//! Dynamic paint: objects that touch a mesh leave something on its vertices - colour, wetness, dents, waves.
use crate::collide::Colliders;
use crate::engine::{self, Kind, Set, Solver, Step};
use crate::frame::{Col, Frame};
use crate::p;
use anyhow::{Result, bail};
use glam::{Mat3, Vec3, Vec4};
use half::f16;
use r3d_core::defs::{Def, PropDef};
use r3d_core::{AttrData, Collection, DataKind, Document, Domain, Id, Modifier, Object};
use r3d_geom::modifier::{Geometry, ModCtx};
use r3d_geom::normals::vertex_normals;
use rayon::prelude::*;
use std::sync::Arc;

pub fn def() -> Def {
	Def::new("dynamic_paint", "Dynamic Paint", r3d_eval::PHYSICS).desc("What objects with Brush touch gets painted, wet, dented or makes waves. Works on vertices: a finer mesh shows more").props([
		PropDef::choice("surface", &["paint", "waves", "dents"]).desc("paint: attributes `paint` (colour) and `wet`. waves: water that is disturbed. dents: snow, sand"),
		p("substeps", 1).range(1.0, 50.0).desc("Steps per frame; fast brushes get more by themselves"),
		PropDef::reference("brushes", DataKind::Collection).desc("Only brushes in here; empty: all"),
		p("dry", 5.0).min(0.0).unit("time").desc("Seconds until wet paint is dry; 0 = never").show_if("surface=paint"),
		p("fade", 0.0).min(0.0).unit("time").desc("Seconds until paint has gone; 0 = it stays").show_if("surface=paint"),
		p("spread", 0.0).min(0.0).unit("length").desc("Wet paint creeps this far per second").show_if("surface=paint"),
		p("wave_speed", 1.0).min(0.0).desc("Metres per second").show_if("surface=waves"),
		p("wave_damping", 0.3).min(0.0).desc("Share of the motion lost per second").show_if("surface=waves"),
		p("still", 0.2).min(0.0).desc("How strongly the water goes back to its height").show_if("surface=waves"),
		p("open_edges", true).desc("Waves run out over the border of the mesh instead of coming back").show_if("surface=waves"),
		p("height", 1.0).desc("Multiplies waves and dents").show_if("surface=waves|dents"),
		p("deepest", 0.0).min(0.0).unit("length").desc("Dents are never deeper; 0 = no limit").show_if("surface=dents"),
		p("heal", 0.0).min(0.0).unit("time").desc("Seconds until a dent has filled up again; 0 = never").show_if("surface=dents"),
		p("rim", 0.3).range(0.0, 1.0).desc("Share of what is pushed away that piles up round the dent").show_if("surface=dents"),
	])
	.props(crate::cloth::span())
}
pub fn brush_def() -> Def {
	Def::new("brush", "Brush", "brush").desc("Leaves marks on meshes that have Dynamic Paint").props([
		PropDef::choice("from", &["mesh", "points"]).desc("The surface and inside of the mesh, or the particles of the object"),
		p("radius", 0.02).min(0.0).unit("length").desc("How far from the surface it still paints"),
		p("strength", 1.0).range(0.0, 1.0),
		PropDef::new("color", Vec3::new(0.8, 0.05, 0.02)).unit("color"),
		p("wetness", 1.0).range(0.0, 1.0),
		p("erase", false).desc("Takes paint away"),
		p("push", 1.0).desc("How strongly it makes waves and dents; below 0 it pulls up"),
	])
}
pub fn init() {
	r3d_core::defs::register(r3d_core::defs::DefKind::Physics, brush_def());
	r3d_geom::modifier::register(def(), show);
	engine::register_kind(Kind { id: "dynamic_paint", make, reads, looks: &[] });
}
fn brushes(doc: &Document, own: Id<Object>, s: &Set) -> Vec<Id<Object>> {
	let l = match s.r::<Collection>("brushes") {
		Some(c) => crate::collide::members(doc, c),
		None => doc.scene_objects(doc.scene),
	};
	let mut l: Vec<_> = l.into_iter().filter(|o| *o != own && doc.objects.get(*o).is_some_and(|o| o.physics.iter().any(|p| p.kind == "brush" && p.show_viewport))).collect();
	l.sort();
	l
}
fn reads(doc: &Document, own: Id<Object>, m: &Modifier) -> Vec<Id<Object>> {
	let Some(def) = r3d_core::defs::def(r3d_core::defs::DefKind::Modifier, &m.kind) else { return Vec::new() };
	brushes(doc, own, &Set { def, params: &m.params })
}

/// Neighbours of each vertex, packed.
#[derive(Clone, Default)]
struct Net {
	at: Vec<u32>,
	next: Vec<u32>,
	/// one over the square of the mean distance to them
	near: Vec<f32>,
	border: Vec<bool>,
	shortest: f32,
}
#[derive(Clone)]
struct Paint {
	net: Arc<Net>,
	/// vertices of this and the last frame, in the world
	p: Vec<Vec3>,
	old: Vec<Vec3>,
	/// colour with its strength multiplied in, and the strength
	paint: Vec<Vec4>,
	wet: Vec<f32>,
	/// height over the mesh and how fast that changes
	h: Vec<f32>,
	v: Vec<f32>,
	shapes: Colliders,
	first: bool,
}
fn mesh(step: &Step) -> Result<(Arc<Geometry>, Vec<Vec3>)> {
	let g = step.input();
	let Some(m) = g.mesh.as_ref().filter(|m| m.verts() > 0) else { bail!("needs a mesh") };
	let t = step.matrix(step.object());
	let p = m.positions.iter().map(|p| t.transform_point3(*p)).collect();
	Ok((g, p))
}
fn make(step: &Step) -> Result<Box<dyn Solver>> {
	let (g, p) = mesh(step)?;
	let m = g.mesh.as_ref().unwrap();
	let n = p.len();
	let mut at = vec![0u32; n + 1];
	m.edges.iter().flatten().for_each(|v| at[*v as usize + 1] += 1);
	(0..n).for_each(|i| at[i + 1] += at[i]);
	let mut next = vec![0u32; at[n] as usize];
	let mut fill = at.clone();
	for e in m.edges.iter() {
		for (a, b) in [(e[0], e[1]), (e[1], e[0])] {
			next[fill[a as usize] as usize] = b;
			fill[a as usize] += 1;
		}
	}
	let mean: Vec<f32> = (0..n).map(|i| { let l = &next[at[i] as usize..at[i + 1] as usize]; l.iter().map(|j| p[i].distance(p[*j as usize])).sum::<f32>() / l.len().max(1) as f32 }).collect();
	let mut uses = vec![0u8; m.edges.len()];
	m.corner_edges.iter().for_each(|e| uses[*e as usize] = uses[*e as usize].saturating_add(1));
	let mut border = vec![false; n];
	m.edges.iter().zip(&uses).filter(|x| *x.1 < 2).for_each(|(e, _)| e.iter().for_each(|v| border[*v as usize] = true));
	let shortest = mean.iter().copied().filter(|l| *l > 0.0).fold(f32::MAX, f32::min);
	let near = mean.iter().map(|l| if *l > 0.0 { 1.0 / (l * l) } else { 0.0 }).collect();
	let mut me = Paint { net: Arc::new(Net { at, next, near, border, shortest }), old: p.clone(), p, paint: vec![Vec4::ZERO; n], wet: vec![0.0; n], h: vec![0.0; n], v: vec![0.0; n], shapes: Colliders::default(), first: true };
	me.go(step, &g)?;
	me.first = false;
	Ok(Box::new(me))
}
impl Solver for Paint {
	fn step(&mut self, step: &Step) -> Result<()> {
		let (g, p) = mesh(step)?;
		if p.len() != self.p.len() {
			bail!("the mesh changed from {} to {} vertices; dynamic paint needs the same ones all the time", self.p.len(), p.len());
		}
		self.old = std::mem::replace(&mut self.p, p);
		self.go(step, &g)
	}
	fn show(&self) -> Frame {
		let half = |v: &mut dyn Iterator<Item = f32>| Col::H(v.map(|x| f16::from_f32(x).to_bits()).collect());
		let mut f = Frame::default();
		if self.paint.iter().any(|p| p.w > 0.0) {
			f = f.with("paint", half(&mut self.paint.iter().flat_map(|p| p.to_array()))).with("wet", half(&mut self.wet.iter().copied()));
		}
		if self.h.iter().any(|h| *h != 0.0) {
			f = f.with("h", Col::F(self.h.clone()));
		}
		f
	}
	fn copy(&self) -> Box<dyn Solver> {
		Box::new(self.clone())
	}
	fn bytes(&self) -> usize {
		self.p.len() * 56 + self.net.next.len() * 4
	}
}
impl Paint {
	fn go(&mut self, step: &Step, g: &Arc<Geometry>) -> Result<()> {
		let s = step.set();
		let doc = step.doc();
		let ids = brushes(doc, step.object(), &s);
		let kind = s.s("surface");
		let entry = |o: Id<Object>| doc.objects.get(o).and_then(|o| o.physics.iter().find(|p| p.kind == "brush" && p.show_viewport)).and_then(Set::physics);
		self.shapes.update_list(step, ids.iter().copied().filter(|o| entry(*o).is_some_and(|e| e.s("from") != "points")).collect(), None);
		let t = step.matrix(step.object());
		let turn = Mat3::from_mat4(t).inverse().transpose();
		let normals: Vec<Vec3> = vertex_normals(g.mesh.as_ref().unwrap()).into_iter().map(|n| (turn * n).normalize_or_zero()).collect();
		// points: the particles of a brush, with their size
		let mut points: Vec<(Id<Object>, crate::cells::Cells, Vec<f32>, f32)> = Vec::new();
		for o in &ids {
			let Some(e) = entry(*o).filter(|e| e.s("from") == "points") else { continue };
			let Some(g) = step.geometry(*o) else { continue };
			let Some(m) = &g.points else { continue };
			let w = step.matrix(*o);
			let p: Vec<Vec3> = m.positions.iter().map(|p| w.transform_point3(*p)).collect();
			let size = Mat3::from_mat4(w).determinant().abs().cbrt();
			let r: Vec<f32> = match m.attrs.get("radius").map(|a| &a.data) {
				Some(AttrData::F32(r)) => r.iter().map(|r| r * size + e.f("radius")).collect(),
				_ => vec![e.f("radius").max(1e-4); p.len()],
			};
			let most = r.iter().copied().fold(1e-4, f32::max);
			points.push((*o, crate::cells::Cells::new(&p, most), r, most));
		}
		let reach = ids.iter().filter_map(|o| entry(*o)).map(|e| e.f("radius")).fold(0.0, f32::max);
		// a brush must not jump over a vertex
		let fine = (reach * 0.7 + self.net.shortest.min(1e3) * 0.7).max(1e-5);
		let mut n = s.i("substeps").max(1) as usize;
		if !self.first {
			n = n.max((self.shapes.travel() / fine).ceil().min(60.0) as usize);
		}
		let dt = step.dt / n as f32;
		let first = self.first;
		for i in 0..n {
			let k = (i + 1) as f32 / n as f32;
			let net = self.net.clone();
			let now: Vec<Vec3> = self.old.iter().zip(&self.p).map(|(a, b)| a.lerp(*b, k)).collect();
			let verts = now.len();
			if kind == "paint" && !first {
				self.dry(&s, dt, &net);
			}
			for c in self.shapes.list.clone() {
				let Some(e) = entry(c.id) else { continue };
				let r = e.f("radius");
				let (lo, hi) = c.bounds(k);
				let (lo, hi) = (lo - r - 1.0, hi + r + 1.0);
				// how much a vertex is touched, and how deep it is inside along its normal
				let touch: Vec<(f32, f32)> = (0..verts)
					.into_par_iter()
					.with_min_len(256)
					.map(|i| {
						let p = now[i];
						if p.cmplt(lo).any() || p.cmpgt(hi).any() {
							return (0.0, 0.0);
						}
						let Some(h) = c.contact(p, k, r.max(1e-4)) else {
							let q = c.pose(k).back(p);
							// far inside a closed brush
							if c.closed() && c.bvh().inside(q) {
								let up = c.bvh().ray(q, c.pose(k).r.conjugate() * -normals[i], 1e3).map_or(0.0, |h| h.t);
								return (1.0, up);
							}
							return (0.0, 0.0);
						};
						if h.dist <= 0.0 && c.closed() {
							let q = c.pose(k).back(p);
							let up = c.bvh().ray(q, c.pose(k).r.conjugate() * -normals[i], 1e3).map_or(0.0, |h| h.t);
							(1.0, up)
						} else {
							(1.0 - (h.dist.abs() / r.max(1e-6)).clamp(0.0, 1.0), 0.0)
						}
					})
					.collect();
				self.put(&kind, &e, &touch);
			}
			if i + 1 == n {
				for (o, cells, r, most) in &points {
					let Some(e) = entry(*o) else { continue };
					let touch: Vec<(f32, f32)> = (0..verts)
						.into_par_iter()
						.with_min_len(256)
						.map(|i| {
							let (mut a, mut d) = (0.0f32, 0.0f32);
							let q = now[i];
							cells.each(q, *most, |j, p, d2| {
								let r = r[j as usize];
								let l = d2.sqrt();
								if l < r {
									a = a.max((2.0 - 2.0 * l / r).min(1.0));
									d = d.max((r * r - d2).sqrt() - (q - p).dot(normals[i]).max(0.0));
								}
							});
							(a, d)
						})
						.collect();
					self.put(&kind, &e, &touch);
				}
			}
			if !first {
				match kind.as_str() {
					"waves" => self.wave(&s, dt, &net),
					"dents" => {
						let heal = s.f("heal");
						if heal > 0.0 {
							let k = (-dt / heal).exp();
							self.h.iter_mut().for_each(|h| *h *= k);
						}
					}
					_ => {}
				}
			}
		}
		let deep = s.f("deepest");
		if kind == "dents" && deep > 0.0 {
			self.h.iter_mut().for_each(|h| *h = h.max(-deep));
		}
		Ok(())
	}
	fn put(&mut self, kind: &str, e: &Set, touch: &[(f32, f32)]) {
		let a = e.f("strength");
		match kind {
			"waves" | "dents" => {
				let push = e.f("push");
				for ((h, v), t) in self.h.iter_mut().zip(&mut self.v).zip(touch) {
					if t.1 > 0.0 {
						let want = -t.1 * push;
						if push >= 0.0 && *h > want || push < 0.0 && *h < want {
							*h += (want - *h) * a;
							*v = 0.0;
						}
					}
				}
			}
			_ => {
				let (c, wet, erase) = (e.v3("color"), e.f("wetness"), e.b("erase"));
				for ((p, w), t) in self.paint.iter_mut().zip(&mut self.wet).zip(touch) {
					let t = t.0 * a;
					if t <= 0.0 {
						continue;
					}
					if erase {
						*p *= 1.0 - t;
						*w *= 1.0 - t;
					} else if t > p.w || p.truncate().distance(c * p.w) > 1e-3 || *w < t * wet {
						// the same brush held still does not get thicker and thicker
						let full = p.w.max(t);
						let mix = p.truncate() * (1.0 - t) + c * t;
						let have = p.w * (1.0 - t) + t;
						*p = (mix * (full / have.max(1e-6))).extend(full);
						*w = w.max(t * wet);
					}
				}
			}
		}
	}
	fn dry(&mut self, s: &Set, dt: f32, net: &Net) {
		let (dry, fade, creep) = (s.f("dry"), s.f("fade"), s.f("spread"));
		if creep > 0.0 {
			let (old, wet) = (self.paint.clone(), self.wet.clone());
			let k = |i: usize| (creep * dt * net.near[i].sqrt()).min(0.4);
			self.paint.par_iter_mut().zip(self.wet.par_iter_mut()).with_min_len(1024).enumerate().for_each(|(i, (p, w))| {
				let l = &net.next[net.at[i] as usize..net.at[i + 1] as usize];
				// the wettest neighbour comes over
				if let Some(j) = l.iter().map(|j| *j as usize).max_by(|a, b| (wet[*a] * old[*a].w).total_cmp(&(wet[*b] * old[*b].w)).then(b.cmp(a)))
					&& wet[j] * old[j].w > *w * p.w
				{
					let k = k(i) * wet[j];
					*p += (old[j] - *p) * k;
					*w += (wet[j] - *w) * k;
				}
			});
		}
		if dry > 0.0 {
			self.wet.iter_mut().for_each(|w| *w = (*w - dt / dry).max(0.0));
		}
		if fade > 0.0 {
			let k = dt / fade;
			self.paint.iter_mut().for_each(|p| if p.w > 0.0 { let a = (p.w - k).max(0.0); *p *= a / p.w; });
		}
	}
	/// The wave equation on the vertices: each is drawn to the mean of its neighbours.
	fn wave(&mut self, s: &Set, dt: f32, net: &Net) {
		let (c, damp, still, open) = (s.f("wave_speed"), s.f("wave_damping"), s.f("still"), s.b("open_edges"));
		// stable only while a wave does not cross an edge in a step
		let n = (c * dt / net.shortest.max(1e-6) * 2.5).ceil().clamp(1.0, 200.0) as usize;
		let h = dt / n as f32;
		let keep = (-damp * h).exp();
		for _ in 0..n {
			let a = &self.h;
			self.v.par_iter_mut().with_min_len(1024).enumerate().for_each(|(i, v)| {
				let l = &net.next[net.at[i] as usize..net.at[i + 1] as usize];
				if l.is_empty() {
					return;
				}
				let m = l.iter().map(|j| a[*j as usize]).sum::<f32>() / l.len() as f32;
				if open && net.border[i] {
					// what comes leaves at the speed of the waves
					*v = c * net.near[i].sqrt() * (m - a[i]);
				} else {
					// the mean of four neighbours at distance d differs by d²/4 times the curvature
					*v = (*v + ((m - a[i]) * 4.0 * net.near[i] * c * c - a[i] * still * still * 10.0) * h) * keep;
				}
			});
			self.h.par_iter_mut().zip(&self.v).with_min_len(4096).for_each(|(x, v)| *x += v * h);
		}
	}
}

fn show(c: &ModCtx, mut g: Geometry) -> Result<Geometry> {
	let Some(view) = engine::shown(c.params) else { return Ok(g) };
	if let Some(e) = &view.error {
		bail!("{e}");
	}
	let (Some(a), Some(m)) = (&view.a, g.mesh.as_mut()) else { return Ok(g) };
	let n = m.verts();
	let b = view.b.as_deref().unwrap_or(a);
	let mix = |name: &str, i: usize| -> f32 {
		let at = |f: &Frame| f.h(name).get(i).map_or(0.0, |v| f16::from_bits(*v).to_f32());
		at(a) + (at(b) - at(a)) * view.k
	};
	match c.s("surface").as_str() {
		"paint" => {
			let p: Vec<Vec4> = (0..n).map(|i| { let v = Vec4::from_array([0, 1, 2, 3].map(|k| mix("paint", i * 4 + k))); if v.w > 0.0 { (v.truncate() / v.w).extend(v.w) } else { Vec4::ZERO } }).collect();
			m.set_attr("paint", Domain::Vertex, AttrData::Vec4(p.into()));
			m.set_attr("wet", Domain::Vertex, AttrData::F32((0..n).map(|i| mix("wet", i)).collect::<Vec<_>>().into()));
		}
		k => {
			let at = |f: &Frame, i: usize| f.f("h").get(i).copied().unwrap_or(0.0);
			let mut h: Vec<f32> = (0..n).map(|i| at(a, i) + (at(b, i) - at(a, i)) * view.k).collect();
			if h.iter().all(|h| *h == 0.0) {
				return Ok(g);
			}
			if k == "dents" && c.f("rim") > 0.0 {
				rim(m, &mut h, c.f("rim"));
			}
			let t = (c.world)(c.object);
			let turn = Mat3::from_mat4(t);
			let back = turn.inverse();
			let high = c.f("height");
			let nn = vertex_normals(m);
			let q: Vec<Vec3> = m.positions.iter().zip(&nn).zip(&h).map(|((p, n), h)| *p + back * ((back.transpose() * *n).normalize_or_zero() * (*h * high))).collect();
			m.positions = q.into();
			m.set_attr(if k == "waves" { "wave" } else { "dent" }, Domain::Vertex, AttrData::F32(h.into()));
		}
	}
	Ok(g)
}
/// Raise the ground round dents by a share of what is missing in them.
fn rim(m: &r3d_core::Mesh, h: &mut [f32], share: f32) {
	let mut f: Vec<f32> = h.iter().map(|h| -h.min(0.0)).collect();
	let mut count = vec![0.0f32; f.len()];
	m.edges.iter().flatten().for_each(|v| count[*v as usize] += 1.0);
	for _ in 0..3 {
		let mut s = vec![0.0f32; f.len()];
		for e in m.edges.iter() {
			s[e[0] as usize] += f[e[1] as usize];
			s[e[1] as usize] += f[e[0] as usize];
		}
		f.iter_mut().zip(&s).zip(&count).for_each(|((f, s), c)| *f = *f * 0.5 + s / c.max(1.0) * 0.5);
	}
	// as much as was taken away, but never a wall
	let (gone, deep) = h.iter().fold((0.0f64, 0.0f32), |a, h| (a.0 - h.min(0.0) as f64, a.1.max(-h)));
	let room: f64 = h.iter().zip(&f).filter(|x| *x.0 > -1e-6).map(|x| *x.1 as f64).sum();
	let k = (gone * share as f64 / room.max(1e-12)) as f32;
	h.iter_mut().zip(&f).filter(|x| *x.0 > -1e-6).for_each(|(h, f)| *h += (f * k).min(deep * 0.5));
}
