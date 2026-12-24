//! Modifiers that make more geometry out of what is there.
use super::{angle, at, axis_of, def, factor, group, invert, len, object, remake, set_faces_smooth, shift_material, unite, weights};
use crate::bvh::Points;
use crate::edit::bevel::{self, Affect, Bevel, Width};
use crate::edit::{extrude, fill, knife};
use crate::flat::{self, Build, Fans};
use crate::modifier::{ModCtx, register as reg, transform_mesh};
use crate::normals;
use crate::subdiv::{self, UvSmooth};
use crate::testing::Rng;
use crate::topo::{NIL, Topo};
use anyhow::{Result, anyhow, bail};
use glam::{Mat4, Vec2, Vec3};
use r3d_core::defs::PropDef;
use r3d_core::{AttrData, Domain, EarClip, Mesh, attr};
use rayon::prelude::*;
use std::f32::consts::TAU;

const LIMIT: usize = 200_000_000;

fn subdivision(c: &ModCtx, m: &mut Mesh) -> Result<()> {
	let n = if c.render { c.i("render_levels") } else { c.i("levels") }.clamp(0, 11) as u32;
	if m.corners().saturating_mul(4usize.pow(n.saturating_sub(1))) > LIMIT {
		bail!("{n} levels would make more than {} million faces", LIMIT / 1_000_000);
	}
	let uv = match c.s("uv_smooth").as_str() {
		"none" => UvSmooth::None,
		"preserve_corners" => UvSmooth::PreserveCorners,
		"smooth_all" => UvSmooth::All,
		_ => UvSmooth::PreserveBoundaries,
	};
	let o = subdiv::Options { smooth: c.s("subdivision_type") != "simple", uv, creases: c.b("use_creases"), keep_corners: c.s("boundary_smooth") == "preserve_corners", limit: c.b("use_limit_surface") };
	*m = subdiv::catmull_clark(m, n, &o);
	Ok(())
}

fn mirror(c: &ModCtx, m: &mut Mesh) -> Result<()> {
	let frame = c.object_param("mirror_object").map_or(Mat4::IDENTITY, |o| c.to_local(o));
	let th = c.f("merge_threshold").max(0.0);
	for (k, name) in ["x", "y", "z"].into_iter().enumerate() {
		if !c.b(&format!("use_axis_{name}")) {
			continue;
		}
		let o = frame.w_axis.truncate();
		let n = frame.inverse().transpose().transform_vector3(Vec3::AXES[k]).normalize_or(Vec3::AXES[k]);
		if c.b(&format!("use_bisect_axis_{name}")) {
			let mut t = Topo::new(m);
			let f: Vec<u32> = t.faces().collect();
			let keep = if c.b(&format!("use_bisect_flip_axis_{name}")) { [true, false] } else { [false, true] };
			knife::cut_away(&mut t, &f, o, n, th.max(1e-6), keep, false);
			*m = t.finish();
		}
		if c.b("use_clip") {
			// what has crossed the plane goes back onto it
			let side: f32 = m.positions.iter().map(|p| (*p - o).dot(n)).sum::<f32>().signum();
			m.positions.make_mut().iter_mut().for_each(|p| {
				let d = (*p - o).dot(n);
				if d * side < 0.0 {
					*p -= n * d;
				}
			});
		}
		let refl = Mat4::from_translation(o) * Mat4::from_mat3(glam::Mat3::IDENTITY - 2.0 * glam::Mat3::from_cols(n * n.x, n * n.y, n * n.z)) * Mat4::from_translation(-o);
		let mut two = m.clone();
		transform_mesh(&mut two, refl);
		let (fu, fv) = (c.b("use_mirror_u"), c.b("use_mirror_v"));
		let off = Vec2::new(c.f("offset_u"), c.f("offset_v"));
		let mid = Vec2::new(c.f("mirror_offset_u"), c.f("mirror_offset_v"));
		if fu || fv || off != Vec2::ZERO {
			for u in two.uv_names() {
				if let Some(AttrData::Vec2(b)) = two.attrs.get_mut(&u).map(|a| &mut a.data) {
					b.make_mut().par_iter_mut().for_each(|p| {
						if fu {
							p.x = 1.0 - p.x + mid.x;
						}
						if fv {
							p.y = 1.0 - p.y + mid.y;
						}
						*p += off;
					});
				}
			}
		}
		if c.b("use_mirror_vertex_groups") {
			let names = two.group_names();
			let mut old: Vec<_> = names.iter().map(|g| two.attrs.remove(&format!("{}{g}", attr::GROUP)).unwrap()).collect();
			for (g, a) in names.iter().zip(old.drain(..)) {
				let o = fill::mirror_name(g);
				// a group without a partner keeps its name
				two.attrs.insert(format!("{}{o}", attr::GROUP), a);
			}
		}
		let v = m.verts();
		let mut j = flat::join(&[(m, Mat4::IDENTITY), (&two, Mat4::IDENTITY)]);
		if c.b("use_mirror_merge") {
			let mut map: Vec<u32> = (0..2 * v as u32).collect();
			let p = j.positions.make_mut();
			let mut any = false;
			for i in 0..v {
				let d = (p[i] - o).dot(n);
				if d.abs() * 2.0 <= th {
					p[i] -= n * d;
					map[i + v] = i as u32;
					any = true;
				}
			}
			if any {
				j = flat::weld(&j, &map);
			}
		}
		*m = j;
	}
	Ok(())
}

fn array(c: &ModCtx, m: &mut Mesh) -> Result<()> {
	let (lo, hi) = m.bounds().unwrap_or_default();
	let mut by = Vec3::ZERO;
	if c.b("use_constant_offset") {
		by += c.v3("constant_offset_displace");
	}
	if c.b("use_relative_offset") {
		by += c.v3("relative_offset_displace") * (hi - lo);
	}
	let mut step = Mat4::from_translation(by);
	if c.b("use_object_offset")
		&& let Some(o) = c.object_param("offset_object")
	{
		step *= c.to_local(o);
	}
	let fit = match c.s("fit_type").as_str() {
		"fit_length" => Some(c.f("fit_length")),
		"fit_curve" => {
			let o = c.object_param("curve").ok_or_else(|| anyhow!("no curve is set"))?;
			let g = (c.geometry)(o).ok_or_else(|| anyhow!("the curve has no shape"))?;
			let scale = c.to_local(o);
			let p = g.curves.as_ref().and_then(crate::curve::Path::new).ok_or_else(|| anyhow!("the curve has no points"))?;
			let q: Vec<Vec3> = p.line.p.iter().map(|p| scale.transform_point3(*p)).collect();
			Some(q.windows(2).map(|w| w[0].distance(w[1])).sum::<f32>() + if p.line.cyclic { q[0].distance(q[q.len() - 1]) } else { 0.0 })
		}
		_ => None,
	};
	let count = match fit {
		Some(l) => {
			let d = step.w_axis.truncate().length();
			if d > 1e-6 { (l / d + 1e-4).floor().max(0.0) as usize + 1 } else { 1 }
		}
		None => c.i("count").max(1) as usize,
	};
	if count.saturating_mul(m.corners().max(m.verts())) > LIMIT {
		bail!("{count} copies are too much");
	}
	let mut place = Vec::with_capacity(count);
	let mut w = Mat4::IDENTITY;
	for _ in 0..count {
		place.push(w);
		w = step * w;
	}
	let caps = ["start_cap", "end_cap"].map(|n| c.object_param(n).and_then(|o| (c.geometry)(o)).and_then(|g| g.mesh.clone()));
	let one = m.clone();
	let mut list: Vec<(&Mesh, Mat4)> = place.iter().map(|w| (&one, *w)).collect();
	let ends = [step.inverse(), w];
	for (cap, w) in caps.iter().zip(ends) {
		if let Some(cap) = cap {
			list.push((cap, w));
		}
	}
	let mut out = flat::join(&list);
	let off = Vec2::new(c.f("offset_u"), c.f("offset_v"));
	if off != Vec2::ZERO {
		let n = one.corners();
		for u in one.uv_names() {
			if let Some(AttrData::Vec2(b)) = out.attrs.get_mut(&u).map(|a| &mut a.data) {
				b.make_mut()[..n * count].par_iter_mut().enumerate().for_each(|(i, p)| *p += off * (i / n) as f32);
			}
		}
	}
	if c.b("use_merge_vertices") {
		let th = c.f("merge_threshold").max(0.0);
		let n = one.verts();
		let tree = Points::new(&one.positions);
		// all neighbours meet in the same places, so one pair of copies tells about all
		let meet = |w: Mat4| -> Vec<(u32, u32)> { one.positions.par_iter().enumerate().filter_map(|(j, p)| tree.nearest(w.transform_point3(*p), th).map(|x| (j as u32, x.0))).collect() };
		let near = meet(step);
		let mut pairs: Vec<(u32, u32)> = (1..count).flat_map(|k| near.iter().map(move |&(j, i)| (j + (k * n) as u32, i + ((k - 1) * n) as u32))).collect();
		if c.b("use_merge_vertices_cap") && count > 1 {
			pairs.extend(meet(place[count - 1]).iter().map(|&(j, i)| (j + ((count - 1) * n) as u32, i)));
		}
		let mut from = n * count;
		for (e, cap) in caps.iter().enumerate() {
			let Some(cap) = cap else { continue };
			let copy = if e == 0 { 0 } else { count - 1 };
			let own = out.positions[copy * n..(copy + 1) * n].to_vec();
			let tree = Points::new(&own);
			for j in 0..cap.verts() {
				if let Some((i, _)) = tree.nearest(out.positions[from + j], th) {
					pairs.push(((from + j) as u32, i + (copy * n) as u32));
				}
			}
			from += cap.verts();
		}
		out = flat::weld(&out, &unite(out.verts(), pairs.into_iter()));
	}
	*m = out;
	Ok(())
}

fn bevel(c: &ModCtx, m: &mut Mesh) -> Result<()> {
	let limit = c.s("limit_method");
	let width = match c.s("offset_type").as_str() {
		"width" => Width::Width,
		"depth" => Width::Depth,
		"percent" => Width::Percent,
		"absolute" => Width::Absolute,
		_ => Width::Offset,
	};
	let p = Bevel {
		offset: if width == Width::Percent { c.f("width_pct") } else { c.f("width") },
		offset_type: width,
		segments: c.i("segments").clamp(1, 100) as u32,
		profile: if c.s("profile_type") == "custom" { 0.5 } else { c.f("profile") },
		custom_profile: if c.s("profile_type") == "custom" { crate::curvemap::points(&c.value("custom_profile")) } else { Vec::new() },
		affect: if c.s("affect") == "vertices" { Affect::Vertices } else { Affect::Edges },
		clamp_overlap: c.b("use_clamp_overlap"),
		material: c.i("material") as i32,
		mark_seam: c.b("mark_seam"),
		mark_sharp: c.b("mark_sharp"),
		harden_normals: c.b("harden_normals"),
	};
	if p.offset <= 0.0 {
		return Ok(());
	}
	if p.affect == Affect::Vertices {
		let w = weights(c, m, "vertex_group", "invert_vertex_group");
		let mut t = Topo::new(m);
		let l: Vec<(u32, f32)> = t
			.verts()
			.map(|v| {
				let k = match limit.as_str() {
					"weight" => t.float(attr::BEVEL_VERT, Domain::Vertex, v),
					"vgroup" => at(&w, v as usize),
					"angle" => (t.edges_of(v).filter_map(|e| t.bend(e)).any(|b| b.abs() > c.f("angle_limit"))) as u32 as f32,
					_ => 1.0,
				};
				(v, k)
			})
			.filter(|x| x.1 > 0.0)
			.collect();
		if !l.is_empty() {
			let _ = bevel::bevel_verts(&mut t, &l, &p);
		}
		*m = t.finish();
		return Ok(());
	}
	let lim = c.f("angle_limit") - 1e-5;
	let (group, other) = (c.s("vertex_group"), c.b("invert_vertex_group"));
	let parts: Vec<(Topo, Vec<(u32, f32)>)> = flat::batches(m)
		.par_iter()
		.map(|m| {
			let w = m.group(&group);
			let t = Topo::new(m);
			let edges: Vec<u32> = t.edges().collect();
			let l = edges
				.par_iter()
				.map(|&e| {
					let k = match limit.as_str() {
						"none" => 1.0,
						"weight" => t.float(attr::BEVEL_EDGE, Domain::Edge, e),
						"vgroup" => t.ev[e as usize].iter().map(|&v| w.map_or(1.0, |w| if other { 1.0 - w[v as usize] } else { w[v as usize] })).fold(1.0, f32::min),
						_ => t.bend(e).is_some_and(|b| b.abs() > lim) as u32 as f32,
					};
					(e, k)
				})
				.filter(|x| x.1 > 0.0)
				.collect();
			(t, l)
		})
		.collect();
	if parts.iter().all(|p| p.1.is_empty()) {
		return Ok(());
	}
	let made: Vec<Mesh> = bevel::bevel_parts(parts, &p).into_par_iter().map(|t| t.finish()).collect();
	*m = match <[Mesh; 1]>::try_from(made) {
		Ok([one]) => one,
		Err(l) => flat::join(&l.iter().map(|m| (m, Mat4::IDENTITY)).collect::<Vec<_>>()),
	};
	Ok(())
}

fn edge_split(c: &ModCtx, m: &mut Mesh) -> Result<()> {
	let lim = c.f("split_angle");
	let (by_angle, by_sharp) = (c.b("use_edge_angle"), c.b("use_edge_sharp"));
	let mut t = Topo::new(m);
	let edges: Vec<u32> = t.edges().collect();
	let l: Vec<u32> = edges.into_par_iter().filter(|&e| t.sides(e) > 1 && (by_sharp && t.bool(attr::SHARP_EDGE, Domain::Edge, e) || by_angle && t.bend(e).is_none_or(|b| b.abs() > lim))).collect();
	if !l.is_empty() {
		extrude::split_edges(&mut t, &l);
		*m = t.finish();
	}
	Ok(())
}

fn weld(c: &ModCtx, m: &mut Mesh) -> Result<()> {
	let d = c.f("merge_threshold").max(0.0);
	let w = weights(c, m, "vertex_group", "invert_vertex_group");
	let on: Option<Vec<bool>> = w.map(|w| w.iter().map(|w| *w > 0.0).collect());
	let map = if c.s("mode") == "connected" {
		let ok = |v: u32| on.as_ref().is_none_or(|o| o[v as usize]);
		let loose = c.b("loose_edges");
		let faced: Vec<bool> = if loose {
			let mut l = vec![false; m.edges.len()];
			m.corner_edges.iter().for_each(|e| l[*e as usize] = true);
			l
		} else {
			Vec::new()
		};
		unite(m.verts(), m.edges.iter().enumerate().filter(|(i, e)| ok(e[0]) && ok(e[1]) && !(loose && faced[*i]) && m.positions[e[0] as usize].distance(m.positions[e[1] as usize]) <= d).map(|(_, e)| (e[0], e[1])))
	} else {
		flat::near_map(&m.positions, d, on.as_deref())
	};
	*m = flat::weld(m, &map);
	Ok(())
}

/// Cut polygons into triangles; `min`: faces with fewer corners stay. All attributes and edges stay in their order.
pub fn triangulate(m: &Mesh, quad: &str, ngon: &str, min: usize, keep_normals: bool) -> Mesh {
	let min = min.max(4);
	let sizes: Vec<usize> = (0..m.faces()).map(|f| m.face_range(f).len()).collect();
	if sizes.iter().all(|&n| n < min) {
		return m.clone();
	}
	let kept = keep_normals.then(|| normals::corner_normals(m)).flatten();
	// triangles of blocks of faces: corners, old edge or number of the cut inside the face
	struct Part {
		corners: Vec<u32>,
		edges: Vec<u32>,
		size: Vec<u32>,
		faces: Vec<u32>,
		cuts: Vec<[u32; 2]>,
	}
	let block = 4096;
	let parts: Vec<Part> = (0..m.faces().div_ceil(block))
		.into_par_iter()
		.map(|b| {
			let mut p = Part { corners: Vec::new(), edges: Vec::new(), size: Vec::new(), faces: Vec::new(), cuts: Vec::new() };
			let mut ear = EarClip::default();
			let mut l: Vec<[u32; 3]> = Vec::new();
			for f in b * block..((b + 1) * block).min(m.faces()) {
				let r = m.face_range(f);
				let n = r.len();
				p.faces.extend(std::iter::repeat_n(f as u32, if n < min { 1 } else { n - 2 }));
				if n < min {
					p.corners.extend(r.start as u32..r.end as u32);
					p.edges.extend(&m.corner_edges[r]);
					p.size.push(n as u32);
					continue;
				}
				l.clear();
				let q = |i: usize| m.positions[m.corner_verts[r.start + i] as usize];
				if n == 4 {
					let k = crate::edit::clean::diagonal([q(0), q(1), q(2), q(3)], quad);
					l.extend(if k == 0 { [[0, 1, 2], [0, 2, 3]] } else { [[1, 2, 3], [1, 3, 0]] });
				} else {
					ear.run(m.face_verts(f).iter().map(|&v| m.positions[v as usize]), |x| l.push(x));
					if ngon != "clip" {
						lawson(&mut l, |i| q(i as usize));
					}
					l.truncate(n - 2);
					while l.len() < n - 2 {
						// a face without any extent
						l.push([0, 1, 2]);
					}
				}
				let first = p.cuts.len();
				for t in &l {
					for k in 0..3 {
						let (a, b) = (t[k] as usize, t[(k + 1) % 3] as usize);
						p.corners.push((r.start + a) as u32);
						if (a + 1) % n == b {
							p.edges.push(m.corner_edges[r.start + a]);
						} else {
							let e = [m.corner_verts[r.start + a], m.corner_verts[r.start + b]];
							let i = p.cuts[first..].iter().position(|c| *c == [e[1], e[0]] || *c == e).unwrap_or_else(|| {
								p.cuts.push(e);
								p.cuts.len() - 1 - first
							});
							p.edges.push(NIL - 1 - (first + i) as u32);
						}
					}
					p.size.push(3);
				}
			}
			p
		})
		.collect();
	let mut off = vec![0u32];
	let (mut corners, mut ce, mut faces, mut edges) = (Vec::new(), Vec::new(), Vec::new(), m.edges.to_vec());
	for p in parts {
		let e0 = edges.len() as u32;
		corners.extend(p.corners);
		ce.extend(p.edges.iter().map(|&e| if (NIL - 1 - e) < p.cuts.len() as u32 { e0 + NIL - 1 - e } else { e }));
		faces.extend(p.faces);
		p.size.iter().for_each(|s| off.push(off[off.len() - 1] + s));
		edges.extend(p.cuts);
	}
	let src: Vec<u32> = (0..edges.len() as u32).map(|e| if e < m.edges.len() as u32 { e } else { NIL }).collect();
	let mut out = Mesh { corner_verts: corners.par_iter().map(|&c| m.corner_verts[c as usize]).collect::<Vec<_>>().into(), corner_edges: ce.into(), edges: edges.into(), face_offsets: off.into(), ..m.clone() };
	for a in out.attrs.values_mut() {
		match a.domain {
			Domain::Corner => a.data = crate::topo::gather(&a.data, &corners),
			Domain::Face => a.data = crate::topo::gather(&a.data, &faces),
			Domain::Edge => a.data = crate::topo::gather(&a.data, &src),
			Domain::Vertex => {}
		}
	}
	if let Some(n) = kept {
		out.set_attr(attr::NORMAL, Domain::Corner, AttrData::Vec3(corners.iter().map(|&c| n[c as usize]).collect()));
	}
	out
}
/// Turn the inner edges of one triangulated polygon until its triangles are as full as they can be.
fn lawson(l: &mut [[u32; 3]], p: impl Fn(u32) -> Vec3) {
	let cot = |a: u32, b: u32, c: u32| {
		let (u, v) = (p(a) - p(c), p(b) - p(c));
		u.dot(v) / u.cross(v).length().max(1e-20)
	};
	let nor = l.iter().map(|t| (p(t[1]) - p(t[0])).cross(p(t[2]) - p(t[0]))).sum::<Vec3>();
	for _ in 0..l.len() * 2 {
		let mut done = true;
		for i in 0..l.len() {
			for j in i + 1..l.len() {
				let Some((x, y)) = (0..3).flat_map(|x| (0..3).map(move |y| (x, y))).find(|&(x, y)| l[i][x] == l[j][(y + 1) % 3] && l[i][(x + 1) % 3] == l[j][y]) else { continue };
				let (a, b, c, d) = (l[i][x], l[i][(x + 1) % 3], l[i][(x + 2) % 3], l[j][(y + 2) % 3]);
				let good = |t: [u32; 3]| (p(t[1]) - p(t[0])).cross(p(t[2]) - p(t[0])).dot(nor) > 0.0;
				if cot(a, b, c) + cot(a, b, d) < -1e-5 && good([a, d, c]) && good([d, b, c]) {
					(l[i], l[j]) = ([a, d, c], [d, b, c]);
					done = false;
				}
			}
		}
		if done {
			break;
		}
	}
}

fn build(c: &ModCtx, m: &mut Mesh) -> Result<()> {
	let mut k = ((c.time - c.f("frame_start") as f64) / c.f("frame_duration").max(1e-6) as f64).clamp(0.0, 1.0);
	if c.b("use_reverse") {
		k = 1.0 - k;
	}
	let order = |n: usize| {
		let mut l: Vec<u32> = (0..n as u32).collect();
		if c.b("use_random_order") {
			let mut r = Rng(c.i("seed") as u64);
			(1..n).rev().for_each(|i| l.swap(i, r.below(i + 1)));
		}
		l.truncate((n as f64 * k).round() as usize);
		l.sort_unstable();
		l
	};
	*m = if m.faces() > 0 {
		flat::part(m, &order(m.faces()), &[], &[])
	} else if !m.edges.is_empty() {
		flat::part(m, &[], &order(m.edges.len()), &[])
	} else {
		flat::part(m, &[], &[], &order(m.verts()))
	};
	Ok(())
}

fn mask(c: &ModCtx, m: &mut Mesh) -> Result<()> {
	let Some(w) = weights(c, m, "vertex_group", "") else { return Ok(()) };
	let (th, inv) = (c.f("threshold"), c.b("invert_vertex_group"));
	if c.b("use_smooth") {
		let mut t = Topo::new(m);
		let f: Vec<u32> = t.faces().collect();
		let d: Vec<f32> = w.iter().map(|w| (w - th.max(1e-6)) * if inv { -1.0 } else { 1.0 }).collect();
		knife::cut_field(&mut t, &f, d);
		*m = t.finish();
		return Ok(());
	}
	let on: Vec<bool> = w.iter().map(|w| (*w > th) != inv).collect();
	let f: Vec<u32> = (0..m.faces()).into_par_iter().filter(|&f| m.face_verts(f).iter().all(|v| on[*v as usize])).map(|f| f as u32).collect();
	let e: Vec<u32> = m.edges.iter().enumerate().filter(|e| e.1.iter().all(|v| on[*v as usize])).map(|e| e.0 as u32).collect();
	let v: Vec<u32> = (0..m.verts() as u32).filter(|v| on[*v as usize]).collect();
	*m = flat::part(m, &f, &e, &v);
	Ok(())
}

fn screw(c: &ModCtx, m: &mut Mesh) -> Result<()> {
	let steps = if c.render { c.i("render_steps") } else { c.i("steps") }.clamp(1, 100_000) as usize;
	let turns = c.i("iterations").max(1) as usize;
	let (mut o, mut dir) = (Vec3::ZERO, Vec3::AXES[axis_of(&c.s("axis"))]);
	let mut rise = c.f("screw_offset");
	if let Some(a) = c.object_param("object") {
		let w = c.to_local(a);
		let d = w.transform_vector3(dir).normalize_or(dir);
		if c.b("use_object_screw_offset") {
			rise = -w.w_axis.truncate().dot(d);
		}
		(o, dir) = (w.w_axis.truncate(), d);
	}
	let ang = c.f("angle") * turns as f32;
	let rise = rise * turns as f32;
	let n = steps * turns;
	let full = rise.abs() < 1e-7 && (ang.abs() - TAU).abs() < 1e-4 && n > 2;
	let rows = if full { n } else { n + 1 };
	let t = Topo::new(m);
	let edges: Vec<u32> = t.edges().filter(|&e| t.sides(e) < 2).collect();
	if rows.saturating_mul(edges.len() * 4) > LIMIT {
		bail!("{n} steps are too much");
	}
	let turn = |k: usize| {
		let f = k as f32 / n as f32;
		Mat4::from_translation(o + dir * rise * f) * Mat4::from_axis_angle(dir, ang * f) * Mat4::from_translation(-o)
	};
	let radial = |p: Vec3| (p - o) - dir * (p - o).dot(dir);
	let th = if c.b("use_merge_vertices") { c.f("merge_threshold").max(0.0) } else { -1.0 };
	let mut b = Build::default();
	// a vertex on the axis stays one, unless the axis is climbed
	let mut id = vec![[NIL, 0u32]; m.verts()];
	let chains = t.chains(&edges);
	let used: Vec<u32> = {
		let mut l: Vec<u32> = edges.iter().flat_map(|&e| t.ev[e as usize]).chain((0..m.verts() as u32).filter(|&v| t.valence(v) == 0)).collect();
		l.sort_unstable();
		l.dedup();
		l
	};
	let mats: Vec<Mat4> = (0..rows).map(turn).collect();
	for &v in &used {
		let p = t.co[v as usize];
		let single = rise == 0.0 && radial(p).length() <= th;
		id[v as usize] = [b.pos.len() as u32, !single as u32];
		for w in &mats[..if single { 1 } else { rows }] {
			b.vert(if single { p - radial(p) } else { w.transform_point3(p) }, v);
		}
	}
	let at_row = |v: u32, k: usize| id[v as usize][0] + id[v as usize][1] * if k == rows { 0 } else { k as u32 };
	let want_uv = m.uvs().is_some();
	let (su, sv) = (c.b("use_stretch_u"), c.b("use_stretch_v"));
	let mut uv: Vec<Vec2> = Vec::new();
	let smooth = c.b("use_smooth_shade");
	for ch in &chains {
		let k = ch.verts.len();
		// which way round looks outwards?
		let pt = |i: usize| t.co[ch.verts[i % k] as usize];
		let sum: f32 = (0..ch.edges.len()).map(|i| { let (p, q) = (pt(i), pt(i + 1)); let r = radial((p + q) * 0.5); dir.cross(r).cross(q - p).dot(r) * ang.signum() }).sum();
		let out = (sum >= 0.0) != c.b("use_normal_flip");
		let total: f32 = (0..ch.edges.len()).map(|i| pt(i).distance(pt(i + 1))).sum::<f32>().max(1e-20);
		let mut l = 0.0;
		for (i, &e) in ch.edges.iter().enumerate() {
			let (v, w) = (ch.verts[i], ch.verts[(i + 1) % k]);
			let next = l + pt(i).distance(pt(i + 1));
			let like = t.corners_of(e).next();
			let src = like.map_or([NIL; 2], |c| if t.cv[c as usize] == v { [c, t.next(c)] } else { [t.next(c), c] });
			let f = like.map_or(NIL, |c| t.cf[c as usize]);
			for r in 0..n {
				let q = [(v, r, l), (v, r + 1, l), (w, r + 1, next), (w, r, next)];
				let mut q: Vec<(u32, u32, Vec2)> = q.iter().map(|&(x, r, l)| (at_row(x, r), src[(x == w) as usize], Vec2::new(if su { r as f32 / n as f32 } else { r as f32 / steps as f32 }, if sv { l / total } else { l }))).collect();
				q.dedup_by_key(|x| x.0);
				if q.len() > 1 && q[0].0 == q[q.len() - 1].0 {
					q.pop();
				}
				if q.len() < 3 {
					continue;
				}
				if !out {
					q.reverse();
				}
				b.face(&q.iter().map(|x| x.0).collect::<Vec<_>>(), &q.iter().map(|x| x.1).collect::<Vec<_>>(), f);
				if want_uv {
					uv.extend(q.iter().map(|x| x.2));
				}
			}
			for r in 0..rows {
				b.edges.push(([at_row(v, r), at_row(w, r)], e));
			}
			l = next;
		}
	}
	b.edges.retain(|e| e.0[0] != e.0[1]);
	for &v in used.iter().filter(|&&v| id[v as usize][1] == 1 && t.valence(v) == 0) {
		(0..n).for_each(|r| b.edges.push(([at_row(v, r), at_row(v, r + 1)], NIL)));
	}
	let walls = b.faces.len();
	if !full && m.faces() > 0 {
		// a cross-section with an inside closes the ends
		for (row, first) in [(0, true), (n, false)] {
			let w = turn(row);
			let mut own: rustc_hash::FxHashMap<u32, u32> = Default::default();
			for f in 0..m.faces() {
				let r = m.face_range(f);
				let mid = m.face_verts(f).iter().map(|&v| m.positions[v as usize]).sum::<Vec3>() / r.len() as f32;
				let along = dir.cross(radial(mid)) * ang + dir * rise;
				let away = (m.face_normal(f).dot(along) > 0.0) != first;
				let mut cs: Vec<u32> = (r.start as u32..r.end as u32).collect();
				if !away {
					cs[1..].reverse();
				}
				let v: Vec<u32> = cs
					.iter()
					.map(|&c| {
						let v = m.corner_verts[c as usize];
						if id[v as usize][0] != NIL { at_row(v, row) } else { *own.entry(v).or_insert_with(|| b.vert(w.transform_point3(m.positions[v as usize]), v)) }
					})
					.collect();
				b.face(&v, &cs, f as u32);
				if want_uv {
					uv.extend(cs.iter().map(|&c| m.uvs().unwrap()[c as usize]));
				}
			}
		}
	}
	let mut out = b.finish(m);
	if want_uv {
		let name = if m.active_uv.is_empty() { attr::UV.to_string() } else { m.active_uv.clone() };
		out.set_attr(&name, Domain::Corner, AttrData::Vec2(uv.into()));
	}
	set_faces_smooth(&mut out, |f| f < walls, smooth);
	*m = out;
	Ok(())
}

fn wireframe(c: &ModCtx, m: &mut Mesh) -> Result<()> {
	let th = c.f("thickness");
	let ofs = c.f("offset").clamp(-1.0, 1.0);
	let even = c.b("use_even_offset");
	let border = c.b("use_boundary");
	let w = weights(c, m, "vertex_group", "invert_vertex_group");
	let low = c.f("thickness_vertex_group");
	let fans = Fans::new(m);
	let cf = flat::corner_faces(m);
	let fnor = normals::face_normals(m);
	let vnor = normals::vertex_normals(m);
	let mut sides = vec![0u8; m.edges.len()];
	m.corner_edges.iter().for_each(|&e| sides[e as usize] = sides[e as usize].saturating_add(1));
	// size at every vertex
	let rel = c.b("use_relative_offset");
	let mut near = vec![(0.0f32, 0u32); if rel { m.verts() } else { 0 }];
	if rel {
		for e in m.edges.iter() {
			let l = m.positions[e[0] as usize].distance(m.positions[e[1] as usize]);
			e.iter().for_each(|&v| near[v as usize] = (near[v as usize].0 + l, near[v as usize].1 + 1));
		}
	}
	let size: Vec<f32> = (0..m.verts()).map(|v| th * (low + (1.0 - low) * at(&w, v)) * if rel { near[v].0 / near[v].1.max(1) as f32 } else { 1.0 }).collect();
	let mut b = Build::default();
	let mut id = vec![[NIL; 3]; m.verts()];
	let corner_dirs = |cc: usize| {
		let f = cf[cc] as usize;
		let r = m.face_range(f);
		let (p, n) = (if cc == r.start { r.end - 1 } else { cc - 1 }, if cc + 1 == r.end { r.start } else { cc + 1 });
		let q = |c: usize| m.positions[m.corner_verts[c] as usize];
		(q(cc) - q(p), q(n) - q(cc), fnor[f], p)
	};
	for v in 0..m.verts() {
		let l = fans.of(v);
		if l.is_empty() {
			continue;
		}
		let n = if even { extrude::even_offset(&l.iter().map(|&c| fnor[cf[c as usize] as usize]).collect::<Vec<_>>()) } else { vnor[v] };
		let s = size[v];
		let (up, down) = (s * 0.5 * (ofs + 1.0), s * 0.5 * (ofs - 1.0));
		id[v][0] = b.vert(m.positions[v] + n * up, v as u32);
		id[v][1] = b.vert(m.positions[v] + n * down, v as u32);
		if border {
			// an open border gets a wire of its own, reaching outwards
			let mut out = Vec3::ZERO;
			let mut k = 0;
			for &c in l {
				let (a, e, n, p) = corner_dirs(c as usize);
				for (edge, d) in [(m.corner_edges[p], a), (m.corner_edges[c as usize], e)] {
					if sides[edge as usize] == 1 {
						out += d.normalize_or_zero().cross(n);
						k += 1;
					}
				}
			}
			if k > 0 {
				let o = out.normalize_or_zero();
				let cos = if even && k == 2 { (out.length() * 0.5).max(0.2) } else { 1.0 };
				id[v][2] = b.vert(m.positions[v] + o * s * 0.5 / cos + n * s * 0.5 * ofs, v as u32);
			}
		}
	}
	let mut inner = vec![NIL; m.corners()];
	for (cc, i) in inner.iter_mut().enumerate() {
		let (a, e, n, _) = corner_dirs(cc);
		let v = m.corner_verts[cc] as usize;
		let d = extrude::mitre(n, a, e, 1.0, 1.0, even) * size[v] * 0.5;
		*i = b.vert(m.positions[v] + d + n * size[v] * 0.5 * ofs, v as u32);
	}
	let shift = shift_material(m, c.i("material_offset") as i32);
	let wire = b.pos.len() as u32;
	let first = if c.b("use_replace") {
		0
	} else {
		let mut ids = vec![NIL; m.verts()];
		for f in 0..m.faces() {
			let v: Vec<u32> = m.face_verts(f).iter().map(|&v| { if ids[v as usize] == NIL { ids[v as usize] = b.vert(m.positions[v as usize], v); } ids[v as usize] }).collect();
			b.face(&v, &m.face_range(f).map(|c| c as u32).collect::<Vec<_>>(), f as u32);
		}
		m.faces()
	};
	for f in 0..m.faces() {
		let r = m.face_range(f);
		for c in r.clone() {
			let n = if c + 1 == r.end { r.start } else { c + 1 };
			let (v, w) = (m.corner_verts[c] as usize, m.corner_verts[n] as usize);
			let (cu, nu) = (c as u32, n as u32);
			b.face(&[id[v][0], id[w][0], inner[n], inner[c]], &[cu, nu, nu, cu], f as u32);
			b.face(&[id[w][1], id[v][1], inner[c], inner[n]], &[nu, cu, cu, nu], f as u32);
			let e = m.corner_edges[c];
			b.edges.push(([id[v][0], id[w][0]], e));
			if sides[e as usize] == 1 {
				if border {
					b.face(&[id[w][0], id[v][0], id[v][2], id[w][2]], &[nu, cu, cu, nu], f as u32);
					b.face(&[id[v][1], id[w][1], id[w][2], id[v][2]], &[cu, nu, nu, cu], f as u32);
				} else {
					b.face(&[id[w][0], id[v][0], id[v][1], id[w][1]], &[nu, cu, cu, nu], f as u32);
				}
			}
		}
	}
	let mut out = b.finish(m);
	out.attrs.remove(attr::NORMAL);
	if c.i("material_offset") != 0 {
		let mut l = out.ints(attr::MATERIAL).map_or_else(|| vec![0; out.faces()], |b| b.to_vec());
		l[first..].iter_mut().for_each(|x| *x = shift(*x));
		out.set_attr(attr::MATERIAL, Domain::Face, AttrData::I32(l.into()));
	}
	if c.b("use_crease") {
		let k = c.f("crease_weight");
		let made = out.edges.iter().map(|e| if e.iter().all(|&v| v < wire) { k } else { 0.0 }).collect::<Vec<_>>();
		out.set_attr(attr::CREASE, Domain::Edge, AttrData::F32(made.into()));
	}
	*m = out;
	Ok(())
}

pub(super) fn register() {
	reg(
		def("subdivision", "Subdivision Surface", "generate", "Smooth surfaces out of few faces", [
			PropDef::choice("subdivision_type", &["catmull_clark", "simple"]).desc("Rounded, or only cut into smaller faces"),
			PropDef::new("levels", 1).range(0.0, 11.0).label("Levels in the viewport"),
			PropDef::new("render_levels", 2).range(0.0, 11.0).label("Levels in the render"),
			PropDef::choice("uv_smooth", &["preserve_boundaries", "none", "preserve_corners", "smooth_all"]),
			PropDef::choice("boundary_smooth", &["all", "preserve_corners"]).desc("Whether open sheets keep their corners"),
			PropDef::new("use_creases", true),
			PropDef::new("use_limit_surface", true).desc("Put the vertices where endless subdivision would bring them"),
		]),
		|c, g| remake(g, |m| subdivision(c, m)),
	);
	reg(
		def("mirror", "Mirror", "generate", "Mirror about the axes of the object or of another one", [
			PropDef::new("use_axis_x", true).label("X"),
			PropDef::new("use_axis_y", false).label("Y"),
			PropDef::new("use_axis_z", false).label("Z"),
			PropDef::new("use_bisect_axis_x", false).label("Bisect X").desc("Cut off what is on the far side first"),
			PropDef::new("use_bisect_axis_y", false).label("Bisect Y"),
			PropDef::new("use_bisect_axis_z", false).label("Bisect Z"),
			PropDef::new("use_bisect_flip_axis_x", false).label("Flip X").desc("Keep the other side"),
			PropDef::new("use_bisect_flip_axis_y", false).label("Flip Y"),
			PropDef::new("use_bisect_flip_axis_z", false).label("Flip Z"),
			object("mirror_object"),
			PropDef::new("use_clip", false).label("Clipping").desc("Nothing may cross the mirror"),
			PropDef::new("use_mirror_merge", true).label("Merge"),
			len("merge_threshold", 0.001).min(0.0),
			PropDef::new("use_mirror_vertex_groups", true).desc("Exchange the groups of left and right"),
			PropDef::new("use_mirror_u", false),
			PropDef::new("use_mirror_v", false),
			PropDef::new("mirror_offset_u", 0.0),
			PropDef::new("mirror_offset_v", 0.0),
			PropDef::new("offset_u", 0.0),
			PropDef::new("offset_v", 0.0),
		]),
		|c, g| remake(g, |m| mirror(c, m)),
	);
	reg(
		def("array", "Array", "generate", "Copies in a row", [
			PropDef::choice("fit_type", &["fixed_count", "fit_length", "fit_curve"]),
			PropDef::new("count", 2).range(1.0, 100000.0).show_if("fit_type=fixed_count"),
			len("fit_length", 0.0).min(0.0).show_if("fit_type=fit_length"),
			object("curve").show_if("fit_type=fit_curve"),
			PropDef::new("use_relative_offset", true),
			PropDef::new("relative_offset_displace", [1.0f32, 0.0, 0.0]).desc("In sizes of the object").show_if("use_relative_offset=true"),
			PropDef::new("use_constant_offset", false),
			PropDef::new("constant_offset_displace", [1.0f32, 0.0, 0.0]).unit("length").show_if("use_constant_offset=true"),
			PropDef::new("use_object_offset", false),
			object("offset_object").desc("Its place, rotation and scale is the step from copy to copy").show_if("use_object_offset=true"),
			PropDef::new("use_merge_vertices", false),
			PropDef::new("use_merge_vertices_cap", false).label("Merge first and last").show_if("use_merge_vertices=true"),
			len("merge_threshold", 0.01).min(0.0).show_if("use_merge_vertices=true"),
			object("start_cap"),
			object("end_cap"),
			PropDef::new("offset_u", 0.0),
			PropDef::new("offset_v", 0.0),
		]),
		|c, g| remake(g, |m| array(c, m)),
	);
	reg(
		def("bevel", "Bevel", "generate", "Cut off or round edges and corners", [
			PropDef::choice("affect", &["edges", "vertices"]),
			PropDef::choice("offset_type", &["offset", "width", "depth", "percent", "absolute"]).label("Width type"),
			len("width", 0.1).min(0.0).show_if("offset_type=offset|width|depth|absolute"),
			PropDef::new("width_pct", 10.0).range(0.0, 100.0).label("Width percent").show_if("offset_type=percent"),
			PropDef::new("segments", 1).range(1.0, 100.0),
			PropDef::choice("limit_method", &["angle", "none", "weight", "vgroup"]),
			angle("angle_limit", 30.0).range(0.0, std::f64::consts::PI).show_if("limit_method=angle"),
			group().show_if("limit_method=vgroup"),
			invert().show_if("limit_method=vgroup"),
			PropDef::choice("profile_type", &["superellipse", "custom"]),
			factor("profile", 0.5).desc("0.5 = arc, 0.25 = flat, 1 = the old corner, 0 = hollow").show_if("profile_type=superellipse"),
			PropDef::new("custom_profile", r3d_core::Value::List(Vec::new())).desc("Outline as pairs of numbers from 0, 0 to 1, 1; 0, 1 is the old corner").show_if("profile_type=custom"),
			PropDef::new("use_clamp_overlap", true),
			PropDef::new("material", -1).min(-1.0).desc("Material slot of the new faces, -1 = that of their neighbours"),
			PropDef::new("harden_normals", false),
			PropDef::new("mark_seam", false),
			PropDef::new("mark_sharp", false),
		]),
		|c, g| remake(g, |m| bevel(c, m)),
	);
	reg(def("edge_split", "Edge Split", "generate", "Pull faces apart along sharp edges", [PropDef::new("use_edge_angle", true), angle("split_angle", 30.0).range(0.0, std::f64::consts::PI), PropDef::new("use_edge_sharp", true)]), |c, g| remake(g, |m| edge_split(c, m)));
	reg(
		def("weld", "Weld", "generate", "Merge vertices that lie close together", [PropDef::choice("mode", &["all", "connected"]).desc("Everything that is near, or only along short edges"), len("merge_threshold", 0.001).min(0.0), PropDef::new("loose_edges", false).desc("Only edges without faces").show_if("mode=connected"), group(), invert()]),
		|c, g| remake(g, |m| weld(c, m)),
	);
	reg(
		def("triangulate", "Triangulate", "generate", "Cut faces into triangles", [
			PropDef::choice("quad_method", &["shortest_diagonal", "beauty", "fixed", "fixed_alternate", "longest_diagonal"]),
			PropDef::choice("ngon_method", &["beauty", "clip"]),
			PropDef::new("min_vertices", 4).min(4.0).desc("Faces with fewer corners stay"),
			PropDef::new("keep_custom_normals", false),
		]),
		|c, g| {
			remake(g, |m| {
				let q = c.s("quad_method");
				*m = triangulate(m, q.split('_').next().filter(|q| matches!(*q, "shortest" | "longest")).unwrap_or(&q), &c.s("ngon_method"), c.i("min_vertices").max(4) as usize, c.b("keep_custom_normals"));
				Ok(())
			})
		},
	);
	reg(
		def("build", "Build", "simulate", "Faces appear one after the other", [PropDef::new("frame_start", 1.0), PropDef::new("frame_duration", 100.0).min(1.0), PropDef::new("use_reverse", false), PropDef::new("use_random_order", false), PropDef::new("seed", 0)]),
		|c, g| remake(g, |m| build(c, m)),
	);
	reg(
		def("mask", "Mask", "generate", "Hide the parts a vertex group does not cover", [PropDef::new("vertex_group", ""), PropDef::new("invert_vertex_group", false), factor("threshold", 0.0), PropDef::new("use_smooth", false).desc("Cut faces where the weight crosses the threshold")]),
		|c, g| remake(g, |m| mask(c, m)),
	);
	reg(
		def("screw", "Screw", "generate", "Turn a profile about an axis: lathed parts, springs, threads", [
			angle("angle", 360.0),
			len("screw_offset", 0.0).desc("Height gained in one turn"),
			PropDef::new("iterations", 1).min(1.0).label("Turns"),
			PropDef::choice("axis", &["z", "x", "y"]),
			object("object").label("Axis object"),
			PropDef::new("use_object_screw_offset", false).desc("Take the height from the distance to the axis object"),
			PropDef::new("steps", 16).range(1.0, 100000.0).label("Steps in the viewport"),
			PropDef::new("render_steps", 16).range(1.0, 100000.0).label("Steps in the render"),
			PropDef::new("use_smooth_shade", true),
			PropDef::new("use_merge_vertices", true).desc("Make vertices on the axis one"),
			len("merge_threshold", 0.001).min(0.0),
			PropDef::new("use_normal_flip", false),
			PropDef::new("use_stretch_u", false),
			PropDef::new("use_stretch_v", false),
		]),
		|c, g| remake(g, |m| screw(c, m)),
	);
	reg(
		def("wireframe", "Wireframe", "generate", "Struts along the edges of the faces", [
			len("thickness", 0.02),
			PropDef::new("offset", 0.0).range(-1.0, 1.0),
			PropDef::new("use_replace", true).desc("Without the surface itself"),
			PropDef::new("use_boundary", true).desc("Also close struts along open borders"),
			PropDef::new("use_even_offset", true),
			PropDef::new("use_relative_offset", false).desc("Thinner where edges are short"),
			PropDef::new("use_crease", false).desc("Crease the struts for a subdivision after this"),
			factor("crease_weight", 1.0),
			PropDef::new("material_offset", 0),
			group(),
			invert(),
			factor("thickness_vertex_group", 0.0).desc("Thickness where the group has no weight"),
		]),
		|c, g| remake(g, |m| wireframe(c, m)),
	);
}

#[cfg(test)]
mod tests {
	use super::super::tests::{with, with_in};
	use super::*;
	use crate::{prim, testing::*};
	use serde_json::json;
	#[test]
	fn mirrored_halves_make_a_whole() {
		// a cube cut in half and mirrored is a cube again
		let mut c = prim::cube(2.0);
		c.positions.make_mut().iter_mut().for_each(|p| p.x += 0.4);
		let m = with(&c, "mirror", json!({ "use_bisect_axis_x": true }));
		assert!(closed(&m) && euler(&m) == 2 && (volume(&m) - 2.0 * 1.4 * 4.0).abs() < 1e-4, "{}", volume(&m));
		let m = with(&c, "mirror", json!({ "use_bisect_axis_x": true, "use_bisect_flip_axis_x": true }));
		assert!((volume(&m) - 2.0 * 0.6 * 4.0).abs() < 1e-4);
		c.positions.make_mut().iter_mut().for_each(|p| *p += Vec3::new(0.6, 1.0, 1.0));
		let m = with(&c, "mirror", json!({ "use_axis_x": true, "use_axis_y": true, "use_axis_z": true }));
		// the walls inside the block are gone where the halves meet, doubled ones stay as one
		assert!((m.bounds().unwrap().0 + 2.0).length() < 1e-6 && euler(&m) > 0);
		let mut c = decorate(prim::cube(1.0), 2);
		let w = c.attrs.remove("group:G").unwrap();
		c.attrs.insert("group:Arm.L".into(), w);
		c.positions.make_mut().iter_mut().for_each(|p| p.x += 5.0);
		let m = with(&c, "mirror", json!({ "use_mirror_u": true }));
		let (l, r) = (m.group("Arm.L").unwrap(), m.group("Arm.R").unwrap());
		assert!((0..8).all(|i| l[i] == r[i + 8] && r[i] == 0.0));
		assert!((volume(&m) - 2.0).abs() < 1e-4);
		assert!(m.uvs().unwrap()[..24].iter().zip(&m.uvs().unwrap()[24..]).map(|(a, b)| a.x + b.x - 1.0).sum::<f32>().abs() < 1e-3);
	}
	#[test]
	fn many_islands_are_bevelled_as_one_mesh() {
		// one of the cubes is so small that it limits the width of all
		let n = 1500;
		let l: Vec<Mesh> = (0..n).map(|i| decorate(prim::cube(if i == 700 { 0.1 } else { 1.0 }), i as u64)).collect();
		let all = flat::join(&l.iter().enumerate().map(|(i, m)| (m, Mat4::from_translation(Vec3::X * 2.0 * i as f32))).collect::<Vec<_>>());
		assert!(flat::batches(&all).len() > 1 && flat::batches(&all).iter().map(|m| m.faces()).sum::<usize>() == all.faces());
		let p = json!({ "width": 0.2, "segments": 2 });
		let m = with(&all, "bevel", p.clone());
		let small = with(&l[700], "bevel", p.clone());
		let large = with(&l[0], "bevel", json!({ "width": 0.05, "segments": 2 }));
		assert!(closed(&m) && euler(&m) == 2 * n && m.faces() == small.faces() * n as usize, "{} {}", euler(&m), m.faces());
		let want = volume(&small) + volume(&large) * (n - 1) as f64;
		assert!((volume(&m) - want).abs() < want * 1e-4, "{} {want}", volume(&m));
		assert_eq!(m.attrs.keys().collect::<Vec<_>>(), small.attrs.keys().collect::<Vec<_>>());
	}
	#[test]
	fn rows_of_copies() {
		let c = prim::cube(1.0);
		let m = with(&c, "array", json!({ "count": 5 }));
		assert!((m.faces(), m.verts()) == (30, 40) && (m.bounds().unwrap().1.x - 4.5).abs() < 1e-5);
		let m = with(&c, "array", json!({ "count": 5, "use_merge_vertices": true }));
		assert_eq!(m.verts(), 24);
		let m = with(&c, "array", json!({ "fit_type": "fit_length", "fit_length": 7.2, "relative_offset_displace": [0, 1.5, 0] }));
		assert_eq!(m.faces(), 6 * 5);
		// a ring of twelve copies turned by an empty
		let mut s = session(&prim::plane(1.0));
		s.mode = r3d_core::Mode::Object;
		let o = s.active().unwrap();
		s.run("object.add_empty", json!({ "name": "Step" })).unwrap();
		s.run("object.transform", json!({ "objects": ["Step"], "rotate": [0, 0, 30] })).unwrap();
		s.doc.select_only(&[o]);
		s.doc.meshes.get_mut(s.active_mesh().unwrap().1).unwrap().positions.make_mut().iter_mut().for_each(|p| *p = Vec3::new(if p.x > 0.0 { 2.0 } else { 1.0 }, (p.x + 1.5) * (15f32.to_radians()).tan() * p.y.signum(), 0.0));
		let m = with_in(&mut s, "array", json!({ "count": 12, "use_relative_offset": false, "use_object_offset": true, "offset_object": "Step", "use_merge_vertices": true, "use_merge_vertices_cap": true }));
		assert!((m.verts(), m.faces()) == (24, 12) && euler(&m) == 0, "{} {}", m.verts(), euler(&m));
	}
	#[test]
	fn turned_profiles_are_solids() {
		let pi = std::f64::consts::PI;
		// a rectangle from the axis outwards: a cylinder
		let mut p = Mesh::from_faces("P", vec![Vec3::ZERO, Vec3::X, Vec3::new(1.0, 0.0, 2.0), Vec3::Z * 2.0], &[] as &[[u32; 3]]);
		p.rebuild_edges(&[[0, 1], [1, 2], [2, 3]]);
		for f in [1.0, -1.0] {
			let m = with(&p, "screw", json!({ "steps": 128, "angle": f * std::f64::consts::TAU }));
			assert!(closed(&m) && euler(&m) == 2 && (volume(&m) - 2.0 * pi).abs() < 0.02, "{}", volume(&m));
		}
		// a thread: a square section climbing
		let q = Mesh::from_faces("Q", vec![Vec3::new(1.0, 0.0, 0.0), Vec3::new(1.2, 0.0, 0.0), Vec3::new(1.2, 0.0, 0.2), Vec3::new(1.0, 0.0, 0.2)], &[[0u32, 1, 2, 3]]);
		let m = with(&q, "screw", json!({ "steps": 64, "iterations": 3, "screw_offset": 0.5 }));
		assert!(closed(&m) && euler(&m) == 2 && (volume(&m) - 3.0 * 2.0 * pi * 1.1 * 0.04).abs() < 0.01, "{}", volume(&m));
		let m = with(&q, "screw", json!({ "steps": 64, "angle": -1.5 }));
		assert!(closed(&m) && volume(&m) > 0.0);
		// a bare curve as the profile
		let mut s = session(&prim::plane(1.0));
		s.mode = r3d_core::Mode::Object;
		s.run("object.add_curve", json!({ "kind": "line", "size": [2, 2], "location": [1, 0, 0], "rotation": [0, 90, 0] })).unwrap();
		let m = with_in(&mut s, "screw", json!({ "steps": 32 }));
		assert!(m.faces() >= 32 && m.faces().is_multiple_of(32), "{}", m.faces());
	}
	#[test]
	fn struts_and_triangles() {
		let m = with(&prim::cube(2.0), "wireframe", json!({ "thickness": 0.2 }));
		assert!(closed(&m) && (m.verts(), m.faces()) == (16 + 24, 48) && euler(&m) == 2 - 2 * 5, "{} {}", m.verts(), euler(&m));
		assert!(volume(&m) > 0.2 && volume(&m) < 1.0, "{}", volume(&m));
		for b in [true, false] {
			let m = with(&prim::grid(2.0, 3, 3), "wireframe", json!({ "thickness": 0.05, "use_boundary": b }));
			assert!(closed(&m) && volume(&m) > 0.0);
		}
		for m in zoo() {
			for (q, n) in [("beauty", "beauty"), ("fixed", "clip"), ("longest_diagonal", "clip")] {
				let t = with(&m, "triangulate", json!({ "quad_method": q, "ngon_method": n }));
				assert_eq!(t.faces(), m.triangles(), "{}", m.name);
				assert!((area(&t) - area(&m)).abs() <= area(&m) * 0.03, "{} {} {}", m.name, area(&t), area(&m));
				assert_eq!(euler(&t), euler(&m));
			}
		}
	}
	#[test]
	fn small_ones() {
		let c = prim::cube(2.0);
		let m = with(&c, "edge_split", json!({}));
		assert!(m.verts() == 24 && m.edges.len() == 24);
		assert_eq!(with(&m, "weld", json!({})).verts(), 8);
		let m = with(&c, "bevel", json!({ "width": 0.2, "segments": 3 }));
		assert!(closed(&m) && volume(&m) < 8.0 && volume(&m) > 7.5);
		assert_eq!(with(&prim::grid(2.0, 4, 4), "bevel", json!({})).faces(), 16);
		let m = with(&prim::grid(2.0, 10, 10), "build", json!({ "frame_start": -49, "frame_duration": 100, "use_random_order": true }));
		assert_eq!(m.faces(), 50);
		let g = decorate(prim::grid(2.0, 10, 10), 3);
		let a = with(&g, "mask", json!({ "vertex_group": "G", "threshold": 0.4, "use_smooth": true }));
		let b = with(&g, "mask", json!({ "vertex_group": "G", "threshold": 0.4, "use_smooth": true, "invert_vertex_group": true }));
		assert!((area(&a) + area(&b) - 4.0).abs() < 1e-3 && area(&a) > area(&b), "{} {}", area(&a), area(&b));
		let m = with(&c, "subdivision", json!({ "levels": 3, "use_limit_surface": false }));
		assert_eq!(m.faces(), 6 * 64);
	}
}
