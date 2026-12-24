//! Basic shapes, with UVs.
use glam::{Vec2, Vec3};
use r3d_core::{AttrData, Domain, Mesh, attr};
use std::f32::consts::{PI, TAU};

struct B {
	p: Vec<Vec3>,
	f: Vec<Vec<u32>>,
	uv: Vec<Vec2>,
}
impl B {
	fn new() -> B {
		B { p: Vec::new(), f: Vec::new(), uv: Vec::new() }
	}
	fn v(&mut self, p: Vec3) -> u32 {
		self.p.push(p);
		self.p.len() as u32 - 1
	}
	fn face(&mut self, v: &[u32], uv: &[Vec2]) {
		self.f.push(v.to_vec());
		self.uv.extend_from_slice(uv);
	}
	fn done(self, name: &str) -> Mesh {
		let mut m = Mesh::from_faces(name, self.p, &self.f);
		m.set_attr("UVMap", Domain::Corner, AttrData::Vec2(self.uv.into()));
		m
	}
}
/// Smooth shading on or off for every face.
pub fn shade(m: &mut Mesh, smooth: bool) {
	let n = m.faces();
	m.set_attr(attr::SHARP_FACE, Domain::Face, AttrData::Bool(vec![!smooth as u8; n].into()));
}

/// A flat grid in the XY plane, `size` wide, with `x` by `y` faces.
pub fn grid(size: f32, x: u32, y: u32) -> Mesh {
	let (x, y) = (x.max(1), y.max(1));
	let mut b = B::new();
	let at = |i: u32, j: u32| Vec2::new(i as f32 / x as f32, j as f32 / y as f32);
	for j in 0..=y {
		for i in 0..=x {
			b.v(((at(i, j) - 0.5) * size).extend(0.0));
		}
	}
	for j in 0..y {
		for i in 0..x {
			let k = j * (x + 1) + i;
			b.face(&[k, k + 1, k + x + 2, k + x + 1], &[at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)]);
		}
	}
	b.done("Plane")
}
pub fn plane(size: f32) -> Mesh {
	grid(size, 1, 1)
}
pub fn cube(size: f32) -> Mesh {
	let h = size * 0.5;
	let mut b = B::new();
	for i in 0..8 {
		b.v(Vec3::new(if i & 1 == 0 { -h } else { h }, if i & 2 == 0 { -h } else { h }, if i & 4 == 0 { -h } else { h }));
	}
	// faces laid out as a cross
	let c = |x: f32, y: f32| Vec2::new(0.125 + x * 0.25, y * 0.25);
	for (f, x, y) in [([0u32, 2, 3, 1], 1.0, 0.0), ([4, 5, 7, 6], 1.0, 2.0), ([0, 1, 5, 4], 1.0, 1.0), ([1, 3, 7, 5], 2.0, 1.0), ([3, 2, 6, 7], 1.0, 3.0), ([2, 0, 4, 6], 0.0, 1.0)] {
		b.face(&f, &[c(x, y), c(x + 1.0, y), c(x + 1.0, y + 1.0), c(x, y + 1.0)]);
	}
	b.done("Cube")
}
pub fn uv_sphere(r: f32, segments: u32, rings: u32) -> Mesh {
	let (s, n) = (segments.max(3), rings.max(3));
	let mut b = B::new();
	let bottom = b.v(Vec3::new(0.0, 0.0, -r));
	for j in 1..n {
		let t = PI * j as f32 / n as f32;
		for i in 0..s {
			let a = TAU * i as f32 / s as f32;
			b.v(Vec3::new(t.sin() * a.cos(), t.sin() * a.sin(), -t.cos()) * r);
		}
	}
	let top = b.v(Vec3::new(0.0, 0.0, r));
	let at = |j: u32, i: u32| 1 + (j - 1) * s + i % s;
	let uv = |i: f32, j: u32| Vec2::new(i / s as f32, j as f32 / n as f32);
	for i in 0..s {
		let f = i as f32;
		b.face(&[bottom, at(1, i + 1), at(1, i)], &[uv(f + 0.5, 0), uv(f + 1.0, 1), uv(f, 1)]);
		for j in 1..n - 1 {
			b.face(&[at(j, i), at(j, i + 1), at(j + 1, i + 1), at(j + 1, i)], &[uv(f, j), uv(f + 1.0, j), uv(f + 1.0, j + 1), uv(f, j + 1)]);
		}
		b.face(&[at(n - 1, i), at(n - 1, i + 1), top], &[uv(f, n - 1), uv(f + 1.0, n - 1), uv(f + 0.5, n)]);
	}
	b.done("Sphere")
}
pub fn ico_sphere(r: f32, level: u32) -> Mesh {
	let g = (1.0 + 5f32.sqrt()) / 2.0;
	let mut p: Vec<Vec3> = [(-1.0, g, 0.0), (1.0, g, 0.0), (-1.0, -g, 0.0), (1.0, -g, 0.0), (0.0, -1.0, g), (0.0, 1.0, g), (0.0, -1.0, -g), (0.0, 1.0, -g), (g, 0.0, -1.0), (g, 0.0, 1.0), (-g, 0.0, -1.0), (-g, 0.0, 1.0)]
		.iter()
		.map(|v| Vec3::new(v.0, v.1, v.2).normalize())
		.collect();
	let mut f: Vec<[u32; 3]> = vec![
		[0, 11, 5], [0, 5, 1], [0, 1, 7], [0, 7, 10], [0, 10, 11], [1, 5, 9], [5, 11, 4], [11, 10, 2], [10, 7, 6], [7, 1, 8], [3, 9, 4], [3, 4, 2], [3, 2, 6], [3, 6, 8], [3, 8, 9], [4, 9, 5], [2, 4, 11], [6, 2, 10], [8, 6, 7], [9, 8, 1],
	];
	for _ in 1..level.clamp(1, 9) {
		let mut mid = std::collections::HashMap::new();
		let mut out = Vec::with_capacity(f.len() * 4);
		for t in &f {
			let m: Vec<u32> = (0..3)
				.map(|k| {
					let (a, b) = (t[k], t[(k + 1) % 3]);
					*mid.entry((a.min(b), a.max(b))).or_insert_with(|| {
						p.push(((p[a as usize] + p[b as usize]) * 0.5).normalize());
						p.len() as u32 - 1
					})
				})
				.collect();
			out.extend([[t[0], m[0], m[2]], [t[1], m[1], m[0]], [t[2], m[2], m[1]], [m[0], m[1], m[2]]]);
		}
		f = out;
	}
	let mut b = B::new();
	let uv = |v: Vec3, near: f32| {
		let mut u = v.y.atan2(v.x) / TAU + 0.5;
		if u - near > 0.5 {
			u -= 1.0;
		} else if near - u > 0.5 {
			u += 1.0;
		}
		Vec2::new(u, v.z.asin() / PI + 0.5)
	};
	for t in &f {
		let c = (p[t[0] as usize] + p[t[1] as usize] + p[t[2] as usize]) / 3.0;
		let n = c.y.atan2(c.x) / TAU + 0.5;
		b.face(t, &t.map(|v| uv(p[v as usize], n)));
	}
	b.p = p.into_iter().map(|v| v * r).collect();
	b.done("Icosphere")
}
/// A cylinder, or a cone when the radii differ. `caps` closes the ends.
pub fn cone(r1: f32, r2: f32, depth: f32, segments: u32, caps: bool) -> Mesh {
	let s = segments.max(3);
	let mut b = B::new();
	let h = depth * 0.5;
	let ring = |b: &mut B, r: f32, z: f32| -> Vec<u32> {
		if r <= 0.0 {
			return vec![b.v(Vec3::new(0.0, 0.0, z))];
		}
		(0..s).map(|i| (TAU * i as f32 / s as f32).sin_cos()).map(|(y, x)| b.v(Vec3::new(x * r, y * r, z))).collect()
	};
	let (a, c) = (ring(&mut b, r1, -h), ring(&mut b, r2, h));
	let get = |v: &[u32], i: u32| v[i as usize % v.len()];
	for i in 0..s {
		let (u, w) = (i as f32 / s as f32, (i + 1) as f32 / s as f32);
		let q = [get(&a, i), get(&a, i + 1), get(&c, i + 1), get(&c, i)];
		let t = [Vec2::new(u, 0.5), Vec2::new(w, 0.5), Vec2::new(w, 1.0), Vec2::new(u, 1.0)];
		if a.len() == 1 {
			b.face(&[q[0], q[2], q[3]], &[t[0], t[2], t[3]]);
		} else if c.len() == 1 {
			b.face(&q[..3], &t[..3]);
		} else {
			b.face(&q, &t);
		}
	}
	if caps {
		let disk = |v: &[u32], x: f32, flip: bool| {
			let mut f = v.to_vec();
			let mut uv: Vec<Vec2> = (0..v.len()).map(|i| Vec2::from_angle(TAU * i as f32 / s as f32) * 0.24 + Vec2::new(x, 0.25)).collect();
			if flip {
				f.reverse();
				uv.reverse();
			}
			(f, uv)
		};
		for (v, x, flip) in [(&a, 0.25, true), (&c, 0.75, false)] {
			if v.len() > 2 {
				let (f, uv) = disk(v, x, flip);
				b.face(&f, &uv);
			}
		}
	}
	b.done(if r1 == r2 { "Cylinder" } else { "Cone" })
}
pub fn circle(r: f32, segments: u32, fill: bool) -> Mesh {
	let s = segments.max(3);
	let p: Vec<Vec3> = (0..s).map(|i| (Vec2::from_angle(TAU * i as f32 / s as f32) * r).extend(0.0)).collect();
	if fill {
		let mut b = B::new();
		let v: Vec<u32> = (0..s).collect();
		let uv: Vec<Vec2> = p.iter().map(|p| p.truncate() / (2.0 * r) + 0.5).collect();
		b.p = p;
		b.face(&v, &uv);
		return b.done("Circle");
	}
	let mut m = Mesh::from_faces("Circle", p, &[] as &[[u32; 3]]);
	let loose: Vec<[u32; 2]> = (0..s).map(|i| [i, (i + 1) % s]).collect();
	m.rebuild_edges(&loose);
	m
}
pub fn torus(major: f32, minor: f32, segments: u32, sides: u32) -> Mesh {
	let (s, n) = (segments.max(3), sides.max(3));
	let mut b = B::new();
	for i in 0..s {
		let a = TAU * i as f32 / s as f32;
		for j in 0..n {
			let t = TAU * j as f32 / n as f32;
			let r = major + minor * t.cos();
			b.v(Vec3::new(r * a.cos(), r * a.sin(), minor * t.sin()));
		}
	}
	let uv = |i: u32, j: u32| Vec2::new(i as f32 / s as f32, j as f32 / n as f32);
	for i in 0..s {
		for j in 0..n {
			let at = |i: u32, j: u32| (i % s) * n + j % n;
			b.face(&[at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)], &[uv(i, j), uv(i + 1, j), uv(i + 1, j + 1), uv(i, j + 1)]);
		}
	}
	b.done("Torus")
}

/// Replace the round end faces by triangles about a middle point.
pub fn fan_caps(m: &Mesh, corners: usize) -> Mesh {
	let mut p = m.positions.to_vec();
	let uv = m.uvs();
	let mut b = B::new();
	for f in 0..m.faces() {
		let (v, r) = (m.face_verts(f), m.face_range(f));
		let t: Vec<Vec2> = r.map(|c| uv.map_or(Vec2::ZERO, |u| u[c])).collect();
		if v.len() != corners {
			b.face(v, &t);
			continue;
		}
		let k = v.len();
		p.push(v.iter().map(|&v| m.positions[v as usize]).sum::<Vec3>() / k as f32);
		let (mid, c) = (t.iter().sum::<Vec2>() / k as f32, p.len() as u32 - 1);
		(0..k).for_each(|i| b.face(&[v[i], v[(i + 1) % k], c], &[t[i], t[(i + 1) % k], mid]));
	}
	b.p = p;
	b.done(&m.name)
}
/// A box whose edges are rounded with `seg` steps. With the greatest radius the faces between the edges vanish.
pub fn rounded_box(size: Vec3, radius: f32, seg: u32) -> Mesh {
	let half = size.abs().max(Vec3::splat(1e-6)) * 0.5;
	let r = radius.clamp(0.0, half.min_element());
	let seg = if r <= 0.0 { 0 } else { seg.max(1) };
	// along an axis: steps over the first edge, then over the second; without a flat part they share the middle
	let gap = [0, 1, 2].map(|a| half[a] - r > half[a] * 1e-5 || seg == 0);
	let n = gap.map(|g| 2 * seg + g as u32);
	// tangent of the angle, and the end of the flat part it belongs to
	let at = |a: usize, i: u32| -> (f32, f32) {
		let q = std::f32::consts::FRAC_PI_4;
		if i <= seg && seg > 0 {
			(-(q * (1.0 - i as f32 / seg as f32)).tan(), -(half[a] - r))
		} else if seg == 0 {
			(if i == 0 { -1.0 } else { 1.0 }, if i == 0 { -half[a] } else { half[a] })
		} else {
			((q * ((i - (n[a] - seg)) as f32 / seg as f32)).tan(), half[a] - r)
		}
	};
	let mut b = B::new();
	let mut ids = rustc_hash::FxHashMap::default();
	let mut vert = |b: &mut B, i: [u32; 3]| {
		*ids.entry(i).or_insert_with(|| {
			let t = [0, 1, 2].map(|a| at(a, i[a]));
			let d = Vec3::new(t[0].0, t[1].0, t[2].0).normalize();
			b.v(Vec3::new(t[0].1, t[1].1, t[2].1) + if seg == 0 { Vec3::ZERO } else { d * r })
		})
	};
	let len = |a: usize, i: u32| {
		let arc = PI * 0.25 * r / seg.max(1) as f32;
		let flat = if gap[a] { 2.0 * (half[a] - r) } else { 0.0 };
		let x = if i <= seg { i as f32 * arc } else { (i - gap[a] as u32) as f32 * arc + flat };
		x / (flat + 2.0 * seg as f32 * arc).max(1e-9)
	};
	// the same cross as the cube: axis that points out, its side, axes along u and v with their directions
	for (a, hi, u, fu, v, fv, x, y) in [(2, false, 1, false, 0, false, 1.0, 0.0), (2, true, 0, false, 1, false, 1.0, 2.0), (1, false, 0, false, 2, false, 1.0, 1.0), (0, true, 1, false, 2, false, 2.0, 1.0), (1, true, 0, true, 2, false, 3.0, 1.0), (0, false, 1, true, 2, false, 0.0, 1.0)] {
		for j in 0..n[v] {
			for i in 0..n[u] {
				let q = [(i, j), (i + 1, j), (i + 1, j + 1), (i, j + 1)].map(|(i, j)| {
					let mut k = [0; 3];
					k[a] = if hi { n[a] } else { 0 };
					k[u] = if fu { n[u] - i } else { i };
					k[v] = if fv { n[v] - j } else { j };
					(vert(&mut b, k), Vec2::new((x + len(u, i)) * 0.25, (y + len(v, j)) * 0.25))
				});
				b.face(&q.map(|q| q.0), &q.map(|q| q.1));
			}
		}
	}
	b.done("Rounded Cube")
}
/// An outline drawn along Z. `inner`: a hole with as many points. The outline turns by `twist` from bottom to top.
pub fn prism(outer: &[Vec2], inner: Option<&[Vec2]>, depth: f32, twist: f32, layers: u32, name: &str) -> Mesh {
	let n = outer.len() as u32;
	let k = if depth == 0.0 { 0 } else { layers.max(1) };
	let mut b = B::new();
	let size = outer.iter().fold(1e-9f32, |s, p| s.max(p.length()));
	let rings: Vec<&[Vec2]> = std::iter::once(outer).chain(inner).collect();
	for (_, z) in (0..=k).map(|j| (j, if k == 0 { 0.0 } else { j as f32 / k as f32 })) {
		let turn = Vec2::from_angle(twist * z);
		rings.iter().for_each(|r| r.iter().for_each(|p| { b.v(turn.rotate(*p).extend((z - 0.5) * depth)); }));
	}
	let w = rings.len() as u32 * n;
	let len: Vec<f32> = (0..n).scan(0.0, |s, i| { let o = *s; *s += outer[i as usize].distance(outer[(i as usize + 1) % n as usize]); Some(o) }).chain([(0..n as usize).map(|i| outer[i].distance(outer[(i + 1) % n as usize])).sum()]).collect();
	let all = len[n as usize].max(1e-9);
	for j in 0..k {
		for i in 0..n {
			let (a, c) = (j * w + i, j * w + (i + 1) % n);
			let (u, x) = (len[i as usize] / all, len[i as usize + 1] / all);
			let (v, y) = (j as f32 / k as f32 * 0.5 + 0.5, (j + 1) as f32 / k as f32 * 0.5 + 0.5);
			let t = [Vec2::new(u, v), Vec2::new(x, v), Vec2::new(x, y), Vec2::new(u, y)];
			b.face(&[a, c, c + w, a + w], &t);
			if inner.is_some() {
				b.face(&[c + n, a + n, a + n + w, c + n + w], &[t[1], t[0], t[3], t[2]]);
			}
		}
	}
	let uv = |p: Vec2, x: f32| p / size * 0.24 + Vec2::new(x, 0.25);
	let mut cap = |base: u32, up: bool| {
		let x = if up { 0.75 } else { 0.25 };
		if let Some(q) = inner {
			for i in 0..n {
				let j = (i + 1) % n;
				let mut f = [base + i, base + j, base + j + n, base + i + n];
				let mut t = [uv(outer[i as usize], x), uv(outer[j as usize], x), uv(q[j as usize], x), uv(q[i as usize], x)];
				if !up {
					f.reverse();
					t.reverse();
				}
				b.face(&f, &t);
			}
		} else {
			let mut f: Vec<u32> = (base..base + n).collect();
			let mut t: Vec<Vec2> = outer.iter().map(|p| uv(*p, x)).collect();
			if !up {
				f.reverse();
				t.reverse();
			}
			b.face(&f, &t);
		}
	};
	if k > 0 {
		cap(0, false);
	}
	cap(k * w, true);
	b.done(name)
}
fn round(r: f32, n: u32) -> Vec<Vec2> {
	(0..n).map(|i| Vec2::from_angle(TAU * i as f32 / n as f32) * r).collect()
}
pub fn tube(outer: f32, inner: f32, depth: f32, segments: u32) -> Mesh {
	let n = segments.max(3);
	prism(&round(outer, n), Some(&round(inner, n)), depth, 0.0, 1, "Tube")
}
pub fn star(points: u32, outer: f32, inner: f32, depth: f32) -> Mesh {
	let n = points.max(2) * 2;
	let l: Vec<Vec2> = (0..n).map(|i| Vec2::from_angle(TAU * i as f32 / n as f32 + std::f32::consts::FRAC_PI_2) * if i % 2 == 0 { outer } else { inner }).collect();
	prism(&l, None, depth, 0.0, 1, "Star")
}
/// A gear with straight flanks. `tooth`: height of the teeth, `angle`: slope of the flanks, `twist`: helical teeth.
pub fn gear(teeth: u32, radius: f32, tooth: f32, hole: f32, depth: f32, angle: f32, twist: f32) -> Mesh {
	let n = teeth.max(4);
	let pitch = TAU / n as f32;
	let (top, foot) = (radius + tooth * 0.5, (radius - tooth * 0.5).max(1e-6));
	// half a tooth is a quarter of the pitch at the middle circle; the flanks lean by the angle
	let lean = |r: f32| ((r - radius) * angle.tan() / r).clamp(-pitch * 0.24, pitch * 0.24);
	let (wt, wf) = ((pitch * 0.25 - lean(top)).max(pitch * 0.02), (pitch * 0.25 - lean(foot)).min(pitch * 0.48));
	let mut out = Vec::new();
	let mut inn = Vec::new();
	for i in 0..n {
		let a = pitch * i as f32;
		// the tip and the ground are cut in two so that both stay round
		for (d, r) in [(-wf, foot), (-wt, top), (0.0, top), (wt, top), (wf, foot), (pitch * 0.5, foot)] {
			out.push(Vec2::from_angle(a + d) * r);
			inn.push(Vec2::from_angle(a + d) * hole);
		}
	}
	let layers = if twist == 0.0 { 1 } else { ((twist.abs() / 0.1).ceil() as u32).clamp(1, 64) };
	prism(&out, (hole > 0.0).then_some(&inn[..]), depth, twist, layers, "Gear")
}
/// Two half spheres with a cylinder between them; `depth` is the height of the cylinder.
pub fn capsule(r: f32, depth: f32, segments: u32, rings: u32) -> Mesh {
	let rings = (rings.max(4) / 2) * 2;
	let s = segments.max(3);
	let ball = uv_sphere(r, s, rings);
	if depth <= 0.0 {
		return Mesh { name: "Capsule".into(), ..ball };
	}
	// the ring at the equator is doubled
	let half = rings / 2;
	let mut b = B::new();
	let first = 1 + (half - 1) * s;
	for (i, p) in ball.positions.iter().enumerate() {
		let i = i as u32;
		let up = if i >= first + s { 0.5 } else { -0.5 };
		b.v(*p + Vec3::Z * depth * up);
	}
	let extra = b.p.len() as u32;
	(first..first + s).for_each(|i| { let p = ball.positions[i as usize]; b.v(p + Vec3::Z * depth * 0.5); });
	let total = PI * r + depth;
	let v_of = |v: f32, up: bool| (v * PI * r + if up { depth } else { 0.0 }) / total;
	let uv = ball.uvs().unwrap();
	for f in 0..ball.faces() {
		let v = ball.face_verts(f);
		let up = v.iter().any(|&i| i >= first + s);
		let w: Vec<u32> = v.iter().map(|&i| if up && (first..first + s).contains(&i) { i - first + extra } else { i }).collect();
		let t: Vec<Vec2> = ball.face_range(f).map(|c| Vec2::new(uv[c].x, v_of(uv[c].y, up))).collect();
		b.face(&w, &t);
	}
	for i in 0..s {
		let j = (i + 1) % s;
		let (u, w) = (i as f32 / s as f32, (i + 1) as f32 / s as f32);
		let (a, c) = (v_of(0.5, false), v_of(0.5, true));
		b.face(&[first + i, first + j, extra + j, extra + i], &[Vec2::new(u, a), Vec2::new(w, a), Vec2::new(w, c), Vec2::new(u, c)]);
	}
	b.done("Capsule")
}

#[cfg(test)]
mod tests {
	use super::*;
	/// Volume by the divergence theorem: right only when the shape is closed and all faces look outwards.
	fn volume(m: &Mesh) -> f32 {
		let mut v = 0.0;
		m.triangulate(|_, t| {
			let [a, b, c] = t.map(|c| m.positions[m.corner_verts[c as usize] as usize]);
			v += a.dot(b.cross(c)) / 6.0;
		});
		v
	}
	#[test]
	fn shapes_are_closed_and_face_outwards() {
		for (m, want) in [
			(cube(2.0), 8.0),
			(uv_sphere(1.0, 64, 32), 4.18),
			(ico_sphere(1.0, 5), 4.18),
			(cone(1.0, 1.0, 2.0, 64, true), TAU),
			(cone(1.0, 0.0, 3.0, 64, true), PI),
			(cone(0.0, 1.0, 3.0, 64, true), PI),
			(torus(1.0, 0.25, 64, 32), 1.23),
			(rounded_box(Vec3::new(2.0, 3.0, 1.0), 0.0, 3), 6.0),
			(rounded_box(Vec3::splat(2.0), 1.0, 16), 4.18),
			(rounded_box(Vec3::splat(2.0), 0.5, 16), 1.0 + 6.0 * 0.5 + 3.0 * PI * 0.25 + PI / 6.0),
			(fan_caps(&cone(1.0, 1.0, 2.0, 64, true), 64), TAU),
			(tube(1.0, 0.5, 1.0, 64), PI * 0.75),
			(star(5, 1.0, 0.5, 1.0), 5.0 * 0.5 * (PI / 5.0).sin()),
			(capsule(1.0, 1.0, 64, 32), 4.18 + PI),
			(gear(24, 1.0, 0.2, 0.0, 1.0, 0.35, 0.3), 3.16),
			(gear(24, 1.0, 0.2, 0.5, 1.0, 0.35, 0.0), 2.4),
		] {
			m.check().unwrap();
			let v = volume(&m);
			assert!((v - want).abs() < 0.03, "{}: {v} instead of {want}", m.name);
			assert_eq!(m.uvs().unwrap().len(), m.corners());
			// closed: Euler number 2, or 0 for the ring
			let e = m.verts() as i64 - m.edges.len() as i64 + m.faces() as i64;
			assert_eq!(e, if m.name == "Torus" || m.name == "Tube" || m.name == "Gear" && v < 3.0 { 0 } else { 2 }, "{}", m.name);
		}
		grid(2.0, 4, 3).check().unwrap();
		circle(1.0, 12, false).check().unwrap();
	}
}
