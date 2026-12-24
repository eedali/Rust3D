//! Lottie files read back: against our own export, and against numbers worked out by hand.
use r3d_2d::{Canvas, Picture, paint_drawing};
use r3d_core::glam::{Vec2, Vec3, Vec4};
use r3d_core::*;
use serde_json::{Value as Json, json};
use std::sync::Arc;

fn session() -> Session {
	r3d_2d::init();
	let mut r = Registry::default();
	commands::register(&mut r);
	r3d_2d::register(&mut r);
	Session::new(Arc::new(r))
}
fn import(s: &mut Session, j: &Json) -> Json {
	s.run("lottie.import", json!({ "text": j.to_string(), "screen": true, "start": 1 })).unwrap()
}
/// The active drawing at a frame, one pixel for a unit.
fn picture(s: &Session, frame: f64) -> Picture {
	let mut d = s.doc.clone();
	r3d_anim::Plan::new(&s.doc).apply(&mut d, frame);
	let o = s.active().unwrap();
	let id = d.objects.get(o).unwrap().data_id::<Drawing>().unwrap();
	let size = d.drawings.get(id).unwrap().canvas;
	paint_drawing(&d, id, o, frame, &Canvas::new(size.x as usize, size.y as usize, Vec2::ZERO, 1.0))
}
/// Middle of what is painted, from the upper left corner, and how much of it there is.
fn middle(p: &Picture) -> (Vec2, f32) {
	let (mut m, mut n) = (Vec2::ZERO, 0.0);
	for y in 0..p.height {
		for x in 0..p.width {
			let a = p.get(x, y).w;
			m += Vec2::new(x as f32 + 0.5, y as f32 + 0.5) * a;
			n += a;
		}
	}
	(m / n.max(1e-6), n)
}
fn still(v: Json) -> Json {
	json!({ "a": 0, "k": v })
}
fn ks(p: Json) -> Json {
	json!({ "o": still(json!(100)), "r": still(json!(0)), "p": p, "a": still(json!([0, 0, 0])), "s": still(json!([100, 100, 100])) })
}
fn square(at: [f32; 2], size: f32, color: [f32; 3]) -> Json {
	json!({ "ty": "gr", "nm": "Square", "it": [
		{ "ty": "rc", "p": still(json!(at)), "s": still(json!([size, size])), "r": still(json!(0)) },
		{ "ty": "fl", "c": still(json!([color[0], color[1], color[2], 1])), "o": still(json!(100)), "r": 1 },
		{ "ty": "tr", "p": still(json!([0, 0])), "a": still(json!([0, 0])), "s": still(json!([100, 100])), "r": still(json!(0)), "o": still(json!(100)) },
	] })
}
fn file(layers: Vec<Json>) -> Json {
	json!({ "v": "5.7.0", "fr": 24, "ip": 0, "op": 48, "w": 200, "h": 100, "assets": [], "layers": layers })
}
fn shapes(ind: i32, ks: Json, items: Vec<Json>) -> Json {
	json!({ "ty": 4, "nm": format!("L{ind}"), "ind": ind, "ip": 0, "op": 48, "st": 0, "ks": ks, "shapes": items })
}
fn close(a: Vec2, b: Vec2, tol: f32) {
	assert!(a.distance(b) < tol, "{a} is not {b}");
}

#[test]
fn easing_and_places() {
	let mut s = session();
	// 24 frames a second in the file and in the scene
	s.doc.active_scene_mut().fps = 24.0;
	let ease = |from: Json, to: Json| json!({ "a": 1, "k": [{ "t": 0, "s": from, "o": { "x": [0.42], "y": [0.0] }, "i": { "x": [0.58], "y": [1.0] } }, { "t": 24, "s": to }] });
	let r = import(&mut s, &file(vec![shapes(1, ks(ease(json!([20, 50, 0]), json!([180, 50, 0]))), vec![square([0.0, 0.0], 10.0, [1.0, 0.0, 0.0])])]));
	assert_eq!((r["layers"].as_i64(), r["not_imported"].as_array().unwrap().len()), (Some(1), 0));
	// cubic-bezier(0.42, 0, 0.58, 1) of CSS: 0.12916 at a quarter, one half in the middle
	for (f, x) in [(1.0, 20.0), (7.0, 20.0 + 160.0 * 0.12916), (13.0, 100.0), (19.0, 180.0 - 160.0 * 0.12916), (25.0, 180.0), (40.0, 180.0)] {
		let (m, n) = middle(&picture(&s, f));
		close(m, Vec2::new(x, 50.0), 0.05);
		assert!((n - 100.0).abs() < 0.5);
	}
	// one curve with the handles of the file
	let d = s.active().unwrap();
	let id = s.doc.objects.get(d).unwrap().data_id::<Drawing>().unwrap();
	let a = s.doc.actions.get(s.doc.drawings.get(id).unwrap().anim.action).unwrap();
	assert_eq!(a.curves.iter().map(|c| (c.path.as_str(), c.keys.len())).collect::<Vec<_>>(), [("layers/L1/location/0", 2)]);
	assert!(!s.doc.drawings.get(id).unwrap().layers[0].frames[0].strokes[0].kind.is_empty());
}
#[test]
fn parents_compositions_and_mattes() {
	let mut s = session();
	s.doc.active_scene_mut().fps = 24.0;
	let turn = json!({ "a": 1, "k": [{ "t": 0, "s": [0] }, { "t": 24, "s": [90] }] });
	let mut hub = json!({ "ty": 3, "nm": "Hub", "ind": 9, "ip": 0, "op": 48, "ks": ks(still(json!([100, 50, 0]))) });
	hub["ks"]["r"] = turn;
	let mut arm = shapes(1, ks(still(json!([30, 0, 0]))), vec![square([0.0, 0.0], 10.0, [0.0, 1.0, 0.0])]);
	arm["parent"] = json!(9);
	import(&mut s, &file(vec![arm.clone(), hub.clone()]));
	// it goes round the middle clockwise
	close(middle(&picture(&s, 1.0)).0, Vec2::new(130.0, 50.0), 0.05);
	close(middle(&picture(&s, 25.0)).0, Vec2::new(100.0, 80.0), 0.05);
	let a = std::f32::consts::FRAC_PI_4;
	close(middle(&picture(&s, 13.0)).0, Vec2::new(100.0 + 30.0 * a.cos(), 50.0 + 30.0 * a.sin()), 0.05);

	// the same inside a composition that starts 12 frames later and lies elsewhere
	let mut j = file(vec![json!({ "ty": 0, "nm": "Inner", "ind": 1, "refId": "c", "ip": 12, "op": 36, "st": 12, "w": 200, "h": 100, "ks": ks(still(json!([-50, 0, 0]))) })]);
	j["assets"] = json!([{ "id": "c", "layers": [arm, hub] }]);
	import(&mut s, &j);
	assert_eq!(middle(&picture(&s, 12.0)).1, 0.0);
	close(middle(&picture(&s, 13.0)).0, Vec2::new(80.0, 50.0), 0.05);
	close(middle(&picture(&s, 36.0)).0, Vec2::new(50.0 + 30.0 * (23.0f32 * 3.75).to_radians().cos(), 50.0 + 30.0 * (23.0f32 * 3.75).to_radians().sin()), 0.05);
	assert_eq!(middle(&picture(&s, 37.0)).1, 0.0);

	// a matte lets a part of the layer below through, the other way round the rest
	for (tt, want) in [(1, 25.0), (2, 75.0)] {
		let mut matte = shapes(1, ks(still(json!([95, 45, 0]))), vec![square([2.5, 2.5], 5.0, [1.0, 1.0, 1.0])]);
		matte["td"] = json!(1);
		let mut l = shapes(2, ks(still(json!([100, 50, 0]))), vec![square([0.0, 0.0], 10.0, [1.0, 0.0, 0.0])]);
		l["tt"] = json!(tt);
		import(&mut s, &file(vec![matte, l]));
		let n = middle(&picture(&s, 3.0)).1;
		assert!((n - want).abs() < 0.5, "{n} {want}");
	}
	// a mask on the layer itself
	let mut l = shapes(1, ks(still(json!([100, 50, 0]))), vec![square([0.0, 0.0], 10.0, [1.0, 0.0, 0.0])]);
	l["masksProperties"] = json!([{ "mode": "a", "inv": false, "o": still(json!(100)), "pt": still(json!({ "c": true, "v": [[-5, -5], [0, -5], [0, 5], [-5, 5]], "i": [[0, 0], [0, 0], [0, 0], [0, 0]], "o": [[0, 0], [0, 0], [0, 0], [0, 0]] })) }]);
	import(&mut s, &file(vec![l]));
	let (m, n) = middle(&picture(&s, 3.0));
	assert!((n - 50.0).abs() < 0.5, "{n}");
	close(m, Vec2::new(97.5, 50.0), 0.05);
}
#[test]
fn shapes_that_change() {
	let mut s = session();
	s.doc.active_scene_mut().fps = 24.0;
	// points that move become a drawing for each frame
	let path = |w: f32| json!([{ "c": true, "v": [[0, 0], [w, 0], [w, 10], [0, 10]], "i": [[0, 0], [0, 0], [0, 0], [0, 0]], "o": [[0, 0], [0, 0], [0, 0], [0, 0]] }]);
	let sh = json!({ "ty": "sh", "ks": { "a": 1, "k": [{ "t": 0, "s": path(10.0), "o": { "x": 0, "y": 0 }, "i": { "x": 1, "y": 1 } }, { "t": 10, "s": path(30.0) }] } });
	let fill = json!({ "ty": "fl", "c": still(json!([1, 1, 0, 1])), "o": still(json!(100)) });
	let r = import(&mut s, &file(vec![shapes(1, ks(still(json!([50, 50, 0]))), vec![sh, fill])]));
	assert_eq!(r["drawings"], 11);
	assert!((middle(&picture(&s, 6.0)).1 - 200.0).abs() < 0.5);
	// a repeater, a star and a line that is written on
	let rep = json!({ "ty": "rp", "c": still(json!(3)), "o": still(json!(0)), "m": 1, "tr": { "p": still(json!([20, 0])), "a": still(json!([0, 0])), "s": still(json!([100, 100])), "r": still(json!(0)), "so": still(json!(100)), "eo": still(json!(100)) } });
	import(&mut s, &file(vec![shapes(1, ks(still(json!([50, 50, 0]))), vec![square([0.0, 0.0], 10.0, [1.0, 0.0, 0.0]), rep])]));
	let (m, n) = middle(&picture(&s, 6.0));
	close(m, Vec2::new(70.0, 50.0), 0.05);
	assert!((n - 300.0).abs() < 1.0);
	let line = json!({ "ty": "sh", "ks": still(json!({ "c": false, "v": [[0, 0], [100, 0]], "i": [[0, 0], [0, 0]], "o": [[0, 0], [0, 0]] })) });
	let trim = json!({ "ty": "tm", "s": still(json!(0)), "e": { "a": 1, "k": [{ "t": 0, "s": [0] }, { "t": 20, "s": [100] }] }, "o": still(json!(0)), "m": 1 });
	let ink = json!({ "ty": "st", "c": still(json!([0, 0, 0, 1])), "o": still(json!(100)), "w": still(json!(4)), "lc": 1, "lj": 1, "ml": 4 });
	let r = import(&mut s, &file(vec![shapes(1, ks(still(json!([50, 50, 0]))), vec![line, trim, ink])]));
	assert_eq!((r["drawings"].as_i64(), r["curves"].as_i64()), (Some(1), Some(1)));
	assert!((middle(&picture(&s, 6.0)).1 - 100.0).abs() < 0.5);
	let star = json!({ "ty": "sr", "sy": 1, "pt": still(json!(4)), "p": still(json!([0, 0])), "r": still(json!(0)), "or": still(json!(20)), "ir": still(json!(10)), "os": still(json!(0)), "is": still(json!(0)) });
	import(&mut s, &file(vec![shapes(1, ks(still(json!([50, 50, 0]))), vec![star, json!({ "ty": "fl", "c": still(json!([1, 1, 0, 1])), "o": still(json!(50)) })])]));
	// eight triangles with sides 20 and 10 and 45 degrees between them, half covered
	assert!((middle(&picture(&s, 6.0)).1 - 8.0 * 0.5 * 200.0 * 0.5f32.sqrt() * 0.5).abs() < 1.0);
}
/// Movements inside a shape stay one curve with the easing of the file.
#[test]
fn easing_inside_shapes() {
	let mut s = session();
	s.doc.active_scene_mut().fps = 24.0;
	let e = |t: i32, v: f64| json!({ "t": t, "s": [v], "o": { "x": [0.6], "y": [0.0] }, "i": { "x": [0.4], "y": [1.0] } });
	let line = json!({ "ty": "sh", "ks": still(json!({ "c": false, "v": [[0, 0], [100, 0]], "i": [[0, 0], [0, 0]], "o": [[0, 0], [0, 0]] })) });
	// waits, eases to 20, holds, jumps to 10
	let width = json!({ "a": 1, "k": [{ "t": 5, "s": [4], "o": { "x": [0.6], "y": [0.0] }, "i": { "x": [0.4], "y": [1.0] } }, { "t": 25, "s": [20], "h": 1 }, { "t": 40, "s": [10] }] });
	let ink = json!({ "ty": "st", "c": still(json!([0, 0, 0, 1])), "o": { "a": 1, "k": [e(0, 100.0), e(10, 50.0), { "t": 30, "s": [100] }] }, "w": width, "lc": 1, "lj": 1, "ml": 4 });
	let r = import(&mut s, &file(vec![shapes(1, ks(still(json!([50, 50, 0]))), vec![line, ink])]));
	assert_eq!(r["drawings"], 1);
	let a = s.doc.actions.iter().last().unwrap().1.clone();
	let get = |n: &str| a.curves.iter().find(|c| c.path.ends_with(n)).unwrap_or_else(|| panic!("{n}: {:?}", a.curves.iter().map(|c| &c.path).collect::<Vec<_>>()));
	let w = get("/width");
	let at: Vec<(f64, Interp)> = w.keys.iter().map(|k| (k.frame - 1.0, k.interp)).collect();
	assert_eq!(at.iter().map(|x| x.0).collect::<Vec<_>>(), [5.0, 25.0, 40.0]);
	assert_eq!((at[0].1, at[1].1), (Interp::Bezier, Interp::Constant));
	assert!((w.keys[0].right_x - 12.0).abs() < 1e-4 && (w.keys[1].left_x + 12.0).abs() < 1e-4);
	let v = |f: f64| r3d_anim::curve::eval(w, 1.0 + f) / w.keys[0].value;
	// the middle of an even ease is the middle
	assert!((v(15.0) - 3.0).abs() < 1e-3 && (v(30.0) - 5.0).abs() < 1e-3 && (v(39.0) - 5.0).abs() < 1e-3 && (v(45.0) - 2.5).abs() < 1e-3, "{} {} {} {}", v(15.0), v(30.0), v(39.0), v(45.0));
	assert_eq!(a.curves.iter().find(|c| c.keys.len() == 3 && !c.path.ends_with("/width")).map(|c| c.keys[1].interp), Some(Interp::Bezier));
}
#[test]
fn there_and_back() {
	let mut s = session();
	s.run("drawing.add", json!({ "screen": true, "canvas": [240, 160] })).unwrap();
	let d = s.active().unwrap();
	let id = s.doc.objects.get(d).unwrap().data_id::<Drawing>().unwrap();
	let stop = |p: f32, c: Vec4| GradientStop { position: p, color: c };
	let grad = Paint { kind: PaintKind::Linear, stops: vec![stop(0.0, Vec4::new(1.0, 0.1, 0.0, 1.0)), stop(1.0, Vec4::new(0.0, 0.2, 1.0, 0.5))], start: Vec2::new(-50.0, 0.0), end: Vec2::new(50.0, 0.0), relative: false, mix: ColorMix::Srgb, ..Default::default() };
	let shape = |kind: &str, at: Vec3| Stroke { name: kind.into(), kind: kind.into(), location: at, fill: true, stroke: true, width: 3.0, fill_color: Vec4::new(0.1, 0.6, 0.3, 1.0), ..Default::default() };
	let size = |w: f64, h: f64| PropMap::from([("width".to_string(), Value::Float(w)), ("height".to_string(), Value::Float(h))]);
	let v = vec![
		Stroke { params: size(100.0, 60.0), fill_paint: grad, ..shape("rectangle", Vec3::new(-40.0, 20.0, 0.0)) },
		Stroke { params: size(50.0, 50.0), alpha: 0.6, ..shape("ellipse", Vec3::new(60.0, -20.0, 0.0)) },
		Stroke { name: "wave".into(), points: (0..20).map(|i| Vec3::new(i as f32 * 10.0 - 95.0, (i as f32 * 0.8).sin() * 20.0 - 50.0, 0.0)).collect(), width: 5.0, dash: vec![12.0, 6.0], cap: CapStyle::Butt, ..Default::default() },
	];
	let x = s.doc.drawings.get_mut(id).unwrap();
	x.screen_mixing = true;
	x.layers[0] = DrawingLayer { name: "all".into(), frames: vec![DrawingFrame { frame: 1, strokes: v.into(), ..Default::default() }], ..Default::default() };
	r3d_2d::keys::set(&mut s.doc, id, "layers/all/rotation/2", &[(1.0, 0.0, "sine"), (20.0, 0.5, "linear")]);
	r3d_2d::keys::set(&mut s.doc, id, "layers/all/frames/0/strokes/wave/trim_end", &[(1.0, 0.2, "linear"), (20.0, 1.0, "linear")]);
	let old: Vec<Picture> = [1.0, 8.0, 20.0].iter().map(|f| picture(&s, *f)).collect();
	let j = s.run("lottie.export", json!({ "start": 1, "end": 20 })).unwrap();
	assert_eq!(j["left_out"], json!([]));
	let r = import(&mut s, &j["lottie"]);
	assert_eq!(r["not_imported"], json!([]));
	assert!(old[0].px.iter().any(|c| c.w > 0.9));
	for (p, f) in old.iter().zip([1.0, 8.0, 20.0]) {
		let q = picture(&s, f);
		let off = p.px.iter().zip(&q.px).map(|(a, b)| (*a - *b).abs().max_element()).fold(0.0, f32::max);
		let sum: f32 = p.px.iter().zip(&q.px).map(|(a, b)| (*a - *b).abs().element_sum()).sum::<f32>() / p.px.len() as f32;
		assert!(sum < 2e-3 && off < 0.25, "frame {f}: {sum} {off}");
	}
}
#[test]
fn bad_files_say_so() {
	let mut s = session();
	for (t, want) in [("PK\u{3}\u{4}", "unpack"), ("nothing", "not a Lottie file"), ("{}", "no layers"), ("{\"w\":0,\"h\":1,\"layers\":[]}", "size")] {
		let e = s.run("lottie.import", json!({ "text": t })).unwrap_err().to_string();
		assert!(e.contains(want), "{e}");
	}
	assert_eq!(s.doc.drawings.iter().count(), 0);
	// layers that are their own parents, compositions inside themselves, numbers that are none
	let mut a = shapes(1, json!({}), vec![json!({ "ty": "gr", "it": [{ "ty": "sr" }, { "ty": "gf", "g": { "p": 3, "k": still(json!([0, 1])) } }, { "ty": "st" }] })]);
	a["parent"] = json!(2);
	let mut b = shapes(2, json!({ "p": { "k": [{ "t": 0 }, { "t": 0 }] } }), vec![json!({ "ty": "rp" }), json!({ "ty": "tm" }), json!({ "ty": "sh", "ks": still(json!({ "v": [[1]] })) }), json!({ "ty": "fl" })]);
	b["parent"] = json!(1);
	let mut j = file(vec![a, b, json!({ "ty": 0, "refId": "c", "ks": {} }), json!({ "ty": 5, "t": { "d": { "k": [{ "s": { "t": "Hi" } }] } } })]);
	j["assets"] = json!([{ "id": "c", "layers": [{ "ty": 0, "refId": "c" }, { "ty": 2, "refId": "../x.png" }, { "ty": 77 }] }]);
	import(&mut s, &j);
	picture(&s, 2.0);
}
