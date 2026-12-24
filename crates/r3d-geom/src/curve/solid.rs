//! Surfaces of curves: swept profiles, extruded and filled outlines.
use super::{Line, frames, lines, of_object};
use crate::topo::NIL;
use glam::{Vec2, Vec3};
use r3d_core::{AttrData, Curve, Document, Domain, FillMode, Id, Mesh, Object, attr};

#[derive(Default)]
struct Build {
	p: Vec<Vec3>,
	off: Vec<u32>,
	cv: Vec<u32>,
	uv: Vec<Vec2>,
	mat: Vec<i32>,
	flat: Vec<u8>,
}
impl Build {
	fn face(&mut self, v: &[u32], uv: &[Vec2], mat: i32, flat: bool) {
		self.cv.extend(v);
		self.uv.extend(uv);
		self.off.push(self.cv.len() as u32);
		self.mat.push(mat);
		self.flat.push(flat as u8);
	}
	fn finish(self, c: &Curve, sharp: bool) -> Mesh {
		let mut m = Mesh { name: c.name.clone(), positions: self.p.into(), corner_verts: self.cv.into(), materials: c.materials.clone(), ..Default::default() };
		m.face_offsets = std::iter::once(0).chain(self.off).collect();
		m.rebuild_edges(&[]);
		m.set_attr(attr::UV, Domain::Corner, AttrData::Vec2(self.uv.into()));
		m.active_uv = attr::UV.into();
		if self.mat.iter().any(|x| *x != 0) {
			m.set_attr(attr::MATERIAL, Domain::Face, AttrData::I32(self.mat.into()));
		}
		if sharp {
			crate::normals::smooth_by_angle(&mut m, 30f32.to_radians(), false);
		}
		if self.flat.iter().any(|x| *x != 0) {
			m.set_attr(attr::SHARP_FACE, Domain::Face, AttrData::Bool(self.flat.into()));
		}
		m
	}
}

/// Cross section: points to the right and up, with places where the surface has an edge.
#[derive(Clone)]
struct Profile {
	p: Vec<Vec2>,
	closed: bool,
}

/// Thickness as a function of the way along the curve, drawn as height over X.
fn taper(doc: &Document, o: Id<Object>) -> Option<Vec<Vec2>> {
	let c = of_object(doc, o)?;
	let l = lines(&c, None).into_iter().next()?;
	let (lo, hi) = l.p.iter().fold((f32::MAX, f32::MIN), |(a, b), p| (a.min(p.x), b.max(p.x)));
	let mut v: Vec<Vec2> = l.p.iter().map(|p| Vec2::new((p.x - lo) / (hi - lo).max(1e-20), p.y)).collect();
	v.sort_by(|a, b| a.x.total_cmp(&b.x));
	(v.len() > 1).then_some(v)
}
fn height(v: &[Vec2], x: f32) -> f32 {
	let i = v.partition_point(|p| p.x <= x).clamp(1, v.len() - 1);
	let (a, b) = (v[i - 1], v[i]);
	a.y + (b.y - a.y) * ((x - a.x) / (b.x - a.x).max(1e-20)).clamp(0.0, 1.0)
}

fn round(c: &Curve) -> Option<Profile> {
	let (d, e) = (c.bevel_depth, c.extrude);
	if d <= 0.0 {
		return (e > 0.0).then(|| Profile { p: vec![Vec2::new(0.0, -e), Vec2::new(0.0, e)], closed: false });
	}
	let half = 2 + c.bevel_resolution.clamp(0, 128) as usize;
	let arc = |k: usize, from: f32| {
		let (s, co) = (from + std::f32::consts::PI * k as f32 / half as f32).sin_cos();
		Vec2::new(co, s) * d
	};
	let up: Vec<Vec2> = (0..=half).map(|k| arc(k, 0.0) + Vec2::Y * e).collect();
	let down: Vec<Vec2> = (0..=half).map(|k| arc(k, std::f32::consts::PI) - Vec2::Y * e).collect();
	Some(match c.fill {
		FillMode::Front => Profile { p: up, closed: false },
		FillMode::Back => Profile { p: down, closed: false },
		FillMode::Half => Profile { p: up.iter().chain(&down).copied().filter(|p| p.x >= -1e-6).collect::<Vec<_>>().into_iter().rev().collect(), closed: false },
		_ => {
			let mut p: Vec<Vec2> = up;
			p.extend(down);
			p.dedup_by(|a, b| a.distance(*b) < d * 1e-5);
			if p.len() > 1 && p[0].distance(*p.last().unwrap()) < d * 1e-5 {
				p.pop();
			}
			Profile { p, closed: true }
		}
	})
}

/// Sweep a cross section along a line.
fn sweep(b: &mut Build, c: &Curve, l: &Line, prof: &Profile, scale: &dyn Fn(f32) -> f32) {
	let l = &trim(c, l);
	let n = l.p.len();
	let k = prof.p.len();
	if n < 2 || k < 2 {
		return;
	}
	let f = frames(l, &c.twist_mode, c.flat);
	let base = b.p.len() as u32;
	for i in 0..n {
		let r = l.radius[i] * scale(f.len[i] / f.total.max(1e-20));
		// flat lines keep their width round corners
		let wide = if c.flat && (l.cyclic || (i > 0 && i + 1 < n)) {
			let d = (l.p[(i + 1) % n] - l.p[i]).normalize_or(f.t[i]);
			1.0 / d.dot(f.t[i]).clamp(0.2, 1.0)
		} else {
			1.0
		};
		b.p.extend(prof.p.iter().map(|q| l.p[i] + f.n[i] * (q.x * r * wide + c.offset) + f.b[i] * (q.y * r)));
	}
	// v runs round the section by length
	let mut v = vec![0.0f32];
	for i in 0..k {
		v.push(v[i] + prof.p[i].distance(prof.p[(i + 1) % k]));
	}
	let sides = if prof.closed { k } else { k - 1 };
	let all = v[sides].max(1e-20);
	let rows = if l.cyclic { n } else { n - 1 };
	for i in 0..rows {
		let i2 = (i + 1) % n;
		let (u0, u1) = (f.len[i] / f.total.max(1e-20), if i2 == 0 { 1.0 } else { f.len[i2] / f.total.max(1e-20) });
		for j in 0..sides {
			let j2 = (j + 1) % k;
			let at = |i: usize, j: usize| base + (i * k + j) as u32;
			let (v0, v1) = (v[j] / all, v[j + 1] / all);
			b.face(&[at(i, j), at(i2, j), at(i2, j2), at(i, j2)], &[Vec2::new(u0, v0), Vec2::new(u1, v0), Vec2::new(u1, v1), Vec2::new(u0, v1)], l.material, !l.smooth);
		}
	}
	if c.fill_caps && prof.closed && !l.cyclic {
		let size = c.bevel_depth.max(1e-6);
		let uv: Vec<Vec2> = prof.p.iter().map(|q| *q / size * 0.5 + 0.5).collect();
		let a: Vec<u32> = (0..k as u32).map(|j| base + j).collect();
		b.face(&a, &uv, l.material, true);
		let z: Vec<u32> = (0..k as u32).rev().map(|j| base + ((n - 1) * k) as u32 + j).collect();
		b.face(&z, &uv.iter().rev().copied().collect::<Vec<_>>(), l.material, true);
	}
}
/// The part of a line between the start and end factors.
fn trim(c: &Curve, l: &Line) -> Line {
	let (a, z) = (c.bevel_start.clamp(0.0, 1.0), c.bevel_end.clamp(0.0, 1.0));
	if a <= 0.0 && z >= 1.0 {
		return l.clone();
	}
	if z <= a {
		return Line::default();
	}
	let f = frames(l, "z_up", false);
	let mut o = Line { cyclic: false, p: Vec::new(), tilt: Vec::new(), radius: Vec::new(), at: Vec::new(), ..l.clone() };
	let mut put = |len: f32| {
		let (i, j, s) = l.find(&f, len);
		let mix = |v: &[f32]| v[i] + (v[j] - v[i]) * s;
		o.p.push(l.p[i].lerp(l.p[j], s));
		o.tilt.push(mix(&l.tilt));
		o.radius.push(mix(&l.radius));
		o.at.push(l.at[i]);
	};
	let (a, z) = (a * f.total, z * f.total);
	put(a);
	f.len.iter().filter(|x| **x > a + f.total * 1e-5 && **x < z - f.total * 1e-5).for_each(|&x| put(x));
	put(z);
	o
}

/// Closed outlines lying in the XY plane: filled, extruded and bevelled. Loops inside others are holes.
fn plate(b: &mut Build, c: &Curve, ls: &[&Line]) {
	let mut polys: Vec<(Vec<Vec3>, i32)> = Vec::new();
	for l in ls {
		let mut p: Vec<Vec3> = l.p.clone();
		p.dedup_by(|a, b| a.distance_squared(*b) < 1e-16);
		while p.len() > 1 && p[0].distance_squared(*p.last().unwrap()) < 1e-16 {
			p.pop();
		}
		if p.len() > 2 {
			polys.push((p, l.material));
		}
	}
	let flat: Vec<Vec<Vec2>> = polys.iter().map(|p| p.0.iter().map(|q| q.truncate()).collect()).collect();
	let boxes: Vec<(Vec2, Vec2)> = flat.iter().map(|p| p.iter().fold((Vec2::MAX, Vec2::MIN), |b, x| (b.0.min(*x), b.1.max(*x)))).collect();
	let area = |p: &[Vec2]| (0..p.len()).map(|i| p[i].perp_dot(p[(i + 1) % p.len()])).sum::<f32>();
	let holds = |a: usize, b: usize| a != b && boxes[b].0.cmpge(boxes[a].0).all() && boxes[b].1.cmple(boxes[a].1).all() && crate::edit::knife::in_polygon(flat[b][0], &flat[a]);
	let outer: Vec<Vec<usize>> = (0..flat.len()).map(|b| (0..flat.len()).filter(|&a| holds(a, b)).collect()).collect();
	let (d, e) = (c.bevel_depth.max(0.0), c.extrude.max(0.0));
	// outline from the front to the back: how far out and how high
	let mut prof: Vec<Vec2> = Vec::new();
	if d > 0.0 {
		let k = 1 + c.bevel_resolution.clamp(0, 128) as usize;
		let q = |i: usize| (std::f32::consts::FRAC_PI_2 * i as f32 / k as f32).sin_cos();
		prof.extend((0..=k).map(|i| { let (s, co) = q(i); Vec2::new(s * d, co * d + e) }));
		prof.extend((0..=k).rev().map(|i| { let (s, co) = q(i); Vec2::new(s * d, -co * d - e) }));
		prof.dedup_by(|a, b| a.distance(*b) < d * 1e-5);
	} else if e > 0.0 {
		prof = vec![Vec2::new(0.0, e), Vec2::new(0.0, -e)];
	} else {
		prof = vec![Vec2::ZERO];
	}
	let (front, back) = match c.fill {
		FillMode::None => (false, false),
		FillMode::Front => (true, false),
		FillMode::Back => (false, true),
		_ => (true, prof.len() > 1),
	};
	let rows = prof.len();
	// first vertex of the rings of every outline
	let mut start = Vec::new();
	let mut rings: Vec<Vec<Vec2>> = Vec::new();
	for (i, (p, mat)) in polys.iter().enumerate() {
		let hole = outer[i].len() % 2 == 1;
		let mut q = p.clone();
		if (area(&flat[i]) > 0.0) == hole {
			q.reverse();
		}
		let n = q.len();
		// away from the filled side, with a constant distance to both neighbours
		let out: Vec<Vec3> = (0..n)
			.map(|j| {
				let (a, b) = ((q[j] - q[(j + n - 1) % n]).normalize_or_zero(), (q[(j + 1) % n] - q[j]).normalize_or_zero());
				let (na, nb) = (Vec3::new(a.y, -a.x, 0.0), Vec3::new(b.y, -b.x, 0.0));
				(na + nb) / (1.0 + na.dot(nb)).max(0.25)
			})
			.collect();
		let base = b.p.len() as u32;
		for r in &prof {
			b.p.extend((0..n).map(|j| q[j] + out[j] * (r.x + c.offset) + Vec3::Z * r.y));
		}
		start.push((base, n as u32));
		rings.push(b.p[base as usize..base as usize + n].iter().map(|p| p.truncate()).collect());
		let mut len = vec![0.0f32];
		(0..n).for_each(|j| len.push(len[j] + q[j].distance(q[(j + 1) % n])));
		let mut hi = vec![0.0f32];
		prof.windows(2).for_each(|w| hi.push(hi.last().unwrap() + w[0].distance(w[1])));
		for r in 0..rows - 1 {
			for j in 0..n {
				let j2 = (j + 1) % n;
				let at = |r: usize, j: usize| base + (r * n + j) as u32;
				let uv = |r: usize, j: usize| Vec2::new(len[j], -hi[r]);
				b.face(&[at(r, j), at(r + 1, j), at(r + 1, j2), at(r, j2)], &[uv(r, j), uv(r + 1, j), uv(r + 1, j + 1), uv(r, j + 1)], *mat, false);
			}
		}
	}
	if !front && !back {
		return;
	}
	let (lo, hi) = rings.iter().flatten().fold((Vec2::MAX, Vec2::MIN), |b, x| (b.0.min(*x), b.1.max(*x)));
	let size = (hi - lo).max_element().max(1e-20);
	let uv = |p: Vec3| (p.truncate() - lo) / size;
	for i in 0..polys.len() {
		if outer[i].len() % 2 == 1 {
			continue;
		}
		let set: Vec<usize> = std::iter::once(i).chain((0..polys.len()).filter(|&h| outer[h].len() == outer[i].len() + 1 && outer[h].contains(&i))).collect();
		let mut tris: Vec<[u32; 3]> = Vec::new();
		if set.len() == 1 && rings[i].len() < 5 {
			// small ones stay whole
			let ids: Vec<u32> = (0..start[i].1).map(|j| start[i].0 + j).collect();
			let far = (rows as u32 - 1) * start[i].1;
			for (on, off, rev) in [(front, 0, false), (back, far, true)] {
				if on {
					let mut v: Vec<u32> = ids.iter().map(|x| x + off).collect();
					if rev {
						v.reverse();
					}
					let u: Vec<Vec2> = v.iter().map(|&x| uv(b.p[x as usize])).collect();
					b.face(&v, &u, polys[i].1, true);
				}
			}
			continue;
		}
		let idx: Vec<Vec<manifold_rust::types::PolyVert>> = set.iter().map(|&h| rings[h].iter().enumerate().map(|(j, p)| manifold_rust::types::PolyVert { pos: manifold_rust::linalg::Vec2::new(p.x as f64, p.y as f64), idx: (start[h].0 as usize + j) as i32 }).collect()).collect();
		tris.extend(manifold_rust::polygon::triangulate_idx(&idx, 0.0, true).into_iter().map(|t| [t.x as u32, t.y as u32, t.z as u32]));
		let owner = |v: u32| set.iter().copied().find(|&h| v >= start[h].0 && v < start[h].0 + start[h].1).map_or(NIL, |h| start[h].1);
		for t in tris {
			if front {
				b.face(&t, &t.map(|x| uv(b.p[x as usize])), polys[i].1, true);
			}
			if back {
				let v = [t[2], t[1], t[0]].map(|x| x + (rows as u32 - 1) * owner(x));
				b.face(&v, &v.map(|x| uv(b.p[x as usize])), polys[i].1, true);
			}
		}
	}
}

/// The surface of a curve, empty when it is only a line.
pub fn mesh(doc: &Document, c: &Curve) -> Mesh {
	let ls = lines(c, None);
	let mut b = Build::default();
	let own: Vec<Profile> = of_object(doc, c.bevel_object)
		.map(|p| lines(&p, None).into_iter().map(|l| Profile { p: l.p.iter().map(|q| q.truncate()).collect(), closed: l.cyclic }).collect())
		.unwrap_or_default();
	let tap = taper(doc, c.taper_object);
	let scale = |x: f32| tap.as_ref().map_or(1.0, |t| height(t, x));
	if c.flat && own.is_empty() {
		let closed: Vec<&Line> = ls.iter().filter(|l| l.cyclic).collect();
		let fills = c.fill != FillMode::None || c.extrude > 0.0 || c.bevel_depth > 0.0;
		if fills {
			plate(&mut b, c, &closed);
		}
		if let Some(p) = round(&Curve { fill: FillMode::Full, ..c.clone() }) {
			ls.iter().filter(|l| !l.cyclic).for_each(|l| sweep(&mut b, c, l, &p, &scale));
		}
		return b.finish(c, true);
	}
	let straight = ls.iter().any(|l| l.straight);
	if !own.is_empty() {
		ls.iter().for_each(|l| own.iter().for_each(|p| sweep(&mut b, c, l, p, &scale)));
		return b.finish(c, true);
	}
	if let Some(p) = round(c) {
		ls.iter().for_each(|l| sweep(&mut b, c, l, &p, &scale));
	}
	b.finish(c, straight || c.extrude > 0.0)
}

/// Only the lines, as edges: what is left when a curve without thickness becomes a mesh.
pub fn wire(c: &Curve) -> Mesh {
	let mut p = Vec::new();
	let mut e = Vec::new();
	let mut r = Vec::new();
	for l in lines(c, None) {
		let (a, n) = (p.len() as u32, l.p.len() as u32);
		e.extend((0..if l.cyclic { n } else { n - 1 }).map(|i| [a + i, a + (i + 1) % n]));
		r.extend(&l.radius);
		p.extend(l.p);
	}
	let mut m = Mesh { name: c.name.clone(), positions: p.into(), edges: e.into(), face_offsets: vec![0].into(), materials: c.materials.clone(), ..Default::default() };
	m.set_attr("radius", Domain::Vertex, AttrData::F32(r.into()));
	m
}
/// Edges of a mesh as poly splines.
pub fn from_mesh(m: &Mesh) -> Curve {
	let t = crate::Topo::new(m);
	let on: Vec<u32> = if m.faces() == 0 { t.edges().collect() } else { t.edges().filter(|&e| t.sides(e) != 2).collect() };
	let radius = m.floats("radius");
	let splines = t
		.chains(&on)
		.into_iter()
		.map(|c| r3d_core::Spline {
			kind: r3d_core::SplineKind::Poly,
			cyclic: c.closed,
			points: c.verts.iter().map(|&v| { let p = m.positions[v as usize]; r3d_core::CurvePoint { co: p, left: p, right: p, radius: radius.map_or(1.0, |r| r[v as usize]), ..Default::default() } }).collect(),
			..Default::default()
		})
		.collect();
	Curve { name: m.name.clone(), splines, materials: m.materials.clone(), ..Default::default() }
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::curve::fix_handles;
	use crate::testing::{area, closed, euler, volume};
	use r3d_core::{CurvePoint, Spline, SplineKind};
	fn spline(l: &[Vec3], cyclic: bool, kind: SplineKind) -> Spline {
		let mut s = Spline { kind, cyclic, resolution: 24, points: l.iter().map(|&co| CurvePoint { co, ..Default::default() }).collect(), ..Default::default() };
		fix_handles(&mut s);
		s
	}
	fn ring(r: f32) -> Spline {
		spline(&[Vec3::X * r, Vec3::Y * r, Vec3::NEG_X * r, Vec3::NEG_Y * r], true, SplineKind::Bezier)
	}
	#[test]
	fn tubes_and_rings() {
		let d = Document::default();
		let pi = std::f64::consts::PI;
		let c = Curve { splines: vec![ring(2.0)], bevel_depth: 0.5, bevel_resolution: 14, ..Default::default() };
		let m = mesh(&d, &c);
		m.check().unwrap();
		assert!(closed(&m) && euler(&m) == 0 && (volume(&m) / (2.0 * pi * pi * 2.0 * 0.25) - 1.0).abs() < 0.02, "{}", volume(&m));
		let c = Curve { splines: vec![spline(&[Vec3::ZERO, Vec3::Z * 3.0], false, SplineKind::Poly)], bevel_depth: 0.5, bevel_resolution: 14, fill_caps: true, ..Default::default() };
		let m = mesh(&d, &c);
		assert!(closed(&m) && euler(&m) == 2 && (volume(&m) / (0.75 * pi) - 1.0).abs() < 0.02);
		let half = mesh(&d, &Curve { bevel_start: 0.25, bevel_end: 0.75, ..c.clone() });
		assert!((volume(&half) / volume(&m) - 0.5).abs() < 1e-4);
		assert_eq!(wire(&c).edges.len(), 1);
		assert_eq!(from_mesh(&wire(&c)).splines[0].points.len(), 2);
	}
	#[test]
	fn plates_with_holes() {
		let d = Document::default();
		let pi = std::f64::consts::PI;
		let mut c = Curve { flat: true, splines: vec![ring(2.0), ring(1.0), ring(0.5)], ..Default::default() };
		let m = mesh(&d, &c);
		m.check().unwrap();
		assert!((area(&m) - pi * 3.25).abs() < 0.02 && (0..m.faces()).all(|f| m.face_normal(f).z > 0.9), "{}", area(&m));
		c.extrude = 0.5;
		let m = mesh(&d, &c);
		assert!(closed(&m) && (volume(&m) - pi * 3.25).abs() < 0.02, "{}", volume(&m));
		c.bevel_depth = 0.1;
		let m = mesh(&d, &c);
		m.check().unwrap();
		assert!(closed(&m) && volume(&m) > pi * 3.25 * 1.1, "{}", volume(&m));
		// a square keeps its corners square
		let q = [Vec3::new(-1.0, -1.0, 0.0), Vec3::new(1.0, -1.0, 0.0), Vec3::new(1.0, 1.0, 0.0), Vec3::new(-1.0, 1.0, 0.0)];
		let c = Curve { flat: true, extrude: 1.0, offset: 0.5, splines: vec![spline(&q, true, SplineKind::Poly)], ..Default::default() };
		assert!((volume(&mesh(&d, &c)) - 18.0).abs() < 1e-4);
	}
}
