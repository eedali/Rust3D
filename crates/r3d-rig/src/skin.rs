//! The `armature` modifier: a mesh that follows bones.
use crate::bones::{Rig, rig_of};
use anyhow::{Result, anyhow, bail};
use glam::{Mat3, Mat4, Quat, Vec3};
use parking_lot::Mutex;
use r3d_core::defs::{Def, PropDef};
use r3d_core::{Armature, AttrData, Buf, DataKind, Document, Domain, Id, Mesh, Modifier, Object, attr, decompose};
use r3d_eval::World;
use r3d_geom::modifier::{self, ModCtx, on_mesh};
pub use r3d_geom::skin::{Binding, linear};
use r3d_geom::skin::{Rest, Skin};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHasher};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, LazyLock};

/// Positions before the first of several armature modifiers.
const INPUT: &str = ".armature_input";
const PART: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reach {
	pub groups: bool,
	pub envelopes: bool,
}
/// Weight of a point in the envelope of a bone: full inside, falling to nothing over the distance around it.
pub fn envelope(rig: &Rig, i: usize, p: Vec3) -> f32 {
	let [r0, r1, far, weight] = rig.envelope[i];
	let q = rig.inv[i].transform_point3(p);
	let l = rig.length[i].max(1e-9);
	let u = (q.y / l).clamp(0.0, 1.0);
	let d = q.distance(Vec3::Y * (u * l)) - (r0 + (r1 - r0) * u);
	if d <= 0.0 {
		weight
	} else if d >= far {
		0.0
	} else {
		let k = 1.0 - d / far;
		weight * k * k
	}
}
type Kept = FxHashMap<u64, Arc<Binding>>;
static KEPT: LazyLock<Mutex<Kept>> = LazyLock::new(Default::default);
/// `to` takes the mesh into the space of the armature.
pub fn bind(m: &Mesh, rig: &Rig, how: Reach, to: Mat4) -> Arc<Binding> {
	let mut h = FxHasher::default();
	(rig.skin_key, m.verts(), how.groups, how.envelopes).hash(&mut h);
	let groups: Vec<(u32, &Buf<f32>)> = if how.groups { rig.names.iter().enumerate().filter(|(i, _)| rig.deform[*i]).filter_map(|(i, n)| Some((i as u32, m.group(n)?))).filter(|(_, g)| g.len() == m.verts()).collect() } else { Vec::new() };
	groups.iter().for_each(|(i, g)| (i, g.key()).hash(&mut h));
	let placed = how.envelopes || !rig.bendy.is_empty();
	if placed {
		m.positions.key().hash(&mut h);
		to.to_cols_array().iter().for_each(|v| v.to_bits().hash(&mut h));
	}
	let k = h.finish();
	if let Some(b) = KEPT.lock().get(&k) {
		return b.clone();
	}
	let mut held: Vec<Buf<f32>> = groups.iter().map(|g| g.1.clone()).collect();
	held.dedup_by(|a, b| a.same(b));
	let mut lists: Vec<Vec<(u32, f32)>> = vec![Vec::new(); m.verts()];
	let n = m.verts();
	lists.par_chunks_mut(PART).enumerate().for_each(|(c, part)| {
		let from = c * PART;
		for (i, g) in &groups {
			for (l, w) in part.iter_mut().zip(&g[from..(from + PART).min(n)]) {
				if *w > 0.0 {
					l.push((*i, *w));
				}
			}
		}
		for (j, l) in part.iter_mut().enumerate() {
			let p = to.transform_point3(m.positions[from + j]);
			if how.envelopes && l.is_empty() {
				l.extend((0..rig.len()).filter(|b| rig.deform[*b]).map(|b| (b as u32, envelope(rig, b, p))).filter(|x| x.1 > 0.0));
			}
			let sum: f32 = l.iter().map(|x| x.1).sum();
			l.sort_by(|a, b| b.1.total_cmp(&a.1));
			let mut out = Vec::with_capacity(l.len());
			for (b, w) in l.iter() {
				let first = rig.first[*b as usize];
				let joints = rig.first[*b as usize + 1] - first;
				if joints == 1 {
					out.push((first, w / sum));
				} else {
					// between the two nearest joints of a bendy bone
					let n = joints - 2;
					let y = rig.inv[*b as usize].transform_point3(p).y / rig.length[*b as usize].max(1e-9);
					let u = y.clamp(0.0, 1.0) * n as f32;
					let k = (u as u32).min(n - 1);
					let f = u - k as f32;
					out.push((first + 1 + k, w / sum * (1.0 - f)));
					if f > 0.0 {
						out.push((first + 2 + k, w / sum * f));
					}
				}
			}
			*l = out;
		}
	});
	let mut b = Binding { start: Vec::with_capacity(n + 1), held: (held, if placed { m.positions.clone() } else { Buf::default() }), ..Default::default() };
	b.start.push(0);
	for l in &lists {
		b.slot.extend(l.iter().map(|x| x.0));
		b.weight.extend(l.iter().map(|x| x.1));
		b.start.push(b.slot.len() as u32);
	}
	let b = Arc::new(b);
	let mut c = KEPT.lock();
	if c.len() > 128 {
		c.clear();
	}
	c.insert(k, b.clone());
	b
}
/// Kavan, Collins, Zara, O'Sullivan, "Skinning with Dual Quaternions", 2007: the rigid parts are blended as dual
/// quaternions, scale and shear before them as matrices.
pub fn dual(b: &Binding, skin: &[Mat4], from: &[Vec3], to: &mut [Vec3], mut turns: Option<&mut [Mat3]>) {
	let parts: Vec<([f32; 8], Mat3)> = skin
		.par_iter()
		.with_min_len(64)
		.map(|m| {
			let q = rotation(*m);
			(pack(q, m.w_axis.truncate()), Mat3::from_quat(q).transpose() * Mat3::from_mat4(*m))
		})
		.collect();
	let rigid = parts.iter().all(|p| p.1.abs_diff_eq(Mat3::IDENTITY, 1e-5));
	let one = |v: usize, p: Vec3| -> (Vec3, Quat, Mat3) {
		let (s, e) = (b.start[v] as usize, b.start[v + 1] as usize);
		if s == e {
			return (p, Quat::IDENTITY, Mat3::IDENTITY);
		}
		let mut a = [0f32; 8];
		let mut size = Mat3::ZERO;
		let lead = &parts[b.slot[s] as usize].0;
		for (k, w) in b.slot[s..e].iter().zip(&b.weight[s..e]) {
			let (d, m) = &parts[*k as usize];
			let w2 = if d[0] * lead[0] + d[1] * lead[1] + d[2] * lead[2] + d[3] * lead[3] < 0.0 { -w } else { *w };
			for i in 0..8 {
				a[i] += d[i] * w2;
			}
			if !rigid {
				size += *m * *w;
			}
		}
		let p = if rigid { p } else { size * p };
		let (q, t) = unpack(&a);
		(q * p + t, q, size)
	};
	to.par_chunks_mut(PART).zip(from.par_chunks(PART)).enumerate().for_each(|(c, (to, from))| to.iter_mut().zip(from).enumerate().for_each(|(i, (t, p))| *t = one(c * PART + i, *p).0));
	if let Some(turns) = &mut turns {
		turns.par_iter_mut().zip(from).enumerate().for_each(|(v, (t, p))| {
			let (_, q, s) = one(v, *p);
			*t = Mat3::from_quat(q) * if rigid { Mat3::IDENTITY } else { s };
		});
	}
}
fn rotation(m: Mat4) -> Quat {
	Quat::from_mat3(&decompose(m).1).normalize()
}
fn pack(q: Quat, t: Vec3) -> [f32; 8] {
	let d = Quat::from_xyzw(t.x, t.y, t.z, 0.0) * q * 0.5;
	[q.x, q.y, q.z, q.w, d.x, d.y, d.z, d.w]
}
fn unpack(a: &[f32; 8]) -> (Quat, Vec3) {
	let l = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2] + a[3] * a[3]).sqrt().max(1e-20);
	let q = Quat::from_xyzw(a[0] / l, a[1] / l, a[2] / l, a[3] / l);
	let d = Quat::from_xyzw(a[4] / l, a[5] / l, a[6] / l, a[7] / l);
	let t = d * q.conjugate();
	(q, Vec3::new(t.x, t.y, t.z) * 2.0)
}
/// Add a rigid motion to a weighted sum of dual quaternions.
pub fn add_dual(sum: &mut [f32; 8], m: Mat4, w: f32) {
	let d = pack(rotation(m), m.w_axis.truncate());
	let s = if d[0] * sum[0] + d[1] * sum[1] + d[2] * sum[2] + d[3] * sum[3] < 0.0 { -w } else { w };
	sum.iter_mut().zip(d).for_each(|(a, d)| *a += d * s);
}
pub fn dual_matrix(sum: &[f32; 8]) -> Mat4 {
	let (q, t) = unpack(sum);
	Mat4::from_rotation_translation(q, t)
}

fn def() -> Def {
	Def::new("armature", "Armature", "deform").desc("Moves the mesh with the bones of an armature. armature.bind sets it up with weights").props([
		PropDef::reference("object", DataKind::Object).desc("The armature"),
		PropDef::new("use_vertex_groups", true).desc("Vertex groups named like bones"),
		PropDef::new("use_envelopes", false).desc("Vertices no group moves follow the bones whose envelopes they are in"),
		PropDef::new("preserve_volume", false).desc("Dual quaternions: joints do not collapse when they twist"),
		PropDef::new("vertex_group", "").desc("Limits the effect"),
		PropDef::new("invert", false),
		PropDef::new("multi_modifier", false).desc("Deform the shape as it was before the armature modifier above, and mix the two by the vertex group"),
	])
}
/// What moves the mesh: the binding to the bones and their matrices, in the space of the mesh.
fn bones_of(c: &ModCtx, m: &Mesh) -> Result<(Arc<Binding>, Vec<Mat4>)> {
	let Some(arm) = c.object_param("object") else { bail!("choose an armature object") };
	let data = c.doc.objects.get(arm).and_then(Object::data_id::<Armature>).ok_or_else(|| anyhow!("'{}' is not an armature", c.doc.objects.get(arm).map_or("", |o| &o.name)))?;
	let (Some(rig), Some(pose)) = (rig_of(c.doc, data), (c.geometry)(arm)) else { bail!("the armature has no pose") };
	if pose.instances.len() != *rig.first.last().unwrap() as usize {
		bail!("the armature has no pose");
	}
	let out = c.to_local(arm);
	let back = out.inverse();
	let how = Reach { groups: c.b("use_vertex_groups"), envelopes: c.b("use_envelopes") };
	Ok((bind(m, &rig, how, back), pose.instances.iter().map(|p| out * p.matrix * back).collect()))
}
/// The plain case, which a graphics card can do as well.
fn late(c: &ModCtx, m: &Mesh, old: Option<&Skin>) -> Option<Skin> {
	if c.b("preserve_volume") || c.b("multi_modifier") || !c.s("vertex_group").is_empty() || m.attrs.contains_key(attr::NORMAL) {
		return None;
	}
	let (b, matrices) = bones_of(c, m).ok()?;
	let rest = old.map(|s| &s.rest).filter(|r| Arc::ptr_eq(&r.binding, &b) && r.positions.same(&m.positions)).cloned();
	Some(Skin { rest: rest.unwrap_or_else(|| Arc::new(Rest::new(m.positions.clone(), b))), matrices: Arc::new(matrices) })
}
fn run(c: &ModCtx, m: &mut Mesh) -> Result<()> {
	let (b, skin) = bones_of(c, m)?;
	let first = m.vec3s(INPUT).cloned().filter(|p| c.b("multi_modifier") && p.len() == m.verts());
	let mask = m.group(&c.s("vertex_group")).cloned();
	let from = first.as_ref().unwrap_or(&m.positions).clone();
	let mut to = vec![Vec3::ZERO; from.len()];
	let mut turns = m.vec3s(attr::NORMAL).map(|_| vec![Mat3::IDENTITY; from.len()]);
	if c.b("preserve_volume") { dual(&b, &skin, &from, &mut to, turns.as_deref_mut()) } else { linear(&b, &skin, &from, &mut to, turns.as_deref_mut()) }
	if let Some(g) = &mask {
		let inv = c.b("invert");
		let now = &m.positions;
		to.par_iter_mut().enumerate().for_each(|(i, p)| *p = now[i].lerp(*p, if inv { 1.0 - g[i] } else { g[i] }));
	}
	if let Some(t) = turns {
		let cv = m.corner_verts.clone();
		if let Some(AttrData::Vec3(n)) = m.attrs.get_mut(attr::NORMAL).map(|a| &mut a.data) {
			n.make_mut().par_iter_mut().zip(&cv[..]).for_each(|(n, v)| {
				let w = mask.as_ref().map_or(1.0, |g| if c.params.get("invert").and_then(|v| v.as_bool()).unwrap_or(false) { 1.0 - g[*v as usize] } else { g[*v as usize] });
				let k = t[*v as usize];
				// directions across the surface go with the cofactors
				let k = Mat3::from_cols(k.y_axis.cross(k.z_axis), k.z_axis.cross(k.x_axis), k.x_axis.cross(k.y_axis));
				*n = n.lerp((k * *n).normalize_or(*n), w).normalize_or(*n);
			});
		}
	}
	let more = c.doc.objects.get(c.object).is_some_and(|o| o.modifiers.iter().any(|m| m.kind == "armature" && m.params.get("multi_modifier").and_then(|v| v.as_bool()) == Some(true)));
	if more {
		m.set_attr(INPUT, Domain::Vertex, AttrData::Vec3(from));
	}
	m.positions = to.into();
	Ok(())
}
/// An armature modifier with a pose, ready to be used on any positions of its mesh.
pub struct Mover {
	binding: Arc<Binding>,
	skin: Vec<Mat4>,
	dual: bool,
	mask: Option<Buf<f32>>,
	invert: bool,
}
impl Mover {
	/// Bones that are not in `on` move by the matrices given instead of by their pose.
	pub fn new(doc: &Document, world: &World, mesh: Id<Object>, k: &Modifier, still: Option<(&[bool], &[Mat4])>) -> Result<Mover> {
		let flag = |n: &str| k.params.get(n).and_then(|v| v.as_bool());
		let arm = k.params.get("object").and_then(|v| v.as_ref()).and_then(|r| r.id::<Object>());
		let (Some(arm), Some(m)) = (arm, doc.objects.get(mesh).and_then(|o| doc.meshes.get(o.data_id::<Mesh>()?))) else { bail!("there is nothing to deform") };
		let (Some(rig), Some(pose)) = (doc.objects.get(arm).and_then(|a| rig_of(doc, a.data_id::<Armature>()?)), world.poses.get(&arm)) else { bail!("the armature has no pose") };
		let out = world.matrix(mesh).inverse() * world.matrix(arm);
		let back = out.inverse();
		let binding = bind(m, &rig, Reach { groups: flag("use_vertex_groups").unwrap_or(true), envelopes: flag("use_envelopes").unwrap_or(false) }, back);
		let mut skin = pose.skin.clone();
		for i in 0..rig.len() {
			for s in &mut skin[rig.first[i] as usize..rig.first[i + 1] as usize] {
				*s = out * still.filter(|l| !l.0[i]).map_or(*s, |l| l.1[i]) * back;
			}
		}
		let mask = k.params.get("vertex_group").and_then(|v| v.as_str()).and_then(|g| m.group(g)).cloned();
		Ok(Mover { binding, skin, dual: flag("preserve_volume").unwrap_or(false), mask, invert: flag("invert").unwrap_or(false) })
	}
	fn share(&self, i: usize) -> f32 {
		self.mask.as_ref().map_or(1.0, |g| if self.invert { 1.0 - g[i] } else { g[i] })
	}
	pub fn go(&self, from: &[Vec3]) -> Vec<Vec3> {
		let mut to = vec![Vec3::ZERO; from.len()];
		if self.dual { dual(&self.binding, &self.skin, from, &mut to, None) } else { linear(&self.binding, &self.skin, from, &mut to, None) }
		if self.mask.is_some() {
			to.iter_mut().enumerate().for_each(|(i, p)| *p = from[i].lerp(*p, self.share(i)));
		}
		to
	}
	/// What happens to each vertex, as a matrix.
	pub fn matrices(&self, from: &[Vec3]) -> Vec<Mat4> {
		let (mut to, mut turns) = (vec![Vec3::ZERO; from.len()], vec![Mat3::IDENTITY; from.len()]);
		if self.dual { dual(&self.binding, &self.skin, from, &mut to, Some(&mut turns)) } else { linear(&self.binding, &self.skin, from, &mut to, Some(&mut turns)) }
		(0..from.len())
			.map(|i| {
				let mut m = Mat4::from_mat3(turns[i]);
				m.w_axis = (to[i] - turns[i] * from[i]).extend(1.0);
				let w = self.share(i);
				if w == 1.0 { m } else { Mat4::IDENTITY * (1.0 - w) + m * w }
			})
			.collect()
	}
}
pub fn register() {
	modifier::register(def(), |c, g| on_mesh(g, |m| run(c, m)));
	modifier::register_late("armature", late);
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::f32::consts::PI;
	/// A tube along Y from 0 to 2 with two bones, weights going over between 0.5 and 1.5.
	fn tube() -> (Vec<Vec3>, Vec<[u32; 3]>, Binding) {
		let (n, k) = (48u32, 40u32);
		let mut p = Vec::new();
		let mut b = Binding { start: vec![0], ..Default::default() };
		for j in 0..=k {
			let y = 2.0 * j as f32 / k as f32;
			for i in 0..n {
				let a = 2.0 * PI * i as f32 / n as f32;
				p.push(Vec3::new(a.cos(), y, a.sin()));
				let w = (y - 0.5).clamp(0.0, 1.0);
				let mut l = [(0, 1.0 - w), (1, w)];
				l.sort_by(|a, b| b.1.total_cmp(&a.1));
				for (s, w) in l {
					b.slot.push(s);
					b.weight.push(w);
				}
				b.start.push(b.slot.len() as u32);
			}
		}
		let mut t = Vec::new();
		for j in 0..k {
			for i in 0..n {
				let (a, b2, c, d) = (j * n + i, j * n + (i + 1) % n, (j + 1) * n + i, (j + 1) * n + (i + 1) % n);
				t.push([a, c, b2]);
				t.push([b2, c, d]);
			}
		}
		// flat ends
		for i in 1..n - 1 {
			t.push([0, i, i + 1]);
			t.push([k * n, k * n + i + 1, k * n + i]);
		}
		(p, t, b)
	}
	fn volume(p: &[Vec3], t: &[[u32; 3]]) -> f32 {
		t.iter().map(|t| p[t[0] as usize].dot(p[t[1] as usize].cross(p[t[2] as usize])) / 6.0).sum::<f32>().abs()
	}
	#[test]
	fn a_twisted_tube_keeps_its_volume_with_dual_quaternions() {
		let (p, t, b) = tube();
		let v = volume(&p, &t);
		assert!((v - 2.0 * PI).abs() < 0.05, "{v}");
		let skin = [Mat4::IDENTITY, Mat4::from_rotation_y(0.95 * PI)];
		let mut q = vec![Vec3::ZERO; p.len()];
		dual(&b, &skin, &p, &mut q, None);
		assert!(q.iter().all(|q| (q.x.hypot(q.z) - 1.0).abs() < 1e-4), "every ring keeps its radius");
		let dq = volume(&q, &t);
		linear(&b, &skin, &p, &mut q, None);
		let lin = volume(&q, &t);
		assert!((dq / v - 1.0).abs() < 0.01 && lin / v < 0.85, "{v} dual {dq} linear {lin}");
	}
	#[test]
	fn both_agree_with_the_matrix_when_one_bone_moves_a_vertex() {
		let (p, _, _) = tube();
		let b = Binding { start: (0..=p.len() as u32).collect(), slot: vec![0; p.len()], weight: vec![1.0; p.len()], ..Default::default() };
		let m = Mat4::from_translation(Vec3::new(1.0, -2.0, 0.5)) * Mat4::from_rotation_x(2.5) * Mat4::from_scale(Vec3::new(1.0, 2.0, 0.5));
		let (mut a, mut c) = (vec![Vec3::ZERO; p.len()], vec![Vec3::ZERO; p.len()]);
		linear(&b, &[m], &p, &mut a, None);
		dual(&b, &[m], &p, &mut c, None);
		for i in 0..p.len() {
			let w = m.transform_point3(p[i]);
			assert!(a[i].distance(w) < 1e-5 && c[i].distance(w) < 2e-5, "{w} {} {}", a[i], c[i]);
		}
		let r = Mat4::from_rotation_translation(Quat::from_rotation_z(1.0), Vec3::X);
		let mut s = [0.0; 8];
		add_dual(&mut s, r, 0.3);
		add_dual(&mut s, r, 0.7);
		assert!(dual_matrix(&s).abs_diff_eq(r, 1e-6));
	}
}
