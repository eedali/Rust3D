//! Modifiers that change what is stored on the mesh: normals, texture coordinates, weights.
use super::{at, axis_of, def, factor, group, invert, len, object, other_mesh, weights};
use crate::bvh::{Points, Tris};
use crate::edit::deform::falloff;
use crate::flat::corner_faces;
use crate::modifier::{ModCtx, on_mesh, register as reg};
use crate::normals;
use anyhow::{Result, anyhow, bail};
use glam::{Mat2, Mat3, Mat4, Vec2, Vec3, Vec4};
use r3d_core::defs::PropDef;
use r3d_core::{AttrData, Attribute, Camera, Collection, DataKind, Domain, Id, Mesh, Object, attr};
use rayon::prelude::*;

/// Angle of the face at every corner.
fn corner_angles(m: &Mesh) -> Vec<f32> {
	(0..m.faces())
		.into_par_iter()
		.with_min_len(4096)
		.flat_map_iter(|f| {
			let v = m.face_verts(f);
			let p = |i: usize| m.positions[v[i % v.len()] as usize];
			let n = v.len();
			(0..n).map(move |i| {
				let a = (p(i + n - 1) - p(i)).angle_between(p(i + 1) - p(i));
				if a.is_finite() { a } else { 0.0 }
			})
		})
		.collect()
}
pub struct Weighting<'a> {
	pub area: bool,
	pub angle: bool,
	/// 1 = as it is, more = large faces win, near 0 = all alike
	pub power: f32,
	/// faces that differ less than this share count as equal
	pub thresh: f32,
	pub keep_sharp: bool,
	/// only the faces of the greatest strength at a vertex count
	pub strength: Option<&'a [i32]>,
}
/// Normals led by the large faces, so that bevelled shapes look flat where they are flat.
pub fn weighted_normals(m: &Mesh, o: &Weighting) -> Vec<Vec3> {
	let root = if o.keep_sharp { normals::smooth_groups(m) } else { m.corner_verts.to_vec() };
	let n = root.iter().map(|r| *r as usize + 1).max().unwrap_or(0);
	let cf = corner_faces(m);
	let area: Vec<Vec3> = (0..m.faces()).into_par_iter().with_min_len(4096).map(|f| r3d_core::newell(m.face_verts(f).iter().map(|&v| m.positions[v as usize]))).collect();
	let ang = o.angle.then(|| corner_angles(m));
	let w: Vec<f32> = (0..m.corners()).map(|c| (if o.area { area[cf[c] as usize].length() } else { 1.0 }) * ang.as_ref().map_or(1.0, |a| a[c])).collect();
	let mut top = vec![(i32::MIN, 0.0f32); n];
	let force = |c: usize| o.strength.map_or(0, |s| s[cf[c] as usize]);
	for (c, &r) in root.iter().enumerate() {
		let (t, s) = (&mut top[r as usize], force(c));
		if s > t.0 {
			*t = (s, w[c]);
		} else if s == t.0 {
			t.1 = t.1.max(w[c]);
		}
	}
	let mut sum = vec![Vec3::ZERO; n];
	for (c, &r) in root.iter().enumerate() {
		let (s, best) = top[r as usize];
		if force(c) != s || best <= 0.0 {
			continue;
		}
		let k = w[c] / best;
		let k = if 1.0 - k < o.thresh { 1.0 } else { k.powf(o.power) };
		sum[r as usize] += area[cf[c] as usize].normalize_or_zero() * k;
	}
	root.iter().enumerate().map(|(c, &r)| sum[r as usize].normalize_or(area[cf[c] as usize].normalize_or(Vec3::Z))).collect()
}
fn weighted_normal(c: &ModCtx, m: &mut Mesh) -> Result<()> {
	let mode = c.s("mode");
	let w = weights(c, m, "vertex_group", "invert_vertex_group");
	let k = c.f("weight").clamp(1.0, 99.0);
	let str = c.b("use_face_influence").then(|| m.ints("face_strength").cloned()).flatten();
	let n = weighted_normals(m, &Weighting { area: mode != "corner_angle", angle: mode != "face_area", power: k / (100.0 - k), thresh: c.f("thresh"), keep_sharp: c.b("keep_sharp"), strength: str.as_ref().map(|b| &b[..]) });
	set_normals(m, n, &w, 0.0);
	Ok(())
}
/// Take over new corner normals where the group has weight, at most `limit` (radians) away from the old ones.
fn set_normals(m: &mut Mesh, mut n: Vec<Vec3>, w: &Option<Vec<f32>>, limit: f32) {
	if w.is_some() || limit > 0.0 {
		let old = normals::corner_normals(m);
		let cf = corner_faces(m);
		n.par_iter_mut().with_min_len(4096).enumerate().for_each(|(c, n)| {
			let o = old.as_ref().map_or_else(|| m.face_normal(cf[c] as usize), |o| o[c]);
			let k = at(w, m.corner_verts[c] as usize);
			*n = o.lerp(*n, k).normalize_or(o);
			let a = o.angle_between(*n);
			if limit > 0.0 && a > limit {
				*n = o.slerp_to(*n, limit / a);
			}
		});
	}
	m.set_attr(attr::NORMAL, Domain::Corner, AttrData::Vec3(n.into()));
	m.attrs.remove(attr::SHARP_FACE);
}
trait Slerp {
	fn slerp_to(self, b: Vec3, t: f32) -> Vec3;
}
impl Slerp for Vec3 {
	fn slerp_to(self, b: Vec3, t: f32) -> Vec3 {
		let a = self.angle_between(b);
		let axis = self.cross(b).normalize_or(self.any_orthonormal_vector());
		glam::Quat::from_axis_angle(axis, a * t) * self
	}
}

fn normal_edit(c: &ModCtx, m: &mut Mesh) -> Result<()> {
	let w = weights(c, m, "vertex_group", "invert_vertex_group");
	let t = c.object_param("target").map(|o| c.to_local(o));
	let off = c.v3("offset");
	let radial = c.s("mode") == "radial";
	if !radial && t.is_none() {
		bail!("directional normals need a target");
	}
	let mid = t.map_or(off, |t| t.w_axis.truncate() + if radial { off } else { Vec3::ZERO });
	let inv = t.map(Mat3::from_mat4);
	let parallel = c.b("use_direction_parallel");
	let old = normals::corner_normals(m);
	let cf = corner_faces(m);
	let mode = c.s("mix_mode");
	let k = c.f("mix_factor");
	let n: Vec<Vec3> = (0..m.corners())
		.into_par_iter()
		.with_min_len(4096)
		.map(|i| {
			let p = m.positions[m.corner_verts[i] as usize];
			let o = old.as_ref().map_or_else(|| m.face_normal(cf[i] as usize), |o| o[i]);
			let n = if radial {
				// normal of the ellipsoid through the point, in the axes of the target
				let r = inv.map(|t| t.inverse() * (p - mid)).unwrap_or(p - mid);
				inv.map_or(r, |t| t.inverse().transpose() * r).normalize_or(o)
			} else if parallel {
				(mid - off).normalize_or(o)
			} else {
				(mid - p - off).normalize_or(o)
			};
			let q = match mode.as_str() {
				"add" => o + n,
				"sub" => o - n,
				"mul" => o * n,
				_ => n,
			};
			o.lerp(q.normalize_or(o), k).normalize_or(o)
		})
		.collect();
	let lim = c.f("mix_limit");
	set_normals(m, n, &w, if lim >= std::f32::consts::PI { 0.0 } else { lim.max(1e-6) });
	Ok(())
}

fn uv_layer(m: &Mesh, name: &str) -> String {
	if !name.is_empty() {
		name.into()
	} else if !m.active_uv.is_empty() {
		m.active_uv.clone()
	} else {
		m.uv_names().into_iter().next().unwrap_or(attr::UV.into())
	}
}
fn uv_project(c: &ModCtx, m: &mut Mesh) -> Result<()> {
	let mut list: Vec<Id<Object>> = c.object_param("projector").into_iter().collect();
	if let Some(k) = c.value("projectors").as_ref().and_then(|r| r.id::<Collection>()).and_then(|i| c.doc.collections.get(i)) {
		list.extend(k.objects.iter().filter(|o| !list.contains(o)).copied().collect::<Vec<_>>());
	}
	if list.is_empty() {
		bail!("no projector is set");
	}
	let (ax, ay) = (c.f("aspect_x").max(1e-6), c.f("aspect_y").max(1e-6));
	let scale = Vec2::new(c.f("scale_x"), c.f("scale_y")).max(Vec2::splat(1e-6));
	// matrix to the picture, and the direction it looks against
	let list: Vec<(Mat4, Vec3)> = list
		.iter()
		.map(|&o| {
			let t = c.to_local(o);
			let cam = c.doc.objects.get(o).and_then(|o| o.data_id::<Camera>()).and_then(|i| c.doc.cameras.get(i));
			let back = t.transform_vector3(Vec3::Z).normalize_or(Vec3::Z);
			match cam {
				Some(k) => (k.lens_at(Mat4::IDENTITY, ax / ay, None).projection(ax / ay) * t.inverse(), back),
				None => (t.inverse(), back),
			}
		})
		.collect();
	let mut uv = vec![Vec2::ZERO; m.corners()];
	for f in 0..m.faces() {
		let n = m.face_normal(f);
		let (t, _) = list.iter().max_by(|a, b| a.1.dot(n).total_cmp(&b.1.dot(n))).unwrap();
		for i in m.face_range(f) {
			let q = *t * m.positions[m.corner_verts[i] as usize].extend(1.0);
			let q = q.truncate().truncate() / if q.w.abs() < 1e-6 { 1e-6 } else { q.w };
			uv[i] = q / scale * 0.5 + 0.5;
		}
	}
	let name = uv_layer(m, &c.s("uv_layer"));
	m.set_attr(&name, Domain::Corner, AttrData::Vec2(uv.into()));
	Ok(())
}
fn uv_warp(c: &ModCtx, m: &mut Mesh) -> Result<()> {
	let w = weights(c, m, "vertex_group", "invert_vertex_group");
	let name = uv_layer(m, &c.s("uv_layer"));
	let Some(uv) = m.vec2s(&name) else { bail!("the mesh has no UV map{}{}", if name.is_empty() { "" } else { " " }, name) };
	let mut uv = uv.to_vec();
	let mid = c.value("center").vec2();
	let turn = Mat2::from_angle(c.f("rotation")) * Mat2::from_diagonal(c.value("scale").vec2());
	let off = c.value("offset").vec2();
	let (u, v) = (axis_of(&c.s("axis_u")), axis_of(&c.s("axis_v")));
	let t = match (c.object_param("object_from"), c.object_param("object_to")) {
		(Some(a), Some(b)) => Some((c.world)(b).inverse() * (c.world)(a)),
		_ => None,
	};
	uv.par_iter_mut().with_min_len(8192).enumerate().for_each(|(i, q)| {
		let mut p = turn * (*q - mid) + off;
		if let Some(t) = t {
			let mut x = Vec3::ZERO;
			x[u] = p.x;
			x[v] = p.y;
			let x = t.transform_point3(x);
			p = Vec2::new(x[u], x[v]);
		}
		*q = q.lerp(p + mid, at(&w, m.corner_verts[i] as usize));
	});
	m.set_attr(&name, Domain::Corner, AttrData::Vec2(uv.into()));
	Ok(())
}

fn blend_mode(mode: &str, a: f32, b: f32) -> f32 {
	match mode {
		"add" => a + b,
		"sub" => a - b,
		"mul" => a * b,
		"div" => if b.abs() > 1e-9 { a / b } else { a },
		"dif" => (a - b).abs(),
		"avg" => (a + b) * 0.5,
		"min" => a.min(b),
		"max" => a.max(b),
		_ => b,
	}
}
/// Write weights through the mask, spread over 0..1 when asked.
fn store(c: &ModCtx, m: &mut Mesh, name: &str, old: &[f32], mut new: Vec<f32>) {
	if c.b("normalize") {
		let (lo, hi) = new.iter().fold((f32::MAX, f32::MIN), |(a, b), v| (a.min(*v), b.max(*v)));
		if hi - lo > 1e-9 {
			new.iter_mut().for_each(|v| *v = (*v - lo) / (hi - lo));
		}
	}
	let mask = weights(c, m, "mask_vertex_group", "invert_mask_vertex_group");
	let k = c.f("mask_constant");
	let w = new.iter().zip(old).enumerate().map(|(i, (n, o))| (o + (n - o) * k * at(&mask, i)).clamp(0.0, 1.0)).collect::<Vec<f32>>();
	m.set_attr(&format!("{}{name}", attr::GROUP), Domain::Vertex, AttrData::F32(w.into()));
}
fn named(c: &ModCtx, n: &str) -> Result<String> {
	let s = c.s(n);
	if s.is_empty() { Err(anyhow!("no vertex group is chosen")) } else { Ok(s) }
}
fn curve_of(kind: &str, own: &[[f32; 2]], x: f32, inv: bool) -> f32 {
	let x = x.clamp(0.0, 1.0);
	let y = match kind {
		"curve" => crate::curvemap::eval(own, x),
		"linear" => x,
		"step" => (x >= 0.5) as u32 as f32,
		// the names say how it feels going down from 1
		k => falloff(if k == "icon_sphere" { "sphere" } else { k }, x, 0.0),
	};
	if inv { 1.0 - y } else { y }
}
fn weight_edit(c: &ModCtx, m: &mut Mesh) -> Result<()> {
	let name = named(c, "vertex_group")?;
	let old = m.group(&name).map_or_else(|| vec![0.0; m.verts()], |g| g.to_vec());
	let base = c.f("default_weight");
	let (kind, inv) = (c.s("falloff_type"), c.b("invert_falloff"));
	let own = crate::curvemap::points(&c.value("falloff_curve"));
	let (add, cut) = (c.b("use_add").then(|| c.f("add_threshold")), c.b("use_remove").then(|| c.f("remove_threshold")));
	let new = old
		.iter()
		.map(|&w| {
			let member = w > 0.0;
			let x = curve_of(&kind, &own, if member { w } else { base }, inv);
			match (member, add, cut) {
				(true, _, Some(t)) if x <= t => 0.0,
				(true, ..) => x,
				(false, Some(t), _) if x >= t => x,
				_ => 0.0,
			}
		})
		.collect();
	store(c, m, &name, &old, new);
	Ok(())
}
fn weight_mix(c: &ModCtx, m: &mut Mesh) -> Result<()> {
	let name = named(c, "vertex_group_a")?;
	let a = m.group(&name).map_or_else(|| vec![0.0; m.verts()], |g| g.to_vec());
	let b = m.group(&c.s("vertex_group_b")).cloned();
	let (da, db) = (c.f("default_weight_a"), c.f("default_weight_b"));
	let (set, mode) = (c.s("mix_set"), c.s("mix_mode"));
	let new = (0..m.verts())
		.map(|i| {
			let (ia, ib) = (a[i] > 0.0, b.as_ref().is_some_and(|b| b[i] > 0.0));
			let on = match set.as_str() {
				"a" => ia,
				"b" => ib,
				"or" => ia || ib,
				"and" => ia && ib,
				_ => true,
			};
			if on { blend_mode(&mode, if ia { a[i] } else { da }, if ib { b.as_ref().unwrap()[i] } else { db }) } else { a[i] }
		})
		.collect();
	store(c, m, &name, &a, new);
	Ok(())
}
fn weight_near(c: &ModCtx, m: &mut Mesh) -> Result<()> {
	let name = named(c, "vertex_group")?;
	let o = c.object_param("target").ok_or_else(|| anyhow!("no target is set"))?;
	let old = m.group(&name).map_or_else(|| vec![1.0; m.verts()], |g| g.to_vec());
	let world = (c.world)(c.object);
	let p: Vec<Vec3> = m.positions.iter().map(|p| world.transform_point3(*p)).collect();
	let d: Vec<f32> = if c.s("proximity_mode") == "object" {
		let q = (c.world)(o).w_axis.truncate();
		let x = world.w_axis.truncate().distance(q);
		// the whole object at once, or every vertex when the mesh itself is to fade
		if c.b("use_origin") { vec![x; p.len()] } else { p.iter().map(|p| p.distance(q)).collect() }
	} else {
		let mut t = other_mesh(c, o).ok_or_else(|| anyhow!("the target has no surface"))?;
		t.positions.make_mut().iter_mut().for_each(|p| *p = world.transform_point3(*p));
		match c.s("proximity_geometry").as_str() {
			"vertex" => {
				let t = Points::new(&t.positions);
				p.par_iter().map(|p| t.nearest(*p, f32::MAX).map_or(f32::MAX, |x| x.1)).collect()
			}
			k => {
				let t = if k == "edge" {
					// an edge is a triangle without area
					Tris::new(&t.edges.iter().map(|e| [t.positions[e[0] as usize], t.positions[e[1] as usize], t.positions[e[1] as usize]]).collect::<Vec<_>>())
				} else {
					Tris::of(&t).0
				};
				p.par_iter().map(|p| t.nearest(*p, f32::MAX).map_or(f32::MAX, |x| x.point.distance(*p))).collect()
			}
		}
	};
	let (lo, hi) = (c.f("min_dist"), c.f("max_dist"));
	let (kind, inv) = (c.s("falloff_type"), c.b("invert_falloff"));
	let own = crate::curvemap::points(&c.value("falloff_curve"));
	let new = d.iter().zip(&old).map(|(d, o)| if *o > 0.0 { curve_of(&kind, &own, if (hi - lo).abs() < 1e-9 { (*d >= hi) as u32 as f32 } else { (d - lo) / (hi - lo) }, inv) } else { 0.0 }).collect();
	store(c, m, &name, &old, new);
	Ok(())
}

/// How to find the place on the other mesh.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Match {
	Surface,
	Vertex,
	Topology,
	Normal,
}
type Three = [(u32, f32); 3];
fn blend3(d: &AttrData, l: &[Three]) -> AttrData {
	macro_rules! s {
		($b:ident, $k:ident, $z:expr) => {
			AttrData::$k(l.par_iter().with_min_len(4096).map(|t| t.iter().fold($z, |s, &(j, w)| s + if w != 0.0 { $b[j as usize] * w } else { $z })).collect::<Vec<_>>().into())
		};
		($b:ident, $k:ident) => {
			AttrData::$k(l.iter().map(|t| $b[t.iter().max_by(|a, b| a.1.total_cmp(&b.1)).unwrap().0 as usize]).collect())
		};
	}
	match d {
		AttrData::Bool(b) => s!(b, Bool),
		AttrData::I32(b) => s!(b, I32),
		AttrData::F32(b) => s!(b, F32, 0.0),
		AttrData::Vec2(b) => s!(b, Vec2, Vec2::ZERO),
		AttrData::Vec3(b) => s!(b, Vec3, Vec3::ZERO),
		AttrData::Vec4(b) => s!(b, Vec4, Vec4::ZERO),
	}
}
fn mix_attr(old: &AttrData, new: &AttrData, mode: &str, k: impl Fn(usize) -> f32 + Sync) -> AttrData {
	let f = |i: usize, a: f32, b: f32| {
		let w = k(i);
		let t = match mode {
			"above_threshold" => return if a >= w { b } else { a },
			"below_threshold" => return if a < w { b } else { a },
			m => blend_mode(m, a, b),
		};
		a + (t - a) * w
	};
	macro_rules! v {
		($a:ident, $b:ident, $k:ident, $n:expr, $t:ty) => {
			AttrData::$k($a.iter().zip($b.iter()).enumerate().map(|(i, (a, b))| { let mut o = <$t>::ZERO; for j in 0..$n { o[j] = f(i, a[j], b[j]); } o }).collect())
		};
	}
	match (old, new) {
		(AttrData::F32(a), AttrData::F32(b)) => AttrData::F32(a.iter().zip(b.iter()).enumerate().map(|(i, (a, b))| f(i, *a, *b)).collect()),
		(AttrData::Vec2(a), AttrData::Vec2(b)) => v!(a, b, Vec2, 2, Vec2),
		(AttrData::Vec3(a), AttrData::Vec3(b)) => v!(a, b, Vec3, 3, Vec3),
		(AttrData::Vec4(a), AttrData::Vec4(b)) => v!(a, b, Vec4, 4, Vec4),
		(AttrData::Bool(a), AttrData::Bool(b)) => AttrData::Bool(a.iter().zip(b.iter()).enumerate().map(|(i, (a, b))| if k(i) >= 0.5 { *b } else { *a }).collect()),
		(AttrData::I32(a), AttrData::I32(b)) => AttrData::I32(a.iter().zip(b.iter()).enumerate().map(|(i, (a, b))| if k(i) >= 0.5 { *b } else { *a }).collect()),
		_ => new.clone(),
	}
}
/// Carry attributes over from another mesh that lies in the same space. `pick` says which ones. Returns their names.
pub fn transfer(m: &mut Mesh, src: &Mesh, how: Match, reach: f32, mode: &str, k: &(dyn Fn(usize) -> f32 + Sync), pick: impl Fn(&str, &Attribute) -> bool) -> Result<Vec<String>> {
	let mut list: Vec<(String, Attribute)> = src.attrs.iter().filter(|(n, a)| pick(n, a)).map(|(n, a)| (n.clone(), a.clone())).collect();
	if pick(attr::NORMAL, &Attribute { domain: Domain::Corner, data: AttrData::Vec3(Default::default()) }) && !list.iter().any(|x| x.0 == attr::NORMAL) {
		let n = normals::corner_normals(src).unwrap_or_else(|| corner_faces(src).iter().map(|&f| src.face_normal(f as usize)).collect());
		list.push((attr::NORMAL.into(), Attribute { domain: Domain::Corner, data: AttrData::Vec3(n.into()) }));
	}
	let has = |d: Domain| list.iter().any(|a| a.1.domain == d);
	let far = if reach > 0.0 { reach } else { f32::MAX };
	const NONE: Three = [(u32::MAX, 0.0); 3];
	let one = |i: u32| [(i, 1.0), (i, 0.0), (i, 0.0)];
	let cf = corner_faces(m);
	let mut maps: [Vec<Three>; 4] = Default::default();
	if how == Match::Topology {
		if m.verts() != src.verts() || m.corners() != src.corners() || m.faces() != src.faces() || m.edges.len() != src.edges.len() {
			bail!("the meshes are not built alike: {} and {} vertices, {} and {} faces", src.verts(), m.verts(), src.faces(), m.faces());
		}
		for (k, d) in [Domain::Vertex, Domain::Edge, Domain::Face, Domain::Corner].into_iter().enumerate() {
			maps[k] = (0..m.domain_len(d) as u32).map(one).collect();
		}
	} else {
		let (tree, tc, tf) = Tris::of(src);
		let pts = (how == Match::Vertex || tree.is_empty()).then(|| Points::new(&src.positions));
		let vn = if how == Match::Normal { normals::vertex_normals(m) } else { Vec::new() };
		let find = |p: Vec3, n: Vec3| {
			if how == Match::Normal && n != Vec3::ZERO {
				let (a, b) = (tree.ray(p, n, far), tree.ray(p, -n, far));
				return match (a, b) {
					(Some(a), Some(b)) => Some(if a.t <= b.t { a } else { b }),
					(a, b) => a.or(b),
				};
			}
			tree.nearest(p, far)
		};
		if has(Domain::Vertex) {
			maps[0] = (0..m.verts())
				.into_par_iter()
				.with_min_len(1024)
				.map(|v| {
					let p = m.positions[v];
					if let Some(t) = &pts {
						return t.nearest(p, far).map_or(NONE, |x| one(x.0));
					}
					find(p, vn.get(v).copied().unwrap_or(Vec3::ZERO)).map_or(NONE, |h| [0, 1, 2].map(|i| (src.corner_verts[tc[h.tri as usize][i] as usize], h.w[i])))
				})
				.collect();
		}
		if has(Domain::Edge) && !src.edges.is_empty() {
			let mid = |m: &Mesh, e: &[u32; 2]| (m.positions[e[0] as usize] + m.positions[e[1] as usize]) * 0.5;
			let t = Points::new(&src.edges.iter().map(|e| mid(src, e)).collect::<Vec<_>>());
			let dir = |m: &Mesh, e: &[u32; 2]| (m.positions[e[1] as usize] - m.positions[e[0] as usize]).normalize_or_zero();
			maps[1] = m
				.edges
				.par_iter()
				.with_min_len(512)
				.map(|e| {
					// of the edges close by the one that runs along
					let (p, d) = (mid(m, e), dir(m, e));
					let l = t.nearest_k(p, 6, far);
					let near = l.first().map_or(0.0, |x| x.1);
					let len = m.positions[e[0] as usize].distance(m.positions[e[1] as usize]);
					l.iter().max_by(|a, b| {
						let s = |x: &(u32, f32)| dir(src, &src.edges[x.0 as usize]).dot(d).abs() - (x.1 - near) / len.max(1e-9);
						s(a).total_cmp(&s(b))
					})
					.map_or(NONE, |x| one(x.0))
				})
				.collect();
		}
		if has(Domain::Face) && !tree.is_empty() {
			maps[2] = (0..m.faces())
				.into_par_iter()
				.with_min_len(512)
				.map(|f| {
					let v = m.face_verts(f);
					let p = v.iter().map(|&v| m.positions[v as usize]).sum::<Vec3>() / v.len().max(1) as f32;
					find(p, m.face_normal(f)).map_or(NONE, |h| one(tf[h.tri as usize]))
				})
				.collect();
		}
		if has(Domain::Corner) && !tree.is_empty() {
			let mids: Vec<Vec3> = (0..m.faces()).map(|f| m.face_verts(f).iter().map(|&v| m.positions[v as usize]).sum::<Vec3>() / m.face_verts(f).len().max(1) as f32).collect();
			maps[3] = (0..m.corners())
				.into_par_iter()
				.with_min_len(512)
				.map(|i| {
					// a bit towards the middle of the face, so that the corner finds its own side of a seam
					let p = m.positions[m.corner_verts[i] as usize];
					let q = p.lerp(mids[cf[i] as usize], 1e-3);
					let Some(h) = find(q, vn.get(m.corner_verts[i] as usize).copied().unwrap_or(Vec3::ZERO)) else { return NONE };
					let c = tc[h.tri as usize];
					let w = if how == Match::Normal { h.w } else { crate::bvh::closest_on_triangle(p, c.map(|c| src.positions[src.corner_verts[c as usize] as usize])).1 };
					[0, 1, 2].map(|i| (c[i], w[i]))
				})
				.collect();
		}
	}
	let mut done = Vec::new();
	for (name, a) in list {
		let d = a.domain;
		let map = &maps[match d { Domain::Vertex => 0, Domain::Edge => 1, Domain::Face => 2, Domain::Corner => 3 }];
		if map.is_empty() {
			continue;
		}
		let mut old = m.attrs.get(&name).filter(|o| o.domain == d && std::mem::discriminant(&o.data) == std::mem::discriminant(&a.data)).map_or_else(|| a.data.zeros_like(map.len()), |o| o.data.clone());
		if name == attr::NORMAL && !m.attrs.contains_key(&name) {
			let n = normals::corner_normals(m).unwrap_or_else(|| cf.iter().map(|&f| m.face_normal(f as usize)).collect());
			old = AttrData::Vec3(n.into());
		}
		// where nothing was found the old value stays
		let hit: Vec<bool> = map.iter().map(|t| t[0].0 != u32::MAX).collect();
		let safe: Vec<Three> = map.iter().map(|t| if t[0].0 == u32::MAX { [(0, 0.0); 3] } else { *t }).collect();
		if a.data.is_empty() {
			continue;
		}
		let new = blend3(&a.data, &safe);
		let vert = |i: usize| match d {
			Domain::Vertex => i,
			Domain::Edge => m.edges[i][0] as usize,
			Domain::Face => m.face_verts(i)[0] as usize,
			Domain::Corner => m.corner_verts[i] as usize,
		};
		let mut out = mix_attr(&old, &new, mode, |i| if hit[i] { k(vert(i)) } else if mode == "above_threshold" { f32::MAX } else if mode == "below_threshold" { f32::MIN } else { 0.0 });
		if name == attr::NORMAL
			&& let AttrData::Vec3(b) = &mut out
		{
			b.make_mut().iter_mut().for_each(|n| *n = n.normalize_or(Vec3::Z));
			m.attrs.remove(attr::SHARP_FACE);
		}
		if name == attr::MATERIAL {
			m.materials.extend(src.materials.iter().skip(m.materials.len()));
		}
		if d == Domain::Corner && matches!(a.data, AttrData::Vec2(_)) && m.active_uv.is_empty() {
			m.active_uv = name.clone();
		}
		m.set_attr(&name, d, out);
		done.push(name);
	}
	Ok(done)
}
/// Which attributes the switches of the modifier (and of `mesh.data_transfer`) mean.
pub fn picks(on: impl Fn(&str) -> bool, name: &str) -> impl Fn(&str, &Attribute) -> bool {
	let l = ["use_vertex_groups", "use_colors", "use_uvs", "use_normals", "use_sharp", "use_seam", "use_crease", "use_bevel_weight", "use_smooth", "use_material"].map(on);
	let name = name.to_string();
	move |n: &str, a: &Attribute| {
		if !name.is_empty() && n == name {
			return true;
		}
		match n {
			_ if n.starts_with('.') => false,
			_ if n.starts_with(attr::GROUP) => l[0],
			attr::NORMAL => l[3],
			attr::SHARP_EDGE => l[4],
			attr::SEAM => l[5],
			attr::CREASE | attr::CREASE_VERT => l[6],
			attr::BEVEL_EDGE | attr::BEVEL_VERT => l[7],
			attr::SHARP_FACE => l[8],
			attr::MATERIAL => l[9],
			_ => match (&a.data, a.domain) {
				(AttrData::Vec4(_), _) => l[1],
				(AttrData::Vec2(_), Domain::Corner) => l[2],
				_ => false,
			},
		}
	}
}
fn data_transfer(c: &ModCtx, m: &mut Mesh) -> Result<()> {
	let o = c.object_param("object").ok_or_else(|| anyhow!("no object is set"))?;
	let src = if c.b("use_object_transform") { other_mesh(c, o) } else { (c.geometry)(o).and_then(|g| g.mesh.clone()) };
	let src = src.ok_or_else(|| anyhow!("the object has no surface"))?;
	let how = match c.s("mapping").as_str() {
		"nearest_vertex" => Match::Vertex,
		"topology" => Match::Topology,
		"projected" => Match::Normal,
		_ => Match::Surface,
	};
	let w = weights(c, m, "vertex_group", "invert_vertex_group");
	let k = c.f("mix_factor");
	transfer(m, &src, how, c.f("max_distance"), &c.s("mix_mode"), &|v| k * at(&w, v), picks(|n| c.b(n), &c.s("attribute")))?;
	Ok(())
}

fn mask() -> [PropDef; 4] {
	[
		PropDef::new("normalize", false).desc("Spread the result over 0 to 1"),
		factor("mask_constant", 1.0).desc("Strength"),
		PropDef::new("mask_vertex_group", "").desc("Strength from another group"),
		PropDef::new("invert_mask_vertex_group", false),
	]
}
fn curve_props() -> [PropDef; 3] {
	[PropDef::choice("falloff_type", &["linear", "sharp", "smooth", "root", "icon_sphere", "step", "curve"]), crate::curvemap::prop("falloff_curve").show_if("falloff_type=curve"), PropDef::new("invert_falloff", false)]
}

pub(super) fn register() {
	reg(
		def("weighted_normal", "Weighted Normal", "edit", "Let large faces lead the normals, so that flat parts look flat beside bevels", [
			PropDef::choice("mode", &["face_area", "corner_angle", "face_area_with_angle"]),
			PropDef::new("weight", 50).range(1.0, 100.0).desc("50 = by area as it is, more = large faces win, less = all alike"),
			PropDef::new("thresh", 0.01).range(0.0, 10.0).desc("Faces that differ less than this count as equally large"),
			PropDef::new("keep_sharp", false).desc("Do not smooth over sharp edges and flat faces"),
			PropDef::new("use_face_influence", false).desc("Only the faces of the greatest `face_strength` count"),
			group(),
			invert(),
		]),
		|c, g| on_mesh(g, |m| weighted_normal(c, m)),
	);
	reg(
		def("normal_edit", "Normal Edit", "edit", "Point the normals away from a centre or towards an object", [
			PropDef::choice("mode", &["radial", "directional"]),
			object("target"),
			PropDef::new("offset", [0.0f32; 3]).unit("length"),
			PropDef::new("use_direction_parallel", false).desc("The same direction everywhere").show_if("mode=directional"),
			PropDef::choice("mix_mode", &["copy", "add", "sub", "mul"]),
			factor("mix_factor", 1.0),
			PropDef::new("mix_limit", std::f64::consts::PI).unit("angle").desc("Greatest turn away from the old normal"),
			group(),
			invert(),
		]),
		|c, g| on_mesh(g, |m| normal_edit(c, m)),
	);
	reg(
		def(
			"data_transfer",
			"Data Transfer",
			"edit",
			"Take over normals, UVs, colours, weights and edge marks from another mesh",
			[object("object"), PropDef::new("use_object_transform", true).desc("Match the meshes where they stand, not in their own spaces"), PropDef::choice("mapping", &["nearest_surface", "nearest_vertex", "projected", "topology"]).desc("Nearest place on the surface, nearest vertex, along the normal, or the same numbers")]
				.into_iter()
				.chain(["use_vertex_groups", "use_colors", "use_uvs", "use_normals", "use_sharp", "use_seam", "use_crease", "use_bevel_weight", "use_smooth", "use_material"].map(|n| PropDef::new(n, false)))
				.chain([
					PropDef::new("attribute", "").desc("Any other attribute by its name"),
					len("max_distance", 0.0).min(0.0).desc("0 = any distance"),
					PropDef::choice("mix_mode", &["replace", "above_threshold", "below_threshold", "add", "sub", "mul"]),
					factor("mix_factor", 1.0),
					group(),
					invert(),
				]),
		),
		|c, g| on_mesh(g, |m| data_transfer(c, m)),
	);
	reg(
		def("uv_project", "UV Project", "edit", "Project a UV map from other objects or cameras, like slides", [
			PropDef::new("uv_layer", ""),
			object("projector").desc("A camera, or anything whose x and y axes span the picture"),
			PropDef::reference("projectors", DataKind::Collection).desc("More of them; every face takes the one it looks at"),
			PropDef::new("aspect_x", 1.0).min(0.0),
			PropDef::new("aspect_y", 1.0).min(0.0),
			PropDef::new("scale_x", 1.0),
			PropDef::new("scale_y", 1.0),
		]),
		|c, g| on_mesh(g, |m| uv_project(c, m)),
	);
	reg(
		def("uv_warp", "UV Warp", "edit", "Move, turn and scale a UV map, also by objects", [
			PropDef::new("uv_layer", ""),
			PropDef::new("center", Vec2::splat(0.5)),
			PropDef::new("offset", Vec2::ZERO),
			PropDef::new("scale", Vec2::ONE),
			PropDef::new("rotation", 0.0).unit("angle"),
			PropDef::choice("axis_u", &["x", "y", "z"]),
			PropDef::choice("axis_v", &["y", "x", "z"]),
			object("object_from"),
			object("object_to"),
			group(),
			invert(),
		]),
		|c, g| on_mesh(g, |m| uv_warp(c, m)),
	);
	reg(
		def("vertex_weight_edit", "Vertex Weight Edit", "edit", "Change the weights of a vertex group by a curve", [group(), factor("default_weight", 0.0).desc("Weight of vertices outside of the group")].into_iter().chain(curve_props()).chain([PropDef::new("use_add", false).desc("Take in vertices whose weight reaches the limit"), factor("add_threshold", 0.01), PropDef::new("use_remove", false).desc("Throw out vertices at or under the limit"), factor("remove_threshold", 0.01)]).chain(mask())),
		|c, g| on_mesh(g, |m| weight_edit(c, m)),
	);
	reg(
		def(
			"vertex_weight_mix",
			"Vertex Weight Mix",
			"edit",
			"Mix two vertex groups into the first",
			[PropDef::new("vertex_group_a", ""), PropDef::new("vertex_group_b", ""), factor("default_weight_a", 0.0), factor("default_weight_b", 0.0), PropDef::choice("mix_set", &["and", "all", "a", "b", "or"]).desc("Vertices to change: those in both groups, all, or those in one of them"), PropDef::choice("mix_mode", &["set", "add", "sub", "mul", "div", "dif", "avg", "min", "max"])].into_iter().chain(mask()),
		),
		|c, g| on_mesh(g, |m| weight_mix(c, m)),
	);
	reg(
		def(
			"vertex_weight_proximity",
			"Vertex Weight Proximity",
			"edit",
			"Weights from the distance to another object",
			[group(), object("target"), PropDef::choice("proximity_mode", &["geometry", "object"]), PropDef::choice("proximity_geometry", &["face", "edge", "vertex"]).show_if("proximity_mode=geometry"), PropDef::new("use_origin", false).desc("Distance between the two objects instead of from every vertex").show_if("proximity_mode=object"), len("min_dist", 0.0).desc("Weight 0 here"), len("max_dist", 1.0).desc("Weight 1 here")].into_iter().chain(curve_props()).chain(mask()),
		),
		|c, g| on_mesh(g, |m| weight_near(c, m)),
	);
}

#[cfg(test)]
mod tests {
	use super::super::tests::{with, with_in};
	use crate::{prim, testing::*};
	use glam::{Vec2, Vec3};
	use r3d_core::{Object, attr};
	use serde_json::json;
	fn beside(s: &mut r3d_core::Session, m: r3d_core::Mesh, name: &str) {
		let a = s.active().unwrap();
		let id = s.doc.add(m);
		r3d_core::commands::add_object(s, Object::new(name, Some(id.into()))).unwrap();
		s.doc.select_only(&[a]);
	}
	#[test]
	fn normals() {
		// the large faces of a cube with small bevels stay flat
		let mut s = session(&prim::cube(2.0));
		run(&mut s, "mesh.bevel", json!({ "offset": 0.1 }));
		let m = with(&mesh(&s), "weighted_normal", json!({}));
		let n = m.vec3s(attr::NORMAL).unwrap();
		let mut flat = 0;
		for f in 0..m.faces() {
			let q = m.face_normal(f);
			if q.abs().max_element() > 0.999 {
				flat += 1;
				assert!(m.face_range(f).all(|c| n[c].dot(q) > 0.99), "{f}");
			}
		}
		assert_eq!(flat, 6);
		let m = with(&prim::cube(2.0), "normal_edit", json!({}));
		let n = m.vec3s(attr::NORMAL).unwrap();
		assert!((0..m.corners()).all(|c| n[c].distance(m.positions[m.corner_verts[c] as usize].normalize()) < 1e-5));
		let mut c = prim::cube(2.0);
		super::super::set_faces_smooth(&mut c, |_| true, false);
		let m = with(&c, "normal_edit", json!({ "mix_limit": 0.1 }));
		let n = m.vec3s(attr::NORMAL).unwrap();
		assert!((0..m.corners()).all(|c| (n[c].angle_between(m.face_normal(c / 4)) - 0.1).abs() < 1e-3));
	}
	#[test]
	fn data_from_another() {
		// coordinates of a fine grid come from a coarse one
		let src = prim::grid(2.0, 3, 3);
		let mut dst = prim::grid(1.4, 9, 9);
		dst.attrs.clear();
		let mut s = session(&dst);
		s.mode = r3d_core::Mode::Object;
		beside(&mut s, src, "Old");
		for k in ["nearest_surface", "projected"] {
			let m = with_in(&mut s, "data_transfer", json!({ "object": "Old", "use_uvs": true, "use_normals": true, "mapping": k }));
			let uv = m.uvs().unwrap();
			for c in 0..m.corners() {
				let p = m.positions[m.corner_verts[c] as usize].truncate();
				assert!(uv[c].distance(p * 0.5 + 0.5) < 1e-4, "{k} {} {p}", uv[c]);
			}
			assert!(m.vec3s(attr::NORMAL).unwrap().iter().all(|n| n.z > 0.999));
		}
	}
	#[test]
	fn coordinates_and_weights() {
		let g = decorate(prim::grid(2.0, 4, 4), 1);
		let m = with(&g, "uv_warp", json!({ "rotation": std::f64::consts::FRAC_PI_2, "offset": [1.0, 0.0] }));
		for (a, b) in g.uvs().unwrap().iter().zip(m.uvs().unwrap().iter()) {
			assert!((Vec2::new(-(a.y - 0.5), a.x - 0.5) + 0.5 + Vec2::X).distance(*b) < 1e-5);
		}
		let mut s = session(&g);
		s.mode = r3d_core::Mode::Object;
		let me = s.active().unwrap();
		s.run("object.add_camera", json!({ "name": "Cam", "location": [0, 0, 5] })).unwrap();
		s.run("object.add_empty", json!({ "name": "E" })).unwrap();
		s.doc.select_only(&[me]);
		let m = with_in(&mut s, "uv_project", json!({ "projector": "E" }));
		assert!((0..m.corners()).all(|c| m.uvs().unwrap()[c].distance(m.positions[m.corner_verts[c] as usize].truncate() * 0.5 + 0.5) < 1e-5));
		let m = with_in(&mut s, "uv_project", json!({ "projector": "Cam" }));
		let mid = (0..m.corners()).find(|&c| m.positions[m.corner_verts[c] as usize].length() < 1e-6).unwrap();
		assert!(m.uvs().unwrap()[mid].distance(Vec2::splat(0.5)) < 1e-5);
		beside(&mut s, prim::cube(1.0), "Box");
		s.run("object.transform", json!({ "objects": ["Box"], "translate": [2.5, 0, 0] })).unwrap();
		let m = with_in(&mut s, "vertex_weight_proximity", json!({ "vertex_group": "New", "target": "Box", "min_dist": 1.0, "max_dist": 3.0 }));
		let w = m.group("New").unwrap();
		for (p, w) in m.positions.iter().zip(w.iter()) {
			let d = (Vec3::new(2.0, p.y.clamp(-0.5, 0.5), 0.0) - *p).length();
			assert!((w - ((d - 1.0) / 2.0).clamp(0.0, 1.0)).abs() < 1e-5, "{p} {w}");
		}
		let m = with(&g, "vertex_weight_mix", json!({ "vertex_group_a": "G", "vertex_group_b": "G", "mix_mode": "sub" }));
		assert!(m.group("G").unwrap().iter().all(|w| *w == 0.0));
		let m = with(&g, "vertex_weight_edit", json!({ "vertex_group": "G", "use_remove": true, "remove_threshold": 0.5 }));
		assert!(m.group("G").unwrap().iter().zip(g.group("G").unwrap().iter()).all(|(a, b)| *a == if *b > 0.5 { *b } else { 0.0 }));
	}
}
