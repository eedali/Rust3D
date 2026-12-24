//! Pictures of files on surfaces: they come back with the project, and films move with the frames.
use r3d_core::*;
use r3d_eval::{Evaluator, Options};
use serde_json::{Value as Json, json};
use std::sync::Arc;

fn session() -> Session {
	let mut r = Registry::default();
	commands::register(&mut r);
	r3d_nodes::commands::register(&mut r);
	r3d_paint::register(&mut r);
	r3d_comp::register(&mut r);
	Session::new(Arc::new(r))
}
fn run(s: &mut Session, id: &str, p: Json) -> Json {
	s.run(id, p.clone()).unwrap_or_else(|e| panic!("{id} {p}: {e:#}"))
}
fn first(i: &Image) -> [f32; 3] {
	match &i.pixels {
		Pixels::U8(b) => [0, 1, 2].map(|k| b[k] as f32 / 255.0),
		Pixels::F32(b) => [b[0], b[1], b[2]],
		Pixels::None => panic!("{} has no pixels", i.name),
	}
}
fn image<'a>(d: &'a Document, n: &str) -> &'a Image {
	d.images.get(d.find(n).unwrap()).unwrap()
}

#[test]
fn files_come_back_with_the_project() {
	let d = std::env::temp_dir().join(format!("r3d-reel-a-{}", std::process::id()));
	std::fs::create_dir_all(d.join("found/deep")).unwrap();
	let file = d.join("red.png");
	::image::RgbImage::from_pixel(8, 4, ::image::Rgb([200, 0, 0])).save(&file).unwrap();
	// 16 bits stay 16 bits
	::image::ImageBuffer::<::image::Luma<u16>, _>::from_pixel(4, 4, ::image::Luma([12345u16])).save(d.join("height.png")).unwrap();
	let mut s = session();
	run(&mut s, "image.open", json!({ "path": file }));
	run(&mut s, "image.open", json!({ "path": d.join("height.png") }));
	assert!((first(image(&s.doc, "height.png"))[0] - 12345.0 / 65535.0).abs() < 1e-7);
	let p = d.join("a.r3d");
	s.save(&p).unwrap();
	assert!(std::fs::metadata(&p).unwrap().len() < 20_000);
	let mut t = session();
	run(&mut t, "file.open", json!({ "path": p }));
	assert_eq!(first(image(&t.doc, "red.png"))[0], 200.0 / 255.0);
	assert!((first(image(&t.doc, "height.png"))[0] - 12345.0 / 65535.0).abs() < 1e-7);

	// gone, looked for, found
	std::fs::rename(&file, d.join("found/deep/red.png")).unwrap();
	let mut t = session();
	run(&mut t, "file.open", json!({ "path": p }));
	assert_eq!(run(&mut t, "file.find_missing", json!({}))["missing"][0]["item"], "images/red.png");
	let r = run(&mut t, "file.find_missing", json!({ "folder": d.join("found") }));
	assert_eq!((r["found"].as_array().unwrap().len(), r["missing"].as_array().unwrap().len()), (1, 0));
	assert_eq!(first(image(&t.doc, "red.png"))[0], 200.0 / 255.0);

	// packed it needs no file, unpacked it has one beside the project
	assert_eq!(run(&mut t, "image.pack", json!({}))["packed"], 2);
	t.save(&p).unwrap();
	std::fs::remove_dir_all(d.join("found")).unwrap();
	std::fs::remove_file(d.join("height.png")).unwrap();
	let mut t = session();
	run(&mut t, "file.open", json!({ "path": p }));
	assert_eq!(first(image(&t.doc, "red.png"))[0], 200.0 / 255.0);
	let r = run(&mut t, "image.unpack", json!({}));
	assert_eq!(r["files"], json!(["//textures/red.png", "//textures/height.png.exr"]));
	t.save(&p).unwrap();
	let mut t = session();
	run(&mut t, "file.open", json!({ "path": p }));
	assert_eq!(first(image(&t.doc, "red.png"))[0], 200.0 / 255.0);
	assert!((first(image(&t.doc, "height.png"))[0] - 12345.0 / 65535.0).abs() < 1e-6);
	std::fs::remove_dir_all(d).unwrap();
}

#[test]
fn pictures_turn_and_change_size() {
	let d = std::env::temp_dir().join(format!("r3d-reel-b-{}", std::process::id()));
	std::fs::create_dir_all(&d).unwrap();
	// 3 x 2, a number in every pixel
	::image::RgbImage::from_fn(3, 2, |x, y| ::image::Rgb([(y * 3 + x) as u8 * 10, 0, 0])).save(d.join("n.png")).unwrap();
	let mut s = session();
	run(&mut s, "image.open", json!({ "path": d.join("n.png") }));
	let see = |s: &Session| {
		let i = image(&s.doc, "n.png");
		let Pixels::U8(b) = &i.pixels else { panic!() };
		(i.width, i.height, b.as_chunks::<4>().0.iter().map(|c| c[0] / 10).collect::<Vec<_>>())
	};
	run(&mut s, "image.flip", json!({ "image": "n.png", "x": true }));
	assert_eq!(see(&s), (3, 2, vec![2, 1, 0, 5, 4, 3]));
	run(&mut s, "image.flip", json!({ "image": "n.png", "x": true, "quarters": 1 }));
	assert_eq!(see(&s), (2, 3, vec![3, 0, 4, 1, 5, 2]));
	run(&mut s, "image.flip", json!({ "image": "n.png", "quarters": -1 }));
	assert_eq!(see(&s), (3, 2, vec![0, 1, 2, 3, 4, 5]));
	run(&mut s, "image.resize", json!({ "image": "n.png", "width": 6, "sharp": true }));
	assert_eq!((see(&s).0, see(&s).1, see(&s).2[2]), (6, 4, 1));
	run(&mut s, "image.reload", json!({ "images": ["n.png"] }));
	assert_eq!(see(&s), (3, 2, vec![0, 1, 2, 3, 4, 5]));
	run(&mut s, "image.invert", json!({ "image": "n.png", "channels": "r" }));
	assert_eq!(first(image(&s.doc, "n.png"))[0], 1.0);
	std::fs::remove_dir_all(d).unwrap();
}

#[test]
fn films_and_rows_of_pictures_follow_the_frame() {
	let d = std::env::temp_dir().join(format!("r3d-reel-c-{}", std::process::id()));
	std::fs::create_dir_all(&d).unwrap();
	for i in 0..5u8 {
		::image::RgbImage::from_pixel(4, 4, ::image::Rgb([i * 50, 0, 0])).save(d.join(format!("row_{:03}.png", i + 7))).unwrap();
	}
	let mut s = session();
	run(&mut s, "image.open", json!({ "path": d.join("row_007.png"), "sequence": true }));
	assert_eq!((image(&s.doc, "row_007.png").frame_count, image(&s.doc, "row_007.png").frame_start), (5, 1));
	run(&mut s, "prop.set", json!({ "path": "images/row_007.png/frame_start", "value": 10 }));
	let e = Evaluator::new();
	assert!(e.moves(&s.doc));
	let see = |s: &Session, n: &str, t: f64| {
		let v = e.scene(&s.doc, &Options { time: t, render: true, aspect: 1.0, camera: Id::NONE });
		(first(image(&v.doc, n))[0] * 255.0 / 50.0).round()
	};
	assert_eq!([1.0, 10.0, 11.0, 11.3, 14.0, 60.0].map(|t| see(&s, "row_007.png", t)), [0.0, 0.0, 1.0, 1.0, 4.0, 4.0]);
	run(&mut s, "prop.set", json!({ "path": "images/row_007.png/cyclic", "value": true }));
	assert_eq!([15.0, 16.0, 9.0].map(|t| see(&s, "row_007.png", t)), [0.0, 1.0, 4.0]);

	// the project keeps the row, not one of its pictures
	let p = d.join("a.r3d");
	s.save(&p).unwrap();
	let mut t = session();
	run(&mut t, "file.open", json!({ "path": p }));
	assert_eq!(see(&t, "row_007.png", 12.0), 2.0);

	#[cfg(windows)]
	{
		let f = d.join("film.mp4");
		let mut w = r3d_video::Writer::create(&f, 64, 64, 24.0, &r3d_video::Options { quality: 90, ..Default::default() }).unwrap();
		for i in 0..12u8 {
			w.frame(&[i * 20, i * 20, i * 20].repeat(64 * 64)).unwrap();
		}
		w.finish().unwrap();
		run(&mut s, "image.open", json!({ "path": f }));
		let i = image(&s.doc, "film.mp4");
		assert_eq!((i.source, i.frame_count, i.width), (ImageSource::Movie, 12, 64));
		for k in [0, 5, 11] {
			let v = e.scene(&s.doc, &Options { time: k as f64 + 1.0, render: true, aspect: 1.0, camera: Id::NONE });
			let c = first(image(&v.doc, "film.mp4"))[0] * 255.0;
			assert!((c - k as f32 * 20.0).abs() < 6.0, "picture {k}: {c}");
		}
	}
	std::fs::remove_dir_all(d).unwrap();
}
