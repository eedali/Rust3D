//! Modifiers that move vertices and leave everything else alone.
use super::{at, axis_of, base, def, factor, group, invert, len, move_points, object, weights};
use crate::bvh::{Points, Tris};
use crate::curve::Path;
use crate::edit::deform::falloff;
use crate::modifier::{Geometry, ModCtx, register as reg};
use crate::noise;
use crate::normals;
use crate::relax::{self, Flow, Links};
use anyhow::{Result, anyhow, bail};
use glam::{DVec3, Mat3, Mat4, Vec2, Vec3};
use r3d_core::defs::{Def, PropDef};
use r3d_core::{DataKind, Id, Image, Lattice, Mesh, Object, Value};
use rayon::prelude::*;

fn par(p: &mut [Vec3], w: &Option<Vec<f32>>, f: impl Fn(usize, Vec3) -> Vec3 + Sync) {
	p.par_iter_mut().with_min_len(2048).enumerate().for_each(|(i, q)| {
		let k = at(w, i);
		if k != 0.0 {
			let n = f(i, *q);
			if n.is_finite() {
				*q = if k == 1.0 { n } else { q.lerp(n, k) };
			}
		}
	});
}
fn bounds(p: &[Vec3]) -> (Vec3, Vec3) {
	if p.is_empty() { (Vec3::ZERO, Vec3::ZERO) } else { p.iter().fold((Vec3::MAX, Vec3::MIN), |(a, b), p| (a.min(*p), b.max(*p))) }
}
fn need(c: &ModCtx, n: &str) -> Result<Id<Object>> {
	c.object_param(n).ok_or_else(|| anyhow!("no {} is set", n.replace('_', " ")))
}

/// Bend, twist and the like, as in "Global and local deformations of solid primitives" (Barr 1984).
fn simple(c: &ModCtx, m: &Mesh, p: &mut [Vec3]) -> Result<()> {
	let w = weights(c, m, "vertex_group", "invert_vertex_group");
	let a = axis_of(&c.s("deform_axis"));
	let kind = c.s("deform_method");
	let to = c.object_param("origin").map(|o| c.to_local(o));
	let inv = to.map(|t| r3d_core::invertible(t).inverse());
	let q: Vec<Vec3> = p.iter().map(|p| inv.map_or(*p, |t| t.transform_point3(*p))).collect();
	let (lo, hi) = bounds(&q);
	let lim = c.value("limits").vec2();
	let (l0, l1) = (lim.x.clamp(0.0, 1.0).min(lim.y), lim.y.clamp(0.0, 1.0).max(lim.x));
	// bending runs along the axis after the one it turns about
	let along = if kind == "bend" { (a + 1) % 3 } else { a };
	let (from, to_) = (lo[along] + (hi[along] - lo[along]) * l0, lo[along] + (hi[along] - lo[along]) * l1);
	let size = (to_ - from).max(1e-6);
	let lock = [c.b("lock_x"), c.b("lock_y"), c.b("lock_z")];
	let ang = c.f("angle") / size;
	let k = c.f("factor");
	let (u, v) = ((a + 1) % 3, (a + 2) % 3);
	par(p, &w, |i, _| {
		let p = q[i];
		let mut o = p;
		let t = p[along].clamp(from, to_);
		match kind.as_str() {
			"bend" => {
				if ang.abs() > 1e-7 {
					let (r, over) = (1.0 / ang, p[along] - t);
					let (s, cc) = (t * ang).sin_cos();
					let d = p[v] - r;
					o[along] = -d * s + over * cc;
					o[v] = d * cc + r + over * s;
				}
			}
			"taper" | "stretch" => {
				let s = (t - (from + to_) * 0.5) / size;
				if kind == "taper" {
					let z = (1.0 + 2.0 * k * s).max(0.0);
					(o[u], o[v]) = (if lock[u] { p[u] } else { p[u] * z }, if lock[v] { p[v] } else { p[v] * z });
				} else {
					let g = (1.0 + k).max(1e-3);
					o[a] = t * g + (p[a] - t);
					// the middle gets thinner so that the volume stays about the same
					let z = 1.0 + (g.sqrt().recip() - 1.0) * (1.0 - 4.0 * s * s) * 1.5;
					(o[u], o[v]) = (if lock[u] { p[u] } else { p[u] * z }, if lock[v] { p[v] } else { p[v] * z });
				}
			}
			_ => {
				let (s, cc) = (t * ang).sin_cos();
				let (x, y) = (p[u], p[v]);
				(o[u], o[v]) = (x * cc - y * s, x * s + y * cc);
			}
		}
		to.map_or(o, |t| t.transform_point3(o))
	});
	Ok(())
}

fn cast(c: &ModCtx, m: &Mesh, p: &mut [Vec3]) -> Result<()> {
	let w = weights(c, m, "vertex_group", "invert_vertex_group");
	let kind = c.s("cast_type");
	let on = Vec3::new(c.b("use_x") as u32 as f32, c.b("use_y") as u32 as f32, c.b("use_z") as u32 as f32);
	let to = c.object_param("object").map(|o| c.to_local(o));
	let to = to.map(|t| if c.b("use_transform") { t } else { Mat4::from_translation(t.w_axis.truncate()) });
	let inv = to.map(|t| r3d_core::invertible(t).inverse());
	let q: Vec<Vec3> = p.iter().map(|p| inv.map_or(*p, |t| t.transform_point3(*p))).collect();
	let flat = if kind == "cylinder" { Vec3::new(1.0, 1.0, 0.0) } else { Vec3::ONE };
	let reach = c.f("radius");
	let mean = q.iter().map(|p| (*p * flat).length() as f64).sum::<f64>() / q.len().max(1) as f64;
	let size = if c.f("size") > 0.0 { c.f("size") } else if c.b("use_radius_as_size") && reach > 0.0 { reach } else { mean as f32 };
	let (lo, hi) = bounds(&q);
	let half = if c.f("size") > 0.0 || c.b("use_radius_as_size") && reach > 0.0 { Vec3::splat(size) } else { hi.abs().max(lo.abs()) };
	let k = c.f("factor");
	par(p, &w, |i, old| {
		let p = q[i];
		let d = (p * flat).length();
		if d < 1e-9 {
			return old;
		}
		let f = if reach > 0.0 { if d > reach { return old } else { k * (1.0 - d / reach) } } else { k };
		let goal = if kind == "cuboid" {
			// the ray from the middle leaves the box here
			let t = (half / p.abs().max(Vec3::splat(1e-9))).min_element();
			p * t
		} else {
			p * flat * (size / d) + p * (Vec3::ONE - flat)
		};
		let o = p + (goal - p) * f * on;
		to.map_or(o, |t| t.transform_point3(o))
	});
	Ok(())
}

fn wave(c: &ModCtx, m: &Mesh, p: &mut [Vec3]) -> Result<()> {
	let w = weights(c, m, "vertex_group", "invert_vertex_group");
	let (x, y) = (c.b("use_x"), c.b("use_y"));
	if !x && !y {
		return Ok(());
	}
	let s = c.object_param("start_position_object").map_or(Vec2::new(c.f("start_position_x"), c.f("start_position_y")), |o| c.to_local(o).w_axis.truncate().truncate());
	let mut t = c.time as f32 - c.f("time_offset");
	let (life, damp) = (c.f("lifetime"), c.f("damping_time"));
	let mut h = c.f("height");
	if life > 0.0 && t > life {
		let k = 1.0 - (t - life) / damp.max(1e-6);
		if k <= 0.0 {
			return Ok(());
		}
		h *= k * k;
	}
	t *= c.f("speed");
	let (width, sharp, reach) = (c.f("width").max(1e-4), c.f("narrowness"), c.f("falloff_radius"));
	let cyclic = c.b("use_cyclic");
	let nor = c.b("use_normal").then(|| normals::vertex_normals(m));
	let floor = (-(sharp * width).powi(2)).exp();
	par(p, &w, |i, p| {
		let d = p.truncate() - s;
		let far = match (x, y) { (true, true) => d.length(), (true, false) => d.x.abs(), _ => d.y.abs() };
		let mut a = far - t;
		if cyclic {
			// crests follow each other every two widths
			a = (a + width).rem_euclid(2.0 * width) - width;
		}
		// before the front and behind the crest all is quiet
		if a.abs() > width || (!cyclic && t < -width) {
			return p;
		}
		let mut k = h * ((-(a * sharp).powi(2)).exp() - floor);
		if reach > 0.0 {
			k *= (1.0 - far / reach).clamp(0.0, 1.0);
		}
		match &nor {
			Some(n) => p + n[i] * k,
			None => p + Vec3::Z * k,
		}
	});
	Ok(())
}

fn displace(c: &ModCtx, m: &Mesh, p: &mut [Vec3]) -> Result<()> {
	let w = weights(c, m, "vertex_group", "invert_vertex_group");
	let tex = c.s("texture");
	let img = c.value("image").as_ref().and_then(|r| r.id::<Image>()).and_then(|i| c.doc.images.get(i));
	if tex == "image" && img.is_none() {
		bail!("no image is set");
	}
	let (scale, depth) = (1.0 / c.f("noise_scale").abs().max(1e-6), c.i("noise_depth").clamp(0, 16) as u32);
	let coords = c.s("texture_coords");
	let world = (c.world)(c.object);
	let other = c.object_param("texture_coords_object").map(|o| r3d_core::invertible(c.to_local(o)).inverse());
	let uv: Option<Vec<Vec2>> = (coords == "uv")
		.then(|| {
			let name = c.s("uv_layer");
			let u = m.vec2s(&name).or(m.uvs())?;
			let mut l = vec![(Vec2::ZERO, 0.0f32); m.verts()];
			for (cc, &v) in m.corner_verts.iter().enumerate() {
				l[v as usize].0 += u[cc];
				l[v as usize].1 += 1.0;
			}
			Some(l.into_iter().map(|x| x.0 / x.1.max(1.0)).collect())
		})
		.flatten();
	let (strength, mid) = (c.f("strength"), c.f("mid_level"));
	let dir = c.s("direction");
	let nor = matches!(dir.as_str(), "normal" | "custom_normal").then(|| normals::vertex_normals(m));
	let global = c.s("space") == "global";
	let back = Mat3::from_mat4(world).inverse();
	par(p, &w, |i, p| {
		let q = match (coords.as_str(), &uv) {
			("global", _) => world.transform_point3(p),
			("object", _) => other.map_or(p, |t| t.transform_point3(p)),
			("uv", Some(u)) => u[i].extend(0.0),
			_ => p,
		};
		let col = match (tex.as_str(), img) {
			("image", Some(m)) => noise::sample(m, if coords == "uv" { q.truncate() } else { q.truncate() * 0.5 * scale + 0.5 }).truncate(),
			("clouds", _) => Vec3::splat(noise::clouds(q * scale, depth) * 0.5 + 0.5),
			("voronoi", _) => Vec3::splat(noise::cells(q * scale)),
			("wood", _) => Vec3::splat(((q.x + q.y + q.z) * scale * 4.0 + noise::clouds(q * scale, depth) * 3.0).sin() * 0.5 + 0.5),
			_ => Vec3::ONE,
		};
		let v = (col.dot(Vec3::new(0.2126, 0.7152, 0.0722)) - mid) * strength;
		let d = match dir.as_str() {
			"x" => Vec3::X * v,
			"y" => Vec3::Y * v,
			"z" => Vec3::Z * v,
			"rgb_to_xyz" => (col - mid) * strength,
			_ => return p + nor.as_ref().unwrap()[i] * v,
		};
		p + if global { back * d } else { d }
	});
	Ok(())
}

fn axes(c: &ModCtx) -> Vec3 {
	Vec3::new(c.b("use_x") as u32 as f32, c.b("use_y") as u32 as f32, c.b("use_z") as u32 as f32)
}

/// Direction frame of every vertex: normal, a direction in the surface that belongs to an edge, and the third.
fn frames(m: &Mesh, p: &[Vec3], l: &Links) -> Vec<Mat3> {
	let mut q = m.clone();
	q.positions = p.to_vec().into();
	let n = normals::vertex_normals(&q);
	(0..p.len())
		.into_par_iter()
		.with_min_len(2048)
		.map(|v| {
			let z = n[v];
			let x = l.of(v).iter().map(|&w| p[w as usize] - p[v]).map(|d| (d - z * z.dot(d)).normalize_or_zero()).next().unwrap_or(Vec3::X);
			let x = if x == Vec3::ZERO { z.any_orthonormal_vector() } else { x };
			Mat3::from_cols(x, z.cross(x), z)
		})
		.collect()
}
/// Smooth a deformed mesh, then put back the detail its rest shape had above its own smooth form.
fn corrective(c: &ModCtx, m: &Mesh, p: &mut Vec<Vec3>) -> Result<()> {
	let l = Links::new(m.verts(), &m.edges);
	let w = weights(c, m, "vertex_group", "invert_vertex_group");
	let mut hold = vec![false; m.verts()];
	if c.b("use_pin_boundary") {
		let mut n = vec![0u8; m.edges.len()];
		m.corner_edges.iter().for_each(|&e| n[e as usize] = n[e as usize].saturating_add(1));
		m.edges.iter().zip(&n).filter(|x| *x.1 == 1).for_each(|(e, _)| e.iter().for_each(|&v| hold[v as usize] = true));
	}
	let (k, n) = (c.f("factor"), c.i("iterations").clamp(0, 1000) as u32);
	let by_length = c.s("smooth_type") == "length_weighted";
	let run = |p: &mut Vec<Vec3>, rest: &[Vec3]| {
		let f = |v: usize| if hold[v] { 0.0 } else { k * at(&w, v) };
		if !by_length {
			return relax::smooth(p, &l, &f, Vec3::ONE, n);
		}
		for _ in 0..n {
			let old = p.clone();
			p.par_iter_mut().with_min_len(2048).enumerate().for_each(|(v, q)| {
				let (mut s, mut sum) = (Vec3::ZERO, 0.0);
				for &o in l.of(v) {
					let g = 1.0 / rest[v].distance(rest[o as usize]).max(1e-9);
					s += old[o as usize] * g;
					sum += g;
				}
				if sum > 0.0 {
					*q += (s / sum - *q) * f(v);
				}
			});
		}
	};
	let o = c.doc.objects.get(c.object).ok_or_else(|| anyhow!("the object is gone"))?;
	let rest = base(c.doc, o)?.mesh.filter(|r| r.verts() == m.verts()).ok_or_else(|| anyhow!("the modifiers above change the number of vertices; put this one before them"))?.positions;
	let mut flat = p.clone();
	run(&mut flat, &rest);
	if c.b("use_only_smooth") {
		*p = flat;
		return Ok(());
	}
	let mut low = rest.to_vec();
	run(&mut low, &rest);
	let (a, b) = (frames(m, &low, &l), frames(m, &flat, &l));
	let s = c.f("scale");
	p.par_iter_mut().with_min_len(2048).enumerate().for_each(|(v, q)| *q = flat[v] + b[v] * (a[v].transpose() * (rest[v] - low[v])) * s);
	Ok(())
}

fn shrinkwrap(c: &ModCtx, m: &Mesh, p: &mut [Vec3]) -> Result<()> {
	let w = weights(c, m, "vertex_group", "invert_vertex_group");
	let method = c.s("wrap_method");
	let mode = c.s("wrap_mode");
	let off = c.f("offset");
	let load = |id: Id<Object>| super::other_mesh(c, id).ok_or_else(|| anyhow!("the target has no surface"));
	let mut targets = vec![load(need(c, "target")?)?];
	if method == "project"
		&& let Some(o) = c.object_param("auxiliary_target")
	{
		targets.push(load(o)?);
	}
	if targets[0].verts() == 0 {
		bail!("the target is empty");
	}
	if method == "nearest_vertex" {
		let t = Points::new(&targets[0].positions);
		par(p, &w, |_, p| {
			let Some((i, d)) = t.nearest(p, f32::MAX) else { return p };
			let q = targets[0].positions[i as usize];
			if d < 1e-9 { q } else { q + (p - q) / d * off }
		});
		return Ok(());
	}
	let trees: Vec<(Tris, Vec<Vec3>, Vec<[u32; 3]>, Vec<Vec3>)> = targets
		.iter()
		.map(|m| {
			let (t, cs, f) = Tris::of(m);
			let n = normals::face_normals(m);
			(t, f.iter().map(|&f| n[f as usize]).collect(), cs.iter().map(|c| c.map(|c| m.corner_verts[c as usize])).collect(), normals::vertex_normals(m))
		})
		.collect();
	// where the point ends up relative to the surface
	let settle = |p: Vec3, q: Vec3, n: Vec3| {
		let side = (p - q).dot(n);
		match mode.as_str() {
			"inside" => if side <= -off.abs() { p } else { q - n * off },
			"outside" => if side >= off { p } else { q + n * off },
			"outside_surface" | "above_surface" => q + n * off,
			_ => {
				let d = p - q;
				q + if off == 0.0 { Vec3::ZERO } else { d.normalize_or(n) * off }
			}
		}
	};
	if method == "project" {
		let dir = ["x", "y", "z"].iter().enumerate().filter(|a| c.b(&format!("use_project_{}", a.1))).map(|a| Vec3::AXES[a.0]).sum::<Vec3>().normalize_or_zero();
		let nor = (dir == Vec3::ZERO).then(|| normals::vertex_normals(m));
		let (fwd, back) = (c.b("use_positive_direction"), c.b("use_negative_direction"));
		let lim = if c.f("project_limit") > 0.0 { c.f("project_limit") } else { f32::MAX };
		let cull = c.s("cull_face");
		par(p, &w, |i, p| {
			let d = nor.as_ref().map_or(dir, |n| n[i]);
			let mut best: Option<(f32, Vec3, Vec3)> = None;
			for (t, n, ..) in &trees {
				for (on, d) in [(fwd, d), (back, -d)] {
					if !on || d == Vec3::ZERO {
						continue;
					}
					let ok = |_: u32, n: Vec3| match cull.as_str() { "front" => n.dot(d) > 0.0, "back" => n.dot(d) < 0.0, _ => true };
					if let Some(h) = t.ray_where(p, d, lim, ok)
						&& best.is_none_or(|b| h.t < b.0)
					{
						best = Some((h.t, h.point, n[h.tri as usize]));
					}
				}
			}
			best.map_or(p, |(_, q, n)| settle(p, q, n))
		});
		return Ok(());
	}
	let (t, n, vs, vn) = &trees[0];
	let smooth = method == "target_project";
	par(p, &w, |_, p| {
		let Some(h) = t.nearest(p, f32::MAX) else { return p };
		if !smooth {
			return settle(p, h.point, n[h.tri as usize]);
		}
		// move along the interpolated normals of the target: a few steps towards the point whose normal hits p
		let v = vs[h.tri as usize];
		let tp = v.map(|v| targets[0].positions[v as usize]);
		let nn = v.map(|v| vn[v as usize]);
		let mut b = h.w;
		for _ in 0..6 {
			let q = tp[0] * b.x + tp[1] * b.y + tp[2] * b.z;
			let n = (nn[0] * b.x + nn[1] * b.y + nn[2] * b.z).normalize_or(n[h.tri as usize]);
			let f = n.dot(p - q);
			// shift inside the triangle by what the normal misses
			let (_, b2) = crate::bvh::closest_on_triangle(p - n * f, tp);
			if b2.distance(b) < 1e-6 {
				break;
			}
			b = b2;
		}
		let q = tp[0] * b.x + tp[1] * b.y + tp[2] * b.z;
		settle(p, q, (nn[0] * b.x + nn[1] * b.y + nn[2] * b.z).normalize_or(n[h.tri as usize]))
	});
	Ok(())
}

/// Weights of four neighbouring lattice points.
fn spline_weights(kind: &str, t: f32) -> [f32; 4] {
	let (t2, t3) = (t * t, t * t * t);
	match kind {
		"linear" => [0.0, 1.0 - t, t, 0.0],
		"cardinal" | "catmull_rom" => {
			let k = if kind == "cardinal" { 0.71 } else { 0.5 };
			[-k * t3 + 2.0 * k * t2 - k * t, (2.0 - k) * t3 + (k - 3.0) * t2 + 1.0, (k - 2.0) * t3 + (3.0 - 2.0 * k) * t2 + k * t, k * t3 - k * t2]
		}
		_ => [(1.0 - t).powi(3) / 6.0, (3.0 * t3 - 6.0 * t2 + 4.0) / 6.0, (-3.0 * t3 + 3.0 * t2 + 3.0 * t + 1.0) / 6.0, t3 / 6.0],
	}
}
/// Free-form deformation (Sederberg & Parry 1986) with the splines the lattice asks for.
fn lattice(c: &ModCtx, m: &Mesh, p: &mut [Vec3]) -> Result<()> {
	let w = weights(c, m, "vertex_group", "invert_vertex_group");
	let o = need(c, "object")?;
	let l = c.doc.objects.get(o).and_then(|o| o.data_id::<Lattice>()).and_then(|i| c.doc.lattices.get(i)).ok_or_else(|| anyhow!("the object is not a lattice"))?;
	let d = l.dims();
	let n = d[0] * d[1] * d[2];
	if l.points.len() != n {
		return Ok(());
	}
	let to = c.to_local(o);
	let inv = r3d_core::invertible(to).inverse();
	let k = c.f("strength");
	// only how far the points were moved counts: an untouched lattice changes nothing, however it is made
	let moved: Vec<Vec3> = (0..n).map(|i| l.points[i] - l.rest_point(i % d[0], i / d[0] % d[1], i / d[0] / d[1])).collect();
	par(p, &w, |_, p| {
		let q = inv.transform_point3(p);
		let mut wt = [[0.0f32; 4]; 3];
		let mut first = [0i32; 3];
		for a in 0..3 {
			if d[a] < 2 {
				wt[a] = [0.0, 1.0, 0.0, 0.0];
				continue;
			}
			let x = (q[a] / l.extent[a].max(1e-6) + 0.5) * (d[a] - 1) as f32;
			// outside, the border goes on
			let x = x.clamp(0.0, (d[a] - 1) as f32);
			let i = (x.floor()).min((d[a] - 2) as f32);
			first[a] = i as i32;
			wt[a] = spline_weights(&l.interpolation, x - i);
		}
		let mut s = Vec3::ZERO;
		for (kz, wz) in wt[2].iter().enumerate() {
			for (ky, wy) in wt[1].iter().enumerate() {
				let wzy = wz * wy;
				if wzy == 0.0 {
					continue;
				}
				for (kx, wx) in wt[0].iter().enumerate() {
					let i = |a: usize, k: usize| (first[a] + k as i32 - 1).clamp(0, d[a] as i32 - 1) as usize;
					s += moved[i(0, kx) + d[0] * (i(1, ky) + d[1] * i(2, kz))] * (wzy * wx);
				}
			}
		}
		p + to.transform_vector3(s) * k
	});
	Ok(())
}

fn along_curve(c: &ModCtx, m: &Mesh, p: &mut [Vec3]) -> Result<()> {
	let w = weights(c, m, "vertex_group", "invert_vertex_group");
	let o = need(c, "object")?;
	let g = (c.geometry)(o).ok_or_else(|| anyhow!("the curve has no shape"))?;
	let path = g.curves.as_ref().and_then(Path::new).ok_or_else(|| anyhow!("the object is not a curve with points"))?;
	let to = c.to_local(o);
	let inv = r3d_core::invertible(to).inverse();
	let name = c.s("deform_axis");
	let a = axis_of(&name);
	let neg = name.starts_with("neg");
	let q: Vec<Vec3> = p.iter().map(|p| inv.transform_point3(*p)).collect();
	let (lo, hi) = bounds(&q);
	let stretch = c.b("use_stretch");
	let total = path.frames.total;
	let (side, up) = match a {
		0 => (Vec3::NEG_Y, Vec3::Z),
		1 => (Vec3::X, Vec3::Z),
		_ => (Vec3::X, Vec3::NEG_Y),
	};
	let side = if neg { -side } else { side };
	par(p, &w, |i, _| {
		let p = q[i];
		let x = if stretch {
			let t = (p[a] - lo[a]) / (hi[a] - lo[a]).max(1e-9);
			(if neg { 1.0 - t } else { t }) * total
		} else if neg {
			// beginning at the end: what lies ahead of the origin comes first
			hi[a] - p[a] + lo[a].min(0.0)
		} else {
			p[a]
		};
		let (f, r) = path.at(x);
		to.transform_point3(f.transform_point3(Vec3::new(p.dot(side) * r, 0.0, p.dot(up) * r)))
	});
	Ok(())
}

fn share(kind: &str, own: &[[f32; 2]], d: f32, reach: f32) -> f32 {
	if reach <= 0.0 || kind == "none" {
		return 1.0;
	}
	if d >= reach { 0.0 } else if kind == "curve" { crate::curvemap::eval(own, 1.0 - d / reach) } else { falloff(kind, 1.0 - d / reach, 0.0) }
}
fn matrix(v: &Value) -> Option<Mat4> {
	let Value::List(l) = v else { return None };
	let f: Vec<f32> = l.iter().filter_map(|v| v.as_f64()).map(|v| v as f32).collect();
	(f.len() == 16).then(|| Mat4::from_cols_slice(&f))
}
fn hook(c: &ModCtx, m: &Mesh, p: &mut [Vec3]) -> Result<()> {
	let w = weights(c, m, "vertex_group", "invert_vertex_group");
	let o = need(c, "object")?;
	let t = c.to_local(o) * matrix(&c.value("matrix_inverse")).unwrap_or(Mat4::IDENTITY);
	let (mid, reach, kind, k) = (c.v3("center"), c.f("falloff_radius"), c.s("falloff_type"), c.f("strength"));
	let own = crate::curvemap::points(&c.value("falloff_curve"));
	par(p, &w, |_, p| p.lerp(t.transform_point3(p), k * share(&kind, &own, p.distance(mid), reach)));
	Ok(())
}
fn warp(c: &ModCtx, m: &Mesh, p: &mut [Vec3]) -> Result<()> {
	let w = weights(c, m, "vertex_group", "invert_vertex_group");
	let (a, b) = (need(c, "object_from")?, need(c, "object_to")?);
	let (a, b) = (c.to_local(a), c.to_local(b));
	let mut t = b * a.inverse();
	if c.b("use_volume_preserve") {
		let s = t.determinant().abs().cbrt();
		if s > 1e-9 {
			let o = a.w_axis.truncate();
			let q = t.transform_point3(o);
			t = Mat4::from_translation(q) * Mat4::from_mat3(Mat3::from_mat4(t) * (1.0 / s)) * Mat4::from_translation(-o);
		}
	}
	let (mid, reach, kind, k) = (a.w_axis.truncate(), c.f("falloff_radius"), c.s("falloff_type"), c.f("strength"));
	let own = crate::curvemap::points(&c.value("falloff_curve"));
	par(p, &w, |_, p| p.lerp(t.transform_point3(p), k * share(&kind, &own, p.distance(mid), reach)));
	Ok(())
}

/// The other mesh as it is and as it was before its own modifiers and shape keys, both in our space.
fn rest_and_now(c: &ModCtx, o: Id<Object>) -> Result<(Mesh, Mesh)> {
	let now = super::other_mesh(c, o).ok_or_else(|| anyhow!("the object has no surface"))?;
	let ob = c.doc.objects.get(o).unwrap();
	let id = ob.data_id::<Mesh>().ok_or_else(|| anyhow!("{} is not a mesh", ob.name))?;
	let mut rest = c.doc.meshes.get(id).ok_or_else(|| anyhow!("the mesh is gone"))?.clone();
	if let Some(k) = rest.shape_keys.first() {
		rest.positions = k.positions.clone();
	}
	rest.shape_keys.clear();
	// the place where it was tied to us: by default where it stands now
	let t = matrix(&c.value("matrix_rest")).unwrap_or_else(|| c.to_local(o));
	crate::modifier::transform_mesh(&mut rest, t);
	if rest.verts() != now.verts() || rest.faces() != now.faces() {
		bail!("the modifiers of {} change its number of vertices", ob.name);
	}
	Ok((rest, now))
}
fn surface(c: &ModCtx, m: &Mesh, p: &mut [Vec3]) -> Result<()> {
	let w = weights(c, m, "vertex_group", "invert_vertex_group");
	let (rest, now) = rest_and_now(c, need(c, "target")?)?;
	let (tree, cs, _) = Tris::of(&rest);
	if tree.is_empty() {
		bail!("the target has no faces");
	}
	let (n0, n1) = (normals::vertex_normals(&rest), normals::vertex_normals(&now));
	let k = c.f("strength");
	par(p, &w, |_, p| {
		let Some(h) = tree.nearest(p, f32::MAX) else { return p };
		let v = cs[h.tri as usize].map(|c| rest.corner_verts[c as usize] as usize);
		// place and frame on the surface, before and after
		let frame = |m: &Mesh, n: &[Vec3]| {
			let q = v.map(|v| m.positions[v]);
			let z = (n[v[0]] * h.w.x + n[v[1]] * h.w.y + n[v[2]] * h.w.z).normalize_or((q[1] - q[0]).cross(q[2] - q[0]).normalize_or(Vec3::Z));
			let e = q[1] - q[0];
			let x = (e - z * z.dot(e)).normalize_or(z.any_orthonormal_vector());
			let size = (q[1] - q[0]).cross(q[2] - q[0]).length().sqrt();
			(q[0] * h.w.x + q[1] * h.w.y + q[2] * h.w.z, Mat3::from_cols(x, z.cross(x), z), size)
		};
		let (a, b) = (frame(&rest, &n0), frame(&now, &n1));
		let d = a.1.transpose() * (p - a.0);
		let s = if a.2 > 1e-12 { (b.2 / a.2).clamp(0.1, 10.0) } else { 1.0 };
		p.lerp(b.0 + b.1 * (d * Vec3::new(s, s, 1.0)), k)
	});
	Ok(())
}
/// Mean value coordinates of a point in a closed triangle mesh (Ju, Schaefer & Warren 2005).
fn mean_value(x: DVec3, p: &[DVec3], tris: &[[u32; 3]], w: &mut [f64]) {
	w.fill(0.0);
	let d: Vec<f64> = p.iter().map(|q| q.distance(x)).collect();
	if let Some(i) = d.iter().position(|d| *d < 1e-9) {
		w[i] = 1.0;
		return;
	}
	let u: Vec<DVec3> = p.iter().zip(&d).map(|(q, d)| (*q - x) / *d).collect();
	for t in tris {
		let v = t.map(|i| i as usize);
		let l = [0, 1, 2].map(|i| u[v[(i + 1) % 3]].distance(u[v[(i + 2) % 3]]));
		let th = l.map(|l| 2.0 * (l * 0.5).clamp(-1.0, 1.0).asin());
		let h = (th[0] + th[1] + th[2]) * 0.5;
		if std::f64::consts::PI - h < 1e-9 {
			// on the triangle: plain coordinates of it
			w.fill(0.0);
			for i in 0..3 {
				w[v[i]] = th[i].sin() * d[v[(i + 1) % 3]] * d[v[(i + 2) % 3]];
			}
			break;
		}
		let cc = [0, 1, 2].map(|i| (2.0 * h.sin() * (h - th[i]).sin()) / (th[(i + 1) % 3].sin() * th[(i + 2) % 3].sin()) - 1.0);
		let sign = u[v[0]].dot(u[v[1]].cross(u[v[2]])).signum();
		let s = cc.map(|c| sign * (1.0 - c * c).max(0.0).sqrt());
		if s.iter().any(|s| s.abs() <= 1e-9) || cc.iter().any(|c| !c.is_finite()) {
			continue;
		}
		for i in 0..3 {
			let (j, k) = ((i + 1) % 3, (i + 2) % 3);
			w[v[i]] += (th[i] - cc[j] * th[k] - cc[k] * th[j]) / (d[v[i]] * th[j].sin() * s[k]);
		}
	}
	let sum: f64 = w.iter().sum();
	w.iter_mut().for_each(|x| *x /= sum);
}
fn cage(c: &ModCtx, m: &Mesh, p: &mut [Vec3]) -> Result<()> {
	let w = weights(c, m, "vertex_group", "invert_vertex_group");
	let (rest, now) = rest_and_now(c, need(c, "object")?)?;
	let (tris, _) = crate::voxel::vert_tris(&rest);
	if tris.is_empty() {
		bail!("the cage has no faces");
	}
	let q: Vec<DVec3> = rest.positions.iter().map(|p| p.as_dvec3()).collect();
	let d: Vec<DVec3> = now.positions.iter().zip(&q).map(|(a, b)| a.as_dvec3() - *b).collect();
	if d.iter().all(|d| d.length_squared() < 1e-16) {
		return Ok(());
	}
	let tree = c.b("use_inside_only").then(|| Tris::of(&rest).0);
	p.par_chunks_mut(256).enumerate().for_each(|(k, l)| {
		let mut u = vec![0.0; q.len()];
		for (i, p) in l.iter_mut().enumerate() {
			let g = at(&w, k * 256 + i);
			if g == 0.0 || tree.as_ref().is_some_and(|t| !t.inside(*p)) {
				continue;
			}
			mean_value(p.as_dvec3(), &q, &tris, &mut u);
			let s: DVec3 = u.iter().zip(&d).map(|(w, d)| *d * *w).sum();
			if s.is_finite() {
				*p += s.as_vec3() * g;
			}
		}
	});
	Ok(())
}

type Run = fn(&ModCtx, &Mesh, &mut Vec<Vec3>) -> Result<()>;
fn add(d: Def, f: Run) {
	// a modifier function carries no state, so each kind finds its own through the definition
	RUNS.write().insert(d.id.clone(), f);
	reg(d, |c: &ModCtx, g: Geometry| {
		let f = *RUNS.read().get(&c.def.id).unwrap();
		move_points(g, |m, p| f(c, m, p))
	});
}
static RUNS: std::sync::LazyLock<parking_lot::RwLock<rustc_hash::FxHashMap<String, Run>>> = std::sync::LazyLock::new(Default::default);

fn xyz() -> [PropDef; 3] {
	["use_x", "use_y", "use_z"].map(|n| PropDef::new(n, true))
}
fn reach() -> [PropDef; 3] {
	[PropDef::choice("falloff_type", &["smooth", "none", "sphere", "root", "inverse_square", "sharp", "linear", "constant", "curve"]), crate::curvemap::prop("falloff_curve").desc("Points x, y from the rim (0) to the middle (1)").show_if("falloff_type=curve"), len("falloff_radius", 0.0).min(0.0).desc("0 = everywhere alike")]
}

pub(super) fn register() {
	add(
		def("simple_deform", "Simple Deform", "deform", "Twist, bend, taper or stretch", [
			PropDef::choice("deform_method", &["twist", "bend", "taper", "stretch"]),
			PropDef::new("angle", 45f64.to_radians()).unit("angle").desc("Over the whole length").show_if("deform_method=twist|bend"),
			PropDef::new("factor", 0.785).desc("Taper: 1 = twice as wide at the far end; stretch: 1 = twice as long").show_if("deform_method=taper|stretch"),
			PropDef::choice("deform_axis", &["x", "y", "z"]).desc("Axis to turn about or to work along. Bending about x bends y, about y z, about z x."),
			object("origin").desc("Take its place and axes"),
			PropDef::new("limits", Vec2::new(0.0, 1.0)).desc("Part of the length that is changed"),
			PropDef::new("lock_x", false),
			PropDef::new("lock_y", false),
			PropDef::new("lock_z", false),
			group(),
			invert(),
		]),
		|c, m, p| simple(c, m, p),
	);
	add(
		def(
			"cast",
			"Cast",
			"deform",
			"Pull towards a sphere, cylinder or box",
			[PropDef::choice("cast_type", &["sphere", "cylinder", "cuboid"])]
				.into_iter()
				.chain(xyz())
				.chain([
					PropDef::new("factor", 0.5),
					len("radius", 0.0).min(0.0).desc("Only within this distance, 0 = everywhere"),
					len("size", 0.0).min(0.0).desc("0 = from the shape itself"),
					PropDef::new("use_radius_as_size", true),
					object("object").desc("Its place is the middle"),
					PropDef::new("use_transform", false).desc("Also take rotation and scale of the object"),
					group(),
					invert(),
				]),
		),
		|c, m, p| cast(c, m, p),
	);
	add(
		def("wave", "Wave", "simulate", "Waves running over the surface", [
			PropDef::new("use_x", true),
			PropDef::new("use_y", true),
			PropDef::new("use_cyclic", true),
			PropDef::new("use_normal", false).desc("Along the normals instead of upwards"),
			PropDef::new("time_offset", 0.0).label("First frame"),
			PropDef::new("lifetime", 0.0).min(0.0).desc("Frames, 0 = for ever"),
			PropDef::new("damping_time", 10.0).min(0.0),
			len("falloff_radius", 0.0).min(0.0),
			len("start_position_x", 0.0),
			len("start_position_y", 0.0),
			object("start_position_object"),
			PropDef::new("speed", 0.25).desc("Distance in one frame"),
			len("height", 0.5),
			len("width", 1.5).min(0.0),
			PropDef::new("narrowness", 1.5),
			group(),
			invert(),
		]),
		|c, m, p| wave(c, m, p),
	);
	add(
		def("displace", "Displace", "deform", "Move vertices by a texture", [
			PropDef::choice("texture", &["none", "clouds", "voronoi", "wood", "image"]),
			PropDef::reference("image", DataKind::Image).show_if("texture=image"),
			len("noise_scale", 0.25).min(0.0).show_if("texture=clouds|voronoi|wood"),
			PropDef::new("noise_depth", 2).range(0.0, 16.0).show_if("texture=clouds|wood"),
			PropDef::choice("texture_coords", &["local", "global", "object", "uv"]),
			object("texture_coords_object").show_if("texture_coords=object"),
			PropDef::new("uv_layer", "").show_if("texture_coords=uv"),
			PropDef::choice("direction", &["normal", "x", "y", "z", "custom_normal", "rgb_to_xyz"]),
			PropDef::choice("space", &["local", "global"]).show_if("direction=x|y|z|rgb_to_xyz"),
			len("strength", 1.0),
			PropDef::new("mid_level", 0.5).desc("Brightness that does not move"),
			group(),
			invert(),
		]),
		|c, m, p| displace(c, m, p),
	);
	add(
		def("smooth", "Smooth", "deform", "Even out by moving vertices towards their neighbours", [PropDef::new("factor", 0.5), PropDef::new("iterations", 1).min(0.0)].into_iter().chain(xyz()).chain([group(), invert()])),
		|c, m, p| {
			let w = weights(c, m, "vertex_group", "invert_vertex_group");
			let k = c.f("factor");
			relax::smooth(p, &Links::new(m.verts(), &m.edges), &|v| k * at(&w, v), axes(c), c.i("iterations").clamp(0, 10_000) as u32);
			Ok(())
		},
	);
	add(
		def(
			"laplacian_smooth",
			"Laplacian Smooth",
			"deform",
			"Even out noise and keep the shape",
			[PropDef::new("iterations", 1).min(0.0), PropDef::new("lambda_factor", 0.01).desc("1 smooths over about one edge length"), PropDef::new("lambda_border", 0.01)].into_iter().chain(xyz()).chain([PropDef::new("use_volume_preserve", true), group(), invert()]),
		),
		|c, m, p| {
			let w = weights(c, m, "vertex_group", "invert_vertex_group");
			let f = |v: usize| at(&w, v);
			let o = Flow { lambda: c.f("lambda_factor"), border: c.f("lambda_border"), repeat: c.i("iterations").clamp(0, 1000) as u32, keep_volume: c.b("use_volume_preserve"), axes: axes(c), weight: w.is_some().then_some(&f) };
			if m.faces() > 0 && !relax::flow(m, p, &o) {
				bail!("the mesh is too degenerate to be smoothed");
			}
			Ok(())
		},
	);
	add(
		def("corrective_smooth", "Corrective Smooth", "deform", "Smooth what a deformation above has crumpled, keeping the detail of the undeformed mesh", [
			PropDef::new("factor", 0.5),
			PropDef::new("iterations", 5).min(0.0),
			PropDef::new("scale", 1.0).desc("Strength of the detail that is put back"),
			PropDef::choice("smooth_type", &["simple", "length_weighted"]),
			PropDef::new("use_only_smooth", false),
			PropDef::new("use_pin_boundary", false),
			group(),
			invert(),
		]),
		corrective,
	);
	add(
		def("shrinkwrap", "Shrinkwrap", "deform", "Lay the mesh onto another one", [
			object("target"),
			PropDef::choice("wrap_method", &["nearest_surfacepoint", "project", "nearest_vertex", "target_project"]),
			PropDef::choice("wrap_mode", &["on_surface", "inside", "outside", "outside_surface", "above_surface"]).desc("On the surface; only when outside or inside of it; or always at a distance along its normals").show_if("wrap_method=nearest_surfacepoint|project|target_project"),
			len("offset", 0.0),
			PropDef::new("use_project_x", false).show_if("wrap_method=project"),
			PropDef::new("use_project_y", false).show_if("wrap_method=project"),
			PropDef::new("use_project_z", false).show_if("wrap_method=project"),
			PropDef::new("use_positive_direction", true).show_if("wrap_method=project"),
			PropDef::new("use_negative_direction", false).show_if("wrap_method=project"),
			PropDef::choice("cull_face", &["off", "front", "back"]).show_if("wrap_method=project"),
			len("project_limit", 0.0).min(0.0).desc("0 = any distance").show_if("wrap_method=project"),
			object("auxiliary_target").show_if("wrap_method=project"),
			group(),
			invert(),
		]),
		|c, m, p| shrinkwrap(c, m, p),
	);
	add(def("lattice", "Lattice", "deform", "Follow the points of a lattice", [object("object"), factor("strength", 1.0), group(), invert()]), |c, m, p| lattice(c, m, p));
	add(
		def("curve", "Curve", "deform", "Bend along a curve", [object("object"), PropDef::choice("deform_axis", &["pos_x", "pos_y", "pos_z", "neg_x", "neg_y", "neg_z"]), PropDef::new("use_stretch", false).desc("Fill the whole length of the curve"), group(), invert()]),
		|c, m, p| along_curve(c, m, p),
	);
	add(
		def("hook", "Hook", "deform", "Pull vertices along with another object; mesh.hook sets it up", [object("object"), factor("strength", 1.0), PropDef::new("center", [0.0f32; 3]), PropDef::new("matrix_inverse", Value::List(Vec::new())).desc("Where the object was when the hook was made: 16 numbers, our space to its space")].into_iter().chain(reach()).chain([group(), invert()])),
		|c, m, p| hook(c, m, p),
	);
	add(
		def("warp", "Warp", "deform", "Move what is near one object to another one", [object("object_from"), object("object_to"), PropDef::new("strength", 1.0), PropDef::new("use_volume_preserve", false).desc("Without the change of scale")].into_iter().chain(reach()).chain([group(), invert()])),
		|c, m, p| warp(c, m, p),
	);
	let rest = || PropDef::new("matrix_rest", Value::List(Vec::new())).desc("Where the other object stood when it was tied: 16 numbers, its space to ours; empty = where it stands now");
	add(def("surface_deform", "Surface Deform", "deform", "Follow the surface of another mesh when its modifiers or shape keys move it", [object("target"), factor("strength", 1.0), rest(), group(), invert()]), |c, m, p| surface(c, m, p));
	add(
		def("mesh_deform", "Mesh Deform", "deform", "Follow a closed cage round the mesh when its modifiers or shape keys move it", [object("object").label("Cage"), PropDef::new("use_inside_only", true).desc("Leave alone what lies outside of the cage"), rest(), group(), invert()]),
		|c, m, p| cage(c, m, p),
	);
}

#[cfg(test)]
mod tests {
	use super::super::tests::{with, with_in};
	use super::*;
	use crate::{prim, testing::*};
	use serde_json::json;
	fn bar() -> Mesh {
		let mut b = crate::subdiv::catmull_clark(&prim::cube(2.0), 4, &crate::subdiv::Options { smooth: false, ..Default::default() });
		b.positions.make_mut().iter_mut().for_each(|p| *p *= Vec3::new(2.0, 0.25, 0.25));
		b.name = "Bar".into();
		b
	}
	/// Another object beside the active one.
	fn beside(s: &mut r3d_core::Session, m: Mesh, name: &str) {
		let a = s.active().unwrap();
		let id = s.doc.add(m);
		r3d_core::commands::add_object(s, Object::new(name, Some(id.into()))).unwrap();
		s.doc.select_only(&[a]);
	}
	#[test]
	fn bends_twists_and_so_on() {
		let b = bar();
		let v = volume(&b);
		let m = with(&b, "simple_deform", json!({ "deform_method": "bend", "deform_axis": "z", "angle": std::f64::consts::PI }));
		// a half ring: ends lie above one another
		let (lo, hi) = m.bounds().unwrap();
		assert!((volume(&m) - v).abs() < 0.02 && (hi.y - lo.y) < 2.0 && hi.x < 1.6, "{lo} {hi} {}", volume(&m));
		let m = with(&b, "simple_deform", json!({ "deform_method": "twist", "deform_axis": "x", "angle": 1.0 }));
		assert!((volume(&m) - v).abs() < 0.02);
		let m = with(&b, "simple_deform", json!({ "deform_method": "stretch", "deform_axis": "x", "factor": 1.0 }));
		assert!((m.bounds().unwrap().1.x - 4.0).abs() < 1e-5 && (volume(&m) / v - 1.0).abs() < 0.2, "{} {v}", volume(&m));
		let m = with(&b, "simple_deform", json!({ "deform_method": "taper", "deform_axis": "x", "factor": 1.0 }));
		assert!((m.bounds().unwrap().1.y - 0.5).abs() < 1e-5);
		let c = crate::subdiv::catmull_clark(&prim::cube(2.0), 4, &crate::subdiv::Options { smooth: false, ..Default::default() });
		let m = with(&c, "cast", json!({ "factor": 1.0, "size": 1.0 }));
		assert!(m.positions.iter().all(|p| (p.length() - 1.0).abs() < 1e-5));
		let m = with(&prim::uv_sphere(1.0, 32, 16), "cast", json!({ "cast_type": "cuboid", "factor": 1.0, "size": 1.0 }));
		assert!(m.positions.iter().all(|p| (p.abs().max_element() - 1.0).abs() < 1e-5));
		let m = with(&prim::grid(8.0, 80, 80), "wave", json!({}));
		assert!(m.bounds().unwrap().1.z > 0.4 && m.positions.iter().all(|p| p.is_finite()));
		let m = with(&prim::grid(2.0, 40, 40), "displace", json!({ "texture": "clouds", "strength": 0.4 }));
		let (lo, hi) = m.bounds().unwrap();
		assert!(hi.z > 0.03 && lo.z < -0.03 && hi.z < 0.2);
	}
	#[test]
	fn along_a_curve() {
		let mut s = session(&bar());
		s.mode = r3d_core::Mode::Object;
		let me = s.active().unwrap();
		s.run("object.add_curve", json!({ "kind": "circle", "radius": 2.0, "name": "C" })).unwrap();
		s.doc.select_only(&[me]);
		let m = with_in(&mut s, "curve", json!({ "object": "C" }));
		for p in m.positions.iter() {
			let r = p.truncate().length();
			assert!(r > 1.74 && r < 2.26 && p.z.abs() < 0.26, "{p}");
		}
		assert!(volume(&m) > 0.9 && closed(&m), "{}", volume(&m));
		let m = with_in(&mut s, "curve", json!({ "object": "C", "use_stretch": true }));
		assert!((m.bounds().unwrap().1.x - 2.25).abs() < 0.02 && (m.bounds().unwrap().0.x + 2.25).abs() < 0.02);
		let m = with_in(&mut s, "array", json!({ "fit_type": "fit_curve", "curve": "C" }));
		assert_eq!(m.faces(), bar().faces() * 4);
	}
	#[test]
	fn other_objects_lead() {
		let g = prim::uv_sphere(1.0, 24, 12);
		let mut s = session(&prim::grid(1.0, 10, 10));
		s.mode = r3d_core::Mode::Object;
		beside(&mut s, g.clone(), "Ball");
		s.run("object.transform", json!({ "objects": ["Ball"], "translate": [0, 0, -2] })).unwrap();
		let m = with_in(&mut s, "shrinkwrap", json!({ "target": "Ball", "wrap_method": "project", "use_project_z": true, "use_positive_direction": false, "use_negative_direction": true }));
		assert!(m.positions.iter().all(|p| { let r = p.distance(Vec3::Z * -2.0); r < 1.001 && r > 0.96 && p.x.abs() < 0.51 }));
		for k in ["nearest_surfacepoint", "target_project", "nearest_vertex"] {
			let m = with_in(&mut s, "shrinkwrap", json!({ "target": "Ball", "wrap_method": k, "wrap_mode": "outside_surface", "offset": 0.1 }));
			assert!(m.positions.iter().all(|p| { let r = p.distance(Vec3::Z * -2.0); r < 1.11 && r > 1.05 }), "{k}");
		}
		// a lattice whose points all move by one moves everything by one
		let l = s.doc.add(Lattice { points: (0..8).map(|i| Lattice::default().rest_point(i & 1, i >> 1 & 1, i >> 2) + Vec3::X).collect(), ..Default::default() });
		let me = s.active().unwrap();
		r3d_core::commands::add_object(&mut s, Object::new("Cage", Some(l.into()))).unwrap();
		s.run("object.transform", json!({ "objects": ["Cage"], "scale": [2, 2, 2] })).unwrap();
		s.doc.select_only(&[me]);
		let m = with_in(&mut s, "lattice", json!({ "object": "Cage" }));
		assert!((m.bounds().unwrap().1.x - 2.5).abs() < 1e-5);
		// cloth follows a ball that is bent: at rest nothing moves
		for (kind, key) in [("surface_deform", "target"), ("mesh_deform", "object")] {
			let mut s = session(&prim::uv_sphere(0.5, 12, 6));
			s.mode = r3d_core::Mode::Object;
			beside(&mut s, prim::ico_sphere(1.0, 3), "Ball");
			let rest = with_in(&mut s, kind, json!({ key: "Ball" }));
			assert!(rest.positions.iter().zip(prim::uv_sphere(0.5, 12, 6).positions.iter()).all(|(a, b)| a.distance(*b) < 1e-5));
			s.run("modifier.add", json!({ "object": "Ball", "kind": "simple_deform", "params": { "deform_method": "stretch", "deform_axis": "z", "factor": 0.5 } })).unwrap();
			let m = with_in(&mut s, kind, json!({ key: "Ball" }));
			assert!(m.bounds().unwrap().1.z > 0.6 && m.bounds().unwrap().1.z < 1.2, "{kind} {:?}", m.bounds());
		}
	}
	#[test]
	fn smoothing_modifiers() {
		let m = noisy(prim::ico_sphere(1.0, 4), 0.03, 1);
		let rough = |m: &Mesh| {
			let r = m.positions.iter().map(|p| p.length()).sum::<f32>() / m.verts() as f32;
			m.positions.iter().map(|p| (p.length() - r).abs()).sum::<f32>()
		};
		let k = rough(&with(&m, "smooth", json!({ "iterations": 3 }))) / rough(&m);
		assert!(k < 0.8, "{k}");
		assert!(rough(&with(&m, "laplacian_smooth", json!({ "lambda_factor": 1.0 }))) < rough(&m) * 0.8);
		// at rest the corrective one changes nothing
		let c = with(&m, "corrective_smooth", json!({}));
		assert!(c.positions.iter().zip(m.positions.iter()).all(|(a, b)| a.distance(*b) < 1e-4));
	}
}
