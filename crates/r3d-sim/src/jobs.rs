//! Commands for the usual jobs: force fields, presets, joints between bodies, breaking things, weighing them.
use crate::commands::{PropMapJson, give, settle};
use crate::{cloth, engine, rnd};
use anyhow::{Context, Result, bail};
use glam::{DVec3, EulerRot, Mat3, Mat4, Quat, Vec3};
use r3d_core::defs::{self, DefKind};
use r3d_core::{AttrData, Collection, DisplayType, Domain, EmptyShape, Id, Material, Mesh, Node, NodeTree, Object, Registry, Session, TreeKind, attr};
use r3d_eval::{Evaluator, Options, World};
use r3d_geom::bvh::Tris;
use r3d_geom::flat;
use r3d_geom::mods::boolean::{self, Op};
use rayon::prelude::*;
use serde_json::{Value as Json, json};

params! {
	struct AddForce {
		/// wind, vortex, turbulence, point, line, harmonic, drag, guide
		r#type: String = "wind".into(),
		/// Name of the empty
		name: String,
		/// m/s of the air for wind, vortex, turbulence, guide; m/s² for point and line; more in defs.list {kind: physics}
		strength: Option<f32>,
		/// Default: the 3D cursor
		location: Option<[f32; 3]>,
		/// Euler angles in degrees; fields work along Z, so [0, 90, 0] blows along +X
		rotation: [f32; 3],
		/// More settings of the field by name
		params: PropMapJson,
	}
	struct Preset {
		/// Object names. Empty: the selected objects.
		objects: Vec<String>,
		/// Cloth: cotton, silk, leather, rubber, denim. Soft body: jelly, flesh, foam, soft rubber
		preset: String = "cotton".into(),
	}
	struct Connect {
		/// Rigid bodies. Empty: the selected objects; things without physics become bodies
		objects: Vec<String>,
		/// fixed, hinge, slider, piston, ball, generic, spring, motor
		joint: String = "fixed".into(),
		/// chain: each to the next, in the order given or along their longest direction; active: all to the active (or last) one; near: all that come nearer than `distance`
		pattern: String = "chain".into(),
		/// For `near`: gap between the bounds of two bodies, metres
		distance: f32 = 0.02,
		/// For `near`: joints per body at most
		most: u32 = 6,
		/// Where the joint sits: between, first, second
		at: String = "between".into(),
		/// Turn of the joint in degrees: a hinge turns about its Z axis, sliders and pistons move along X. Default: X points from the first body to the second
		rotation: Option<[f32; 3]>,
		/// More settings of the joint by name: breaks, strength, stiffness, motor_speed ...
		params: PropMapJson,
	}
	struct Fracture {
		/// Closed meshes to break. Empty: the selected objects.
		objects: Vec<String>,
		/// Number of pieces, about
		pieces: u32 = 20,
		/// Another number, another way of breaking
		seed: u32,
		/// Place in the world where it was hit: pieces are smaller there
		around: Option<[f32; 3]>,
		/// How much smaller they are near `around`, 0 to 1
		focus: f32 = 0.7,
		/// Stretch of the cells along x, y and z of the object: [1, 1, 5] makes splinters
		stretch: [f32; 3] = [1.0; 3],
		/// Room between the pieces, metres
		gap: f32,
		/// Material of the broken faces; empty: that of the object
		inner_material: String,
		/// Make the pieces rigid bodies, so that they drop
		physics: bool = true,
		/// Settings of the rigid bodies by name; the weight comes from the object
		params: PropMapJson,
		/// Hold the pieces together until the force of this many newtons breaks them apart; 0 = loose
		hold: f32,
		/// Pieces wait until something hits them
		wait: bool,
		/// hide the object, delete it, or keep it as it is
		original: String = "hide".into(),
	}
	struct FluidSetup {
		/// What the fluid comes out of. Empty: the selected objects.
		objects: Vec<String>,
		/// smoke, fire, both, water, oil, honey, lava
		r#type: String = "smoke".into(),
		/// Cells along the longest side of the box. Twice as many take about ten times as long
		resolution: u32 = 64,
		/// Size of the box in metres, x y z. Default: room above for smoke, round about and below for liquid
		size: Option<[f32; 3]>,
		/// always: it keeps coming; start: the objects turn into the fluid. Default: always for smoke and fire, start for liquids
		when: Option<String>,
		/// Do not show the objects themselves. Default: only liquids
		hide: Option<bool>,
		/// A material that fits, on the box
		material: bool = true,
		/// More settings of the fluid by name: vorticity, dissolve, detail, viscosity, foam ...
		params: PropMapJson,
		/// More settings of what feeds it: density, heat, fuel, velocity, noise ...
		flow: PropMapJson,
	}
	struct Weigh {
		/// Rigid bodies. Empty: the selected objects.
		objects: Vec<String>,
		/// Kilograms per cubic metre, or a name: water, wood, plastic, rubber, brick, concrete, glass, stone, aluminium, steel, gold, ice, cork, foam
		stuff: String = "wood".into(),
	}
	struct Keep {
		/// Object names. Empty: the selected objects.
		objects: Vec<String>,
		/// Frame of the state; empty: the present one
		frame: Option<f64>,
	}
}
const STUFF: &[(&str, f32)] = &[("water", 1000.0), ("wood", 650.0), ("plastic", 1100.0), ("rubber", 1200.0), ("brick", 1900.0), ("concrete", 2400.0), ("glass", 2500.0), ("stone", 2700.0), ("aluminium", 2700.0), ("steel", 7800.0), ("gold", 19300.0), ("ice", 917.0), ("cork", 240.0), ("foam", 40.0)];

fn turn(d: [f32; 3]) -> Vec3 {
	Vec3::from(d) * std::f32::consts::PI / 180.0
}
fn add_force(s: &mut Session, a: AddForce) -> Result<Json> {
	let at = a.location.map_or(s.doc.active_scene().cursor.location, Vec3::from);
	let label = { let mut c = a.r#type.chars(); c.next().map(|x| x.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default() };
	let shape = match a.r#type.as_str() { "wind" => EmptyShape::SingleArrow, "point" | "harmonic" => EmptyShape::Sphere, _ => EmptyShape::PlainAxes };
	let o = Object { location: at, rotation_euler: turn(a.rotation), empty_shape: shape, ..Object::new(if a.name.is_empty() { &label } else { &a.name }, None) };
	let o = s.doc.spawn(o, None);
	let mut p = a.params;
	p.insert("type".into(), a.r#type.into());
	if let Some(x) = a.strength {
		p.insert("strength".into(), x.into());
	}
	give(&mut s.doc, o, "force", &p, "")?;
	s.doc.select_only(&[o]);
	Ok(json!({ "name": s.doc.objects.get(o).unwrap().name }))
}
fn preset(s: &mut Session, a: Preset) -> Result<Json> {
	let Some((_, kind, l)) = cloth::PRESETS.iter().find(|p| p.0 == a.preset) else { bail!("no preset '{}'; there are {}", a.preset, cloth::PRESETS.iter().map(|p| p.0).collect::<Vec<_>>().join(", ")) };
	let p: PropMapJson = l.iter().map(|(k, v)| (k.to_string(), json!(v))).collect();
	let l = s.targets(&a.objects)?;
	for o in &l {
		give(&mut s.doc, *o, kind, &p, "")?;
	}
	Ok(json!({ "objects": l.len(), "kind": kind }))
}

/// Bounds of what an object shows, in the world.
fn bounds(ev: &Evaluator, s: &Session, w: &World, o: Id<Object>, opt: &Options) -> (Vec3, Vec3) {
	let m = w.matrix(o);
	let g = ev.geometry(&s.doc, w, o, opt);
	let p = g.as_ref().and_then(|g| g.mesh.as_ref()).map(|m| m.positions.to_vec()).filter(|p| !p.is_empty()).unwrap_or(vec![Vec3::ZERO]);
	p.iter().map(|p| m.transform_point3(*p)).fold((Vec3::MAX, Vec3::MIN), |(a, b), p| (a.min(p), b.max(p)))
}
fn connect(s: &mut Session, a: Connect) -> Result<Json> {
	let mut l = s.targets(&a.objects)?;
	if l.len() < 2 {
		bail!("select at least two bodies");
	}
	let has = |s: &Session, o: Id<Object>| s.doc.objects.get(o).unwrap().physics.iter().any(|p| p.kind == "rigid_body");
	for o in &l {
		if !has(s, *o) {
			give(&mut s.doc, *o, "rigid_body", &Default::default(), "")?;
		}
	}
	let ev = Evaluator::new();
	let w = World::new(&s.doc);
	let opt = Options { time: s.doc.active_scene().frame, render: false, aspect: 1.0, camera: Id::NONE };
	let boxes: Vec<(Vec3, Vec3)> = l.iter().map(|o| bounds(&ev, s, &w, *o, &opt)).collect();
	let mid = |i: usize| (boxes[i].0 + boxes[i].1) * 0.5;
	let pairs: Vec<(usize, usize)> = match a.pattern.as_str() {
		"chain" => {
			let mut order: Vec<usize> = (0..l.len()).collect();
			if a.objects.is_empty() {
				let (lo, hi) = (0..l.len()).fold((Vec3::MAX, Vec3::MIN), |(a, b), i| (a.min(mid(i)), b.max(mid(i))));
				let d = hi - lo;
				let k = (0..3).max_by(|a, b| d[*a].total_cmp(&d[*b])).unwrap();
				order.sort_by(|a, b| mid(*a)[k].total_cmp(&mid(*b)[k]));
			}
			order.windows(2).map(|w| (w[0], w[1])).collect()
		}
		"active" => {
			let hub = s.doc.active().and_then(|x| l.iter().position(|o| *o == x)).unwrap_or(l.len() - 1);
			(0..l.len()).filter(|i| *i != hub).map(|i| (hub, i)).collect()
		}
		"near" => {
			let gap = |a: usize, b: usize| (boxes[a].0 - boxes[b].1).max(boxes[b].0 - boxes[a].1).max(Vec3::ZERO).length();
			let mut all: Vec<(f32, usize, usize)> = (0..l.len()).flat_map(|i| (i + 1..l.len()).map(move |j| (i, j))).filter(|(i, j)| gap(*i, *j) <= a.distance).map(|(i, j)| (mid(i).distance(mid(j)), i, j)).collect();
			all.sort_by(|a, b| a.0.total_cmp(&b.0).then((a.1, a.2).cmp(&(b.1, b.2))));
			let mut n = vec![0; l.len()];
			all.into_iter().filter(|(_, i, j)| { let ok = n[*i] < a.most && n[*j] < a.most; if ok { n[*i] += 1; n[*j] += 1; } ok }).map(|x| (x.1, x.2)).collect()
		}
		p => bail!("no pattern '{p}'; there are chain, active, near"),
	};
	if pairs.is_empty() {
		bail!("no two of them are near enough; try a larger distance");
	}
	let mut names = Vec::new();
	for (i, j) in pairs {
		let (p, q) = (mid(i), mid(j));
		let at = match a.at.as_str() {
			"first" => p,
			"second" => q,
			// where the two boxes come nearest
			_ => {
				let (lo, hi) = (boxes[i].0.max(boxes[j].0), boxes[i].1.min(boxes[j].1));
				(lo + hi) * 0.5
			}
		};
		let e = match a.rotation {
			Some(r) => turn(r),
			None => {
				let x = (q - p).normalize_or(Vec3::X);
				let z = if x.z.abs() > 0.9 { Vec3::Y } else { Vec3::Z };
				let y = z.cross(x).normalize();
				let (x2, y2, z2) = Quat::from_mat3(&Mat3::from_cols(x, y, x.cross(y))).to_euler(EulerRot::ZYXEx);
				Vec3::new(z2, y2, x2)
			}
		};
		let size = (boxes[i].1 - boxes[i].0).min_element().min((boxes[j].1 - boxes[j].0).min_element()).max(0.05) * 0.5;
		let o = Object { location: at, rotation_euler: e, empty_shape: EmptyShape::Arrows, empty_size: size, ..Object::new("Joint", None) };
		let o = s.doc.spawn(o, None);
		let mut p = a.params.clone();
		p.insert("type".into(), a.joint.clone().into());
		p.insert("object1".into(), s.doc.objects.get(l[i]).unwrap().name.clone().into());
		p.insert("object2".into(), s.doc.objects.get(l[j]).unwrap().name.clone().into());
		give(&mut s.doc, o, "joint", &p, "")?;
		names.push(s.doc.objects.get(o).unwrap().name.clone());
	}
	l.clear();
	Ok(json!({ "joints": names }))
}

/// A convex solid as polygons, cut down plane by plane.
struct Cell(Vec<Vec<DVec3>>);
impl Cell {
	fn cube(lo: DVec3, hi: DVec3) -> Cell {
		let c = |i: usize| DVec3::new(if i & 1 > 0 { hi.x } else { lo.x }, if i & 2 > 0 { hi.y } else { lo.y }, if i & 4 > 0 { hi.z } else { lo.z });
		Cell([[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]].iter().map(|f| f.map(c).to_vec()).collect())
	}
	/// Keep what lies on the back side of a plane.
	fn cut(&mut self, n: DVec3, d: f64) {
		let far = self.0.iter().flatten().map(|p| n.dot(*p) - d).fold(f64::MIN, f64::max);
		if far <= 1e-12 {
			return;
		}
		let mut rim: Vec<DVec3> = Vec::new();
		for f in &mut self.0 {
			let mut out = Vec::with_capacity(f.len() + 1);
			for i in 0..f.len() {
				let (a, b) = (f[i], f[(i + 1) % f.len()]);
				let (x, y) = (n.dot(a) - d, n.dot(b) - d);
				if x <= 0.0 {
					out.push(a);
				}
				if (x < 0.0) != (y < 0.0) && x != 0.0 && y != 0.0 {
					// the same corner from both sides: cut the edge in one fixed direction
					let (p, q, u, v) = if (a.x, a.y, a.z) < (b.x, b.y, b.z) { (a, b, x, y) } else { (b, a, y, x) };
					let c = p + (q - p) * (u / (u - v));
					out.push(c);
					rim.push(c);
				} else if x == 0.0 {
					rim.push(a);
				}
			}
			*f = out;
		}
		self.0.retain(|f| f.len() > 2);
		if rim.len() < 3 {
			return;
		}
		let mid = rim.iter().sum::<DVec3>() / rim.len() as f64;
		let u = n.any_orthonormal_vector();
		let v = n.cross(u);
		rim.sort_by(|a, b| { let g = |p: &DVec3| (*p - mid).dot(v).atan2((*p - mid).dot(u)); g(a).total_cmp(&g(b)) });
		rim.dedup_by(|a, b| a.distance_squared(*b) < 1e-20);
		if rim.len() > 2 {
			self.0.push(rim);
		}
	}
	fn mesh(&self) -> Option<Mesh> {
		if self.0.len() < 4 {
			return None;
		}
		let mut p: Vec<Vec3> = Vec::new();
		let size = self.0.iter().flatten().fold(0.0f64, |a, p| a.max(p.abs().max_element()));
		let faces: Vec<Vec<u32>> = self
			.0
			.iter()
			.map(|f| {
				let mut l: Vec<u32> = f
					.iter()
					.map(|q| {
						let q = q.as_vec3();
						p.iter().position(|x| x.distance(q) < size as f32 * 1e-6).unwrap_or_else(|| { p.push(q); p.len() - 1 }) as u32
					})
					.collect();
				l.dedup();
				if l.len() > 1 && l[0] == l[l.len() - 1] {
					l.pop();
				}
				l
			})
			.filter(|f| f.len() > 2)
			.collect();
		(faces.len() > 3).then(|| Mesh::from_faces("Cell", p, &faces))
	}
}
fn volume(m: &Mesh) -> f32 {
	let t: Vec<[u32; 3]> = m.tris().0.iter().map(|t| t.map(|c| m.corner_verts[c as usize])).collect();
	r3d_geom::parts::volume(&m.positions, &t) as f32
}
/// Pieces of a closed mesh, all in its space.
fn shatter(m: &Mesh, a: &Fracture, focus: Option<Vec3>, scale: Vec3, inner: Option<Id<Material>>) -> Result<Vec<Mesh>> {
	let (lo, hi) = m.bounds().context("the mesh is empty")?;
	let size = hi - lo;
	let (bvh, ..) = Tris::of(m);
	if a.pieces > 5000 {
		bail!("{} pieces are too many; 5000 is the most", a.pieces);
	}
	let n = a.pieces.max(2) as usize;
	// cells are measured in a space where they are round
	let st = Vec3::from(a.stretch).max(Vec3::splat(1e-3));
	let round = scale.abs() / st;
	let mut seeds: Vec<Vec3> = Vec::new();
	for i in 0..(n * 60) as u32 {
		if seeds.len() == n {
			break;
		}
		let r = |k: u32| rnd(a.seed, i, k);
		let mut p = lo + size * Vec3::new(r(0), r(1), r(2));
		if let Some(f) = focus {
			// drawn in towards the place that was hit
			p = f + (p - f) * r(3).powf(3.0 * a.focus.clamp(0.0, 1.0));
		}
		if bvh.inside(p) {
			seeds.push(p);
		}
	}
	if seeds.len() < 2 {
		bail!("the mesh is not closed: fill its holes first (mesh.fill_holes)");
	}
	let grow = size * 0.01 + 1e-4;
	let gap = a.gap as f64 * 0.5;
	let smooth = m.attrs.contains_key(attr::SHARP_FACE) || m.attrs.contains_key(attr::SHARP_EDGE) || m.attrs.contains_key(attr::NORMAL);
	let out: Vec<Result<Vec<Mesh>>> = (0..seeds.len())
		.into_par_iter()
		.map(|i| {
			let mut c = Cell::cube((lo - grow).as_dvec3(), (hi + grow).as_dvec3());
			let p = seeds[i].as_dvec3();
			let r = round.as_dvec3();
			let mut near: Vec<(f64, usize)> = seeds.iter().enumerate().filter(|x| x.0 != i).map(|(j, q)| (((q.as_dvec3() - p) * r).length_squared(), j)).collect();
			near.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
			for (d2, j) in near {
				// beyond twice the farthest corner nothing cuts any more
				let far = c.0.iter().flatten().map(|q| ((*q - p) * r).length_squared()).fold(0.0, f64::max);
				if d2 > far * 4.0 {
					break;
				}
				let q = seeds[j].as_dvec3();
				let k = (q - p) * r * r;
				let len = k.length();
				c.cut(k / len, (k / len).dot((p + q) * 0.5) - gap / scale.abs().max_element().max(1e-6) as f64);
			}
			let Some(mut cell) = c.mesh() else { return Ok(Vec::new()) };
			cell.materials = match inner {
				Some(x) => vec![x],
				None => m.materials.first().copied().into_iter().collect(),
			};
			if smooth {
				cell.set_attr(attr::SHARP_FACE, Domain::Face, AttrData::Bool(vec![1u8; cell.faces()].into()));
			}
			let x = boolean::boolean(m, &[cell], Op::Intersect, &boolean::Options::default())?;
			// a cell may reach into two arms of the thing: two pieces
			Ok(if x.faces() == 0 { Vec::new() } else { flat::loose_parts(&x) })
		})
		.collect();
	let mut l = Vec::new();
	for x in out {
		l.extend(x?);
	}
	let all: f32 = l.iter().map(volume).sum();
	l.retain(|m| volume(m).abs() > all.abs() * 1e-7);
	Ok(l)
}
fn fracture(s: &mut Session, a: Fracture) -> Result<Json> {
	let l = s.targets(&a.objects)?;
	let inner = match a.inner_material.as_str() {
		"" => None,
		n => Some(s.doc.find::<Material>(n).with_context(|| format!("no material '{n}'"))?),
	};
	let ev = Evaluator::new();
	let w = World::new(&s.doc);
	let time = s.doc.active_scene().frame;
	let mut out = Vec::new();
	for id in l {
		let o = s.doc.objects.get(id).unwrap().clone();
		let g = ev.geometry(&s.doc, &w, id, &Options { time, render: false, aspect: 1.0, camera: Id::NONE });
		let m = g.and_then(|g| g.mesh.clone()).filter(|m| m.faces() > 0).with_context(|| format!("{} is no mesh", o.name))?;
		let t = w.matrix(id);
		let (scale, rot, _) = t.to_scale_rotation_translation();
		let mut parts = shatter(&m, &a, a.around.map(|p| t.inverse().transform_point3(p.into())), scale, inner).with_context(|| o.name.clone())?;
		if parts.len() < 2 {
			bail!("{} did not break", o.name);
		}
		let body = o.physics.iter().find(|p| p.kind == "rigid_body").and_then(engine::Set::physics);
		let size = t.determinant().abs();
		let all: f32 = parts.iter().map(volume).sum::<f32>() * size;
		let density = match &body {
			Some(b) if b.s("mass_by") == "density" => b.f("density"),
			Some(b) => b.f("mass") / all.max(1e-9),
			None => 1000.0,
		};
		let mut p: PropMapJson = body.as_ref().map(|b| ["friction", "bounce", "margin", "groups", "collides_with"].iter().filter(|k| b.params.contains_key(**k)).map(|k| (k.to_string(), b.value(k).to_json())).collect()).unwrap_or_default();
		p.insert("mass_by".into(), "density".into());
		p.insert("density".into(), density.into());
		if a.wait {
			p.insert("start_asleep".into(), true.into());
		}
		p.extend(a.params.clone());
		let c = s.doc.add(Collection { name: format!("{} pieces", o.name), ..Default::default() });
		let root = s.doc.active_scene().collection;
		s.doc.collections.get_mut(root).unwrap().children.push(c);
		let mut names = Vec::new();
		for m in parts.iter_mut() {
			// each turns about its own middle
			let (lo, hi) = m.bounds().unwrap();
			let mid = (lo + hi) * 0.5;
			m.positions.make_mut().iter_mut().for_each(|p| *p -= mid);
			m.name = format!("{} piece", o.name);
			let d = s.doc.add(m.clone());
			let mut x = Object { material_slots: if inner.is_none() { o.material_slots.clone() } else { Vec::new() }, color: o.color, ..Object::new(&format!("{} piece", o.name), Some(d.into())) };
			x.set_basis(Mat4::from_scale_rotation_translation(scale, rot, t.transform_point3(mid)));
			let x = s.doc.spawn(x, Some(c));
			if a.physics {
				give(&mut s.doc, x, "rigid_body", &p, "")?;
			}
			names.push(s.doc.objects.get(x).unwrap().name.clone());
		}
		let mut joints = 0;
		if a.physics && a.hold > 0.0 {
			let q: PropMapJson = [("breaks".to_string(), json!(true)), ("strength".to_string(), json!(a.hold))].into();
			joints = connect(s, Connect { objects: names.clone(), pattern: "near".into(), distance: a.gap + 1e-3, most: 12, params: q, ..Default::default() })?["joints"].as_array().map_or(0, |l| l.len());
			// out of the way
			let c = s.doc.add(Collection { name: format!("{} joints", o.name), hide_viewport: false, ..Default::default() });
			let root = s.doc.active_scene().collection;
			let r = s.doc.collections.get_mut(root).unwrap();
			let n = r.objects.len();
			let l = r.objects.split_off(n - joints);
			r.children.push(c);
			s.doc.collections.get_mut(c).unwrap().objects = l;
		}
		match a.original.as_str() {
			"delete" => s.doc.delete_object(id),
			"keep" => {}
			_ => {
				let o = s.doc.objects.get_mut(id).unwrap();
				(o.hide_viewport, o.hide_render) = (true, true);
				o.physics.iter_mut().for_each(|p| p.show_viewport = false);
			}
		}
		let ids: Vec<_> = names.iter().filter_map(|n| s.doc.find::<Object>(n)).collect();
		s.doc.select_only(&ids);
		out.push(json!({ "object": o.name, "pieces": names.len(), "joints": joints, "volume": all, "collection": s.doc.collections.get(c).unwrap().name }));
	}
	Ok(json!(out))
}
/// A shader tree in a few words: kind, values, and what is plugged in as (from, output, input).
type Plug = (usize, &'static str, &'static str);
fn stuff(name: &str, l: Vec<(&str, Vec<(&str, Json)>, Vec<Plug>)>) -> Result<Material> {
	let mut t = NodeTree::new(TreeKind::Shader);
	let (mut ids, count) = (Vec::new(), l.len());
	for (i, (kind, values, plugs)) in l.into_iter().enumerate() {
		let d = defs::def(DefKind::Node, kind).with_context(|| format!("no node {kind}"))?;
		let mut n = Node { kind: kind.into(), name: t.unique_name(&d.label), params: d.defaults(), inputs: d.default_inputs(), location: glam::Vec2::new((i as f32 - count as f32) * 240.0, 0.0), ..Default::default() };
		for (k, v) in values {
			let at = if n.inputs.contains_key(k) { &mut n.inputs } else { &mut n.params };
			at.insert(k.into(), r3d_core::Value::from_json(&v));
		}
		let id = t.add(n);
		for (from, a, b) in plugs {
			t.link(ids[from], a, id, b, false);
		}
		ids.push(id);
	}
	Ok(Material { name: name.into(), nodes: t, ..Default::default() })
}
/// A box round the objects, what it needs to run, and something to look at.
fn setup(s: &mut Session, a: FluidSetup) -> Result<Json> {
	let (gas, viscosity) = match a.r#type.as_str() {
		"smoke" | "fire" | "both" => (true, 0.0),
		"water" => (false, 0.0),
		"oil" => (false, 1e-4),
		"honey" => (false, 5e-3),
		"lava" => (false, 0.1),
		x => bail!("no fluid '{x}'; there are smoke, fire, both, water, oil, honey, lava"),
	};
	let l: Vec<_> = s.targets(&a.objects)?.into_iter().filter(|o| s.doc.objects.get(*o).is_some_and(|o| o.data_id::<Mesh>().is_some())).collect();
	if l.is_empty() {
		bail!("select the meshes that the {} comes out of", a.r#type);
	}
	let ev = Evaluator::new();
	let w = World::new(&s.doc);
	let opt = Options { time: s.doc.active_scene().frame, render: false, aspect: 1.0, camera: Id::NONE };
	let (lo, hi) = l.iter().map(|o| bounds(&ev, s, &w, *o, &opt)).fold((Vec3::MAX, Vec3::MIN), |m, b| (m.0.min(b.0), m.1.max(b.1)));
	let own = (hi - lo).max(Vec3::splat(1e-3));
	let wide = own.max_element();
	let (size, mid) = if gas {
		let z = a.size.map_or(own.z + wide * 5.0, |s| s[2]);
		(Vec3::new(own.x + wide * 2.0, own.y + wide * 2.0, z), Vec3::new(0.0, 0.0, lo.z - wide * 0.25 + z * 0.5))
	} else {
		let z = a.size.map_or(own.z + wide * 1.5, |s| s[2]);
		(Vec3::new(own.x + wide * 2.5, own.y + wide * 2.5, z), Vec3::new(0.0, 0.0, hi.z + own.z * 0.1 - z * 0.5))
	};
	let size = a.size.map_or(size, Vec3::from);
	let at = Vec3::new((lo.x + hi.x) * 0.5, (lo.y + hi.y) * 0.5, mid.z);
	let mut cube = r3d_geom::prim::cube(1.0);
	cube.positions.make_mut().iter_mut().for_each(|p| *p *= size);
	cube.name = "Fluid".into();
	if a.material {
		let grey = |v: f64| json!([v, v, v, 1.0]);
		let m = match a.r#type.as_str() {
			"smoke" => stuff("Smoke", vec![
				("volume_principled", vec![("Density", json!(12.0 / wide)), ("Color", grey(0.75)), ("Anisotropy", json!(0.2))], vec![]),
				("output_material", vec![], vec![(0, "Volume", "Volume")]),
			]),
			"fire" | "both" => stuff("Fire", vec![
				("volume_info", vec![], vec![]),
				("blackbody", vec![], vec![(0, "Temperature", "Temperature")]),
				("math", vec![("operation", json!("multiply")), ("B", json!(12.0 / wide))], vec![(0, "Flame", "A")]),
				("volume_principled", vec![("Density", json!(8.0 / wide)), ("Color", grey(0.3)), ("Emission Strength", json!(1.0))], vec![(1, "Color", "Emission Color"), (2, "Value", "Emission Strength")]),
				("output_material", vec![], vec![(3, "Volume", "Volume")]),
			]),
			"lava" => stuff("Lava", vec![
				("bsdf_principled", vec![("Base Color", json!([0.05, 0.02, 0.01, 1.0])), ("Roughness", json!(0.6)), ("Emission Color", json!([1.0, 0.18, 0.02, 1.0])), ("Emission Strength", json!(4.0))], vec![]),
				("output_material", vec![], vec![(0, "BSDF", "Surface")]),
			]),
			x => {
				let (name, c, ior, rough) = match x { "water" => ("Water", [0.9, 0.97, 1.0, 1.0], 1.333, 0.0), "oil" => ("Oil", [1.0, 0.85, 0.4, 1.0], 1.47, 0.0), _ => ("Honey", [1.0, 0.55, 0.08, 1.0], 1.5, 0.05) };
				stuff(name, vec![
					("bsdf_principled", vec![("Base Color", json!(c)), ("Roughness", json!(rough)), ("IOR", json!(ior)), ("Transmission Weight", json!(1.0))], vec![]),
					("output_material", vec![], vec![(0, "BSDF", "Surface")]),
				])
			}
		}?;
		let seen = match a.r#type.as_str() { "water" => [0.3, 0.6, 0.9], "oil" => [0.8, 0.65, 0.2], "honey" => [0.85, 0.5, 0.1], "lava" => [0.9, 0.25, 0.05], _ => [0.75; 3] };
		cube.materials = vec![s.doc.add(Material { viewport_color: Vec3::from(seen).extend(1.0), viewport_roughness: 0.15, ..m })];
	}
	let d = s.doc.add(cube);
	let id = s.doc.spawn(Object { location: at, ..Object::new("Fluid", Some(d.into())) }, None);
	let mut p: PropMapJson = [("type".to_string(), json!(if gas { "gas" } else { "liquid" })), ("resolution".to_string(), json!(a.resolution))].into();
	if viscosity > 0.0 {
		p.insert("viscosity".into(), json!(viscosity));
	}
	p.extend(a.params);
	give(&mut s.doc, id, "fluid", &p, "")?;
	let mut p: PropMapJson = [("type".to_string(), json!(if gas { &a.r#type } else { "liquid" })), ("when".to_string(), json!(a.when.as_deref().unwrap_or(if gas { "always" } else { "start" })))].into();
	p.extend(a.flow);
	let mut names = Vec::new();
	for o in l {
		give(&mut s.doc, o, "flow", &p, "")?;
		let o = s.doc.objects.get_mut(o).unwrap();
		if a.hide.unwrap_or(!gas) {
			(o.display_type, o.hide_render) = (DisplayType::Wire, true);
		}
		names.push(o.name.clone());
	}
	s.doc.select_only(&[id]);
	Ok(json!({ "box": s.doc.objects.get(id).unwrap().name, "size": size.to_array(), "location": at.to_array(), "flow": names }))
}
fn weigh(s: &mut Session, a: Weigh) -> Result<Json> {
	let d = match a.stuff.trim().parse::<f32>() {
		Ok(d) if d > 0.0 => d,
		_ => STUFF.iter().find(|x| x.0 == a.stuff).map(|x| x.1).with_context(|| format!("no density for '{}'; there are {}, or give kg/m³", a.stuff, STUFF.iter().map(|x| x.0).collect::<Vec<_>>().join(", ")))?,
	};
	let ev = Evaluator::new();
	let w = World::new(&s.doc);
	let time = s.doc.active_scene().frame;
	let mut out = serde_json::Map::new();
	for id in s.targets(&a.objects)? {
		let o = s.doc.objects.get(id).unwrap().clone();
		if !o.physics.iter().any(|p| p.kind == "rigid_body") {
			continue;
		}
		let g = ev.geometry(&s.doc, &w, id, &Options { time, render: false, aspect: 1.0, camera: Id::NONE });
		let v = g.and_then(|g| g.mesh.as_ref().map(volume)).unwrap_or(0.0).abs() * w.matrix(id).determinant().abs();
		let kg = (v * d).max(0.0001);
		give(&mut s.doc, id, "rigid_body", &[("mass".to_string(), json!(kg)), ("mass_by".to_string(), json!("mass"))].into(), "")?;
		out.insert(o.name, json!(kg));
	}
	if out.is_empty() {
		bail!("select rigid bodies");
	}
	Ok(Json::Object(out))
}
/// Where things are now becomes where they start.
/// The frame that is asked for. Every one before it has to be worked out first, so one far beyond the end would never come.
fn when(s: &Session, frame: Option<f64>) -> Result<f64> {
	let sc = s.doc.active_scene();
	let (f, last) = (frame.unwrap_or(sc.frame), sc.frame_end.max(sc.frame as i32));
	if f > last as f64 {
		bail!("frame {f} lies behind the last one of the scene, {last}");
	}
	Ok(f)
}
fn keep(s: &mut Session, a: Keep) -> Result<Json> {
	let l = s.targets(&a.objects)?;
	let time = when(s, a.frame)?;
	let ev = Evaluator::new();
	let d = ev.at(&s.doc, time);
	let w = World::new(&d);
	let (mut moved, mut shaped) = (0, 0);
	for id in l {
		let o = s.doc.objects.get(id).unwrap().clone();
		if d.live.placed.as_ref().is_some_and(|p| p.contains_key(&id)) {
			let up = if o.parent == Id::NONE { Mat4::IDENTITY } else { w.matrix(o.parent) * o.parent_inverse };
			s.doc.objects.get_mut(id).unwrap().set_basis(up.inverse() * w.matrix(id));
			moved += 1;
		}
		if let Some(i) = o.modifiers.iter().rposition(|m| matches!(m.kind.as_str(), "cloth" | "soft_body")) {
			if o.modifiers[..i].iter().any(|m| m.show_viewport) {
				bail!("{} has modifiers before {}: apply them first (modifier.apply)", o.name, o.modifiers[i].name);
			}
			let mut cut = d.clone();
			cut.objects.get_mut(id).unwrap().modifiers.truncate(i + 1);
			let g = ev.geometry(&cut, &w, id, &Options { time, render: false, aspect: 1.0, camera: Id::NONE });
			let p = g.and_then(|g| g.mesh.as_ref().map(|m| m.positions.clone())).context("no mesh")?;
			let m = o.data_id::<Mesh>().and_then(|m| s.doc.meshes.get_mut(m)).context("no mesh")?;
			if p.len() != m.verts() {
				bail!("the number of vertices differs");
			}
			m.positions = p;
			m.attrs.remove(attr::NORMAL);
			shaped += 1;
		}
	}
	if moved + shaped == 0 {
		bail!("select rigid bodies, cloth or soft bodies");
	}
	Ok(json!({ "moved": moved, "shaped": shaped }))
}
/// What is seen at a frame, as meshes that do not change any more.
fn to_mesh(s: &mut Session, a: Keep) -> Result<Json> {
	let l = s.targets(&a.objects)?;
	let time = when(s, a.frame)?;
	let ev = Evaluator::new();
	let d = ev.at(&s.doc, time);
	let w = World::new(&d);
	let mut made = Vec::new();
	for id in l {
		let o = s.doc.objects.get(id).unwrap().clone();
		let Some(g) = ev.geometry(&d, &w, id, &Options { time, render: true, aspect: 1.0, camera: Id::NONE }) else { continue };
		for (what, m) in [("", &g.mesh), (" points", &g.points)] {
			let Some(m) = m.as_ref().filter(|m| m.verts() > 0) else { continue };
			let mut m = Mesh::clone(m);
			m.name = format!("{}{what} at {time}", o.name);
			m.shape_keys.clear();
			m.attrs.remove(r3d_eval::VELOCITY);
			let data = s.doc.add(m);
			let mut n = Object { material_slots: o.material_slots.clone(), color: o.color, ..Object::new(&format!("{}{what} at {time}", o.name), Some(data.into())) };
			n.set_basis(w.matrix(id));
			made.push(s.doc.spawn(n, None));
		}
	}
	if made.is_empty() {
		bail!("nothing to be seen at frame {time}");
	}
	s.doc.select_only(&made);
	Ok(json!({ "objects": made.iter().map(|o| s.doc.objects.get(*o).unwrap().name.clone()).collect::<Vec<_>>() }))
}

pub fn register(r: &mut Registry) {
	r.add::<AddForce, _, _>("force.add", "Force Field", "Add an empty that pushes everything that simulates: wind, vortex, turbulence, attraction, drag, a curve to follow.", |s, a| {
		settle(&mut s.doc);
		add_force(s, a)
	})
	.menu("Add/Force Field");
	r.add::<Preset, _, _>("physics.preset", "Physics Preset", "Numbers for well known stuff. Adds cloth or a soft body where there is none.", preset).menu("Object/Physics");
	r.add::<Connect, _, _>("rigid.connect", "Connect Rigid Bodies", "Tie rigid bodies together with joints, each on an empty of its own.", connect).menu("Object/Physics");
	r.add::<Fracture, _, _>("rigid.fracture", "Fracture", "Break closed meshes into pieces (Voronoi cells) that are rigid bodies and drop.", fracture).menu("Object/Physics");
	r.add::<FluidSetup, _, _>("fluid.setup", "Quick Smoke, Fire, Liquid", "Everything at once: a box round the objects in which smoke, fire or liquid is worked out, what feeds it, and a material.", setup).menu("Object/Physics");
	r.add::<Weigh, _, _>("rigid.mass", "Calculate Mass", "Set the mass of rigid bodies from their volume and what they are made of.", weigh).menu("Object/Physics");
	r.add::<Keep, _, _>("sim.apply", "Start from Here", "Make the present state of rigid bodies, cloth and soft bodies the one they start from.", keep).menu("Object/Physics");
	r.add::<Keep, _, _>("sim.to_mesh", "Frame to Mesh", "A copy of what is seen at one frame, as a mesh that does not change any more: liquids, cloth, points.", to_mesh).menu("Object/Physics");
	debug_assert!(defs::def(DefKind::Physics, "force").is_some());
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn cells_fill_the_box() {
		let seeds: Vec<DVec3> = (0..30).map(|i| DVec3::new(rnd(1, i, 0) as f64, rnd(1, i, 1) as f64, rnd(1, i, 2) as f64)).collect();
		let mut all = 0.0;
		for (i, p) in seeds.iter().enumerate() {
			let mut c = Cell::cube(DVec3::ZERO, DVec3::ONE);
			for q in seeds.iter().enumerate().filter(|x| x.0 != i).map(|x| x.1) {
				let n = (*q - *p).normalize();
				c.cut(n, n.dot((*p + *q) * 0.5));
			}
			let m = c.mesh().unwrap();
			m.check().unwrap();
			let v = volume(&m);
			assert!(v > 0.0);
			all += v;
		}
		assert!((all - 1.0).abs() < 1e-4, "{all}");
	}
}
