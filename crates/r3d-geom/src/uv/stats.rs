//! How good a map is: stretch, overlap, texel density.
use super::chart::{Chart, Split};
use super::{Work, each, gather};
use anyhow::{Result, bail};
use glam::Vec2;
use r3d_core::{Mesh, Registry, Session};
use rayon::prelude::*;
use serde_json::{Value as Json, json};
use std::fmt::Write;

params! {
	struct StatsArgs {
		/// Objects; empty = the selected faces in edit mode, else the selected objects
		objects: Vec<String>,
		/// Width and height of the texture in pixels, for the density
		texture: [f32; 2] = [1024.0, 1024.0],
	}
	struct Density {
		/// Objects; empty = the selected faces in edit mode, else the selected objects
		objects: Vec<String>,
		/// Pixels per unit of length in the world
		density: f32 = 512.0,
		/// Width and height of the texture in pixels
		texture: [f32; 2] = [1024.0, 1024.0],
	}
	struct Export {
		/// Objects; empty = the selected faces in edit mode, else the selected objects
		objects: Vec<String>,
		/// File to write, .svg
		path: String,
		/// Width and height in pixels
		size: [u32; 2] = [1024, 1024],
		/// Colour the faces lightly
		fill: bool = true,
	}
}

fn cross(a: Vec2, b: Vec2, c: Vec2) -> f32 {
	(b - a).perp_dot(c - a)
}
/// Triangles that share more than a border. Both are drawn in a little first.
fn clash(a: &[Vec2; 3], b: &[Vec2; 3]) -> bool {
	let shrink = |t: &[Vec2; 3]| {
		let c = (t[0] + t[1] + t[2]) / 3.0;
		let t = t.map(|p| c + (p - c) * 0.999);
		if cross(t[0], t[1], t[2]) < 0.0 { [t[0], t[2], t[1]] } else { t }
	};
	let (a, b) = (shrink(a), shrink(b));
	let apart = |a: &[Vec2; 3], b: &[Vec2; 3]| (0..3).any(|i| b.iter().all(|p| cross(a[i], a[(i + 1) % 3], *p) <= 0.0));
	cross(a[0], a[1], a[2]) > 0.0 && cross(b[0], b[1], b[2]) > 0.0 && !apart(&a, &b) && !apart(&b, &a)
}
/// Pairs of overlapping triangles, by index.
pub fn clashes(t: &[[Vec2; 3]]) -> Vec<(u32, u32)> {
	if t.is_empty() {
		return Vec::new();
	}
	let bx: Vec<(Vec2, Vec2)> = t.iter().map(|t| (t[0].min(t[1]).min(t[2]), t[0].max(t[1]).max(t[2]))).collect();
	let mut order: Vec<u32> = (0..t.len() as u32).collect();
	// rows as high as an ordinary triangle, swept from left to right
	let (lo, hi) = bx.iter().fold((Vec2::MAX, Vec2::MIN), |(a, b), x| (a.min(x.0), b.max(x.1)));
	let mut h: Vec<f32> = bx.iter().map(|b| b.1.y - b.0.y).collect();
	h.sort_by(|a, b| a.total_cmp(b));
	let step = (h[h.len() * 9 / 10]).max((hi.y - lo.y) / 4096.0).max(1e-12);
	let rows = (((hi.y - lo.y) / step) as usize + 1).min(4097);
	let mut row: Vec<Vec<u32>> = vec![Vec::new(); rows];
	order.sort_unstable_by(|a, b| bx[*a as usize].0.x.total_cmp(&bx[*b as usize].0.x));
	let at = |y: f32| (((y - lo.y) / step) as usize).min(rows - 1);
	for &i in &order {
		let b = &bx[i as usize];
		(at(b.0.y)..=at(b.1.y)).for_each(|r| row[r].push(i));
	}
	let mut out: Vec<(u32, u32)> = row
		.par_iter()
		.enumerate()
		.flat_map_iter(|(r, l)| {
			let mut hits = Vec::new();
			let mut live: Vec<u32> = Vec::new();
			for &i in l {
				let b = &bx[i as usize];
				live.retain(|&j| bx[j as usize].1.x > b.0.x);
				for &j in &live {
					let c = &bx[j as usize];
					// each pair is reported by the lowest row both are in
					if c.0.y < b.1.y && c.1.y > b.0.y && at(b.0.y.max(c.0.y)) == r && clash(&t[i as usize], &t[j as usize]) {
						hits.push((i.min(j), i.max(j)));
					}
				}
				live.push(i);
			}
			hits
		})
		.collect();
	out.sort_unstable();
	out
}
/// Islands in groups that lie over each other.
pub fn overlapping(l: &[Vec<[Vec2; 3]>]) -> Vec<Vec<usize>> {
	let all: Vec<[Vec2; 3]> = l.iter().flatten().copied().collect();
	let own: Vec<u32> = l.iter().enumerate().flat_map(|(i, t)| t.iter().map(move |_| i as u32)).collect();
	let root = crate::mods::unite(l.len(), clashes(&all).into_iter().map(|(a, b)| (own[a as usize], own[b as usize])));
	let mut g: std::collections::BTreeMap<u32, Vec<usize>> = Default::default();
	root.iter().enumerate().for_each(|(i, r)| g.entry(*r).or_default().push(i));
	g.into_values().collect()
}

pub struct Quality {
	/// L2 stretch of Sander et al. 2001, sizes evened out: 1 is perfect
	pub stretch: f64,
	/// mean over the surface of larger by smaller singular value, 1 = no angle is changed
	pub angle: f64,
	/// mean of larger by smaller of size and mean size, 1 = all alike
	pub area: f64,
	pub worst: f64,
	pub flipped: usize,
	pub flat: usize,
	pub area2: f64,
	pub area3: f64,
}
pub fn quality(w: &Work, s: &Split) -> Quality {
	let mut l: Vec<(f64, f64, f64)> = Vec::new();
	let (mut flipped, mut flat) = (0, 0);
	let mut ear = r3d_core::EarClip::default();
	let mut sum = 0.0;
	for k in 0..s.faces.len() {
		let c = Chart::new(&w.m, s, k, &mut ear);
		let at = s.corners(&w.m, k);
		for (t, (f, a)) in c.tris.iter().zip(c.flat.iter().zip(&c.area)) {
			let q = t.map(|v| w.uv[at[v as usize] as usize].as_dvec2());
			let (u, v) = (q[1] - q[0], q[2] - q[0]);
			let (x, y) = (u / f[0], (v - u / f[0] * f[1]) / f[2]);
			let (det, sq) = (x.perp_dot(y), x.length_squared() + y.length_squared());
			sum += det;
			if det == 0.0 || !det.is_finite() {
				flat += 1;
				continue;
			}
			let d = ((sq * sq - 4.0 * det * det).max(0.0)).sqrt();
			let (g, h) = (((sq + d) * 0.5).sqrt(), ((sq - d) * 0.5).max(1e-300).sqrt());
			l.push((g, if det < 0.0 { -h } else { h }, *a));
		}
	}
	let side = if sum < 0.0 { -1.0 } else { 1.0 };
	let (mut a2, mut a3, mut st, mut an) = (0.0, 0.0, 0.0, 0.0);
	for (g, h, a) in &l {
		if h * side < 0.0 {
			flipped += 1;
		}
		let h = h.abs();
		a3 += a;
		a2 += a * g * h;
		// stretch of the map from texture to surface
		st += a * (1.0 / (g * g) + 1.0 / (h * h)) * 0.5;
		an += a * g / h;
	}
	let mean = if a3 > 0.0 { a2 / a3 } else { 0.0 };
	let (mut ar, mut worst) = (0.0, 1.0f64);
	for (g, h, a) in &l {
		let r = g * h.abs() / mean.max(1e-300);
		let r = r.max(1.0 / r.max(1e-300));
		ar += a * r;
		worst = worst.max(r).max(g / h.abs());
	}
	let n = a3.max(1e-300);
	Quality { stretch: (st / n * mean).sqrt(), angle: an / n, area: ar / n, worst, flipped, flat, area2: a2, area3: a3 }
}
/// Area of the surface in the world by area in the object.
fn world_factor(m: &Mesh, on: &[bool], w: glam::Mat4) -> f64 {
	let of = |t: glam::Mat4| (0..m.faces()).filter(|&f| on[f]).map(|f| r3d_core::newell(m.face_verts(f).iter().map(|&v| t.transform_vector3(m.positions[v as usize]))).length() as f64).sum::<f64>();
	let a = of(glam::Mat4::IDENTITY);
	if a > 0.0 { of(w) / a } else { 1.0 }
}
fn stats(s: &mut Session, a: StatsArgs) -> Result<Json> {
	let l = gather(s, &a.objects)?;
	let mut out = Vec::new();
	for w in &l {
		if w.m.vec2s(&w.name).is_none() {
			bail!("{} has no UV map; run uv.unwrap or uv.smart_project", s.doc.objects.get(w.object).unwrap().name);
		}
		let i = w.islands();
		let q = quality(w, &i);
		let tris: Vec<[Vec2; 3]> = (0..i.faces.len()).flat_map(|k| w.tris(&i, k)).collect();
		let pairs = clashes(&tris);
		let mut over = vec![false; tris.len()];
		pairs.iter().for_each(|p| (over[p.0 as usize], over[p.1 as usize]) = (true, true));
		let size = |t: &[Vec2; 3]| (cross(t[0], t[1], t[2]) * 0.5).abs() as f64;
		let (all, doubled) = tris.iter().zip(&over).fold((0.0, 0.0), |x, (t, o)| (x.0 + size(t), x.1 + if *o { size(t) } else { 0.0 }));
		let (lo, hi) = tris.iter().flatten().fold((Vec2::MAX, Vec2::MIN), |(a, b), p| (a.min(*p), b.max(*p)));
		let k = world_factor(&w.m, &w.on, s.doc.world_matrix(w.object));
		let px = (a.texture[0] * a.texture[1]) as f64;
		let outside = tris.iter().filter(|t| t.iter().any(|p| p.min_element() < -1e-5 || p.max_element() > 1.0 + 1e-5)).count();
		out.push(json!({
			"name": s.doc.objects.get(w.object).unwrap().name,
			"map": w.name,
			"islands": i.faces.len(),
			"stretch": q.stretch,
			"angle_distortion": q.angle,
			"area_distortion": q.area,
			"worst": q.worst,
			"flipped_triangles": q.flipped,
			"collapsed_triangles": q.flat,
			"overlap": if all > 0.0 { doubled / all } else { 0.0 },
			"overlapping_pairs": pairs.len(),
			"coverage": all,
			"min": lo.to_array(),
			"max": hi.to_array(),
			"triangles_outside": outside,
			"texel_density": if q.area3 > 0.0 { (q.area2 * px / (q.area3 * k)).sqrt() } else { 0.0 },
		}));
	}
	Ok(if out.len() == 1 { out.pop().unwrap() } else { json!({ "objects": out }) })
}
fn density(s: &mut Session, a: Density) -> Result<Json> {
	if a.density <= 0.0 || a.texture.iter().any(|t| *t <= 0.0) {
		bail!("density and texture size must be greater than 0");
	}
	let doc = s.doc.clone();
	each(s, &a.objects.clone(), |w| {
		let i = w.islands();
		let l = w.chosen(&i)?;
		let k = world_factor(&w.m, &w.on, doc.world_matrix(w.object));
		super::even_scale(w, &i, &l);
		let q = quality(w, &i);
		if q.area2 <= 0.0 {
			bail!("the map has no size yet; unwrap first");
		}
		let now = (q.area2 * (a.texture[0] * a.texture[1]) as f64 / (q.area3 * k)).sqrt() as f32;
		let f = a.density / now;
		for &k in &l {
			let (lo, hi) = w.corners(&i, k).map(|c| w.uv[c]).fold((Vec2::MAX, Vec2::MIN), |(a, b), p| (a.min(p), b.max(p)));
			let mid = (lo + hi) * 0.5;
			w.move_island(&i, k, |p| mid + (p - mid) * f);
		}
		Ok(json!({ "scale": f, "was": now }))
	})
}
fn export(s: &mut Session, a: Export) -> Result<Json> {
	if !a.path.to_lowercase().ends_with(".svg") {
		bail!("the file name must end in .svg");
	}
	let (w, h) = (a.size[0].max(1) as f32, a.size[1].max(1) as f32);
	let mut t = format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\">\n<g stroke=\"#000\" stroke-width=\"0.7\" stroke-linejoin=\"round\" fill=\"{}\" fill-opacity=\"0.15\">\n", if a.fill { "#4488cc" } else { "none" });
	let mut n = 0;
	for m in gather(s, &a.objects)? {
		for f in (0..m.m.faces()).filter(|&f| m.on[f]) {
			t.push_str("<path d=\"");
			for (i, c) in m.m.face_range(f).enumerate() {
				let p = m.uv[c];
				let _ = write!(t, "{}{:.2} {:.2}", if i == 0 { "M" } else { "L" }, p.x * w, (1.0 - p.y) * h);
			}
			t.push_str("Z\"/>\n");
			n += 1;
		}
	}
	t.push_str("</g>\n</svg>\n");
	let path = s.abs_path(&a.path);
	std::fs::write(&path, t)?;
	Ok(json!({ "path": path.display().to_string(), "faces": n }))
}

pub fn register(r: &mut Registry) {
	r.add::<StatsArgs, _, _>("uv.stats", "UV Statistics", "Islands, stretch (1 is perfect), overlap, coverage and texel density of the map.", stats).no_undo().menu("UV");
	r.add::<Density, _, _>("uv.texel_density", "Set Texel Density", "Scale every island so that the texture has this many pixels per unit of length.", density).menu("UV");
	r.add::<Export, _, _>("uv.export_layout", "Export UV Layout", "Write the outlines of the faces to an SVG file, to paint over.", export).no_undo().menu("UV");
}
