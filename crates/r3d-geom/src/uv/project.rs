//! Coordinates by projection, and other ways that need no solving.
use super::chart::{Split, next};
use super::pack::{self, Turn};
use super::{Packing, Work, each, pack_islands};
use crate::topo::NIL;
use anyhow::{Result, anyhow, bail};
use glam::{Mat3, Mat4, Vec2, Vec3};
use r3d_core::{Camera, ReflectEnum, Registry, Session, attr};
use serde_json::{Value as Json, json};
use std::collections::VecDeque;
use std::f32::consts::{PI, TAU};

#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Along {
	X,
	Y,
	#[default]
	Z,
	View,
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Follow {
	Even,
	Length,
	#[default]
	LengthAverage,
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum By {
	#[default]
	Face,
	Island,
}

params! {
	struct Smart {
		/// Objects; empty = the selected faces in edit mode, else the selected objects
		objects: Vec<String>,
		/// Greatest angle in degrees between a face and the direction it is projected along
		angle_limit: f32 = 66.0,
		/// Gap between islands, as a share of the square
		margin: f32 = 0.003,
		/// How much large faces lead the directions, 0 to 1
		area_weight: f32,
		/// none, cardinal or any
		rotate: Turn,
		/// Pack the islands into the square
		pack: bool = true,
		/// Width by height of the texture
		aspect: f32 = 1.0,
	}
	struct Box {
		/// Objects; empty = the selected faces in edit mode, else the selected objects
		objects: Vec<String>,
		/// Length of the surface that fills the texture once; default: the longest side of the selection
		cube_size: Option<f32>,
		/// Middle in object space; default: the middle of the selection
		center: Option<[f32; 3]>,
		/// Measure in world units, so that scaled objects are not stretched
		world_scale: bool = true,
		/// Fit the result into the square
		scale_to_bounds: bool,
	}
	struct Round {
		/// Objects; empty = the selected faces in edit mode, else the selected objects
		objects: Vec<String>,
		/// Axis of the shape in object space, or view: up along the picture of the scene camera
		axis: Along,
		/// Middle in object space; default: the middle of the selection
		center: Option<[f32; 3]>,
		/// Radius of a cylinder: sets the height so that squares stay square; default: the mean of the selection
		radius: Option<f32>,
		/// Turn about the axis in degrees: moves the seam
		angle: f32,
		/// Fit the result into the square
		scale_to_bounds: bool,
	}
	struct View {
		/// Objects; empty = the selected faces in edit mode, else the selected objects
		objects: Vec<String>,
		/// front, back, left, right, top, bottom or camera; `matrix` goes before it
		view: String = "camera".into(),
		/// Camera object; default: the scene camera
		camera: String,
		/// World to picture as 16 numbers, column after column: x and y from -1 to 1
		matrix: Vec<f32>,
		/// Fit the result into the square; always so for the views along an axis
		scale_to_bounds: bool,
		/// Width by height of the picture
		aspect: Option<f32>,
	}
	struct Light {
		/// Objects; empty = the selected faces in edit mode, else the selected objects
		objects: Vec<String>,
		/// face: every face is a piece of its own; island: keep the islands there are and make them even in size
		by: By,
		/// Gap between pieces, as a share of the square
		margin: f32 = 0.004,
		/// Put it into a map of this name, which is made when missing. Empty = the active map.
		map: String,
	}
	struct FollowArgs {
		/// Quad to start from; default: the active face, else the first one with a square layout
		face: Option<u32>,
		/// even (all alike), length (each edge by its length) or length_average (one length per loop)
		mode: Follow,
	}
	struct Reset {
		/// Objects; empty = the selected faces in edit mode, else the selected objects
		objects: Vec<String>,
	}
}

fn middle(w: &Work, m: &[Vec3]) -> (Vec3, Vec3) {
	(0..w.m.faces()).filter(|&f| w.on[f]).flat_map(|f| w.m.face_verts(f)).map(|&v| m[v as usize]).fold((Vec3::MAX, Vec3::MIN), |(a, b), p| (a.min(p), b.max(p)))
}
/// Fit what is worked on into the square, sides kept.
fn fit(w: &mut Work) {
	let l: Vec<usize> = (0..w.uv.len()).filter(|&c| w.on[w.cf[c] as usize]).collect();
	let (lo, hi) = l.iter().map(|&c| w.uv[c]).fold((Vec2::MAX, Vec2::MIN), |(a, b), p| (a.min(p), b.max(p)));
	let s = (hi - lo).max_element().max(1e-12);
	l.iter().for_each(|&c| w.uv[c] = (w.uv[c] - lo) / s);
}
fn set(w: &mut Work, mut f: impl FnMut(&Work, usize, &mut Vec<Vec2>)) {
	let mut l = Vec::new();
	for i in 0..w.m.faces() {
		if !w.on[i] {
			continue;
		}
		l.clear();
		f(w, i, &mut l);
		let r = w.m.face_range(i);
		w.uv[r].copy_from_slice(&l);
	}
	w.changed = true;
}

/// Directions that together see every face at less than the limit, and the one every face takes.
pub fn directions(w: &Work, limit: f32, by_area: f32) -> Vec<u32> {
	let faces: Vec<u32> = (0..w.m.faces() as u32).filter(|&f| w.on[f as usize]).collect();
	let raw: Vec<Vec3> = faces.iter().map(|&f| r3d_core::newell(w.m.face_verts(f as usize).iter().map(|&v| w.m.positions[v as usize]))).collect();
	let n: Vec<Vec3> = raw.iter().map(|n| n.normalize_or(Vec3::Z)).collect();
	let mean = raw.iter().map(|n| n.length()).sum::<f32>() / raw.len().max(1) as f32;
	let wt: Vec<f32> = raw.iter().map(|n| 1.0 + (n.length() / mean.max(1e-20) - 1.0) * by_area.clamp(0.0, 1.0)).collect();
	let cos = limit.to_radians().clamp(0.01, 1.56).cos();
	let near = (limit.to_radians() * 0.5).cos();
	let mut dirs: Vec<Vec3> = Vec::new();
	let mut best: Vec<f32> = vec![-2.0; n.len()];
	// the largest face first, then always the one that is seen worst
	let mut start = (0..n.len()).max_by(|a, b| raw[*a].length_squared().total_cmp(&raw[*b].length_squared()));
	while let Some(i) = start {
		let mut d = n[i];
		for _ in 0..3 {
			let s: Vec3 = n.iter().zip(&wt).filter(|(n, _)| n.dot(d) > near).map(|(n, w)| *n * *w).sum();
			d = s.normalize_or(d);
		}
		// the start must be seen by its own direction
		if d.dot(n[i]) < cos {
			d = n[i];
		}
		dirs.push(d);
		best.iter_mut().zip(&n).for_each(|(b, n)| *b = b.max(n.dot(d)));
		start = (0..n.len()).min_by(|a, b| best[*a].total_cmp(&best[*b])).filter(|&i| best[i] < cos && dirs.len() < 256);
	}
	let mut out = vec![NIL; w.m.faces()];
	for (&f, n) in faces.iter().zip(&n) {
		out[f as usize] = (0..dirs.len()).max_by(|a, b| dirs[*a].dot(*n).total_cmp(&dirs[*b].dot(*n))).unwrap() as u32;
	}
	// every face lies flat in the plane of its direction
	out.iter().map(|&d| if d == NIL { NIL } else { pack_dir(dirs[d as usize]) }).collect()
}
fn pack_dir(d: Vec3) -> u32 {
	crate::normals::oct(d)
}
fn unpack_dir(v: u32) -> Vec3 {
	let f = |v: u32| (v as u16 as i16) as f32 / 32767.0;
	let (x, y) = (f(v & 0xffff), f(v >> 16));
	let z = 1.0 - x.abs() - y.abs();
	let (x, y) = if z < 0.0 { ((1.0 - y.abs()) * if x >= 0.0 { 1.0 } else { -1.0 }, (1.0 - x.abs()) * if y >= 0.0 { 1.0 } else { -1.0 }) } else { (x, y) };
	Vec3::new(x, y, z).normalize()
}
pub fn smart(w: &mut Work, limit: f32, by_area: f32) -> Split {
	let d = directions(w, limit, by_area);
	let mut frame = rustc_hash::FxHashMap::default();
	set(w, |w, f, l| {
		let (u, v) = *frame.entry(d[f]).or_insert_with(|| {
			let n = unpack_dir(d[f]);
			// upright pictures where that means something
			let u = if n.z.abs() > 0.99 { Vec3::X } else { Vec3::Z.cross(n).normalize() };
			let v = n.cross(u).normalize();
			(v.cross(n), v)
		});
		l.extend(w.m.face_verts(f).iter().map(|&i| { let p = w.m.positions[i as usize]; Vec2::new(p.dot(u), p.dot(v)) }));
	});
	let seam: Vec<bool> = w.m.bools(attr::SEAM).map_or_else(|| vec![false; w.m.edges.len()], |s| s.iter().map(|x| *x != 0).collect());
	Split::new(&w.m, &w.cf, &w.sides, &|f| w.on[f], &|e, [a, b]| !seam[e] && d[w.cf[a] as usize] == d[w.cf[b] as usize])
}

fn box_map(w: &mut Work, a: &Box, world: Mat4) {
	let k = if a.world_scale { world.to_scale_rotation_translation().0.abs() } else { Vec3::ONE };
	let p: Vec<Vec3> = w.m.positions.iter().map(|p| *p * k).collect();
	let (lo, hi) = middle(w, &p);
	let mid = a.center.map_or((lo + hi) * 0.5, |c| Vec3::from(c) * k);
	let size = a.cube_size.unwrap_or((hi - lo).max_element()).max(1e-9);
	set(w, |w, f, l| {
		let v = w.m.face_verts(f);
		let n = r3d_core::newell(v.iter().map(|&i| p[i as usize]));
		let i = n.abs().max_position();
		let (s, t, flip) = [(1, 2, n.x < 0.0), (0, 2, n.y > 0.0), (0, 1, n.z < 0.0)][i];
		l.extend(v.iter().map(|&i| { let q = (p[i as usize] - mid) / size; Vec2::new(if flip { -q[s] } else { q[s] }, q[t]) + 0.5 }));
	});
	if a.scale_to_bounds {
		fit(w);
	}
}
/// Round the axis: angle and height, or angle and latitude.
fn round_map(w: &mut Work, a: &Round, ball: bool, view: Option<Mat3>) {
	let turn = match a.axis {
		Along::Z => Mat3::IDENTITY,
		Along::X => Mat3::from_cols(Vec3::Y, Vec3::Z, Vec3::X),
		Along::Y => Mat3::from_cols(Vec3::Z, Vec3::X, Vec3::Y),
		Along::View => view.unwrap_or_default(),
	}
	.transpose();
	let (lo, hi) = middle(w, &w.m.positions);
	let mid = a.center.map_or((lo + hi) * 0.5, Vec3::from);
	let p: Vec<Vec3> = w.m.positions.iter().map(|p| turn * (*p - mid)).collect();
	let (lo, _) = middle(w, &p);
	let used: Vec<u32> = (0..w.m.faces()).filter(|&f| w.on[f]).flat_map(|f| w.m.face_verts(f).to_vec()).collect();
	let r = a.radius.unwrap_or_else(|| used.iter().map(|&v| p[v as usize].truncate().length()).sum::<f32>() / used.len().max(1) as f32).max(1e-9);
	let size = (p.iter().map(|p| p.abs().max_element()).fold(0.0, f32::max) * 1e-5).max(1e-12);
	let shift = a.angle.to_radians();
	set(w, |w, f, l| {
		let v = w.m.face_verts(f);
		let q: Vec<Vec3> = v.iter().map(|&i| p[i as usize]).collect();
		let c = q.iter().sum::<Vec3>() / q.len() as f32;
		// the angle is counted from the middle of the face, so that no face runs across the seam the wrong way
		let base = if c.truncate().length() > size { (c.y.atan2(c.x) + shift + PI).rem_euclid(TAU) } else { PI };
		let ang: Vec<Option<f32>> = q
			.iter()
			.map(|p| {
				(p.truncate().length() > size).then(|| {
					let t = p.y.atan2(p.x) + shift + PI - base;
					base + t - (t / TAU).round() * TAU
				})
			})
			.collect();
		let n = ang.iter().flatten().count();
		// a corner on the axis has no angle of its own
		let mean = if n > 0 { ang.iter().flatten().sum::<f32>() / n as f32 } else { base };
		let flat = r3d_core::newell(q.iter().copied()).normalize_or_zero();
		if !ball && flat.z.abs() > 0.99 {
			// caps lie flat
			l.extend(q.iter().map(|p| Vec2::new(p.x * flat.z.signum(), p.y) / (TAU * r) + 0.5));
			return;
		}
		l.extend(q.iter().zip(&ang).map(|(p, t)| {
			let u = t.unwrap_or(mean) / TAU;
			Vec2::new(u, if ball { p.z.atan2(p.truncate().length()) / PI + 0.5 } else { (p.z - lo.z) / (TAU * r) })
		}));
	});
	if a.scale_to_bounds {
		fit(w);
	}
}
fn view_map(s: &mut Session, a: View) -> Result<Json> {
	let doc = s.doc.clone();
	let mut own = a.scale_to_bounds;
	let m = if !a.matrix.is_empty() {
		if a.matrix.len() != 16 {
			bail!("the matrix needs 16 numbers, not {}", a.matrix.len());
		}
		Mat4::from_cols_slice(&a.matrix)
	} else if a.view == "camera" || !a.camera.is_empty() {
		let o = if a.camera.is_empty() { Some(doc.active_scene().camera).filter(|c| doc.objects.get(*c).is_some()).ok_or_else(|| anyhow!("the scene has no camera; name one or give a view"))? } else { s.object(&a.camera)? };
		let ob = doc.objects.get(o).unwrap();
		let c = ob.data_id::<Camera>().and_then(|i| doc.cameras.get(i)).ok_or_else(|| anyhow!("{} is not a camera", ob.name))?;
		let r = &doc.active_scene().render;
		let aspect = a.aspect.filter(|x| *x > 0.0).unwrap_or(r.width as f32 / r.height.max(1) as f32);
		let l = c.lens_at(doc.world_matrix(o), aspect, None);
		l.projection(aspect) * l.view()
	} else {
		own = true;
		let (x, y) = match a.view.as_str() {
			"front" => (Vec3::X, Vec3::Z),
			"back" => (Vec3::NEG_X, Vec3::Z),
			"right" => (Vec3::Y, Vec3::Z),
			"left" => (Vec3::NEG_Y, Vec3::Z),
			"top" => (Vec3::X, Vec3::Y),
			"bottom" => (Vec3::X, Vec3::NEG_Y),
			v => bail!("unknown view '{v}'; use front, back, left, right, top, bottom or camera"),
		};
		Mat4::from_mat3(Mat3::from_cols(x, y, x.cross(y)).transpose())
	};
	each(s, &a.objects.clone(), |w| {
		let t = m * doc.world_matrix(w.object);
		let mut behind = 0;
		set(w, |w, f, l| {
			l.extend(w.m.face_verts(f).iter().map(|&v| {
				let q = t * w.m.positions[v as usize].extend(1.0);
				if q.w <= 0.0 {
					behind += 1;
				}
				q.truncate().truncate() / if q.w.abs() < 1e-6 { 1e-6 } else { q.w } * 0.5 + 0.5
			}));
		});
		if own {
			fit(w);
		}
		Ok(json!({ "corners_behind": behind }))
	})
}

/// Every face flat and true to size.
fn unfold_faces(w: &mut Work) {
	set(w, |w, f, l| {
		let v = w.m.face_verts(f);
		let p = |i: usize| w.m.positions[v[i] as usize];
		let n = w.m.face_normal(f);
		let n = if n == Vec3::ZERO { Vec3::Z } else { n };
		// lie along the longest edge
		let k = (0..v.len()).max_by(|a, b| p(*a).distance_squared(p((*a + 1) % v.len())).total_cmp(&p(*b).distance_squared(p((*b + 1) % v.len())))).unwrap();
		let x = (p((k + 1) % v.len()) - p(k)).normalize_or(n.any_orthonormal_vector());
		let y = n.cross(x);
		l.extend((0..v.len()).map(|i| Vec2::new((p(i) - p(k)).dot(x), (p(i) - p(k)).dot(y))));
	});
}
fn lightmap(s: &mut Session, a: Light) -> Result<Json> {
	if !a.map.is_empty() {
		let l = super::gather(s, &a.objects)?;
		for w in &l {
			let id = s.doc.objects.get(w.object).unwrap().data_id::<r3d_core::Mesh>().unwrap();
			let m = s.doc.meshes.get_mut(id).unwrap();
			if m.vec2s(&a.map).is_none() {
				m.set_attr(&a.map, r3d_core::Domain::Corner, r3d_core::AttrData::Vec2(w.uv.clone().into()));
			}
			m.active_uv = a.map.clone();
		}
	}
	each(s, &a.objects.clone(), |w| {
		let split = if a.by == By::Face {
			unfold_faces(w);
			Split::new(&w.m, &w.cf, &w.sides, &|f| w.on[f], &|_, _| false)
		} else {
			let s = w.islands();
			let l: Vec<usize> = (0..s.faces.len()).collect();
			super::even_scale(w, &s, &l);
			s
		};
		let n = split.faces.len();
		let p = Packing { o: pack::Options { margin: a.margin, ..Default::default() }, ..Default::default() };
		pack_islands(&mut [w], std::slice::from_ref(&split), &(0..n).map(|k| (0, k)).collect::<Vec<_>>(), &p);
		w.changed = true;
		Ok(json!({ "pieces": n }))
	})
}

fn follow(w: &mut Work, a: &FollowArgs) -> Result<Json> {
	let quad = |f: usize| w.on[f] && w.m.face_range(f).len() == 4;
	let order = w.m.ints(".select_order_face");
	let start = match a.face {
		Some(f) => f as usize,
		None => order.and_then(|o| (0..w.m.faces()).filter(|&f| quad(f) && o[f] > 0).max_by_key(|&f| o[f])).or_else(|| (0..w.m.faces()).find(|&f| quad(f))).ok_or_else(|| anyhow!("select quads"))?,
	};
	if start >= w.m.faces() || !quad(start) {
		bail!("face {start} is not a selected quad");
	}
	let len = |e: usize| w.m.positions[w.m.edges[e][0] as usize].distance(w.m.positions[w.m.edges[e][1] as usize]).max(1e-9);
	let mut lens: Vec<f32> = (0..w.m.edges.len()).map(len).collect();
	if a.mode == Follow::LengthAverage {
		// edges that face each other across quads belong to one loop
		let pairs = (0..w.m.faces()).filter(|&f| quad(f)).flat_map(|f| { let r = w.m.face_range(f); let e = |i: usize| w.m.corner_edges[r.start + i]; [(e(0), e(2)), (e(1), e(3))] }).collect::<Vec<_>>();
		let root = crate::mods::unite(lens.len(), pairs.into_iter());
		let mut sum = vec![(0.0f64, 0u32); lens.len()];
		for (e, &r) in root.iter().enumerate() {
			sum[r as usize].0 += lens[e] as f64;
			sum[r as usize].1 += 1;
		}
		lens = root.iter().map(|&r| (sum[r as usize].0 / sum[r as usize].1 as f64) as f32).collect();
	}
	// the first quad must have a size of its own
	let r = w.m.face_range(start);
	let mut uv = w.uv.clone();
	let area: f32 = (0..4).map(|i| uv[r.start + i].perp_dot(uv[r.start + (i + 1) % 4])).sum();
	if area.abs() < 1e-9 {
		let k = lens[w.m.corner_edges[r.start + 1] as usize] / lens[w.m.corner_edges[r.start] as usize];
		for (i, p) in [Vec2::ZERO, Vec2::X, Vec2::new(1.0, k), Vec2::new(0.0, k)].into_iter().enumerate() {
			uv[r.start + i] = p * 0.1;
		}
	}
	let mut seen = vec![false; w.m.faces()];
	seen[start] = true;
	let mut todo = VecDeque::from([start as u32]);
	let mut n = 1;
	let even = a.mode == Follow::Even;
	while let Some(f) = todo.pop_front() {
		for ca in w.m.face_range(f as usize) {
			let e = w.m.corner_edges[ca] as usize;
			let Some([x, y]) = w.sides.pair(&w.m, e) else { continue };
			let cb = if x == ca { y } else { x };
			let g = w.cf[cb];
			if seen[g as usize] || !quad(g as usize) {
				continue;
			}
			seen[g as usize] = true;
			n += 1;
			// here a, b, c, d; there b, a, e, f
			let nx = |f: u32, c: usize| next(&w.m, f, c);
			let (a, b) = (ca, nx(f, ca));
			let (c, d) = (nx(f, b), nx(f, nx(f, b)));
			let (gb, ga) = (cb, nx(g, cb));
			let (ge, gf) = (nx(g, ga), nx(g, nx(g, ga)));
			let el = |c: usize| lens[w.m.corner_edges[c] as usize];
			let (ra, rb) = if even { (1.0, 1.0) } else { (el(ga) / el(d), el(gf) / el(b)) };
			uv[ga] = uv[a];
			uv[gb] = uv[b];
			uv[ge] = uv[a] + (uv[a] - uv[d]) * ra;
			uv[gf] = uv[b] + (uv[b] - uv[c]) * rb;
			todo.push_back(g);
		}
	}
	w.uv = uv;
	w.changed = true;
	Ok(json!({ "faces": n }))
}

pub fn register(r: &mut Registry) {
	r.add::<Smart, _, _>("uv.smart_project", "Smart UV Project", "Group faces by the way they look and project each group flat: quick maps without seams for hard shapes.", |s, a| {
		each(s, &a.objects, |w| {
			let i = smart(w, a.angle_limit.clamp(1.0, 89.0), a.area_weight);
			let n = i.faces.len();
			if a.pack {
				let p = Packing { o: pack::Options { margin: a.margin, turn: a.rotate, ..Default::default() }, aspect: a.aspect, ..Default::default() };
				pack_islands(&mut [w], std::slice::from_ref(&i), &(0..n).map(|k| (0, k)).collect::<Vec<_>>(), &p);
			}
			Ok(json!({ "islands": n }))
		})
	})
	.menu("UV");
	r.add::<Box, _, _>("uv.cube_project", "Cube Projection", "Project every face along the axis it faces most.", |s, a| {
		let doc = s.doc.clone();
		each(s, &a.objects.clone(), |w| {
			let m = doc.world_matrix(w.object);
			box_map(w, &a, m);
			Ok(json!({}))
		})
	})
	.menu("UV");
	r.add::<Round, _, _>("uv.cylinder_project", "Cylinder Projection", "Wrap the map round an axis.", |s, a| round(s, a, false)).menu("UV");
	r.add::<Round, _, _>("uv.sphere_project", "Sphere Projection", "Longitude and latitude round an axis.", |s, a| round(s, a, true)).menu("UV");
	r.add::<View, _, _>("uv.project_from_view", "Project from View", "Coordinates as the camera or a straight view sees the surface.", view_map).menu("UV");
	r.add::<Light, _, _>("uv.lightmap_pack", "Lightmap Pack", "Room of its own for every face, or for every island, all in the size of the surface: for baked light.", lightmap).menu("UV");
	r.add::<FollowArgs, _, _>("uv.follow_active_quads", "Follow Active Quads", "Lay quads out as a grid that goes on from one quad.", |s, a| each(s, &[], |w| follow(w, &a))).menu("UV");
	r.add::<Reset, _, _>("uv.reset", "Reset", "Every face over the whole square.", |s, a| {
		each(s, &a.objects, |w| {
			set(w, |w, f, l| {
				let n = w.m.face_range(f).len();
				l.extend((0..n).map(|i| if n == 4 { [Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y][i] } else { Vec2::from_angle((i as f32 / n as f32 - 0.25) * TAU) * 0.5 + 0.5 }));
			});
			Ok(json!({}))
		})
	})
	.menu("UV");
}
fn round(s: &mut Session, a: Round, ball: bool) -> Result<Json> {
	let doc = s.doc.clone();
	each(s, &a.objects.clone(), |w| {
		let cam = doc.active_scene().camera;
		let view = doc.objects.get(cam).map(|_| {
			// up along the picture: the axis of the camera that points up
			let c = Mat3::from_mat4(doc.world_matrix(w.object)).inverse() * Mat3::from_mat4(doc.world_matrix(cam));
			let (z, x) = (c.y_axis.normalize_or(Vec3::Z), c.x_axis.normalize_or(Vec3::X));
			Mat3::from_cols(x, z.cross(x).normalize_or(Vec3::Y), z)
		});
		if a.axis == Along::View && view.is_none() {
			bail!("the scene has no camera");
		}
		round_map(w, &a, ball, view);
		Ok(json!({}))
	})
}
