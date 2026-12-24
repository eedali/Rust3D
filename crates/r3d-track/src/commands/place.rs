//! What was found, as things of the scene.
use super::solving::glass;
use super::*;
use glam::{DVec2, Mat3, Mat4, Vec3};
use r3d_core::data::mat_euler;
use r3d_core::{Value, Interp, Keyframe, Mesh, Mode, Object, RotationMode, SensorFit};
use r3d_video::{Options, Reader, Writer};
use rayon::prelude::*;

#[derive(Deserialize, JsonSchema)]
#[serde(default)]
struct ToScene {
	/// Name of the film among the images; default: the one that is tracked, or the only one
	clip: String,
	/// Name of the camera object; one of this name that is there is used again. Default: that of the film with "Camera"
	camera: String,
	/// The camera stands still and this object moves instead: for films of a thing that turns or is carried. It is made when it does not exist
	object: String,
	/// Show the film behind the scene when looking through the camera
	background: bool,
	/// A mesh whose points are the tracked ones, to build on
	points: bool,
	/// Tracks that get an empty at their place; * and ? stand for anything
	empties: Vec<String>,
	/// Give the scene the size, the pictures per second and the frames of the film
	match_scene: bool,
	/// Put the render over the film in the compositor: transparent world, film as it is, no change of its colours
	compose: bool,
}
impl Default for ToScene {
	fn default() -> Self {
		ToScene { clip: String::new(), camera: String::new(), object: String::new(), background: true, points: true, empties: Vec::new(), match_scene: true, compose: false }
	}
}
/// Location and rotation of an object at these frames, straight on in between. The rotation goes the short way round.
fn key(d: &mut Document, o: Id<Object>, l: &[(f64, Mat4)]) {
	let mode = RotationMode::Xyz;
	let mut rows: Vec<(f64, [f64; 6])> = Vec::with_capacity(l.len());
	let near = |x: f32, last: f64| { let t = std::f64::consts::TAU; let x = x as f64; x + ((last - x) / t).round() * t };
	for (f, m) in l {
		let e = mat_euler(Mat3::from_mat4(*m), mode);
		let p = m.w_axis;
		let e = match rows.last() {
			None => [e.x as f64, e.y as f64, e.z as f64],
			Some((_, q)) => {
				// two sets of angles mean the same turn: the nearer one goes on without a jump
				let pi = std::f32::consts::PI;
				[e, Vec3::new(e.x + pi, pi - e.y, e.z + pi)].map(|e| [near(e.x, q[3]), near(e.y, q[4]), near(e.z, q[5])]).into_iter().min_by(|a, b| { let d = |a: &[f64; 3]| (0..3).map(|i| (a[i] - q[3 + i]).abs()).sum::<f64>(); d(a).total_cmp(&d(b)) }).unwrap()
			}
		};
		rows.push((*f, [p.x as f64, p.y as f64, p.z as f64, e[0], e[1], e[2]]));
	}
	for (i, path) in ["location/0", "location/1", "location/2", "rotation_euler/0", "rotation_euler/1", "rotation_euler/2"].iter().enumerate() {
		r3d_2d::keys::put(d, o, path, rows.iter().map(|r| Keyframe::with(r.0, r.1[i], Interp::Linear)).collect());
	}
	let ob = d.objects.get_mut(o).unwrap();
	ob.rotation_mode = mode;
	let r = rows[0].1.map(|x| x as f32);
	(ob.location, ob.rotation_euler) = (Vec3::new(r[0], r[1], r[2]), Vec3::new(r[3], r[4], r[5]));
}
fn to_scene_cmd(s: &mut Session, a: ToScene) -> Result<Json> {
	let id = film(&s.doc, &a.clip)?;
	let i = s.doc.get(id).unwrap().clone();
	let t = &i.tracking;
	if !t.solved || t.cameras.is_empty() {
		bail!("the camera of '{}' is not known yet; track.auto or track.solve finds it", i.name);
	}
	let stem = std::path::Path::new(&i.name).file_stem().map_or(i.name.clone(), |n| n.to_string_lossy().into_owned());
	let mut made = Vec::new();
	// ---- the lens
	let (w, h) = (i.width.max(1) as f32, i.height.max(1) as f32);
	let name = if a.camera.is_empty() { format!("{stem} Camera") } else { a.camera.clone() };
	let data = |c: &mut Camera| {
		(c.lens, c.sensor_width, c.sensor_height, c.sensor_fit) = (t.lens, t.sensor_width, t.sensor_width * h / w, SensorFit::Horizontal);
		c.shift = -t.center;
		if a.background {
			(c.background_image, c.background_alpha) = (id, 1.0);
		}
	};
	let cam = match s.doc.objects.find(&name) {
		Some(o) => {
			let c = s.doc.objects.get(o).unwrap().data_id::<Camera>().ok_or_else(|| anyhow!("'{name}' is there and no camera; give another name with `camera`"))?;
			data(s.doc.get_mut(c).unwrap());
			o
		}
		None => {
			let mut c = Camera { name: name.clone(), ..Default::default() };
			data(&mut c);
			let c = s.doc.add(c);
			s.doc.spawn(Object::new(&name, Some(c.into())), None)
		}
	};
	s.doc.active_scene_mut().camera = cam;
	made.push(name.clone());
	// ---- who moves
	let world: Vec<(f64, Mat4)> = t.cameras.iter().map(|c| (to_scene(&i, c.frame) as f64, c.matrix)).collect();
	let mut parent = Id::NONE;
	if a.object.is_empty() {
		key(&mut s.doc, cam, &world);
	} else {
		let still = world[0].1;
		let o = match s.doc.objects.find(&a.object) {
			Some(o) if o == cam => bail!("the camera cannot be the thing that moves before it"),
			Some(o) => o,
			None => s.doc.spawn(Object::new(&a.object, None), None),
		};
		if let Some(r) = s.doc.anim_mut(cam.into()) {
			r.action = Id::NONE;
		}
		s.doc.objects.get_mut(cam).unwrap().set_basis(still);
		let l: Vec<(f64, Mat4)> = world.iter().map(|(f, m)| (*f, still * m.inverse())).collect();
		key(&mut s.doc, o, &l);
		parent = o;
		made.push(a.object.clone());
	}
	// what hangs on the thing that moves must not have that thing hanging on itself
	let mut above = Vec::new();
	let mut at = parent;
	while let Some(o) = s.doc.objects.get(at).filter(|_| !above.contains(&at)) {
		above.push(at);
		at = o.parent;
	}
	let free = |o: Id<Object>, n: &str| if above.contains(&o) { Err(anyhow!("'{n}' is made of the points of the film and cannot be, or carry, the thing that moves; give another name with `object`")) } else { Ok(()) };
	// ---- points
	let known: Vec<&Track> = t.tracks.iter().filter(|t| t.solved).collect();
	if a.points && !known.is_empty() {
		let n = format!("{stem} Points");
		let m = Mesh { name: n.clone(), positions: known.iter().map(|t| t.place).collect::<Vec<_>>().into(), face_offsets: vec![0].into(), ..Default::default() };
		match s.doc.objects.find(&n).and_then(|o| Some((o, s.doc.objects.get(o)?.data_id::<Mesh>()?))) {
			Some((o, d)) => {
				free(o, &n)?;
				s.doc.get_mut(d).unwrap().positions = m.positions;
				s.doc.objects.get_mut(o).unwrap().parent = parent;
			}
			None => {
				let m = s.doc.add(m);
				s.doc.spawn(Object { parent, ..Object::new(&n, Some(m.into())) }, None);
			}
		}
		made.push(n);
	}
	for p in &a.empties {
		let k = made.len();
		for t in known.iter().filter(|t| wild(p, &t.name)) {
			match s.doc.objects.find(&t.name).filter(|o| s.doc.objects.get(*o).unwrap().data.is_none()) {
				Some(o) => {
					free(o, &t.name)?;
					let o = s.doc.objects.get_mut(o).unwrap();
					(o.location, o.parent) = (t.place, parent);
				}
				None => {
					s.doc.spawn(Object { location: t.place, parent, empty_size: 0.1, ..Object::new(&t.name, None) }, None);
				}
			}
			made.push(t.name.clone());
		}
		if made.len() == k {
			bail!("no track '{p}' whose place is known");
		}
	}
	// ---- the scene
	if a.match_scene {
		let fps = Clip::of(&s.doc, &i).ok().and_then(|c| c.fps);
		let sc = s.doc.active_scene_mut();
		(sc.render.width, sc.render.height, sc.render.scale) = (i.width, i.height, 100);
		(sc.frame_start, sc.frame_end) = (to_scene(&i, 1), to_scene(&i, i.frame_count.max(1)));
		sc.fps = fps.filter(|f| *f > 0.0).unwrap_or(sc.fps);
	}
	if a.compose {
		s.quiet("comp.setup", json!({}))?;
		s.quiet("node.build", json!({ "tree": "scene", "nodes": { "Film": ["image", { "image": i.name }], "Over Film": ["alpha_over", { "Background": "@Film.Image", "Foreground": "@Render Layers.Image" }], "Composite": { "set": { "Image": "@Over Film.Image" } } } }))?;
		let sc = s.doc.active_scene_mut();
		sc.render.transparent = true;
		sc.grade.view = r3d_core::ViewTransform::Standard;
	}
	s.doc.select_only(&[if parent == Id::NONE { cam } else { parent }]);
	s.mode = Mode::Object;
	let f = s.doc.active_scene().frame;
	s.go_to_frame(f);
	let mut j = json!({ "camera": name, "made": made, "keys": world.len() });
	if t.distortion != Vec3::ZERO {
		j["note"] = json!("the lens of the film bends lines and the camera of the scene does not; track.undistort makes a film without it");
	}
	Ok(j)
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct ToCompositor {
	/// Name of the film among the images; default: the one that is tracked, or the only one
	clip: String,
	/// Names of tracks, * and ? stand for anything; empty = the selected ones, or all when none is selected. Their order is that of the outputs Point 1 to Point 4
	tracks: Vec<String>,
	/// A Track Motion node of the compositor that gets them. Default: a new one behind the film
	node: String,
}
/// The ways of tracked points become those of a Track Motion node: it holds the film still or moves other pictures along.
fn to_compositor(s: &mut Session, a: ToCompositor) -> Result<Json> {
	let id = film(&s.doc, &a.clip)?;
	let i = s.doc.get(id).unwrap().clone();
	let which = Which { clip: a.clip.clone(), tracks: a.tracks.clone() };
	let mut l = which.find(&i.tracking)?;
	if !a.tracks.is_empty() {
		// as they were named: corners have an order
		l.sort_by_key(|t| a.tracks.iter().position(|n| wild(n, &i.tracking.tracks[*t].name)));
	}
	let l: Vec<&r3d_core::Track> = l.iter().map(|t| &i.tracking.tracks[*t]).filter(|t| t.span().is_some()).collect();
	let (Some(from), Some(to)) = (l.iter().filter_map(|t| t.span()).map(|s| s.0).min(), l.iter().filter_map(|t| t.span()).map(|s| s.1).max()) else { bail!("no point of this film has been followed yet: track.auto, or track.add and track.follow") };
	let row = |f: i32| l.iter().map(|t| t.at(f).map_or(Value::None, |m| Value::Vec2(m.at))).collect::<Vec<_>>();
	let seen = |f: i32| l.iter().filter(|t| t.at(f).is_some()).count();
	// measured from the picture that shows most of them
	let start = (from..=to).rev().max_by_key(|f| seen(*f)).unwrap();
	let marks: Vec<Value> = (from..=to).filter(|f| seen(*f) > 0).map(|f| Value::List([Value::Int(to_scene(&i, f) as i64)].into_iter().chain(row(f)).collect())).collect();
	let name = if a.node.is_empty() {
		s.quiet("comp.setup", json!({}))?;
		let made = s.quiet("node.build", json!({ "tree": "scene", "nodes": { "Tracked Film": ["image", { "image": i.name }], "Track Motion": ["motion_track", { "Image": "@Tracked Film.Image" }] } }))?;
		made["nodes"]["Track Motion"].as_str().unwrap_or("Track Motion").to_string()
	} else {
		a.node
	};
	let n = marks.len();
	r3d_nodes::commands::edit(s, "scene", |_, t| {
		let id = t.find(&name).filter(|n| n.kind == "motion_track").with_context(|| format!("'{name}' is no Track Motion node of the compositor"))?.id;
		t.node_mut(id).context("the node is gone")?.params.extend([("marks".to_string(), Value::List(marks)), ("points".into(), Value::List(row(start))), ("start".into(), Value::Int(to_scene(&i, start) as i64))]);
		Ok(())
	})?;
	Ok(json!({ "node": name, "tracks": l.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), "start": to_scene(&i, start), "frames": n }))
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Undistort {
	/// Name of the film among the images; default: the one that is tracked, or the only one
	clip: String,
	/// The new film, .mp4; default: beside the old one with "straight" in its name
	path: String,
	/// 1 to 100; default 95
	quality: Option<u32>,
}
/// A picture between pixels (Catmull-Rom).
fn sample(px: &[u8], w: usize, h: usize, x: f64, y: f64) -> [u8; 3] {
	let (ix, iy) = (x.floor(), y.floor());
	let k = |t: f32| [((-0.5 * t + 1.0) * t - 0.5) * t, (1.5 * t - 2.5) * t * t + 1.0, ((-1.5 * t + 2.0) * t + 0.5) * t, (0.5 * t - 0.5) * t * t];
	let (kx, ky) = (k((x - ix) as f32), k((y - iy) as f32));
	let mut o = [0.0f32; 3];
	for (j, wy) in ky.iter().enumerate() {
		let r = (iy as i64 + j as i64 - 1).clamp(0, h as i64 - 1) as usize * w;
		for (i, wx) in kx.iter().enumerate() {
			let c = (r + (ix as i64 + i as i64 - 1).clamp(0, w as i64 - 1) as usize) * 3;
			(0..3).for_each(|n| o[n] += px[c + n] as f32 * wx * wy);
		}
	}
	o.map(|v| (v + 0.5).clamp(0.0, 255.0) as u8)
}
fn undistort(s: &mut Session, a: Undistort) -> Result<Json> {
	let id = film(&s.doc, &a.clip)?;
	let i = s.doc.get(id).unwrap().clone();
	let clip = Clip::of(&s.doc, &i)?;
	if !clip.film {
		bail!("this works on films, not on numbered pictures");
	}
	if i.tracking.distortion == Vec3::ZERO {
		bail!("the lens of '{}' bends nothing as far as is known; track.solve with \"distortion\": true finds out", i.name);
	}
	let path = if a.path.is_empty() { clip.path.with_file_name(format!("{} straight.mp4", clip.path.file_stem().unwrap_or_default().to_string_lossy())) } else { s.abs_path(&a.path) };
	if path == clip.path {
		bail!("the new film cannot take the place of the old one");
	}
	let (w, h) = (clip.w, clip.h);
	let g = glass(&i.tracking, Vec2::new(w as f32, h as f32));
	let mut r = Reader::open(&clip.path)?;
	let mut out = Writer::create(&path, w, h, clip.fps.unwrap_or(25.0), &Options { quality: a.quality.unwrap_or(95).clamp(1, 100), ..Default::default() })?;
	let mut n = 0;
	while let Some((_, px)) = r.next()? {
		let mut to = vec![0u8; w * h * 3];
		to.par_chunks_mut(w * 3).enumerate().for_each(|(y, row)| {
			for (x, o) in row.as_chunks_mut::<3>().0.iter_mut().enumerate() {
				let p = g.pixel((DVec2::new(x as f64 + 0.5, y as f64 + 0.5) - g.c) / g.f) - 0.5;
				*o = sample(&px, w, h, p.x, p.y);
			}
		});
		out.frame(&to)?;
		n += 1;
		if !progress::tell(n as f64 / clip.count.max(1) as f64) {
			drop(out);
			std::fs::remove_file(&path).ok();
			bail!("stopped");
		}
	}
	out.finish()?;
	// ---- the same tracks where they are now
	let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
	let mut new = Image { name, path: path.to_string_lossy().replace('\\', "/"), ..i.clone() };
	new.anim = Default::default();
	let z = Vec2::new(w as f32, h as f32);
	for t in new.tracking.tracks.iter_mut() {
		for m in t.markers.iter_mut() {
			let p = DVec2::new(m.at.x as f64, 1.0 - m.at.y as f64) * z.as_dvec2();
			let q = g.direction(p) * g.f + g.c;
			m.at = Vec2::new((q.x / w as f64) as f32, (1.0 - q.y / h as f64) as f32);
		}
	}
	new.tracking.distortion = Vec3::ZERO;
	let id = s.doc.add(new);
	Ok(json!({ "clip": s.doc.get(id).unwrap().name, "path": path.to_string_lossy(), "frames": n }))
}
pub fn register(r: &mut Registry) {
	r.add::<ToScene, _, _>("track.to_scene", "Set Up Scene", "Bring the camera of a solved film into the scene, with the film behind it and the tracked points as a mesh. Things put into the scene then stay in their place in the film.", to_scene_cmd).menu("Track");
	r.add::<ToCompositor, _, _>("track.to_compositor", "Tracks to Compositor", "Hand the ways of tracked points to a Track Motion node of the compositor: it holds the film still, or moves and pins other pictures to it.", to_compositor).menu("Track");
	r.add::<Undistort, _, _>("track.undistort", "Straighten Film", "Write a film without the bending of its lens and open it, tracks and camera included.", undistort).menu("Track").slow();
}
