//! Files, commands, the renderer behind it all, and the two ways a graph is looked at.
use super::*;
use r3d_core::{Registry, Session};
use std::path::Path;

fn folder(name: &str) -> PathBuf {
	let d = std::env::temp_dir().join(format!("r3d-comp-{}-{name}", std::process::id()));
	let _ = std::fs::remove_dir_all(&d);
	std::fs::create_dir_all(&d).unwrap();
	d
}
fn session() -> Option<Session> {
	Gpu::shared().ok()?;
	init();
	let mut r = Registry::default();
	r3d_core::commands::register(&mut r);
	r3d_nodes::register(&mut r);
	r3d_render::register(&mut r);
	register(&mut r);
	let mut s = Session::new(Arc::new(r));
	s.doc = r3d_core::commands::start_scene();
	Some(s)
}
#[track_caller]
fn go(s: &mut Session, id: &str, a: Json) -> Json {
	s.run(id, a).unwrap_or_else(|e| panic!("{id}: {e:#}"))
}
/// Light of a picture file, as this program reads it.
fn light(p: &Path) -> (usize, usize, Vec<Px>) {
	if p.extension().unwrap() == "exr" {
		let l = &ops::layers(p).unwrap()[0];
		let n = l.channels.len();
		return (l.width, l.height, l.data.chunks_exact(n).map(|c| if n == 1 { [c[0], c[0], c[0], 1.0] } else { [c[0], c[1], c[2], c.get(3).copied().unwrap_or(1.0)] }).collect());
	}
	let (w, h, p) = r3d_nodes::commands::load_pixels(p).unwrap();
	let r3d_core::Pixels::U8(b) = p else { panic!() };
	(w as usize, h as usize, b.as_chunks::<4>().0.iter().map(|c| [r3d_render::color::Curve::Srgb.decode(c[0] as f32 / 255.0), r3d_render::color::Curve::Srgb.decode(c[1] as f32 / 255.0), r3d_render::color::Curve::Srgb.decode(c[2] as f32 / 255.0), c[3] as f32 / 255.0]).collect())
}
fn png(p: &Path, w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 4]) {
	let v: Vec<u8> = (0..w * h).flat_map(|i| f(i % w, i / w)).collect();
	let v: Vec<Px> = v.as_chunks::<4>().0.iter().map(|c| std::array::from_fn(|i| c[i] as f32 / 255.0)).collect();
	Sheet { kind: SocketKind::Color, px: &v, size: (w as usize, h as usize), grade: None, full: false, quality: 90, frame: 1 }.write(p, r3d_core::FileFormat::Png).unwrap();
}

#[test]
fn many_pictures_in_one_file() {
	let d = folder("exr");
	let p = d.join("all.exr");
	let (w, h) = (7, 5);
	let color: Vec<f32> = (0..w * h * 4).map(|i| i as f32 * 0.25).collect();
	let depth: Vec<f32> = (0..w * h).map(|i| 1000.0 + i as f32 * 0.001).collect();
	let normal: Vec<f32> = (0..w * h * 3).map(|i| (i as f32).sin()).collect();
	ops::write_exr(&p, w, h, &[("Combined".into(), vec!["R", "G", "B", "A"], color.clone()), ("Depth".into(), vec!["V"], depth.clone()), ("Normal".into(), vec!["X", "Y", "Z"], normal.clone())], false).unwrap();
	let l = ops::layers(&p).unwrap();
	assert_eq!(l.iter().map(|l| (l.name.as_str(), l.channels.len())).collect::<Vec<_>>(), [("Combined", 4), ("Depth", 1), ("Normal", 3)]);
	assert_eq!((&*l[0].data, &*l[1].data, &*l[2].data), (&color, &depth, &normal));
	assert!(l[0].color() && !l[2].color());
	// one without a name is a picture any program opens
	let q = d.join("one.exr");
	ops::write_exr(&q, w, h, &[(String::new(), vec!["R", "G", "B", "A"], color.clone())], true).unwrap();
	assert_eq!(*ops::layers(&q).unwrap()[0].data, color);
	std::fs::remove_dir_all(d).unwrap();
}
/// File Output writes them, the Image node reads them again, each layer from its own socket.
#[test]
fn out_and_in_again() {
	let Some(mut g) = G::new(40, 30) else { return };
	let d = folder("out");
	g.root = Some(d.clone());
	g.plate("Image", scenery(40.0, 30.0));
	g.numbers("Depth", |x, y| x + y * 100.0);
	let r = g.layers();
	let f = g.node("file_output", json!({"path": "//pass/shot_####", "format": "exr_multilayer", "slots": ["Beauty", ["Far", "float"]], "full_float": true}), json!({}));
	g.link(r, "Image", f, "Beauty");
	g.link(r, "Depth", f, "Far");
	let c = g.comp.take().unwrap();
	let i = g.inputs();
	let o = c.run(&g.t, &i, &Want { files: true, ..Default::default() }).unwrap();
	assert_eq!(o.files.len(), 1);
	let l = save(&c, &o.files[0], &i, 12).unwrap();
	assert_eq!(l, [d.join("pass/shot_0012.exr")], "{l:?}");
	g.comp = Some(c);
	let image = g.see(r, "Image");
	let far = g.see(r, "Depth");
	let n = g.node("image", json!({"file": "//pass/shot_0012.exr", "interpolation": "nearest"}), json!({}));
	let again = g.see(n, "Image");
	assert!(apart(&again, &image) < 1e-5, "{}", apart(&again, &image));
	let again = g.see(n, "Far");
	assert!(apart(&again, &far) < 1e-6, "{:?} {:?} {:?} {:?}", again[0], far[0], again[700], far[700]);
	// numbered files run with the frames
	std::fs::copy(d.join("pass/shot_0012.exr"), d.join("pass/shot_0013.exr")).unwrap();
	g.set(n, "sequence", json!(true));
	g.set(n, "start", json!(5));
	g.frame = 6.0;
	assert!(apart(&g.see(n, "Image"), &image) < 1e-6);
	// pictures for screens: as many files as sockets, with the view of the scene
	g.set(f, "format", json!("png"));
	g.set(f, "path", json!("//pass/"));
	let c = g.comp.take().unwrap();
	let i = g.inputs();
	let o = c.run(&g.t, &i, &Want { files: true, ..Default::default() }).unwrap();
	let l = save(&c, &o.files[0], &i, 3).unwrap();
	assert_eq!(l.len(), 2, "{l:?}");
	assert!(l.iter().all(|p| p.exists() && p.extension().unwrap() == "png"), "{l:?}");
	std::fs::remove_dir_all(d).unwrap();
}

#[test]
fn every_preset_works() {
	let Some(mut s) = session() else { return };
	let d = folder("presets");
	let (w, h) = (480, 270);
	let p = scenery(w as f32, h as f32);
	let px: Vec<f32> = (0..w * h).flat_map(|i| p((i % w) as f32 + 0.5, (i / w) as f32 + 0.5)).collect();
	let depth: Vec<f32> = (0..w * h).map(|i| 3.0 + (i / w) as f32 * 0.2).collect();
	let speed: Vec<f32> = (0..w * h).flat_map(|_| [-6.0, 2.0, -6.0, 2.0]).collect();
	let mist: Vec<f32> = (0..w * h).map(|i| (i % w) as f32 / w as f32).collect();
	let file = d.join("shot.exr");
	ops::write_exr(&file, w, h, &[("Combined".into(), vec!["R", "G", "B", "A"], px), ("Depth".into(), vec!["V"], depth), ("Vector".into(), vec!["X", "Y", "Z", "W"], speed), ("Mist".into(), vec!["V"], mist)], true).unwrap();
	let cam = s.doc.active_scene().camera;
	let c = s.doc.objects.get(cam).unwrap().data_id::<r3d_core::Camera>().unwrap();
	let c = &mut s.doc.cameras.get_mut(c).unwrap().dof;
	(c.enabled, c.fstop) = (true, 0.1);
	let list: Vec<String> = go(&mut s, "comp.preset", json!({}))["presets"].as_object().unwrap().keys().cloned().collect();
	assert!(list.len() >= 20);
	go(&mut s, "comp.setup", json!({"clear": true}));
	let out = d.join("out.exr");
	go(&mut s, "comp.render", json!({"image": file, "path": out, "raw": true}));
	let plain = light(&out).2;
	for p in &list {
		go(&mut s, "comp.setup", json!({"clear": true}));
		let n = go(&mut s, "comp.preset", json!({"preset": p}))["nodes"].as_array().unwrap().len();
		assert!(n > 0);
		let r = go(&mut s, "comp.render", json!({"image": file, "path": out, "raw": true}));
		// the denoiser may not be there
		if p != "denoise" {
			assert!(r["notes"].as_array().unwrap().is_empty(), "{p}: {r}");
			let v = light(&out).2;
			assert!(v.iter().flatten().all(|v| v.is_finite()), "{p}");
			assert!(apart(&v, &plain) > 0.01, "{p} changes nothing");
		}
	}
	assert!(s.doc.active_scene().render.use_compositor);
	// one after the other, with settings changed
	go(&mut s, "comp.setup", json!({"clear": true}));
	go(&mut s, "comp.preset", json!({"preset": "glow", "set": {"glow": {"Strength": 0.0}}}));
	go(&mut s, "comp.render", json!({"image": file, "path": out, "raw": true}));
	assert!(apart(&light(&out).2, &plain) < 2e-3);
	go(&mut s, "comp.preset", json!({"preset": "black_and_white"}));
	go(&mut s, "comp.preset", json!({"preset": "vignette"}));
	let kinds: Vec<String> = s.doc.active_scene().compositor.nodes.iter().map(|n| n.kind.clone()).collect();
	assert_eq!(kinds.len(), 5, "{kinds:?}");
	assert!(s.run("comp.preset", json!({"preset": "nonsense"})).unwrap_err().to_string().contains("glow"));
	assert!(s.run("comp.preset", json!({"preset": "glow", "set": {"other": {}}})).is_err());
	std::fs::remove_dir_all(d).unwrap();
}
#[test]
fn files_without_a_scene() {
	let Some(mut s) = session() else { return };
	let d = folder("apply");
	let (a, b) = (d.join("a.png"), d.join("b.png"));
	png(&a, 32, 24, |x, y| [(x * 8) as u8, (y * 10) as u8, 90, 255]);
	let before = s.doc.stamp();
	// nothing done to it: the same picture again
	let r = go(&mut s, "comp.apply", json!({"image": a, "path": b, "nodes": {"e": ["exposure", {"Image": "@in.Image", "Exposure": 0.0}]}, "result": "e.Image"}));
	assert_eq!((r["width"].as_i64(), r["height"].as_i64()), (Some(32), Some(24)));
	let (u, v) = (light(&a).2, light(&b).2);
	assert!(apart(&u, &v) < 0.01, "{}", apart(&u, &v));
	// a stop darker, then grey
	go(&mut s, "comp.apply", json!({"image": a, "path": b, "nodes": {"e": ["exposure", {"Image": "@in.Image", "Exposure": -1.0}]}, "result": "e", "presets": ["black_and_white"]}));
	let v = light(&b).2;
	for (u, v) in u.iter().zip(&v) {
		let g = (u[0] * 0.2126 + u[1] * 0.7152 + u[2] * 0.0722) * 0.5;
		assert!((v[0] - g).abs() < 0.01 && v[0] == v[1] && v[1] == v[2], "{u:?} {v:?}");
	}
	assert_eq!(s.doc.stamp(), before, "the project stays as it is");
	// a pass from a file of its own
	go(&mut s, "comp.setup", json!({}));
	go(&mut s, "comp.preset", json!({"preset": "mist", "set": {"fog": {"B": [0.0, 0.0, 0.0]}}}));
	let m = d.join("mist.png");
	png(&m, 32, 24, |x, _| if x < 16 { [255; 4] } else { [0, 0, 0, 255] });
	go(&mut s, "comp.render", json!({"image": a, "passes": {"Mist": m}, "path": b}));
	let v = light(&b).2;
	assert!(v[5][2] < 0.001 && v[25][2] > 0.05);
	// looking at a node inside
	let r = go(&mut s, "comp.render", json!({"image": a, "passes": {"Mist": m}, "node": "Render Layers", "socket": "Mist", "raw": true, "path": b}));
	assert_eq!(r["notes"], json!([]));
	assert!(light(&b).2[5][0] > 0.99);
	assert!(s.run("comp.render", json!({"image": a, "node": "nobody"})).is_err());
	std::fs::remove_dir_all(d).unwrap();
}
#[test]
fn tables_and_viewers() {
	let Some(mut s) = session() else { return };
	let d = folder("lut");
	// red and blue change places
	let mut t = String::from("TITLE \"swap\"\nLUT_3D_SIZE 2\n");
	for i in 0..8 {
		t += &format!("{} {} {}\n", i >> 2 & 1, i >> 1 & 1, i & 1);
	}
	let cube = d.join("swap.cube");
	std::fs::write(&cube, t).unwrap();
	let (a, b) = (d.join("a.png"), d.join("b.png"));
	png(&a, 8, 8, |_, _| [200, 100, 30, 255]);
	let r = go(&mut s, "comp.lut", json!({"path": cube, "place": "node"}));
	assert_eq!((r["title"].as_str(), r["size"].as_i64()), (Some("swap"), Some(2)));
	go(&mut s, "comp.render", json!({"image": a, "path": b, "raw": true}));
	let (u, v) = (light(&a).2[9], light(&b).2[9]);
	// `raw` writes the numbers as they are
	assert!((v[0] - r3d_render::color::Curve::Srgb.decode(u[2])).abs() < 0.02 || (v[0] - u[2]).abs() < 0.02, "{u:?} {v:?}");
	go(&mut s, "comp.lut", json!({"path": cube, "strength": 0.5}));
	let g = &s.doc.active_scene().grade;
	assert!(g.lut.ends_with("swap.cube") && g.lut_space.is_empty() && g.lut_strength == 0.5);
	assert!(s.run("comp.lut", json!({"path": cube, "space": "nonsense"})).is_err());
	// one output after the other
	let names = |s: &Session| {
		let t = &s.doc.active_scene().compositor;
		let v = t.by_kind("image_viewer").unwrap().id;
		t.input_link(v, "Image").map(|l| l.from_socket.clone()).unwrap()
	};
	go(&mut s, "comp.viewer", json!({"node": "Render Layers"}));
	assert_eq!(names(&s), "Image");
	go(&mut s, "comp.viewer", json!({"node": "Render Layers"}));
	assert_eq!(names(&s), "Alpha");
	go(&mut s, "comp.viewer", json!({"node": "Render Layers", "socket": "Depth"}));
	assert_eq!(names(&s), "Depth");
	std::fs::remove_dir_all(d).unwrap();
}

/// A whole frame: traced, sent through the graph, developed and written.
#[test]
fn behind_the_renderer() {
	let Some(mut s) = session() else { return };
	if !Gpu::shared().unwrap().ray {
		return;
	}
	attach();
	let d = folder("render");
	s.path = Some(d.join("scene.r3d"));
	let sc = s.doc.active_scene_mut();
	(sc.render.samples, sc.render.denoise) = (8, false);
	sc.grade = r3d_core::Grade { view: r3d_core::ViewTransform::Raw, grain: 0.0, vignette: 0.0, glow: 0.0, exposure: 0.0, dither: false, ..Default::default() };
	let shot = |s: &mut Session, n: &str| {
		let p = d.join(n);
		let r = go(s, "render.still", json!({"path": p, "width": 96, "height": 54}));
		assert_eq!(r["problems"], json!([]), "{n}");
		light(&p).2
	};
	let plain = shot(&mut s, "plain.exr");
	go(&mut s, "comp.setup", json!({}));
	assert!(apart(&shot(&mut s, "same.exr"), &plain) < 2e-3, "a graph that does nothing");
	go(&mut s, "node.build", json!({"tree": "scene", "nodes": {
		"half": ["exposure", {"Image": "@Render Layers.Image", "Exposure": -1.0}],
		"files": ["file_output", {"path": "//passes/", "format": "exr", "slots": [["Far", "float"]], "Far": "@Render Layers.Depth"}],
	}}));
	go(&mut s, "node.link", json!({"tree": "scene", "from": "half.Image", "to": "Composite.Image"}));
	let v = shot(&mut s, "half.exr");
	assert!(v.iter().zip(&plain).all(|(a, b)| (0..3).all(|i| (a[i] - b[i] * 0.5).abs() < 2e-3 + b[i] * 0.002)));
	let far: Vec<PathBuf> = std::fs::read_dir(d.join("passes")).unwrap().map(|e| e.unwrap().path()).collect();
	assert_eq!(far.len(), 1, "{far:?}");
	let far = light(&far[0]).2;
	assert!(far.iter().any(|v| v[0] > 1.0 && v[0] < 100.0));
	// the frame is still there to work on
	let l = last().unwrap();
	assert_eq!((l.size, l.plates.contains_key("Depth")), ((96, 54), true));
	go(&mut s, "node.set", json!({"tree": "scene", "node": "half", "set": {"Exposure": 0.0}}));
	let p = d.join("again.exr");
	go(&mut s, "comp.render", json!({"path": p, "raw": true}));
	// the background is part of the picture here, so nothing is see-through
	let v = light(&p).2;
	assert!(v.iter().zip(&plain).all(|(a, b)| (0..3).all(|i| (a[i] - b[i]).abs() < 2e-3) && a[3] == 1.0));
	std::fs::remove_dir_all(d).unwrap();
}

/// Over a picture that lies on the card as the tracer keeps it: sums of samples, twelve numbers per pixel.
#[test]
fn in_a_view() {
	let Some(mut g) = G::new(64, 36) else { return };
	let gpu = Gpu::shared().unwrap();
	let r = g.layers();
	let e = g.node("exposure", json!({}), json!({"Exposure": 1.0}));
	let c = g.node("composite", json!({}), json!({}));
	g.link(r, "Image", e, "Image");
	g.link(e, "Image", c, "Image");
	g.doc.active_scene_mut().compositor = g.t.clone();
	g.doc.active_scene_mut().render.transparent = true;
	let f = scenery(64.0, 36.0);
	let px: Vec<Px> = (0..64 * 36).map(|i| f((i % 64) as f32 + 0.5, (i / 64) as f32 + 0.5)).collect();
	let sums: Vec<f32> = px.iter().flat_map(|p| p.iter().map(|v| v * 4.0).chain([9.0; 8])).collect();
	let b = gpu.storage("sums", &sums);
	let mut p = Pane::default();
	let pic = |seen| Picture { buffer: &b, stride: 12, scale: 0.25, size: (64, 36), seen, rect: [0.0, 0.0, 64.0, 36.0], lens: None, frame: 1.0, layers: None };
	let (out, k) = p.show(&gpu, &g.doc, None, &pic(1)).unwrap().unwrap();
	let v: Vec<Px> = gpu.start_read(&out, 0, 64 * 36 * 16).with(&gpu, |b| bytemuck::cast_slice(b).to_vec()).unwrap();
	for (a, b) in v.iter().zip(&px) {
		near(*a, [b[0] * 2.0, b[1] * 2.0, b[2] * 2.0, b[3]], 0.02);
	}
	assert_eq!(p.show(&gpu, &g.doc, None, &pic(1)).unwrap().unwrap().1, k, "nothing changed");
	assert_ne!(p.show(&gpu, &g.doc, None, &pic(2)).unwrap().unwrap().1, k);
	g.doc.active_scene_mut().compositor.nodes.clear();
	assert!(p.show(&gpu, &g.doc, None, &pic(3)).unwrap().is_none());
}
#[test]
fn small_pictures_of_nodes() {
	let Some(mut g) = G::new(320, 180) else { return };
	g.plate("Image", |x, _| if x < 160.0 { [1.0, 0.0, 0.0, 1.0] } else { [0.0, 0.0, 0.5, 0.5] });
	let r = g.layers();
	let e = g.on_render("exposure", json!({}), json!({"Exposure": -1.0}), "Image");
	let v = g.on_render("separate_color", json!({}), json!({}), "Color");
	let c = g.comp.take().unwrap();
	let grade = r3d_core::Grade { view: r3d_core::ViewTransform::Standard, ..Default::default() };
	let ids: Vec<(Vec<u32>, u32)> = [r, e, v].map(|n| (Vec::new(), n)).to_vec();
	let (l, notes) = thumbs(&c, &g.t, &g.inputs(), &ids, &grade, 80).unwrap();
	assert!(notes.is_empty(), "{notes:?}");
	assert_eq!(l.len(), 3);
	let get = |n: u32, x: usize| {
		let t = &l.iter().find(|t| t.0.1 == n).unwrap().1;
		assert_eq!((t.width, t.height, t.px.len()), (80, 45, 80 * 45 * 4));
		let i = (20 * 80 + x) * 4;
		[t.px[i], t.px[i + 1], t.px[i + 2], t.px[i + 3]]
	};
	let close = |a: [u8; 4], b: [u8; 4]| assert!(a.iter().zip(&b).all(|(a, b)| a.abs_diff(*b) <= 3), "{a:?} {b:?}");
	close(get(r, 10), [255, 0, 0, 255]);
	close(get(r, 70), [0, 0, 255, 128]);
	close(get(e, 10), [188, 0, 0, 255]);
	close(get(v, 10), [255, 255, 255, 255]);
	// kept until something changes
	g.doc.active_scene_mut().compositor = g.t.clone();
	let (gpu, mut p) = (Gpu::shared().unwrap(), Previews::default());
	let ids = [(Vec::new(), e)];
	assert!(p.update(&gpu, &g.doc, None, 1.0, &ids, 64).unwrap());
	assert_eq!(p.get(&ids[0]).unwrap().width, 64);
	// a picture another test finishes in between counts as a change
	assert!((0..20).any(|_| !p.update(&gpu, &g.doc, None, 1.0, &ids, 64).unwrap()));
	g.doc.active_scene_mut().compositor.nodes.retain(|n| n.id == e);
	assert!(p.update(&gpu, &g.doc, None, 1.0, &ids, 64).unwrap());
}

/// A film that shakes: it stands still afterwards, and other things can be hung on to it.
#[test]
fn a_shaking_film_stands_still() {
	let Some(mut s) = session() else { return };
	let d = folder("shake");
	let (w, h) = (320u32, 180u32);
	let way = |f: i32| {
		let t = f as f32 - 4.0;
		(glam::Vec2::new(t * 2.3 + (f as f32 * 2.1).sin() * 4.0, (f as f32 * 1.7).cos() * 5.0 - (4f32 * 1.7).cos() * 5.0), t * 0.012)
	};
	let first = way(4).0;
	for f in 1..=10 {
		let (by, turn) = way(f);
		let by = by - first;
		png(&d.join(format!("shot_{f:04}.png")), w, h, |x, y| {
			// 4 samples: no steps at the edges of the checks
			let mut s = 0.0;
			for k in 0..16 {
				let q = glam::Vec2::new(x as f32 + (k % 4) as f32 * 0.25 + 0.125, y as f32 + (k / 4) as f32 * 0.25 + 0.125) - glam::Vec2::new(160.0, 90.0) - by;
				let q = glam::Vec2::from_angle(-turn).rotate(q) + 1000.0;
				let c = ((q.x / 23.0).floor() * 7.0 + (q.y / 19.0).floor() * 13.0).sin() * 0.5 + 0.5;
				s += c * 200.0 + 30.0;
			}
			let v = (s / 16.0) as u8;
			[v, v, 255 - v, 255]
		});
	}
	let r = &mut s.doc.active_scene_mut().render;
	(r.width, r.height, r.scale) = (w as i32, h as i32, 100);
	let sc = s.doc.active_scene_mut();
	(sc.frame, sc.frame_start, sc.frame_end) = (4.0, 1, 10);
	go(&mut s, "node.build", json!({ "tree": "scene", "clear": true, "nodes": {
		"film": ["image", { "file": d.join("shot_0001.png").display().to_string(), "sequence": true, "color_space": "linear" }],
		"track": ["motion_track", { "Image": "@film.Image", "fill": false }],
		"mark": ["box_mask", { "Width": 0.1, "Height": 0.1, "X": 0.5, "Y": 0.5 }],
		"hung": ["transform", { "Image": "@mark.Mask", "X": "@track.X", "Y": "@track.Y", "Angle": "@track.Angle", "Scale": "@track.Scale" }],
		"out": ["composite", { "Image": "@track.Image" }] } }));
	let j = go(&mut s, "comp.track", json!({ "node": "track", "count": 16 }));
	assert!(j["from"] == 1 && j["to"] == 10 && j["start"] == 4, "{j}");
	assert!(j["all_the_way"].as_u64().unwrap() >= 6, "{j}");
	let mut g = G::new(w, h).unwrap();
	(g.doc, g.t) = (s.doc.clone(), s.doc.active_scene().compositor.clone());
	let mut see = |node: &str, f: i32| {
		g.frame = f as f64;
		let n = g.t.find(node).unwrap().id;
		g.see(n, "Image")
	};
	let still = see("track", 4);
	let moved = see("film", 10);
	let mid = |a: &[Px], b: &[Px]| {
		let l: Vec<usize> = (40..140).flat_map(|y| (60..260).map(move |x| y * 320 + x)).collect();
		l.iter().map(|i| (a[*i][0] - b[*i][0]).abs() as f64).sum::<f64>() / l.len() as f64
	};
	assert!(mid(&still, &moved) > 0.08, "the test does not shake");
	for f in [1, 2, 7, 10] {
		let e = mid(&still, &see("track", f));
		assert!(e < 0.02, "frame {f}: {e}");
		// what hangs on to it is where the middle of the first frame went
		let v = see("hung", f);
		let all: f32 = v.iter().map(|p| p[0]).sum();
		let c = v.iter().enumerate().map(|(i, p)| glam::Vec2::new((i % 320) as f32 + 0.5, (i / 320) as f32 + 0.5) * p[0]).sum::<glam::Vec2>() / all;
		let want = glam::Vec2::new(160.0, 90.0) + way(f).0 - first;
		assert!(c.distance(want) < 0.2, "frame {f}: {c} for {want}");
	}
	// larger, so that no edge is seen: it stands still all the same
	let id = g.t.find("track").unwrap().id;
	g.t.node_mut(id).unwrap().params.insert("fill".into(), Value::Bool(true));
	let mut see = |f: i32| {
		g.frame = f as f64;
		g.see(id, "Image")
	};
	let big = see(4);
	assert!(mid(&still, &big) > 0.02);
	for f in [1, 9] {
		let v = see(f);
		assert!(mid(&big, &v) < 0.02 && v.iter().all(|p| p[3] > 0.99), "frame {f}: {}", mid(&big, &v));
	}
	// one step back takes the way of the points off again
	s.undo().unwrap();
	let t = &s.doc.active_scene().compositor;
	assert!(!matches!(t.find("track").unwrap().params.get("marks"), Some(Value::List(l)) if !l.is_empty()), "{:?}", t.find("track").unwrap().params);
	std::fs::remove_dir_all(d).unwrap();
}
