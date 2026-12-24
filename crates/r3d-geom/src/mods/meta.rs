//! Metaballs: every vertex is a ball, and balls that come near each other melt together (after Blinn 1982 and the
//! "metaballs" of Nishimura et al. 1985, whose fields end at a radius).
//!
//! The field of a ball is `stiffness * (1 - d² / radius²)³`, and the surface lies where the sum of all fields is
//! `threshold`. Attributes of the vertices make them differ.
use super::{def, factor, len, set_faces_smooth};
use crate::flat;
use crate::modifier::{Geometry, ModCtx, register as reg};
use crate::voxel::{Grid, Place};
use anyhow::{Result, bail};
use glam::{Mat4, Quat, Vec3, Vec4};
use r3d_core::defs::PropDef;
use r3d_core::{AttrData, Domain, Collection, DataKind, Id, Mesh, Object};
use rayon::prelude::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Form {
	#[default]
	Ball,
	/// a line along x
	Capsule,
	/// a rectangle in x and y
	Plane,
	/// a ball stretched by its size
	Ellipsoid,
	/// a box
	Cube,
}
pub const FORMS: [&str; 5] = ["ball", "capsule", "plane", "ellipsoid", "cube"];
impl Form {
	fn of(i: i32) -> Form {
		[Form::Ball, Form::Capsule, Form::Plane, Form::Ellipsoid, Form::Cube].get(i.max(0) as usize).copied().unwrap_or_default()
	}
}
#[derive(Clone, Copy, Debug)]
pub struct Ball {
	pub form: Form,
	pub at: Vec3,
	pub turn: Quat,
	/// half sizes of the core of long, flat and square ones; the stretch of an ellipsoid
	pub size: Vec3,
	pub radius: f32,
	pub stiffness: f32,
	/// takes away instead
	pub negative: bool,
	/// from the space of the ball into that of the mesh
	pub to: Mat4,
}
impl Default for Ball {
	fn default() -> Self {
		Ball { form: Form::Ball, at: Vec3::ZERO, turn: Quat::IDENTITY, size: Vec3::ONE, radius: 1.0, stiffness: 2.0, negative: false, to: Mat4::IDENTITY }
	}
}
impl Ball {
	fn field(&self, q: Vec3) -> f32 {
		let s = self.size.abs();
		let d = match self.form {
			Form::Ball => q,
			Form::Capsule => Vec3::new(q.x - q.x.clamp(-s.x, s.x), q.y, q.z),
			Form::Plane => Vec3::new(q.x - q.x.clamp(-s.x, s.x), q.y - q.y.clamp(-s.y, s.y), q.z),
			Form::Ellipsoid => q / s.max(Vec3::splat(1e-6)),
			Form::Cube => q - q.clamp(-s, s),
		};
		let k = 1.0 - d.length_squared() / (self.radius * self.radius);
		if k <= 0.0 {
			return 0.0;
		}
		let v = self.stiffness * k * k * k;
		if self.negative { -v } else { v }
	}
	/// Half of the box it lies in, in its own space.
	fn reach(&self) -> Vec3 {
		let (s, r) = (self.size.abs(), self.radius);
		match self.form {
			Form::Ball => Vec3::splat(r),
			Form::Capsule => Vec3::new(s.x + r, r, r),
			Form::Plane => Vec3::new(s.x + r, s.y + r, r),
			Form::Ellipsoid => s.max(Vec3::splat(1e-6)) * r,
			Form::Cube => s + r,
		}
	}
	fn matrix(&self) -> Mat4 {
		self.to * Mat4::from_rotation_translation(self.turn, self.at)
	}
	/// The box in the space of the mesh.
	fn bounds(&self) -> (Vec3, Vec3) {
		let m = self.matrix();
		let (c, r) = (m.w_axis.truncate(), self.reach());
		let half = m.x_axis.truncate().abs() * r.x + m.y_axis.truncate().abs() * r.y + m.z_axis.truncate().abs() * r.z;
		(c - half, c + half)
	}
}

/// The common surface of all balls, in squares of about `step`.
pub fn surface(l: &[Ball], step: f32, threshold: f32) -> Result<Mesh> {
	if step.is_nan() || step <= 0.0 {
		bail!("the resolution has to be larger than 0");
	}
	let good: Vec<(Ball, Mat4, Vec3, Vec3)> = l.iter().filter(|b| b.radius > 0.0 && b.stiffness > 0.0).map(|b| { let (lo, hi) = b.bounds(); (*b, b.matrix().inverse(), lo, hi) }).filter(|b| b.1.is_finite() && b.2.is_finite() && b.3.is_finite()).collect();
	// only what adds something can have a surface
	let (lo, hi) = good.iter().filter(|b| !b.0.negative).fold((Vec3::MAX, Vec3::MIN), |(a, b), x| (a.min(x.2), b.max(x.3)));
	if !lo.is_finite() || lo.x > hi.x {
		return Ok(Mesh { face_offsets: vec![0].into(), ..Default::default() });
	}
	let n = ((hi - lo) / step).ceil();
	let dims = [n.x, n.y, n.z].map(|n| n as usize + 3);
	if dims.iter().map(|d| *d as f64).product::<f64>() > 6e8 {
		bail!("{} x {} x {} cells are too many; take a coarser resolution", dims[0], dims[1], dims[2]);
	}
	let origin = lo - Vec3::splat(step);
	let sheet = dims[0] * dims[1];
	let mut v = vec![-threshold.max(1e-6); sheet * dims[2]];
	v.par_chunks_mut(sheet).enumerate().for_each(|(z, v)| {
		let pz = origin.z + z as f32 * step;
		for (b, inv, lo, hi) in good.iter().filter(|b| b.2.z <= pz && pz <= b.3.z) {
			let from = ((*lo - origin) / step).ceil().max(Vec3::ZERO);
			let to = ((*hi - origin) / step).floor();
			for y in from.y as usize..=(to.y.max(-1.0) as isize).min(dims[1] as isize - 1).max(-1) as usize {
				for x in from.x as usize..=(to.x as usize).min(dims[0] - 1) {
					let p = origin + Vec3::new(x as f32, y as f32, z as f32) * step;
					v[x + dims[0] * y] += b.field(inv.transform_point3(p));
				}
			}
		}
	});
	let (mut p, q) = Grid::of_field(dims, origin, step, &v).surface(Place::Mean);
	drop(v);
	// from the mean of the crossings onto the surface itself
	let near = Near::new(&good, lo, hi);
	p.par_iter_mut().with_min_len(512).for_each(|p| {
		let h = step * 0.05;
		for _ in 0..2 {
			let f = |x: Vec3| near.of(x).map(|i| good[*i as usize].0.field(good[*i as usize].1.transform_point3(x))).sum::<f32>();
			let g = Vec3::new(f(*p + Vec3::X * h) - f(*p - Vec3::X * h), f(*p + Vec3::Y * h) - f(*p - Vec3::Y * h), f(*p + Vec3::Z * h) - f(*p - Vec3::Z * h)) / (2.0 * h);
			let d = g * ((threshold - f(*p)) / g.length_squared().max(1e-12));
			if d.is_finite() {
				*p += d.clamp_length_max(step * 0.35);
			}
		}
	});
	let mut out = Mesh { positions: p.into(), face_offsets: (0..=q.len() as u32).map(|i| 4 * i).collect(), corner_verts: q.into_flattened().into(), ..Default::default() };
	let (e, ce) = flat::find_edges(out.verts(), &out.face_offsets, &out.corner_verts, &[]);
	(out.edges, out.corner_edges) = (e.into(), ce.into());
	Ok(out)
}
/// Which balls may be felt at a place: boxes over everything.
struct Near {
	lo: Vec3,
	size: Vec3,
	n: usize,
	boxes: Vec<Vec<u32>>,
}
impl Near {
	fn new(l: &[(Ball, Mat4, Vec3, Vec3)], lo: Vec3, hi: Vec3) -> Near {
		let n = ((l.len() as f32).cbrt().ceil() as usize * 2).clamp(1, 48);
		let size = ((hi - lo) / n as f32).max(Vec3::splat(1e-9));
		let mut s = Near { lo, size, n, boxes: vec![Vec::new(); n * n * n] };
		for (i, b) in l.iter().enumerate() {
			let (a, z) = (s.cell(b.2 - size * 0.1), s.cell(b.3 + size * 0.1));
			for z_ in a[2]..=z[2] {
				for y in a[1]..=z[1] {
					for x in a[0]..=z[0] {
						s.boxes[x + n * (y + n * z_)].push(i as u32);
					}
				}
			}
		}
		s
	}
	fn cell(&self, p: Vec3) -> [usize; 3] {
		let q = ((p - self.lo) / self.size).to_array();
		q.map(|v| (v.max(0.0) as usize).min(self.n - 1))
	}
	fn of(&self, p: Vec3) -> impl Iterator<Item = &u32> {
		let c = self.cell(p);
		self.boxes[c[0] + self.n * (c[1] + self.n * c[2])].iter()
	}
}

/// The balls of a mesh: its vertices with their attributes, and settings for those without.
pub fn balls(m: &Mesh, radius: f32, stiffness: f32, form: Form, size: Vec3, to: Mat4) -> Vec<Ball> {
	let (r, s, f, z, t, n) = (m.floats("radius"), m.floats("stiffness"), m.ints("form"), m.vec3s("size"), m.vec4s("rotation"), m.bools("negative"));
	(0..m.verts())
		.map(|i| Ball {
			form: f.map_or(form, |f| Form::of(f[i])),
			at: m.positions[i],
			turn: t.map_or(Quat::IDENTITY, |t| Quat::from_vec4(t[i]).normalize()),
			size: z.map_or(size, |z| z[i]),
			radius: radius * r.map_or(1.0, |r| r[i]),
			stiffness: s.map_or(stiffness, |s| s[i]),
			negative: n.is_some_and(|n| n[i] != 0),
			to,
		})
		.filter(|b| b.turn.is_finite())
		.collect()
}
fn run(c: &ModCtx, m: Option<&Mesh>) -> Result<Mesh> {
	let form = Form::of(FORMS.iter().position(|f| *f == c.s("form")).unwrap_or(0) as i32);
	let (radius, stiffness, size) = (c.f("radius"), c.f("stiffness"), c.v3("size"));
	let mut l = m.map_or_else(Vec::new, |m| balls(m, radius, stiffness, form, size, Mat4::IDENTITY));
	let with: Option<Id<Collection>> = c.value("collection").as_ref().and_then(|r| r.id());
	if let Some(id) = with {
		let mut seen: Vec<Id<Object>> = vec![c.object];
		for k in c.doc.collection_tree(id) {
			for &o in &c.doc.collections.get(k).unwrap().objects {
				if seen.contains(&o) {
					continue;
				}
				seen.push(o);
				let Some(x) = c.doc.objects.get(o) else { continue };
				let to = c.to_local(o);
				match x.data.and_then(|d| d.id::<Mesh>()).and_then(|d| c.doc.meshes.get(d)) {
					// what the vertices are, not what modifiers made of them
					Some(m) => l.extend(balls(m, radius, stiffness, form, size, to)),
					None if x.data.is_none() => l.push(Ball { form, size, radius, stiffness, to, ..Default::default() }),
					None => {}
				}
			}
		}
	}
	let step = if c.render { c.f("render_resolution") } else { c.f("resolution") };
	let mut out = surface(&l, step, c.f("threshold"))?;
	if let Some(m) = m {
		(out.name, out.materials) = (m.name.clone(), m.materials.clone());
	}
	if !c.b("use_smooth_shade") {
		set_faces_smooth(&mut out, |_| true, false);
	}
	Ok(out)
}

pub(super) fn register() {
	reg(
		def("metaballs", "Metaballs", "generate", "Every vertex becomes a ball, and balls that come near each other melt together. The vertex attributes radius, stiffness, negative, form, size and rotation make them differ", [
			len("resolution", 0.2).min(0.0).desc("Size of the faces in the viewport"),
			len("render_resolution", 0.1).min(0.0).desc("Size of the faces in renders"),
			factor("threshold", 0.6).desc("Where the surface lies: small melts early and is thick, large is thin"),
			len("radius", 1.0).min(0.0).desc("How far a ball is felt; times the attribute radius"),
			PropDef::new("stiffness", 2.0).min(0.0).desc("How strong a ball is in its middle: small ones only show where several meet"),
			PropDef::choice("form", &FORMS),
			PropDef::new("size", Vec3::ONE).desc("Half length of the line, half sides of the rectangle and the box, stretch of the ellipsoid").show_if("form=capsule|plane|ellipsoid|cube"),
			PropDef::reference("collection", DataKind::Collection).desc("Objects whose vertices melt in, too; empties count as one ball each"),
			PropDef::new("use_smooth_shade", true),
		]),
		|c, g| {
			let m = run(c, g.mesh.as_ref())?;
			Ok(Geometry { mesh: Some(m), ..g })
		},
	);
	reg(
		def("points", "Vertices to Points", "generate", "Shows every vertex as a small ball instead of the mesh: for scans and other clouds of points", [
			len("radius", 0.05).min(0.0).desc("Of the balls, where the vertices have no attribute radius of their own"),
			PropDef::new("scale", 1.0).min(0.0).desc("Makes all of them larger or smaller"),
		]),
		|c, g| {
			let Some(m) = &g.mesh else { return Ok(g) };
			let (r, k) = (c.f("radius"), c.f("scale"));
			let mut p = Mesh { name: m.name.clone(), positions: m.positions.clone(), face_offsets: vec![0].into(), materials: m.materials.clone(), ..Default::default() };
			for (n, a) in m.attrs.iter().filter(|a| a.1.domain == Domain::Vertex) {
				p.set_attr(n, Domain::Vertex, a.data.clone());
			}
			let r: Vec<f32> = match m.floats("radius") {
				Some(l) if l.len() == m.verts() => l.iter().map(|r| r * k).collect(),
				_ => vec![r * k; m.verts()],
			};
			p.set_attr("radius", Domain::Vertex, AttrData::F32(r.into()));
			Ok(Geometry { mesh: None, points: Some(p), ..g })
		},
	);
}
/// How a ball lies in the attributes of its vertex.
pub fn rotation(q: Quat) -> Vec4 {
	Vec4::from(q)
}

#[cfg(test)]
mod tests {
	use super::super::tests::with;
	use super::*;
	use crate::testing::*;

	use serde_json::json;
	fn points(l: &[Vec3]) -> Mesh {
		Mesh { positions: l.to_vec().into(), face_offsets: vec![0].into(), ..Default::default() }
	}
	/// One ball ends where its field says; two far apart are two, two near ones are one; a negative one digs a hole.
	#[test]
	fn balls_melt() {
		let one = with(&points(&[Vec3::ZERO]), "metaballs", json!({ "radius": 2.0, "resolution": 0.1 }));
		// 2 (1 - x²)³ = 0.6
		let r = 2.0 * (1.0 - 0.3f32.cbrt()).sqrt();
		assert!(closed(&one) && euler(&one) == 2, "{}", euler(&one));
		assert!(one.positions.iter().all(|p| (p.length() - r).abs() < 2e-3), "{r} {:?}", one.positions.iter().map(|p| p.length()).fold((9.0f32, 0.0f32), |a, b| (a.0.min(b), a.1.max(b))));
		for (d, e) in [(3.0, 4), (1.6, 2)] {
			let m = with(&points(&[Vec3::ZERO, Vec3::X * d]), "metaballs", json!({ "radius": 2.0, "resolution": 0.1 }));
			assert!(closed(&m) && euler(&m) == e, "{d}: {}", euler(&m));
		}
		let mut p = points(&[Vec3::ZERO, Vec3::X * 0.9]);
		p.set_attr("negative", Domain::Vertex, AttrData::Bool(vec![0, 1].into()));
		let m = with(&p, "metaballs", json!({ "radius": 2.0, "resolution": 0.1 }));
		assert!(closed(&m) && volume(&m) < volume(&one) * 0.6 && volume(&m) > 0.1);
		assert_eq!(with(&points(&[]), "metaballs", json!({})).verts(), 0);
	}
	#[test]
	fn forms() {
		let r = (1.0 - 0.3f32.cbrt()).sqrt();
		for (i, f) in FORMS.iter().enumerate() {
			let m = with(&points(&[Vec3::ZERO]), "metaballs", json!({ "form": f, "size": [1.0, 0.5, 0.25], "resolution": 0.05 }));
			let hi = m.bounds().unwrap().1;
			let want = [Vec3::splat(r), Vec3::new(1.0 + r, r, r), Vec3::new(1.0 + r, 0.5 + r, r), Vec3::new(r, 0.5 * r, 0.25 * r), Vec3::new(1.0, 0.5, 0.25) + r][i];
			assert!((hi - want).abs().max_element() < 0.02 && closed(&m), "{f}: {hi} {want}");
		}
	}
	#[test]
	#[ignore = "a measurement"]
	fn speed() {
		let mut x = 7u32;
		let mut r = || { x = x.wrapping_mul(1664525).wrapping_add(1013904223); (x >> 8) as f32 / (1 << 24) as f32 };
		let l: Vec<Ball> = (0..10_000).map(|_| Ball { at: Vec3::new(r(), r(), r()) * 20.0, radius: 0.5, ..Default::default() }).collect();
		let t = std::time::Instant::now();
		let m = surface(&l, 0.1, 0.6).unwrap();
		println!("10000 balls, {} faces: {:?}", m.faces(), t.elapsed());
	}
}
