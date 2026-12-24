//! The same jobs on every machine, with the same input.
use crate::args::Args;
use anyhow::{Context, Result, bail};
use r3d_core::{Action, Armature, AttrData, Bone, Buf, Document, Domain, FCurve, Id, Interp, Keyframe, Lens, Mesh, Object, PoseBone, RotationMode, Session, World, WorldKind, attr};
use r3d_eval::{EvalScene, Evaluator, Options};
use r3d_geom::prim;
use r3d_render::view::{Input, Look, Orbit, Overlay, Renderer};
use serde_json::{Value as Json, json};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

pub const HELP: &str = "\
r3d bench [options]                 times of 21 jobs on this machine
--jobs a,b         some of the jobs only (r3d bench --list)
--repeat N         runs of every job (5); the middle one counts
--out FILE.md      write the table there as well
--keep FOLDER      keep the files that were written there";

/// Name, and what is done.
const JOBS: [(&str, &str); 21] = [
	("start", "Start without a window, add a cube, quit"),
	("subdivide", "Subdivision surface, 98k quads, 2 levels"),
	("bevel", "Bevel 4,000 cubes, 3 segments"),
	("solidify", "Solidify 500k quads"),
	("boolean", "Boolean difference of two balls, 328k triangles each"),
	("remesh", "Voxel remesh of a ball with bumps, voxel 0.006"),
	("decimate", "Decimate 328k triangles to a tenth"),
	("skin", "Animated armature: 60 bones, 200k vertices, per frame"),
	("skin_card", "The same moved by the graphics card, until it is done"),
	("objects", "10,000 animated objects, per frame"),
	("extrude", "Edit mode: extrude 98k quads as one region"),
	("unwrap", "Smart UV project of 328k triangles"),
	("save", "Save a project with 500k quads"),
	("open", "Open a project with 500k quads"),
	("glb_out", "Write GLB, 500k quads"),
	("glb_in", "Read GLB, 500k quads"),
	("obj_out", "Write OBJ, 500k quads"),
	("obj_in", "Read OBJ, 500k quads"),
	("undo", "Undo and redo an extrusion of 98k quads"),
	("view", "Turn the view round 10 million triangles, 1920 x 1080, per picture"),
	("render", "Path tracing, 1920 x 1080, 256 samples"),
];
const SIZE: [u32; 2] = [1920, 1080];
const SAMPLES: u32 = 256;
const BOUNCES: u32 = 8;

/// A sheet with waves, and texture coordinates.
fn sheet(n: u32) -> Mesh {
	let mut m = prim::grid(10.0, n, n);
	let p: Vec<_> = m.positions.iter().map(|p| p.with_z((p.x * 2.1).sin() * (p.y * 1.7).cos() * 0.4)).collect();
	m.positions = p.into();
	smooth(m)
}
fn smooth(mut m: Mesh) -> Mesh {
	prim::shade(&mut m, true);
	m
}
fn input(name: &str) -> Mesh {
	match name {
		"sheet" => sheet(313),
		"file" => sheet(707),
		"big" => sheet(2237),
		"cube" => {
			let mut m = prim::cube(1.0);
			prim::shade(&mut m, false);
			m
		}
		"cubes" => {
			let c = prim::cube(1.0);
			let at = |i: u32| glam::Vec3::new((i % 20) as f32, (i / 20 % 20) as f32, (i / 400) as f32) * 2.0;
			let p: Vec<_> = (0..4000).flat_map(|i| c.positions.iter().map(move |p| *p + at(i)).collect::<Vec<_>>()).collect();
			let f: Vec<Vec<u32>> = (0..4000).flat_map(|i| (0..c.faces()).map(move |f| (i, f))).map(|(i, f)| c.face_verts(f).iter().map(|v| v + i * c.verts() as u32).collect()).collect();
			let mut m = Mesh::from_faces("cubes", p, &f);
			prim::shade(&mut m, false);
			m
		}
		"ball" => smooth(prim::ico_sphere(1.0, 7)),
		"ball2" => {
			let mut m = prim::ico_sphere(0.8, 7);
			let turn = glam::Quat::from_euler(glam::EulerRot::XYZ, 0.3, 0.5, 0.7);
			m.positions = m.positions.iter().map(|p| turn * *p + glam::Vec3::new(0.61, 0.23, 0.37)).collect::<Vec<_>>().into();
			smooth(m)
		}
		"bumps" => {
			let mut m = prim::ico_sphere(1.0, 7);
			m.positions = m.positions.iter().map(|p| *p * (1.0 + 0.06 * (p.x * 9.0).sin() * (p.y * 11.0).sin() * (p.z * 7.0).cos())).collect::<Vec<_>>().into();
			smooth(m)
		}
		"tube" => {
			// rings of 400 vertices
			let (n, h) = (400u32, 501u32);
			let p = (0..h * n).map(|i| {
				let a = (i % n) as f32 / n as f32 * std::f32::consts::TAU;
				glam::Vec3::new(a.cos() * 2.0, a.sin() * 2.0, (i / n) as f32 / (h - 1) as f32 * 60.0)
			});
			let f: Vec<[u32; 4]> = (0..(h - 1) * n).map(|i| [i, i - i % n + (i + 1) % n, i - i % n + (i + 1) % n + n, i + n]).collect();
			smooth(Mesh::from_faces("tube", p.collect(), &f))
		}
		"floor" => smooth(prim::plane(14.0)),
		"ring" => smooth(prim::torus(0.8, 0.3, 192, 96)),
		"glass" => smooth(prim::uv_sphere(0.9, 192, 96)),
		"gear" => {
			let mut m = prim::gear(24, 1.0, 0.18, 0.35, 0.4, 0.35, 0.0);
			prim::shade(&mut m, false);
			m
		}
		_ => smooth(prim::rounded_box(glam::Vec3::splat(1.4), 0.12, 8)),
	}
}
struct Bench {
	dir: PathBuf,
	repeat: usize,
}
/// Seconds of every run, and the amount that was made.
type Times = (Vec<f64>, u64);

fn at(t: f64) -> Options {
	Options { time: t, render: false, aspect: 16.0 / 9.0, camera: Id::NONE }
}
fn made(s: &EvalScene) -> Result<u64> {
	if let Some(e) = s.errors.first() {
		bail!("{e:?}");
	}
	Ok(s.instances.iter().map(|i| i.mesh.indices.len() as u64).sum())
}
fn put(d: &mut Document, name: &str, m: Mesh) -> Id<Object> {
	let m = d.add(m);
	d.spawn(Object::new(name, Some(m.into())), None)
}
fn session() -> Session {
	Session::new(crate::cli::registry())
}
fn curve(path: String, keys: &[(f64, f64)]) -> FCurve {
	FCurve { path, keys: keys.iter().map(|k| Keyframe::with(k.0, k.1, Interp::Bezier)).collect::<Vec<_>>().into(), ..Default::default() }
}
fn animate(d: &mut Document, o: Id<Object>, curves: Vec<FCurve>) {
	let a = d.add(Action { curves, ..Default::default() });
	d.get_mut(o).unwrap().anim.action = a;
}

impl Bench {
	fn time(&self, mut f: impl FnMut() -> Result<(f64, u64)>) -> Result<Times> {
		let mut l = (Vec::new(), 0);
		for _ in 0..self.repeat {
			let (t, n) = f()?;
			l.0.push(t);
			l.1 = n;
		}
		Ok(l)
	}
	fn modifier(&self, mesh: &str, kind: &str, params: Json, other: Option<&str>) -> Result<Times> {
		let (m, c) = (input(mesh), other.map(input));
		self.time(|| {
			// arrays of their own: nothing is known from the run before
			let own = |m: &Mesh| Mesh { positions: m.positions.to_vec().into(), ..m.clone() };
			let mut s = session();
			if let Some(c) = &c {
				let c = put(&mut s.doc, "Other", own(c));
				s.doc.get_mut(c).unwrap().hide_viewport = true;
			}
			put(&mut s.doc, "Object", own(&m));
			s.run("modifier.add", json!({ "object": "Object", "kind": kind, "params": params }))?;
			let e = Evaluator::new();
			let t = Instant::now();
			let r = e.scene(&s.doc, &at(1.0));
			Ok((t.elapsed().as_secs_f64(), made(&r)?))
		})
	}
	/// Seconds per frame.
	fn play(&self, d: &Document, last: u32) -> Result<Times> {
		let e = Evaluator::new();
		let mut n = made(&e.scene(d, &at(1.0)))?;
		self.time(|| {
			let t = Instant::now();
			for f in 2..=last {
				n = made(&e.scene(d, &at(f as f64)))?;
			}
			Ok((t.elapsed().as_secs_f64() / (last - 1) as f64, n))
		})
	}
	fn skin(&self) -> Result<Times> {
		self.play(&self.rig()?, 100)
	}
	/// As in a window: the pose is worked out here, the vertices and their normals over there.
	fn skin_card(&self) -> Result<Times> {
		let d = self.rig()?;
		let e = Evaluator::new();
		e.card.store(true, std::sync::atomic::Ordering::Relaxed);
		let mut r = Renderer::new(r3d_render::Gpu::shared()?)?;
		let mut v = r.view((64, 64));
		let look = Look::default();
		let mut frame = |f: u32, stamp: u64| -> Result<u64> {
			let s = e.scene(&d, &at(f as f64));
			let lens = Lens { matrix: glam::Mat4::from_translation(glam::Vec3::new(0.0, -200.0, 30.0)) * glam::Mat4::from_rotation_x(1.57), tan: 0.4, near: 0.1, far: 1000.0, ..Default::default() };
			r.draw(&mut v, &Input { scene: &s, stamp, lens, size: (64, 64), look: &look, overlay: &Overlay::default(), edit: None, film: None, hidden: &Default::default(), behind: None })?;
			r.gpu.wait(None)?;
			made(&s)
		};
		let mut stamp = 0;
		let mut n = frame(1, stamp)?;
		self.time(|| {
			let t = Instant::now();
			for f in 2..=100 {
				stamp += 1;
				n = frame(f, stamp)?;
			}
			Ok((t.elapsed().as_secs_f64() / 99.0, n))
		})
	}
	fn rig(&self) -> Result<Document> {
		let mut s = session();
		let bones: Vec<_> = (0..60).map(|i| Bone { name: format!("B{i}"), parent: if i > 0 { format!("B{}", i - 1) } else { String::new() }, connected: i > 0, head: glam::Vec3::Z * i as f32, tail: glam::Vec3::Z * (i + 1) as f32, ..Default::default() }).collect();
		let a = s.doc.add(Armature { bones, ..Default::default() });
		let r = s.doc.spawn(Object::new("Rig", Some(a.into())), None);
		s.doc.get_mut(r).unwrap().pose = (0..60).map(|i| (format!("B{i}"), PoseBone { rotation_mode: RotationMode::Xyz, ..Default::default() })).collect();
		let turn = |i: usize| (i as f64).cos() * 0.1;
		animate(&mut s.doc, r, (0..60).map(|i| curve(format!("pose/B{i}/rotation_euler/0"), &[(1.0, 0.0), (50.0, turn(i)), (100.0, -turn(i))])).collect());
		let mut m = input("tube");
		for i in 0..60 {
			let w: Vec<f32> = m.positions.iter().map(|p| {
				let b = (p.z as usize).min(59);
				let t = p.z - b as f32;
				if i == b { if b < 59 { 1.0 - t } else { 1.0 } } else if i == b + 1 { t } else { 0.0 }
			}).collect();
			m.set_attr(&format!("{}B{i}", attr::GROUP), Domain::Vertex, AttrData::F32(Buf::from(w)));
		}
		put(&mut s.doc, "Tube", m);
		s.run("modifier.add", json!({ "object": "Tube", "kind": "armature", "params": { "object": "objects/Rig" } }))?;
		Ok(s.doc.clone())
	}
	fn objects(&self) -> Result<Times> {
		let mut d = Document::new();
		let m = d.add(input("cube"));
		for i in 0..10_000 {
			let o = d.spawn(Object { location: glam::Vec3::new((i % 100 * 2) as f32, (i / 100 * 2) as f32, 0.0), ..Object::new(&format!("O{i}"), Some(m.into())) }, None);
			animate(&mut d, o, vec![curve("location/2".into(), &[(1.0, 0.0), (24.0, 1.0)])]);
		}
		let (t, n) = self.play(&d, 24)?;
		Ok((t, n / 12))
	}
	/// A mesh in edit mode with everything selected.
	fn editing(&self, name: &str) -> Result<Session> {
		let mut s = session();
		let o = put(&mut s.doc, "Object", input(name));
		s.doc.select_only(&[o]);
		s.run("mode.set", json!({ "mode": "edit" }))?;
		s.run("mesh.select_all", json!({}))?;
		Ok(s)
	}
	fn extrude(&self) -> Result<Times> {
		self.time(|| {
			let mut s = self.editing("sheet")?;
			let e = Evaluator::new();
			e.scene(&s.doc, &at(1.0));
			let t = Instant::now();
			s.run("mesh.extrude", json!({ "translate": [0, 0, 0.5] }))?;
			let r = e.scene(&s.doc, &at(1.0));
			Ok((t.elapsed().as_secs_f64(), made(&r)?))
		})
	}
	fn undo(&self) -> Result<Times> {
		let mut s = self.editing("sheet")?;
		let e = Evaluator::new();
		s.run("mesh.extrude", json!({ "translate": [0, 0, 0.5] }))?;
		e.scene(&s.doc, &at(1.0));
		self.time(|| {
			let t = Instant::now();
			s.undo().context("nothing to undo")?;
			e.scene(&s.doc, &at(1.0));
			s.redo().context("nothing to redo")?;
			let r = e.scene(&s.doc, &at(1.0));
			Ok((t.elapsed().as_secs_f64(), made(&r)?))
		})
	}
	/// The solid view with everything on, waiting for the card after every picture.
	fn view(&self) -> Result<Times> {
		let mut d = Document::new();
		put(&mut d, "Object", input("big"));
		let s = Evaluator::new().scene(&d, &at(1.0));
		let mut r = Renderer::new(r3d_render::Gpu::shared()?)?;
		let size = (SIZE[0], SIZE[1]);
		let mut v = r.view(size);
		let mut eye = Orbit { distance: 14.0, ..Default::default() };
		let (look, over, hidden) = (Look::default(), Overlay::default(), Default::default());
		let n = made(&s)?;
		let mut show = |eye: &Orbit| -> Result<()> {
			r.draw_all(&mut v, &Input { scene: &s, stamp: 1, lens: eye.lens(), size, look: &look, overlay: &over, edit: None, film: None, hidden: &hidden, behind: None })?;
			r.probe(&v, 0, 0, 1, 1, 0).map(drop)
		};
		show(&eye)?;
		self.time(|| {
			let t = Instant::now();
			for _ in 0..60 {
				eye.turn(glam::Vec2::new(0.03, 0.0));
				show(&eye)?;
			}
			Ok((t.elapsed().as_secs_f64() / 60.0, n))
		})
	}
	fn unwrap(&self) -> Result<Times> {
		self.time(|| {
			let mut s = session();
			let o = put(&mut s.doc, "Object", input("bumps"));
			s.doc.select_only(&[o]);
			let t = Instant::now();
			s.run("uv.smart_project", json!({}))?;
			Ok((t.elapsed().as_secs_f64(), 1))
		})
	}
	fn filled(&self) -> Result<Session> {
		let mut s = session();
		put(&mut s.doc, "Object", input("file"));
		Ok(s)
	}
	fn write(&self, name: &str) -> Result<Times> {
		let p = self.dir.join(name);
		let mut s = self.filled()?;
		self.time(|| {
			let t = Instant::now();
			if name.ends_with("r3d") { s.save(&p)? } else { drop(s.run("file.export", json!({ "path": p }))?) }
			Ok((t.elapsed().as_secs_f64(), std::fs::metadata(&p)?.len()))
		})
	}
	fn read(&self, name: &str) -> Result<Times> {
		let p = self.dir.join(name);
		if !p.exists() {
			let mut s = self.filled()?;
			if name.ends_with("r3d") { s.save(&p)? } else { drop(s.run("file.export", json!({ "path": p }))?) }
		}
		self.time(|| {
			let mut s = session();
			let t = Instant::now();
			if name.ends_with("r3d") { s.open(&p)? } else { drop(s.run("file.import", json!({ "path": p }))?) }
			let r = Evaluator::new().scene(&s.doc, &at(1.0));
			Ok((t.elapsed().as_secs_f64(), made(&r)?))
		})
	}
	/// Metal, glass, plastic and matt things under two lamps.
	fn render(&self) -> Result<Times> {
		let item = |name: &str, mesh: &str, smooth: bool, at: [f32; 3], material: Json| json!({ "name": name, "mesh": mesh, "smooth": smooth, "at": at, "material": material });
		let d = json!({
			"world": [0.05, 0.055, 0.065], "lens": 45, "eye": [0, -9, 3.2], "look": [0, 0, 0.7],
			"lights": [
				{ "at": [-4, -3, 5], "to": [0, 0, 0.6], "size": [2.5, 2.5], "power": 500, "color": [1, 0.94, 0.86] },
				{ "at": [5, -1, 3], "to": [0, 0, 0.6], "size": [1.0, 3.0], "power": 220, "color": [0.8, 0.9, 1] },
			],
			"objects": [
				item("Floor", "floor", true, [0.0, 0.0, 0.0], json!({ "Base Color": [0.55, 0.52, 0.48], "Roughness": 0.7 })),
				item("Ring", "ring", true, [-2.6, 0.4, 0.3], json!({ "Base Color": [0.95, 0.72, 0.4], "Metallic": 1, "Roughness": 0.22 })),
				item("Glass", "glass", true, [-0.7, -0.9, 0.9], json!({ "Base Color": [1, 1, 1], "Roughness": 0, "Transmission Weight": 1, "IOR": 1.5 })),
				item("Box", "box", true, [1.2, 0.5, 0.7], json!({ "Base Color": [0.7, 0.09, 0.06], "Roughness": 0.4 })),
				item("Gear", "gear", false, [3.0, -0.5, 0.2], json!({ "Base Color": [0.62, 0.63, 0.66], "Metallic": 1, "Roughness": 0.12 })),
			],
		});
		let mut s = session();
		for o in d["objects"].as_array().unwrap() {
			let (name, mesh) = (o["name"].as_str().unwrap(), o["mesh"].as_str().unwrap());
			let id = put(&mut s.doc, name, input(mesh));
			s.doc.get_mut(id).unwrap().location = serde_json::from_value(o["at"].clone())?;
			s.run("material.new", json!({ "name": name, "objects": [name], "set": o["material"] }))?;
		}
		for l in d["lights"].as_array().unwrap() {
			s.run("object.add_light", json!({ "kind": "area", "location": l["at"], "look_at": l["to"], "size": l["size"], "power": l["power"], "color": l["color"] }))?;
		}
		s.run("object.add_camera", json!({ "location": d["eye"], "look_at": d["look"], "lens": d["lens"] }))?;
		for (k, v) in [("max_bounces", json!(BOUNCES)), ("diffuse_bounces", json!(BOUNCES)), ("glossy_bounces", json!(BOUNCES)), ("transmission_bounces", json!(BOUNCES)), ("clamp_indirect", json!(0)), ("clamp_direct", json!(0)), ("regularize", json!(0)), ("noise_threshold", json!(0)), ("motion_blur", json!(false)), ("denoise", json!(false))] {
			s.run("prop.set", json!({ "path": format!("scene/render/{k}"), "value": v }))?;
		}
		let w = s.doc.add(World { kind: WorldKind::Color, color: serde_json::from_value(d["world"].clone())?, strength: 1.0, ..Default::default() });
		let scene = s.doc.scene;
		s.doc.get_mut(scene).context("no scene")?.world = w;
		let mut shot = || -> Result<(f64, u64)> {
			let t = Instant::now();
			let r = s.run("render.still", json!({ "path": self.dir.join("render.exr"), "width": SIZE[0], "height": SIZE[1], "samples": SAMPLES, "denoise": false }))?;
			if let Some(p) = r["problems"].as_array().and_then(|l| l.first()) {
				bail!("{p}");
			}
			Ok((t.elapsed().as_secs_f64(), 1))
		};
		// once before the clock runs, so that the shaders are ready
		shot()?;
		self.time(shot)
	}
	/// From nothing to nothing.
	fn start(&self, exe: &Path, args: &[&str]) -> Result<Times> {
		self.time(|| {
			let t = Instant::now();
			let o = Command::new(exe).args(args).stdin(Stdio::null()).output().with_context(|| exe.display().to_string())?;
			if !o.status.success() {
				bail!("{}", String::from_utf8_lossy(&o.stderr));
			}
			Ok((t.elapsed().as_secs_f64(), 1))
		})
	}
	fn job(&self, job: &str) -> Result<Times> {
		match job {
			"start" => self.start(&std::env::current_exe()?, &["run", "object.add_mesh", "{}"]),
			"subdivide" => self.modifier("sheet", "subdivision", json!({ "levels": 2 }), None),
			"bevel" => self.modifier("cubes", "bevel", json!({ "width": 0.05, "segments": 3 }), None),
			"solidify" => self.modifier("file", "solidify", json!({ "thickness": 0.02 }), None),
			"boolean" => self.modifier("ball", "boolean", json!({ "object": "objects/Other", "solver": "fast" }), Some("ball2")),
			"remesh" => self.modifier("bumps", "remesh", json!({ "voxel_size": 0.006 }), None),
			"decimate" => self.modifier("bumps", "decimate", json!({ "ratio": 0.1 }), None),
			"skin" => self.skin(),
			"skin_card" => self.skin_card(),
			"objects" => self.objects(),
			"extrude" => self.extrude(),
			"undo" => self.undo(),
			"unwrap" => self.unwrap(),
			"view" => self.view(),
			"render" => self.render(),
			"save" => self.write("file.r3d"),
			"open" => self.read("file.r3d"),
			"glb_out" => self.write("file.glb"),
			"glb_in" => self.read("file.glb"),
			"obj_out" => self.write("file.obj"),
			_ => self.read("file.obj"),
		}
	}
}

fn middle(l: &[f64]) -> f64 {
	let mut l = l.to_vec();
	l.sort_by(f64::total_cmp);
	l.get(l.len() / 2).copied().unwrap_or(f64::NAN)
}
fn seconds(t: f64) -> String {
	match t {
		t if t >= 9.95 => format!("{t:.1} s"),
		t if t >= 0.995 => format!("{t:.2} s"),
		t if t >= 0.00995 => format!("{:.0} ms", t * 1e3),
		t => format!("{:.2} ms", t * 1e3),
	}
}
pub fn run(a: &[String]) -> Result<()> {
	let a = Args::new(a, &["list"]);
	if a.fixed.first().is_some_and(|f| f == "help") {
		println!("{HELP}");
		return Ok(());
	}
	if a.has("list") {
		JOBS.iter().for_each(|j| println!("{:10} {}", j.0, j.1));
		return Ok(());
	}
	a.only(&["list", "jobs", "repeat", "out", "keep"])?;
	let pick: Option<Vec<&str>> = a.get("jobs").map(|l| l.split(',').map(str::trim).collect());
	if let Some(x) = pick.iter().flatten().find(|x| !JOBS.iter().any(|j| j.0 == **x)) {
		bail!("no job '{x}'; r3d bench --list shows them");
	}
	let keep = a.get("keep").map(PathBuf::from);
	let dir = keep.clone().unwrap_or_else(|| std::env::temp_dir().join(format!("r3d-bench-{}", std::process::id())));
	std::fs::create_dir_all(&dir)?;
	let dir = std::path::absolute(dir)?;
	let b = Bench { dir: dir.clone(), repeat: a.number("repeat")?.unwrap_or(5usize).max(1) };
	let r = all(&b, pick.as_deref());
	if keep.is_none() {
		let _ = std::fs::remove_dir_all(&dir);
	}
	let t = r?;
	if let Some(p) = a.get("out") {
		std::fs::write(p, t).with_context(|| p.to_string())?;
	}
	Ok(())
}
fn all(b: &Bench, pick: Option<&[&str]>) -> Result<String> {
	let mut table = "| Job | Time |\n|---|---|\n".to_string();
	print!("{table}");
	for (id, what) in JOBS.iter().filter(|j| pick.is_none_or(|p| p.contains(&j.0))) {
		let (times, _) = b.job(id).with_context(|| id.to_string())?;
		let line = format!("| {what} | {} |", seconds(middle(&times)));
		println!("{line}");
		writeln!(table, "{line}")?;
	}
	Ok(table)
}
