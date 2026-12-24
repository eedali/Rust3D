//! Volumes in OpenVDB files: written and read back, and files that the library of the format wrote.
use glam::{Mat4, UVec3, Vec3};
use r3d_core::{Grid, Registry, SequenceMode, Session, Volume};
use r3d_eval::{Evaluator, Options};
use r3d_io::vdb::{self, MOST, Settings};
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;

fn session() -> Session {
	r3d_geom::init();
	r3d_io::init();
	let mut r = Registry::default();
	r3d_core::commands::register(&mut r);
	r3d_geom::register(&mut r);
	r3d_io::register(&mut r);
	Session::new(Arc::new(r))
}
fn file(name: &str) -> PathBuf {
	let d = std::env::temp_dir().join(format!("r3d-vdb-{}", std::process::id()));
	std::fs::create_dir_all(&d).unwrap();
	d.join(name)
}
/// A ball of smoke in a box, `c` numbers per cell.
fn puff(d: UVec3, c: u32, transform: Mat4) -> Grid {
	let data: Vec<f32> = (0..d.z).flat_map(|z| (0..d.y).flat_map(move |y| (0..d.x).flat_map(move |x| (0..c).map(move |k| {
		let q = (Vec3::new(x as f32, y as f32, z as f32) + 0.5) / d.as_vec3() * 2.0 - 1.0;
		(1.0 - q.length()).max(0.0) * (1.0 + k as f32 + (x * 7 + y * 3 + z) as f32 * 0.01)
	})))).collect();
	Grid { dims: d, channels: c, data: data.into(), transform }
}
/// Value of the cell at a place, 0 outside.
fn at(g: &Grid, p: Vec3) -> [f32; 3] {
	let q = g.transform.inverse().transform_point3(p).floor();
	if q.cmplt(Vec3::ZERO).any() || q.cmpge(g.dims.as_vec3()).any() {
		return [0.0; 3];
	}
	let (q, c) = (q.as_uvec3(), g.channels as usize);
	let k = ((q.z * g.dims.y + q.y) * g.dims.x + q.x) as usize * c;
	[0, 1, 2].map(|i| if i < c { g.data[k + i] } else { 0.0 })
}
fn alike(a: &Grid, b: &Grid, off: f32) {
	for z in 0..a.dims.z {
		for y in 0..a.dims.y {
			for x in 0..a.dims.x {
				let p = a.transform.transform_point3(Vec3::new(x as f32, y as f32, z as f32) + 0.5);
				let (u, v) = (at(a, p), at(b, p));
				assert!((0..3).all(|k| (u[k] - v[k]).abs() <= off), "{x} {y} {z}: {u:?} {v:?}");
			}
		}
	}
}

#[test]
fn round_trip() {
	let to = Mat4::from_translation(Vec3::new(3.0, -40.0, 0.7)) * Mat4::from_rotation_x(0.4) * Mat4::from_scale(Vec3::new(0.1, 0.2, 0.15));
	let (a, b) = (puff(UVec3::new(37, 21, 150), 1, to), puff(UVec3::new(9, 30, 12), 3, Mat4::from_scale(Vec3::splat(0.5))));
	// a flat block is kept as one value; a distance keeps its value around it
	let mut c = a.clone();
	c.data.make_mut().fill(2.5);
	let mut d = puff(UVec3::splat(24), 1, Mat4::from_scale(Vec3::splat(0.1)));
	d.data.make_mut().iter_mut().for_each(|v| *v = 0.3 - v.min(0.6));
	for (half, zip) in [(false, true), (false, false), (true, true), (true, false)] {
		let f = vdb::write(&[("density", &a), ("velocity", &b), ("block", &c), ("surface", &d)], &Settings { half, zip }).unwrap();
		let (l, notes) = vdb::read(&f, MOST).unwrap();
		assert!(notes.is_empty(), "{notes:?}");
		let of = |n: &str| l.iter().find(|l| l.name == n).unwrap();
		let off = if half { 2e-3 } else { 0.0 };
		alike(&a, &of("density").grid, off);
		alike(&b, &of("velocity").grid, off * 3.0);
		alike(&c, &of("block").grid, off);
		assert_eq!((of("density").class.as_str(), of("surface").class.as_str(), of("surface").back), ("fog volume", "level set", 0.3));
	}
	// too many cells: coarser, with the same whole
	let f = vdb::write(&[("density", &a)], &Settings { half: false, zip: true }).unwrap();
	let sum = |g: &Grid| g.data.iter().map(|v| *v as f64).sum::<f64>() * g.transform.determinant() as f64;
	for most in [30_000.0, 2_000.0, 150.0, 4.0] {
		let (l, notes) = vdb::read(&f, most).unwrap();
		assert!(l[0].grid.data.len() as f64 <= most && notes.len() == 1, "{notes:?}");
		assert!((sum(&l[0].grid) / sum(&a) - 1.0).abs() < 1e-4, "{most}: {} {}", sum(&l[0].grid), sum(&a));
	}
	// broken files are refused, whatever is missing or wrong
	for n in (0..f.len()).step_by(997) {
		assert!(vdb::read(&f[..n], MOST).is_err());
		let mut g = f.clone();
		g[n] ^= 0x55;
		let _ = vdb::read(&g, 1e6);
	}
}

/// A file with every kind of grid, written by OpenVDB itself (tools/blend_vdb.py).
#[test]
fn from_openvdb() {
	let d = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/grids");
	let j: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(format!("{d}.json")).unwrap()).unwrap();
	let (l, notes) = vdb::read(&std::fs::read(format!("{d}.vdb")).unwrap(), MOST).unwrap();
	assert_eq!(notes, ["grid 'points' was left out: it has values of the kind ptdataidx32"]);
	assert_eq!(l.len(), j.as_object().unwrap().len());
	for l in &l {
		let j = &j[&l.name];
		place(&l.name, j, l);
		let (n, c) = (l.grid.dims, l.grid.channels);
		let (mut sum, mut weighed, mut i) = (0.0, 0.0, 0u64);
		for x in 0..n.x {
			for y in 0..n.y {
				for z in 0..n.z {
					for k in 0..c {
						let v = l.grid.data[(((z * n.y + y) * n.x + x) * c + k) as usize] as f64;
						(sum, weighed, i) = (sum + v, weighed + v * (i % 97 + 1) as f64, i + 1);
					}
				}
			}
		}
		for (a, b) in [(sum, &j["sum"]), (weighed, &j["weighed"])] {
			let b = b.as_f64().unwrap();
			assert!((a - b).abs() <= 1e-9 * (weighed.abs() + b.abs()), "{}: {a} {b}", l.name);
		}
	}
}

#[test]
fn as_objects() {
	let mut s = session();
	// two objects that share a volume, one of them moved
	let mut v = Volume { name: "Smoke".into(), ..Default::default() };
	v.grids.insert("density".into(), puff(UVec3::splat(16), 1, Mat4::from_scale(Vec3::splat(0.25))));
	let v = s.doc.add(v);
	for (n, x) in [("A", 0.0), ("B", 10.0)] {
		let mut o = r3d_core::Object::new(n, Some(v.into()));
		o.location.x = x;
		s.doc.spawn(o, None);
	}
	let p = file("both.vdb");
	let r = s.run("file.export", json!({ "path": p, "half": false })).unwrap();
	assert_eq!(r["grids"], json!(["density", "B_density"]));
	let mut t = session();
	let r = t.run("file.import", json!({ "path": p })).unwrap();
	assert!(r["notes"][1].as_str().unwrap().starts_with("grid 'B_density': "), "{r}");
	let show = |s: &Session, f: f64| Evaluator::new().scene(&s.doc, &Options { time: f, render: true, aspect: 1.0, camera: Default::default() });
	let e = show(&t, 1.0);
	assert_eq!(e.instances.len(), 1);
	let g = &e.instances[0].volume.as_ref().unwrap().grids;
	alike(&puff(UVec3::splat(16), 1, Mat4::from_translation(Vec3::X * 10.0) * Mat4::from_scale(Vec3::splat(0.25))), &g["B_density"], 0.0);
	// the box round it reaches from one to the other
	let (lo, hi) = e.instances[0].mesh.bounds;
	assert!(lo.x < 1.0 && hi.x > 12.0);

	// ---- a sequence: the smoke gets thicker from frame 3 to 6
	for n in 3..7 {
		let mut g = puff(UVec3::splat(4), 1, Mat4::IDENTITY);
		g.data.make_mut().fill(n as f32);
		std::fs::write(file(&format!("puff_{n:04}.vdb")), vdb::write(&[("density", &g)], &Settings { half: false, zip: true }).unwrap()).unwrap();
	}
	let mut t = session();
	let r = t.run("file.import", json!({ "path": file("puff_0004.vdb") })).unwrap();
	assert!(r["notes"][0].as_str().unwrap().starts_with("sequence of 4 files, 3 to 6"), "{r}");
	let seen = |s: &Session, f: f64| show(s, f).instances.first().and_then(|i| i.volume.as_ref()?.grids.get("density").map(|g| g.data[0])).unwrap_or(0.0);
	let row = |s: &Session| (-3..12).map(|f| seen(s, f as f64) as i32).collect::<Vec<_>>();
	assert_eq!(row(&t), [0, 0, 0, 0, 3, 4, 5, 6, 0, 0, 0, 0, 0, 0, 0]);
	let id = t.doc.volumes.iter().next().unwrap().0;
	for (m, want) in [(SequenceMode::Extend, [3, 3, 3, 3, 3, 4, 5, 6, 6, 6, 6, 6, 6, 6, 6]), (SequenceMode::Repeat, [3, 4, 5, 6, 3, 4, 5, 6, 3, 4, 5, 6, 3, 4, 5]), (SequenceMode::PingPong, [5, 6, 5, 4, 3, 4, 5, 6, 5, 4, 3, 4, 5, 6, 5])] {
		t.doc.volumes.get_mut(id).unwrap().sequence_mode = m;
		assert_eq!(row(&t), want, "{m:?}");
	}
	// ---- out again, one file per frame
	t.doc.volumes.get_mut(id).unwrap().sequence_mode = SequenceMode::Clip;
	(t.doc.active_scene_mut().frame_start, t.doc.active_scene_mut().frame_end) = (2, 5);
	let r = t.run("file.export", json!({ "path": file("again.###.vdb") })).unwrap();
	assert_eq!(r["files"], 4);
	let (l, _) = vdb::read(&std::fs::read(file("again.004.vdb")).unwrap(), MOST).unwrap();
	assert_eq!(l[0].grid.data[0], 6.0);
	let mut u = session();
	assert_eq!(u.run("file.import", json!({ "path": file("again.###.vdb") })).unwrap()["count"], 1);
	assert_eq!(seen(&u, 1.0), 4.0);
	assert!(u.run("file.import", json!({ "path": file("none.###.vdb") })).is_err());
	// ---- geometry nodes read the same file
	let g = r3d_geonodes::nodes::load("vdb", p.to_str().unwrap()).unwrap();
	assert_eq!(g.volume.unwrap().grids.len(), 2);
	std::fs::remove_dir_all(file("x").parent().unwrap()).unwrap();
}

/// `lo`, `dims`, `frame` as the library tells them.
fn place(name: &str, j: &serde_json::Value, l: &vdb::Layer) {
	let v3 = |v: &serde_json::Value| Vec3::from_array([0, 1, 2].map(|k| v[k].as_f64().unwrap() as f32));
	let f: Vec<Vec3> = (0..4).map(|k| v3(&j["frame"][k])).collect();
	assert_eq!(l.grid.dims.as_vec3(), v3(&j["dims"]), "{name}");
	assert_eq!(l.class, j["cls"].as_str().unwrap(), "{name}");
	// the middle of a cell lies where the voxel is
	for p in [Vec3::ZERO, Vec3::new(3.0, 1.0, 2.0)] {
		let q = v3(&j["lo"]) + p;
		let want = f[0] + (f[1] - f[0]) * q.x + (f[2] - f[0]) * q.y + (f[3] - f[0]) * q.z;
		assert!(l.grid.transform.transform_point3(p + 0.5).distance(want) < 1e-4 * (1.0 + want.length()), "{name}");
	}
}
/// Numbers with x slowest.
fn compare(name: &str, j: &serde_json::Value, l: &vdb::Layer, want: &[f32]) {
	place(name, j, l);
	let n = l.grid.dims.to_array();
	let c = l.grid.channels as usize;
	let mut worst = 0.0f32;
	for x in 0..n[0] {
		for y in 0..n[1] {
			for z in 0..n[2] {
				let (a, b) = (((z * n[1] + y) * n[0] + x) as usize * c, ((x * n[1] + y) * n[2] + z) as usize * c);
				for k in 0..c {
					worst = worst.max((l.grid.data[a + k] - want[b + k]).abs());
				}
			}
		}
	}
	assert!(worst == 0.0, "{name}: {worst}");
}
/// A folder that tools/blend_vdb.py filled: `R3D_VDB=folder cargo test -p r3d-io --test vdb -- --ignored folder`
#[test]
#[ignore]
fn folder() {
	let d = std::path::PathBuf::from(std::env::var("R3D_VDB").unwrap());
	for f in std::fs::read_dir(&d).unwrap().flatten().map(|f| f.path()).filter(|p| p.extension().is_some_and(|e| e == "vdb")) {
		let stem = f.file_stem().unwrap().to_string_lossy().into_owned();
		let Ok(j) = std::fs::read_to_string(d.join(format!("{stem}.json"))) else { continue };
		let j: serde_json::Value = serde_json::from_str(&j).unwrap();
		let (l, notes) = vdb::read(&std::fs::read(&f).unwrap(), MOST).unwrap();
		println!("{stem}: {} grids, {notes:?}", l.len());
		for (n, j) in j.as_object().unwrap() {
			let b: Vec<f32> = std::fs::read(d.join(format!("{stem}.{n}.f32"))).unwrap().as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
			compare(&format!("{stem}/{n}"), j, l.iter().find(|l| l.name == *n).unwrap_or_else(|| panic!("{stem}: no {n}")), &b);
		}
	}
}
/// Volume objects of a .blend: a file, a packed file, sequences.
#[test]
#[ignore]
fn folder_blend() {
	let mut s = session();
	let r = s.run("file.import", json!({ "path": format!("{}/volumes.blend", std::env::var("R3D_VDB").unwrap()) })).unwrap();
	println!("{r}");
	let of = |n: &str| s.doc.find::<Volume>(n).and_then(|v| s.doc.volumes.get(v)).unwrap().clone();
	assert_eq!((of("Smoke").grids.len(), of("Smoke").step_size, of("Smoke").materials.len()), (4, 0.05, 1));
	assert_eq!(of("Packed").grids["one"].data[..], [7.5]);
	for (n, want) in [("CLIP", [0, 0, 0, 0, 0, 0, 3, 4, 5, 6, 7, 0]), ("EXTEND", [3, 3, 3, 3, 3, 3, 3, 3, 4, 5, 6, 7]), ("REPEAT", [5, 6, 7, 3, 4, 5, 6, 7, 3, 4, 5, 6]), ("PING_PONG", [4, 3, 4, 5, 6, 7, 6, 5, 4, 3, 4, 5])] {
		let got: Vec<i32> = (-4..8).map(|f| {
			let e = Evaluator::new().scene(&s.doc, &Options { time: f as f64, render: true, aspect: 1.0, camera: Default::default() });
			let i = e.instances.iter().find(|i| s.doc.objects.get(i.object).unwrap().name == n);
			i.map_or(0, |i| i.volume.as_ref().unwrap().grids["density"].data[0] as i32)
		}).collect();
		assert_eq!(got, want, "{n}");
	}
}
/// The same way back: writes `ours_*.vdb` into the folder.
#[test]
#[ignore]
fn folder_out() {
	let d = std::path::PathBuf::from(std::env::var("R3D_VDB").unwrap());
	for n in ["smoke", "ball", "tiles"] {
		let (l, _) = vdb::read(&std::fs::read(d.join(format!("{n}.vdb"))).unwrap(), MOST).unwrap();
		let g: Vec<(&str, &Grid)> = l.iter().map(|l| (l.name.as_str(), &l.grid)).collect();
		for (k, half, zip) in [("zip", false, true), ("raw", false, false), ("half", true, true)] {
			std::fs::write(d.join(format!("ours_{k}_{n}.vdb")), vdb::write(&g, &Settings { half, zip }).unwrap()).unwrap();
		}
	}
}
