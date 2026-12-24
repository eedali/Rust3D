//! Hair, fur and grass as a modifier: strands grow out of a surface, more of them fill the space between, and all may
//! swing. The shape follows from the settings alone; only swinging needs a simulation, which moves the grown strands,
//! never the ones between.
//!
//! Every strand is its own chain: pulled back into its shape link by link from the root on (Han & Harada 2012), and kept
//! at its length by following the link before it (Müller et al. 2012).
use crate::cloth::span;
use crate::collide::{self, Colliders};
use crate::engine::{self, Kind, Solver, Step};
use crate::forces::{self, Fields, Weights};
use crate::frame::{Col, Frame};
use crate::{p, rnd};
use anyhow::{Result, bail};
use glam::{Mat3, Mat4, Quat, Vec2, Vec3};
use r3d_core::defs::{Def, PropDef};
use r3d_core::{DataKind, Document, Hair, Id, Image, Mesh, Object, PropMap};
use r3d_geom::bvh::Points;
use r3d_geom::modifier::{Geometry, ModCtx};
use r3d_geom::noise;
use rayon::prelude::*;
use std::sync::Arc;

pub fn def() -> Def {
	Def::new("hair_growth", "Hair", r3d_eval::PHYSICS)
		.desc("Lets hair, fur or grass grow out of a surface")
		.props([
			p("count", 500).range(0.0, 2_000_000.0).desc("Strands that are grown; children fill the space between them"),
			p("seed", 0),
			p("segments", 8).range(1.0, 200.0).desc("Links per strand"),
			p("length", 0.2).min(0.0).unit("length"),
			p("length_random", 0.2).range(0.0, 1.0).desc("Share of the length that chance takes away"),
			p("length_group", "").desc("Vertex group that scales the length"),
			PropDef::reference("length_image", DataKind::Image).desc("Picture whose brightness scales the length, by the UVs"),
			p("density_group", "").desc("Vertex group: more hair where the weight is larger"),
			PropDef::reference("density_image", DataKind::Image).desc("Picture whose brightness says where hair grows"),
			p("comb", Vec3::ZERO).desc("Direction the hair lies in, in the space of the object; its length says how strongly"),
			p("random", 0.15).min(0.0).desc("How much directions differ from strand to strand"),
			p("droop", 0.0).min(0.0).desc("How much strands hang down, without simulation"),
			p("root_radius", 0.0008).min(0.0).unit("length"),
			p("tip_radius", 0.0).min(0.0).unit("length"),
			// ---- children
			p("children", 0).range(0.0, 10_000.0).desc("More strands per grown one"),
			p("clump", 0.0).range(0.0, 1.0).desc("Draw children to the grown strand they stand next to"),
			p("clump_shape", 0.0).range(-1.0, 1.0).desc("Together only at the tip (1), all along (-1)"),
			p("curl", 0.0).min(0.0).unit("length").desc("Radius of curls"),
			p("curl_turns", 3.0).desc("Turns from root to tip"),
			p("curl_random", 0.0).range(0.0, 1.0).desc("0: locks curl together; 1: each strand for itself"),
			p("rough", 0.0).min(0.0).unit("length").desc("Waves that neighbours share"),
			p("rough_size", 0.1).min(0.001).unit("length").desc("Size of those waves"),
			p("rough_tip", 0.0).min(0.0).unit("length").desc("How far tips go astray"),
			p("rough_random", 0.0).min(0.0).unit("length").desc("Frizz: each strand for itself"),
			// ---- motion
			p("dynamics", false).desc("Swing with the motion of the object, wind and gravity"),
			p("substeps", 8).range(1.0, 200.0).show_if("dynamics=true"),
			p("stiffness", 0.5).range(0.0, 1.0).desc("How firmly strands keep their shape").show_if("dynamics=true"),
			p("stiffness_tip", 0.2).range(0.0, 1.0).desc("The same at the tip").show_if("dynamics=true"),
			p("slow", 1.0).min(0.0).desc("Share of the speed lost per second").show_if("dynamics=true"),
			p("air", 1.0).min(0.0).desc("How much moving air takes hold").show_if("dynamics=true"),
			p("skin", true).desc("Strands do not go into the surface they grow from").show_if("dynamics=true"),
			p("gap", 0.002).min(0.0).unit("length").desc("Room kept in front of colliders").show_if("dynamics=true"),
			p("show_emitter", true).desc("Show the surface as well"),
			PropDef::reference("material", DataKind::Material).desc("Material of the hair; empty: that of the object"),
		])
		.props(collide::props())
		.props(forces::weights())
		.props(span())
}

/// Settings, for the solver and the modifier alike.
struct Style<'a> {
	doc: &'a Document,
	def: Arc<Def>,
	params: &'a PropMap,
}
impl Style<'_> {
	fn f(&self, n: &str) -> f32 {
		self.def.get(self.params, n).f32()
	}
	fn i(&self, n: &str) -> i64 {
		self.def.get(self.params, n).as_i64().unwrap_or(0)
	}
	fn s(&self, n: &str) -> String {
		self.def.get(self.params, n).as_str().unwrap_or_default().to_string()
	}
	fn image(&self, n: &str) -> Option<&Image> {
		self.doc.images.get(self.def.get(self.params, n).as_ref()?.id()?)
	}
}
/// Where a strand grows: on which triangle, and where on it.
#[derive(Clone, Copy)]
struct Root {
	tri: u32,
	w: Vec3,
	long: f32,
}
struct Skin {
	tris: Vec<[u32; 3]>,
	corners: Vec<[u32; 3]>,
	n: Vec<Vec3>,
}
impl Skin {
	fn new(m: &Mesh) -> Skin {
		let corners = m.tris().0;
		let tris: Vec<[u32; 3]> = corners.iter().map(|t| t.map(|c| m.corner_verts[c as usize])).collect();
		let mut n = vec![Vec3::ZERO; m.verts()];
		for t in &tris {
			let [a, b, c] = t.map(|v| m.positions[v as usize]);
			let x = (b - a).cross(c - a);
			t.iter().for_each(|v| n[*v as usize] += x);
		}
		Skin { tris, corners, n }
	}
	/// Place and turn of a root: Z is the normal.
	fn frame(&self, p: &[Vec3], r: &Root) -> (Vec3, Mat3) {
		let t = self.tris[r.tri as usize];
		let [a, b, c] = t.map(|v| p[v as usize]);
		let n = (self.n[t[0] as usize] * r.w.x + self.n[t[1] as usize] * r.w.y + self.n[t[2] as usize] * r.w.z).normalize_or((b - a).cross(c - a).normalize_or(Vec3::Z));
		let x = (b - a) - n * (b - a).dot(n);
		let x = x.normalize_or(n.any_orthonormal_vector());
		(a * r.w.x + b * r.w.y + c * r.w.z, Mat3::from_cols(x, n.cross(x), n))
	}
	fn uv(&self, m: &Mesh, r: &Root) -> Vec2 {
		m.uvs().map_or(Vec2::ZERO, |u| { let [a, b, c] = self.corners[r.tri as usize].map(|c| u[c as usize]); a * r.w.x + b * r.w.y + c * r.w.z })
	}
}
/// Choose places. The areas come from the mesh as it was modelled, so that hair does not wander when the skin bends.
fn roots(st: &Style, own: Option<&Mesh>, m: &Mesh, skin: &Skin, n: usize, seed: u32) -> Result<Vec<Root>> {
	let still = own.filter(|o| o.verts() == m.verts() && o.corners() == m.corners()).map_or(&m.positions, |o| &o.positions);
	let find = |name: &str| -> Result<Option<&r3d_core::Buf<f32>>> {
		let g = st.s(name);
		match (g.as_str(), m.group(&g)) {
			("", _) => Ok(None),
			(_, Some(w)) => Ok(Some(w)),
			(g, None) => bail!("no vertex group '{g}'"),
		}
	};
	let (dense, long) = (find("density_group")?, find("length_group")?);
	let (dense_map, long_map) = (st.image("density_image"), st.image("length_image"));
	let mut sum = Vec::with_capacity(skin.tris.len());
	let mut all = 0.0f64;
	for t in &skin.tris {
		let [a, b, c] = t.map(|v| still[v as usize]);
		let w = dense.map_or(1.0, |w| t.iter().map(|v| w[*v as usize].max(0.0)).sum::<f32>() / 3.0);
		all += ((b - a).cross(c - a).length() * w) as f64;
		sum.push(all);
	}
	if all <= 0.0 {
		return Ok(Vec::new());
	}
	let shrink = st.f("length_random");
	Ok((0..n as u32)
		.into_par_iter()
		.with_min_len(512)
		.filter_map(|i| {
			// a few tries: where the picture or the group says no, look for another place
			(0..12).find_map(|k| {
				let q = |j: u32| rnd(seed, i, k * 8 + j);
				let r = q(0) as f64 + q(1) as f64 / 16_777_216.0;
				let t = sum.partition_point(|s| *s <= r * all).min(sum.len() - 1);
				let (a, b) = (q(2).sqrt(), q(3));
				let w = Vec3::new(1.0 - a, a * (1.0 - b), a * b);
				let mix = |g: &r3d_core::Buf<f32>| { let v = skin.tris[t]; g[v[0] as usize] * w.x + g[v[1] as usize] * w.y + g[v[2] as usize] * w.z };
				let mut root = Root { tri: t as u32, w, long: 1.0 };
				if let Some(g) = dense {
					let v = skin.tris[t].iter().map(|v| g[*v as usize]).sum::<f32>() / 3.0;
					if q(4) * v.max(1e-6) > mix(g) {
						return None;
					}
				}
				let look = |i: &Image| { let c = noise::sample(i, skin.uv(m, &root)); (c.x + c.y + c.z) / 3.0 };
				if dense_map.is_some_and(|i| q(5) > look(i)) {
					return None;
				}
				let l = long.map_or(1.0, mix) * long_map.map_or(1.0, look) * (1.0 - shrink * q(6));
				root.long = l;
				Some(root)
			})
		})
		.filter(|r| r.long > 1e-4)
		.collect())
}
/// Points of a grown strand in the frame of its root, before gravity.
fn grown(st: &Style, i: u32, r: &Root, f: &Mat3, down: Vec3) -> Vec<Vec3> {
	let n = st.i("segments").max(1) as usize;
	let (length, random, comb, droop) = (st.f("length") * r.long, st.f("random"), st.def.get(st.params, "comb").vec3(), st.f("droop"));
	let seed = st.i("seed") as u32;
	let k = comb.length();
	let wild = Vec3::new(rnd(seed, i, 200) * 2.0 - 1.0, rnd(seed, i, 201) * 2.0 - 1.0, rnd(seed, i, 202) - 0.5) * random;
	let lie = if k > 1e-6 { f.transpose() * (comb / k) } else { Vec3::ZERO };
	let mut d = (Vec3::Z + wild + lie * (k * 0.5)).normalize_or(Vec3::Z);
	let fall = f.transpose() * down;
	let step = length / n as f32;
	let mut out = vec![Vec3::ZERO];
	for j in 0..n {
		out.push(out[j] + d * step);
		// lying down more towards the tip, but never into the skin
		d += (lie * k + fall * droop) * (1.0 / n as f32) * 1.5;
		if d.z < 0.02 && out[j + 1].z < length * 0.1 {
			d.z = 0.02;
		}
		d = d.normalize_or(Vec3::Z);
	}
	out
}
fn own_mesh(doc: &Document, o: Id<Object>) -> Option<&Mesh> {
	doc.objects.get(o)?.data_id::<Mesh>().and_then(|m| doc.meshes.get(m))
}
const DOWN: Vec3 = Vec3::NEG_Z;

// ---- swinging
#[derive(Clone)]
struct Sway {
	n: usize,
	roots: Arc<Vec<Root>>,
	/// shape in the frame of the root
	rest: Arc<Vec<Vec3>>,
	x: Vec<Vec3>,
	v: Vec<Vec3>,
	/// places and turns of the roots a frame ago
	at: Vec<(Vec3, Mat3)>,
	col: Colliders,
}
fn anchors(m: &Mesh, skin: &Skin, roots: &[Root], t: Mat4) -> Vec<(Vec3, Mat3)> {
	let turn = Mat3::from_mat4(t);
	roots.par_iter().with_min_len(512).map(|r| { let (p, f) = skin.frame(&m.positions, r); (t.transform_point3(p), turn * f) }).collect()
}
fn style<'a>(step: &'a Step) -> Style<'a> {
	let s = step.set();
	Style { doc: step.doc(), def: s.def.clone(), params: s.params }
}
fn make(step: &Step) -> Result<Box<dyn Solver>> {
	let st = style(step);
	let s = step.set();
	let g = step.input();
	if !s.b("dynamics") {
		return Ok(Box::new(Nothing));
	}
	let Some(m) = g.mesh.as_ref().filter(|m| m.faces() > 0) else { bail!("needs a mesh with faces to grow on") };
	let skin = Skin::new(m);
	let roots = roots(&st, own_mesh(step.doc(), step.object()), m, &skin, s.i("count").max(0) as usize, s.i("seed") as u32)?;
	let n = s.i("segments").max(1) as usize + 1;
	let rest: Vec<Vec3> = roots.par_iter().enumerate().with_min_len(256).map(|(i, r)| { let f = skin.frame(&m.positions, r).1; let mut l = grown(&st, i as u32, r, &f, Vec3::ZERO); l.truncate(n); l }).flatten().collect();
	let at = anchors(m, &skin, &roots, step.matrix(step.object()));
	let x: Vec<Vec3> = at.par_iter().zip(rest.par_chunks(n)).flat_map_iter(|((p, f), r)| r.iter().map(move |q| *p + *f * *q)).collect();
	let mut me = Sway { n, v: vec![Vec3::ZERO; x.len()], x, rest: Arc::new(rest), roots: Arc::new(roots), at, col: Colliders::default() };
	me.colliders(step, &g);
	Ok(Box::new(me))
}
impl Sway {
	fn colliders(&mut self, step: &Step, g: &Arc<Geometry>) {
		let s = step.set();
		let skin = s.b("skin").then(|| (step.object(), g.clone()));
		self.col.update_with(step, step.object(), &s, skin);
	}
}
/// Share of a pull that is left after a time, so that more steps are not stiffer.
fn firm(k: f32, h: f32) -> f32 {
	if k >= 1.0 { 1.0 } else { 1.0 - (1.0 - k).powf(h * 120.0) }
}
impl Solver for Sway {
	fn step(&mut self, step: &Step) -> Result<()> {
		let s = step.set();
		let g = step.input();
		let Some(m) = g.mesh.as_ref() else { bail!("the mesh is gone") };
		let skin = Skin::new(m);
		if self.roots.iter().any(|r| r.tri as usize >= skin.tris.len()) {
			bail!("the surface has fewer faces than at the first frame");
		}
		let to = anchors(m, &skin, &self.roots, step.matrix(step.object()));
		let from = std::mem::replace(&mut self.at, to);
		self.colliders(step, &g);
		let steps = s.i("substeps").max(1) as usize;
		let h = step.dt / steps as f32;
		if h <= 0.0 {
			return Ok(());
		}
		let w = Weights::of(&s);
		let fields = Fields::gather(step, &s);
		let g = step.gravity() * w.gravity;
		let (stiff, tip, slow, air, gap) = (s.f("stiffness"), s.f("stiffness_tip"), s.f("slow"), s.f("air"), s.f("gap"));
		let n = self.n;
		let (at, rest, col) = (&self.at, &self.rest, &self.col);
		let most = col.thickest() + gap;
		self.x.par_chunks_mut(n).zip(self.v.par_chunks_mut(n)).enumerate().with_min_len(8).for_each(|(i, (x, v))| {
			let r = &rest[i * n..(i + 1) * n];
			let mut old = vec![Vec3::ZERO; n];
			let mut free = vec![0.0f32; n];
			let (qa, qb) = (Quat::from_mat3(&unit(from[i].1)), Quat::from_mat3(&unit(at[i].1)));
			let size = at[i].1.x_axis.length();
			let len: Vec<f32> = (1..n).map(|k| r[k].distance(r[k - 1]) * size).collect();
			for j in 0..steps {
				let (k0, k1) = (j as f32 / steps as f32, (j + 1) as f32 / steps as f32);
				let root = from[i].0.lerp(at[i].0, k1);
				let turn = qa.slerp(qb, k1);
				old.copy_from_slice(x);
				let calm = (-slow * h).exp();
				for k in 2..n {
					let mut a = g;
					if !fields.is_empty() {
						let f = fields.at(x[k], v[k], j as f32 * h, &w);
						a += f.acc;
						if f.windy {
							// a hair is so light that it nearly goes with the air
							a += (f.air - v[k]) * (air * 8.0).min(0.9 / h);
						}
					}
					x[k] += (v[k] * calm + a * h) * h;
				}
				// root and first link belong to the skin
				x[0] = root;
				x[1] = root + turn * (r[1] * size);
				// ---- back into its shape, link by link
				let mut q = turn;
				for k in 2..n {
					// the turn of the link before, carried on
					let was = q * (r[k - 1] - r[k - 2]);
					q = Quat::from_rotation_arc(was.normalize_or(Vec3::Z), (x[k - 1] - x[k - 2]).normalize_or(Vec3::Z)) * q;
					let want = x[k - 1] + q * ((r[k] - r[k - 1]) * size);
					let f = firm(stiff + (tip - stiff) * (k - 2) as f32 / (n - 2).max(1) as f32, h);
					let d = (want - x[k]) * f;
					x[k] += d * 0.6;
					if k > 2 {
						x[k - 1] -= d * 0.4;
					}
				}
				for _ in 0..2 {
					for k in 1..n {
						let d = x[k] - x[k - 1];
						let l = d.length().max(1e-9);
						let e = d * ((l - len[k - 1]) / l);
						if k == 1 {
							continue;
						}
						if k == 2 {
							x[k] -= e;
						} else {
							x[k] -= e * 0.5;
							x[k - 1] += e * 0.5;
						}
					}
				}
				if !col.is_empty() {
					for k in 2..n {
						let way = x[k].distance(old[k]) + col.travel() / steps as f32;
						free[k] -= way;
						if free[k] > most {
							continue;
						}
						let reach = most * 1.5 + way * 4.0;
						let start = x[k];
						let mut near = reach;
						let mut p = start;
						col.each(start, old[k], k0, k1, reach, |c| {
							let room = col.list[c.which].thickness + gap;
							let d = c.dist + (p - start).dot(c.normal);
							near = near.min(d);
							if d < room {
								p += c.normal * (room - d);
								let go = p - old[k] - c.moved / steps as f32;
								let side = go - c.normal * go.dot(c.normal);
								p -= side * (col.list[c.which].friction * 0.5).min(1.0);
							}
						});
						free[k] = near;
						x[k] = p;
					}
				}
				// the length is exact at the end: each follows the one before
				for k in 2..n {
					let d = x[k] - x[k - 1];
					x[k] = x[k - 1] + d.normalize_or(turn * Vec3::Z) * len[k - 1];
				}
				for k in 0..n {
					v[k] = (x[k] - old[k]) / h;
				}
			}
		});
		if self.x.par_iter().any(|p| !p.is_finite()) {
			bail!("the strands flew apart: use more substeps");
		}
		Ok(())
	}
	fn show(&self) -> Frame {
		Frame::default().with("p", Col::V(self.x.clone()))
	}
	fn copy(&self) -> Box<dyn Solver> {
		Box::new(self.clone())
	}
	fn bytes(&self) -> usize {
		self.x.len() * 24 + self.roots.len() * 48
	}
}
fn unit(m: Mat3) -> Mat3 {
	let x = m.x_axis.normalize_or(Vec3::X);
	let z = m.z_axis.normalize_or(Vec3::Z);
	let y = z.cross(x).normalize_or(Vec3::Y);
	Mat3::from_cols(y.cross(z), y, z)
}
/// Hair that only stands there has no state.
struct Nothing;
impl Solver for Nothing {
	fn step(&mut self, _: &Step) -> Result<()> {
		Ok(())
	}
	fn show(&self) -> Frame {
		Frame::default()
	}
	fn copy(&self) -> Box<dyn Solver> {
		Box::new(Nothing)
	}
	fn bytes(&self) -> usize {
		1
	}
}

fn show(c: &ModCtx, mut g: Geometry) -> Result<Geometry> {
	let Some(m) = g.mesh.as_ref().filter(|m| m.faces() > 0).cloned() else { bail!("needs a mesh with faces to grow on") };
	let st = Style { doc: c.doc, def: c.def.clone(), params: c.params };
	let skin = Skin::new(&m);
	let own = own_mesh(c.doc, c.object);
	let seed = c.i("seed") as u32;
	let parents = roots(&st, own, &m, &skin, c.i("count").max(0) as usize, seed)?;
	let n = c.i("segments").max(1) as usize + 1;
	let at = (c.world)(c.object);
	let down = (Mat3::from_mat4(at).inverse() * DOWN).normalize_or(DOWN);
	let mut x: Vec<Vec3> = Vec::new();
	if c.b("dynamics")
		&& let Some(v) = engine::shown(c.params)
	{
		if let Some(e) = &v.error {
			bail!("{e}");
		}
		if let Some(a) = &v.a {
			let back = at.inverse();
			let (a, b) = (a.v("p"), v.b.as_ref().map(|b| b.v("p")).filter(|b| b.len() == a.v("p").len()));
			if a.len() == parents.len() * n {
				x = a.par_iter().enumerate().with_min_len(4096).map(|(i, p)| back.transform_point3(b.map_or(*p, |b| p.lerp(b[i], v.k)))).collect();
			}
		}
	}
	if x.is_empty() {
		let down = if c.b("dynamics") { Vec3::ZERO } else { down };
		x = parents.par_iter().enumerate().with_min_len(256).flat_map_iter(|(i, r)| { let (p, f) = skin.frame(&m.positions, r); grown(&st, i as u32, r, &f, down).into_iter().map(move |q| p + f * q).collect::<Vec<_>>() }).collect();
	}
	let kids = c.i("children").max(0) as usize;
	let extra = if kids > 0 && !parents.is_empty() { roots(&st, own, &m, &skin, (parents.len() * kids).min(20_000_000), seed ^ 0x5bd1_e995)? } else { Vec::new() };
	let base: Vec<Vec3> = x.iter().step_by(n).copied().collect();
	let near = Points::new(&base);
	let (clump, shape) = (c.f("clump"), c.f("clump_shape"));
	let (curl, turns, alone) = (c.f("curl"), c.f("curl_turns"), c.f("curl_random"));
	let (rough, wave, astray, frizz) = (c.f("rough"), c.f("rough_size"), c.f("rough_tip"), c.f("rough_random"));
	let style = |i: u32, lead: u32, guide: &[Vec3], s: &mut [Vec3]| {
		let start = s[0];
		let mut before = (s[1] - s[0]).normalize_or(Vec3::Z);
		let mut side = before.any_orthonormal_vector();
		let phase = (rnd(seed, lead, 300) * (1.0 - alone) + rnd(seed, i, 301) * alone) * std::f32::consts::TAU;
		let away = Vec3::new(rnd(seed, i, 302) - 0.5, rnd(seed, i, 303) - 0.5, rnd(seed, i, 304) - 0.5) * 2.0;
		let plain: Vec<Vec3> = s.to_vec();
		for k in 1..n {
			let t = k as f32 / (n - 1) as f32;
			let mut p = plain[k];
			if clump > 0.0 {
				let a = clump * t.powf((2.0f32).powf(shape * 3.0));
				p = p.lerp(guide[k], a);
			}
			let d = (plain[k] - plain[k - 1]).normalize_or(before);
			side = Quat::from_rotation_arc(before, d) * side;
			before = d;
			if curl > 0.0 {
				let (y, x) = (phase + turns * t * std::f32::consts::TAU).sin_cos();
				let r = curl * (t * 4.0).min(1.0);
				p += (side * x + d.cross(side) * y) * r;
			}
			if rough > 0.0 {
				let q = plain[k] / wave;
				p += Vec3::new(noise::clouds(q, 2), noise::clouds(q + Vec3::splat(17.3), 2), noise::clouds(q + Vec3::splat(41.9), 2)) * (rough * t);
			}
			if frizz > 0.0 {
				let q = start * 97.0 + Vec3::splat(i as f32 * 0.731) + Vec3::splat(t * 6.0);
				p += Vec3::new(noise::clouds(q, 1), noise::clouds(q + Vec3::splat(7.7), 1), noise::clouds(q + Vec3::splat(23.1), 1)) * (frizz * t);
			}
			s[k] = p + away * (astray * t * t);
		}
	};
	let uv = m.uvs().is_some();
	let mut points = x.clone();
	if curl + rough + frizz + astray > 0.0 {
		points.par_chunks_mut(n).enumerate().with_min_len(128).for_each(|(i, s)| style(i as u32, i as u32, &x[i * n..(i + 1) * n], s));
	}
	let long = |i: usize| parents[i].long.max(1e-6);
	let more: Vec<Vec3> = extra
		.par_iter()
		.enumerate()
		.with_min_len(128)
		.flat_map_iter(|(i, r)| {
			let p = skin.frame(&m.positions, r).0;
			let l = near.nearest_k(p, 3, f32::MAX);
			let w: Vec<f32> = l.iter().map(|x| 1.0 / (x.1 + 1e-6)).collect();
			let all: f32 = w.iter().sum();
			let mut s = vec![p; n];
			for ((g, _), w) in l.iter().zip(&w) {
				let q = &x[*g as usize * n..(*g as usize + 1) * n];
				let k = w / all * (r.long / long(*g as usize)).min(4.0);
				for j in 1..n {
					s[j] += (q[j] - q[0]) * k;
				}
			}
			let lead = l[0].0;
			style(parents.len() as u32 + i as u32, lead, &x[lead as usize * n..(lead as usize + 1) * n], &mut s);
			s
		})
		.collect();
	points.extend(more);
	let count = points.len() / n;
	let roots_uv: Vec<Vec2> = if uv { parents.iter().chain(&extra).map(|r| skin.uv(&m, r)).collect() } else { Vec::new() };
	let materials = match c.value("material").as_ref().and_then(|r| r.id()) {
		Some(x) => vec![x],
		None => m.materials.clone(),
	};
	g.hair = Some(Hair { name: "Hair".into(), points: points.into(), offsets: (0..=count as u32).map(|i| i * n as u32).collect::<Vec<_>>().into(), roots: roots_uv.into(), surface: c.object, root_radius: c.f("root_radius"), tip_radius: c.f("tip_radius"), materials, ..Default::default() });
	if !c.b("show_emitter") {
		g.mesh = None;
	}
	Ok(g)
}
pub fn init() {
	r3d_geom::modifier::register(def(), show);
	let looks = &["root_radius", "tip_radius", "children", "clump", "clump_shape", "curl", "curl_turns", "curl_random", "rough", "rough_size", "rough_tip", "rough_random", "show_emitter", "material"];
	engine::register_kind(Kind { id: "hair_growth", make, reads: crate::cloth::reads, looks });
}
