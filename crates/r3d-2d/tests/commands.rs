//! The commands of the 2D studio, run the way the window and agents run them.
use r3d_2d::{Canvas, paint_drawing};
use r3d_core::glam::{Vec2, Vec4};
use r3d_core::*;
use serde_json::{Value as Json, json};
use std::sync::{Arc, LazyLock};

static REG: LazyLock<Arc<Registry>> = LazyLock::new(|| {
	let mut r = Registry::default();
	commands::register(&mut r);
	r3d_2d::register(&mut r);
	Arc::new(r)
});
fn session() -> Session {
	let mut s = Session::new(REG.clone());
	s.doc.active_scene_mut().frame = 1.0;
	s.run("drawing.add", json!({ "name": "D" })).unwrap();
	s
}
#[track_caller]
fn run(s: &mut Session, id: &str, p: Json) -> Json {
	match s.run(id, p) {
		Ok(j) => j,
		Err(e) => panic!("{id}: {e:#}"),
	}
}
fn fails(s: &mut Session, id: &str, p: Json) -> String {
	format!("{:#}", s.run(id, p).expect_err(id))
}
fn drawing(s: &Session) -> &Drawing {
	let o = s.active().unwrap();
	s.doc.drawings.get(s.doc.objects.get(o).unwrap().data_id().unwrap()).unwrap()
}
fn strokes(s: &Session) -> &[Stroke] {
	let d = drawing(s);
	let l = d.layer(&d.active_layer).unwrap();
	&l.at(s.doc.active_scene().frame).unwrap().strokes
}
fn frames(s: &Session) -> Vec<i32> {
	let d = drawing(s);
	d.layer(&d.active_layer).unwrap().frames.iter().map(|f| f.frame).collect()
}
fn pixel(s: &Session, at: Vec2) -> Vec4 {
	let o = s.active().unwrap();
	let id = s.doc.objects.get(o).unwrap().data_id().unwrap();
	let k = Canvas::new(3, 3, at, 500.0);
	paint_drawing(&s.doc, id, o, s.doc.active_scene().frame, &k).get(1, 1)
}

#[test]
fn no_setting_hides_behind_a_common_parameter() {
	for d in r3d_2d::shape::definitions().iter().filter(|d| d.category != "callout") {
		for p in &d.props {
			assert!(!r3d_2d::commands::COMMON.contains(&p.name.as_str()), "{}: {}", d.id, p.name);
		}
	}
}

#[test]
fn a_line_has_the_width_it_was_given() {
	let mut s = session();
	run(&mut s, "drawing.add", json!({}));
	for p in [json!({ "width": 0.3 }), json!({ "line_width": 0.3 }), json!({ "width": 0.3, "brush": "pen" })] {
		let mut p = p;
		p["points"] = json!([[0, 0], [1, 0]]);
		run(&mut s, "drawing.add_stroke", p.clone());
		assert_eq!(strokes(&s).last().unwrap().width, 0.3, "{p}");
	}
}
#[test]
fn draw_and_undo() {
	let mut s = session();
	let j = run(&mut s, "drawing.add_stroke", json!({ "points": [[0, 0], [1, 0], [1, 1]], "pressure": [0.2, 1, 0.5], "color": "#ff0000", "line_width": 0.1, "name": "a" }));
	assert_eq!((j["strokes"].as_u64(), j["points"].as_u64()), (Some(1), Some(3)));
	let k = &strokes(&s)[0];
	assert!(k.stroke_color.abs_diff_eq(Vec4::new(1.0, 0.0, 0.0, 1.0), 1e-6) && k.width == 0.1 && k.pressure[0] == 0.2);
	assert!(pixel(&s, Vec2::new(0.8, 0.0)).abs_diff_eq(Vec4::new(1.0, 0.0, 0.0, 1.0), 1e-4));
	run(&mut s, "drawing.add_stroke", json!({ "points": [[0, 0], [0.1, 0], [0.2, 0.01], [0.3, 0]], "brush": "ink", "color": "rebeccapurple", "opacity": 0.5 }));
	assert_eq!(strokes(&s).len(), 2);
	s.undo();
	assert_eq!(strokes(&s).len(), 1);
	assert!(fails(&mut s, "drawing.add_stroke", json!({ "points": [[0, 0]], "brush": "feather" })).contains("calligraphy"));
	assert!(fails(&mut s, "drawing.add_stroke", json!({ "points": [[0, 0], [1]] })).contains("point 1"));
	assert!(fails(&mut s, "drawing.add_stroke", json!({ "points": [[0, 0]], "color": "redish" })).contains("redish"));
	// points of the world land in the drawing plane, which stands upright
	run(&mut s, "drawing.add_stroke", json!({ "points": [[0, 0, 2], [1, 0, 2]], "world": true }));
	assert!(strokes(&s)[1].points[1].abs_diff_eq(glam::Vec3::new(1.0, 2.0, 0.0), 1e-5));
	// a new key when auto-keying
	s.doc.active_scene_mut().frame = 10.0;
	run(&mut s, "drawing.add_stroke", json!({ "points": [[0, 0], [1, 0]], "new_frame": true }));
	assert_eq!((frames(&s), strokes(&s).len()), (vec![1, 10], 1));
	let i = run(&mut s, "drawing.info", json!({ "strokes": true }));
	assert_eq!(i["layers"][0]["strokes"].as_array().unwrap().len(), 1);
}

#[test]
fn select_and_edit() {
	let mut s = session();
	run(&mut s, "drawing.add_strokes", json!({ "strokes": [
		{ "points": [[0, 0], [1, 0], [1, 1], [0, 1]], "closed": true, "fill": "red", "color": "none", "name": "square" },
		{ "points": [[2, 0], [3, 0]], "name": "line" },
		{ "points": [[5, 0], [6, 0], [7, 0], [8, 0]], "name": "long" }
	]}));
	assert!(fails(&mut s, "stroke.reverse", json!({})).contains("select strokes first"));
	assert_eq!(run(&mut s, "stroke.select", json!({ "how": "box", "shape": [[-1, -1], [4, 2]] }))["strokes"], 2);
	assert_eq!(run(&mut s, "stroke.select", json!({ "how": "lasso", "shape": [[1.5, -1], [4, -1], [4, 1], [1.5, 1]] }))["strokes"], 1);
	assert_eq!(run(&mut s, "stroke.select", json!({ "strokes": ["l*"] }))["strokes"], 2);
	assert_eq!(run(&mut s, "stroke.select", json!({ "how": "color", "color": "red" }))["strokes"], 1);
	run(&mut s, "stroke.select", json!({ "how": "none" }));
	let h = run(&mut s, "stroke.pick", json!({ "at": [0.5, 0.5] }));
	assert_eq!(h["name"], "square");
	assert!(run(&mut s, "stroke.pick", json!({ "at": [4, 4], "select": false })).is_null());
	assert!(strokes(&s)[0].selected);
	// move, turn, scale
	run(&mut s, "stroke.transform", json!({ "translate": [1, 0, 0], "rotate": [0, 0, 90], "scale": [2, 2, 1] }));
	let p = &strokes(&s)[0].points;
	assert!(p[0].abs_diff_eq(glam::Vec3::new(2.5, -0.5, 0.0), 1e-5), "{}", p[0]);
	// one point only
	run(&mut s, "stroke.select", json!({ "how": "box", "shape": [[4.9, -0.1], [5.1, 0.1]], "points": true }));
	run(&mut s, "stroke.transform", json!({ "translate": [0, 1, 0] }));
	let long = strokes(&s)[2].clone();
	assert_eq!((long.points[0].y, long.points[1].y), (1.0, 0.0));
	run(&mut s, "stroke.delete", json!({ "points": true }));
	assert_eq!(strokes(&s)[2].points.len(), 3);
	run(&mut s, "stroke.subdivide", json!({ "strokes": ["long"], "cuts": 2 }));
	assert_eq!(strokes(&s)[2].points.len(), 9);
	run(&mut s, "stroke.simplify", json!({ "strokes": ["long"] }));
	assert_eq!(strokes(&s)[2].points.len(), 2);
	run(&mut s, "stroke.resample", json!({ "strokes": ["long"], "count": 5 }));
	assert_eq!(strokes(&s)[2].points.len(), 5);
	run(&mut s, "stroke.set", json!({ "strokes": ["long"], "color": [0, 1, 0], "line_width": 0.3, "cap": "butt", "dash": [0.1, 0.2], "name": "renamed" }));
	let k = &strokes(&s)[2];
	assert!(k.name == "renamed" && k.cap == CapStyle::Butt && k.dash == [0.1, 0.2] && k.stroke_color.y == 1.0);
	assert!(fails(&mut s, "stroke.set", json!({ "strokes": ["renamed"], "cap": "pointy" })).contains("butt"));
	run(&mut s, "stroke.order", json!({ "strokes": ["renamed"], "to": "back" }));
	assert_eq!(strokes(&s)[0].name, "renamed");
	run(&mut s, "stroke.order", json!({ "strokes": ["renamed"], "to": "forward" }));
	assert_eq!(strokes(&s)[1].name, "renamed");
	run(&mut s, "stroke.duplicate", json!({ "strokes": ["renamed"], "translate": [0, 3, 0] }));
	assert_eq!((strokes(&s).len(), strokes(&s)[3].name.as_str(), strokes(&s)[3].points[0].y), (4, "renamed.001", 3.0));
	run(&mut s, "stroke.delete", json!({ "strokes": ["renamed*"] }));
	assert_eq!(strokes(&s).len(), 2);
}

#[test]
fn join_split_cut_trim() {
	let mut s = session();
	run(&mut s, "drawing.add_strokes", json!({ "strokes": [{ "points": [[0, 0], [1, 0]] }, { "points": [[2, 1], [1, 0]] }, { "points": [[2, 1], [0, 1]] }] }));
	run(&mut s, "stroke.join", json!({ "strokes": ["*"], "close": true }));
	assert_eq!((strokes(&s).len(), strokes(&s)[0].points.len(), strokes(&s)[0].cyclic), (1, 4, true));
	run(&mut s, "stroke.close", json!({ "strokes": ["*"], "closed": false }));
	assert!(!strokes(&s)[0].cyclic);
	run(&mut s, "stroke.split", json!({ "strokes": [0], "at": [0.1, 0.5] }));
	assert_eq!(strokes(&s).len(), 3);
	run(&mut s, "stroke.delete", json!({ "strokes": ["*"] }));
	// a filled square falls in two along a line
	run(&mut s, "shape.rectangle", json!({ "width": 2, "height": 2, "fill": "white" }));
	assert!(!strokes(&s)[0].stroke);
	run(&mut s, "stroke.cut", json!({ "strokes": ["*"], "from": [0.5, -5], "to": [0.5, 5] }));
	let areas: Vec<f32> = strokes(&s).iter().map(|k| r3d_2d::boolean::total(&r3d_2d::boolean::area_of(k, 1e-4))).collect();
	assert!(areas.len() == 2 && (areas[0] + areas[1] - 4.0).abs() < 1e-4 && (areas[0].min(areas[1]) - 1.0).abs() < 1e-4, "{areas:?}");
	run(&mut s, "stroke.delete", json!({ "strokes": ["*"] }));
	// a noughts and crosses board: take out the middle of one line
	run(&mut s, "drawing.add_strokes", json!({ "strokes": [{ "points": [[0, 1], [3, 1]] }, { "points": [[0, 2], [3, 2]] }, { "points": [[1, 0], [1, 3]] }, { "points": [[2, 0], [2, 3]] }] }));
	let j = run(&mut s, "stroke.trim", json!({ "at": [1.5, 1.01] }));
	assert_eq!(j["pieces"], 2);
	assert_eq!((strokes(&s).len(), strokes(&s)[0].points[1].x, strokes(&s)[1].points[0].x), (5, 1.0, 2.0));
	assert!(fails(&mut s, "stroke.trim", json!({ "at": [9, 9] })).contains("no line"));
	// out of a circle, up to the lines that cross it
	run(&mut s, "shape.ellipse", json!({ "at": [1.5, 1.5], "width": 2.4, "height": 2.4, "name": "o" }));
	let j = run(&mut s, "stroke.trim", json!({ "at": [2.7, 1.5] }));
	assert_eq!((j["pieces"].as_u64(), j["whole"].as_bool()), (Some(1), Some(false)));
}

#[test]
fn eraser() {
	let mut s = session();
	run(&mut s, "drawing.add_stroke", json!({ "points": [[-1, 0], [1, 0]] }));
	run(&mut s, "drawing.erase", json!({ "path": [[0, 0]], "radius": 0.25 }));
	assert_eq!(strokes(&s).len(), 2);
	assert!((strokes(&s)[0].points[1].x + 0.25).abs() < 1e-4);
	run(&mut s, "drawing.erase", json!({ "path": [[0.6, 0]], "radius": 0.2, "mode": "soft", "strength": 0.5 }));
	let soft = &strokes(&s)[1];
	assert!(soft.opacity.len() == soft.points.len() && soft.opacity.iter().any(|o| (*o - 0.5).abs() < 0.05));
	run(&mut s, "drawing.erase", json!({ "path": [[-0.5, 0.1], [-0.5, 0.0]], "radius": 0.02, "mode": "stroke" }));
	assert_eq!(strokes(&s).len(), 1);
	run(&mut s, "shape.rectangle", json!({ "width": 2, "height": 2, "fill": "white", "at": [5, 0] }));
	run(&mut s, "drawing.erase", json!({ "path": [[5, -9], [5, 9]], "radius": 0.5 }));
	let k = strokes(&s).last().unwrap();
	assert_eq!(k.contours.len() + 1, 2);
	assert!((r3d_2d::boolean::total(&r3d_2d::boolean::area_of(k, 1e-4)) - 2.0).abs() < 1e-3);
}

#[test]
fn bucket_boolean_offset() {
	let mut s = session();
	run(&mut s, "drawing.add_stroke", json!({ "points": [[-1, -1], [1, -1], [1, 1], [-1, 1], [-1, -0.9]], "line_width": 0.05 }));
	assert!(fails(&mut s, "drawing.fill", json!({ "at": [0, 0] })).contains("gap"));
	let j = run(&mut s, "drawing.fill", json!({ "at": [0, 0], "gap": 0.2, "color": "blue" }));
	assert!((j["area"].as_f64().unwrap() - 4.0).abs() < 0.01, "{j}");
	assert!(strokes(&s)[0].fill && pixel(&s, Vec2::ZERO).z > 0.99);
	run(&mut s, "stroke.delete", json!({ "strokes": ["*"] }));
	for x in [0.0, 0.5] {
		run(&mut s, "shape.ellipse", json!({ "width": 1, "height": 1, "at": [x, 0], "fill": "white" }));
	}
	let circle = std::f64::consts::FRAC_PI_4;
	let lens = 2.0 * 0.25 * (0.5f64).acos() - 0.5 * (0.25f64 * 0.75).sqrt() ;
	for (op, want) in [("union", 2.0 * circle - lens), ("subtract", circle - lens), ("intersect", lens), ("exclude", 2.0 * (circle - lens))] {
		let j = run(&mut s, "stroke.boolean", json!({ "strokes": ["Ellipse*"], "op": op }));
		assert!((j["shapes"][0]["area"].as_f64().unwrap() - want).abs() < 2e-3, "{op}: {j} {want}");
		assert!(j["shapes"][0]["points"].as_u64().unwrap() < 26, "{j}");
		s.undo();
	}
	run(&mut s, "stroke.offset", json!({ "strokes": [0], "distance": 0.5 }));
	let a = r3d_2d::boolean::total(&r3d_2d::boolean::area_of(&strokes(&s)[0], 1e-4));
	assert!((a - std::f32::consts::PI).abs() < 5e-3, "{a}");
	run(&mut s, "stroke.set", json!({ "strokes": [1], "color": "red", "line_width": 0.2, "fill": "none" }));
	run(&mut s, "stroke.outline", json!({ "strokes": [1] }));
	let k = &strokes(&s)[1];
	assert!(k.fill && !k.stroke && k.fill_color.x == 1.0 && k.contours.len() == 1);
}

#[test]
fn live_shapes() {
	let mut s = session();
	for d in r3d_2d::shape::definitions().iter().filter(|d| d.category != "callout" && d.id != "text") {
		let j = run(&mut s, &format!("shape.{}", d.id), json!({ "corner_a": [0, 0], "corner_b": [2, 1] }));
		let k = strokes(&s).last().unwrap();
		assert_eq!(k.kind, d.id);
		let b = r3d_2d::geo::tight(&r3d_2d::commands::settled(k)).unwrap();
		assert!(b.0.x > -0.6 && b.1.x < 2.6 && b.0.y > -0.8 && b.1.y < 1.8, "{}: {b:?}", d.id);
		let p = j["path"].as_str().unwrap();
		assert!(s.doc.get_value(&format!("{p}/params")).is_ok(), "{p}");
	}
	run(&mut s, "stroke.delete", json!({ "strokes": ["*"] }));
	let j = run(&mut s, "shape.rectangle", json!({ "width": 2, "height": 1, "radius": 0.2, "gradient": { "colors": ["red", "blue"], "angle": 90 } }));
	let p = j["path"].as_str().unwrap().to_string();
	// settings stay live through property paths
	s.doc.set_json(&format!("{p}/params/width"), &json!(4)).unwrap();
	let area = |s: &Session| r3d_2d::boolean::total(&r3d_2d::boolean::area_of(&r3d_2d::commands::settled(&strokes(s)[0]), 1e-5));
	assert!((area(&s) - (4.0 - 0.04 * (4.0 - std::f32::consts::PI))).abs() < 1e-3);
	run(&mut s, "shape.set", json!({ "strokes": ["*"], "params": { "radius": 0 } }));
	assert!((area(&s) - 4.0).abs() < 1e-4);
	assert!(pixel(&s, Vec2::new(0.0, 0.49)).z > 0.9);
	assert!(fails(&mut s, "shape.rectangle", json!({ "with": 2 })).contains("width"));
	assert!(fails(&mut s, "shape.set", json!({ "strokes": ["*"], "params": { "sides": 2 } })).contains("no setting"));
	run(&mut s, "stroke.transform", json!({ "strokes": ["*"], "rotate": [0, 0, 90] }));
	assert_eq!(strokes(&s)[0].kind, "rectangle");
	assert!(pixel(&s, Vec2::new(0.0, 1.9)).w > 0.9);
	run(&mut s, "stroke.add_operator", json!({ "strokes": ["*"], "kind": "repeat" }));
	assert_eq!(strokes(&s)[0].modifiers[0].name, "Repeater");
	run(&mut s, "stroke.bake", json!({ "strokes": ["*"] }));
	assert!(strokes(&s).len() > 1 && strokes(&s)[0].kind.is_empty());
	// align and distribute
	run(&mut s, "stroke.delete", json!({ "strokes": ["*"] }));
	for (x, w) in [(0.0, 1.0), (3.0, 2.0), (9.0, 1.0)] {
		run(&mut s, "shape.rectangle", json!({ "width": w, "height": w, "at": [x, x] }));
	}
	run(&mut s, "stroke.align", json!({ "strokes": ["*"], "to": "bottom" }));
	run(&mut s, "stroke.distribute", json!({ "strokes": ["*"], "gap": 1 }));
	let b: Vec<_> = strokes(&s).iter().map(|k| r3d_2d::geo::tight(&r3d_2d::commands::settled(k)).unwrap()).collect();
	assert!(b.iter().all(|b| (b.0.y + 0.5).abs() < 1e-5));
	assert!((b[1].0.x - b[0].1.x - 1.0).abs() < 1e-5 && (b[2].0.x - b[1].1.x - 1.0).abs() < 1e-5);
}

#[test]
fn layers() {
	let mut s = session();
	run(&mut s, "shape.rectangle", json!({ "width": 2, "height": 2, "fill": "red" }));
	assert_eq!(run(&mut s, "layer.add", json!({ "name": "Top" }))["name"], "Top");
	run(&mut s, "shape.rectangle", json!({ "width": 1, "height": 1, "fill": "lime" }));
	assert!(pixel(&s, Vec2::ZERO).y > 0.99);
	run(&mut s, "layer.set", json!({ "opacity": 0.5 }));
	assert!((pixel(&s, Vec2::ZERO).x - 0.5).abs() < 1e-3);
	run(&mut s, "layer.set", json!({ "opacity": 1, "blend": "multiply" }));
	assert!(pixel(&s, Vec2::ZERO).abs_diff_eq(Vec4::new(0.0, 0.0, 0.0, 1.0), 1e-4));
	assert!(fails(&mut s, "layer.set", json!({ "blend": "melt" })).contains("multiply"));
	run(&mut s, "layer.set", json!({ "blend": "normal" }));
	// the red layer shows only below the green square
	run(&mut s, "layer.mask", json!({ "layers": ["Layer"], "by": ["Top"] }));
	assert!(pixel(&s, Vec2::ZERO).x > 0.99 && pixel(&s, Vec2::new(0.9, 0.0)).w < 1e-3);
	run(&mut s, "layer.mask", json!({ "layers": ["Layer"], "remove": true }));
	assert!(pixel(&s, Vec2::ZERO).y > 0.99);
	// animation follows a new name
	let id = s.doc.objects.get(s.active().unwrap()).unwrap().data_id::<Drawing>().unwrap();
	r3d_2d::keys::set(&mut s.doc, id, "layers/Top/opacity", &[(1.0, 1.0, "linear")]);
	run(&mut s, "layer.rename", json!({ "name": "Above" }));
	let a = drawing(&s).anim.action;
	assert_eq!(s.doc.actions.get(a).unwrap().curves[0].path, "layers/Above/opacity");
	run(&mut s, "layer.duplicate", json!({}));
	assert_eq!(drawing(&s).active_layer, "Above.001");
	assert_eq!(s.doc.actions.get(a).unwrap().curves.len(), 2);
	run(&mut s, "layer.group", json!({ "layers": ["Above*"], "name": "G" }));
	run(&mut s, "layer.hide", json!({ "layers": ["G"] }));
	assert!(pixel(&s, Vec2::ZERO).x > 0.99);
	run(&mut s, "layer.hide", json!({ "layers": ["G"] }));
	run(&mut s, "layer.move", json!({ "layers": ["Layer"], "above": "G" }));
	assert!(pixel(&s, Vec2::ZERO).x > 0.99);
	run(&mut s, "layer.ungroup", json!({ "layers": ["G"] }));
	run(&mut s, "layer.lock", json!({ "layers": ["Layer"] }));
	assert!(fails(&mut s, "drawing.add_stroke", json!({ "layer": "Layer", "points": [[0, 0]] })).contains("locked"));
	run(&mut s, "layer.lock", json!({ "layers": ["Layer"], "on": false }));
	run(&mut s, "layer.activate", json!({ "layers": ["Layer"] }));
	run(&mut s, "layer.set", json!({ "location": [3, 0, 0] }));
	run(&mut s, "layer.merge_down", json!({}));
	let d = drawing(&s);
	assert_eq!(d.layers.len(), 2);
	assert!(pixel(&s, Vec2::new(3.0, 0.0)).x > 0.99);
	run(&mut s, "layer.add_effect", json!({ "kind": "blur", "params": { "size": 0.5 } }));
	assert!(pixel(&s, Vec2::new(3.0, 0.0)).w < 0.999);
	run(&mut s, "layer.remove_item", json!({ "name": "Blur" }));
	run(&mut s, "layer.add_modifier", json!({ "kind": "opacity", "params": { "factor": 0.0 } }));
	assert_eq!(drawing(&s).layer(&drawing(&s).active_layer).unwrap().modifiers[0].kind, "draw_opacity");
	run(&mut s, "layer.delete", json!({ "layers": ["*"] }));
	assert!(drawing(&s).layers.is_empty());
}

#[test]
fn timeline() {
	let mut s = session();
	for (f, x) in [(1, 0.0), (5, 1.0), (9, 2.0)] {
		s.doc.active_scene_mut().frame = f as f64;
		run(&mut s, "frame.insert", json!({}));
		run(&mut s, "drawing.add_stroke", json!({ "points": [[x, 0], [x + 1.0, 0]], "name": "k" }));
	}
	assert_eq!(frames(&s), [1, 5, 9]);
	s.doc.active_scene_mut().frame = 3.0;
	run(&mut s, "frame.interpolate", json!({}));
	assert_eq!(frames(&s), [1, 3, 5, 9]);
	assert!((strokes(&s)[0].points[0].x - 0.5).abs() < 1e-5);
	s.undo();
	run(&mut s, "frame.tween", json!({ "tween": "linear" }));
	let d = drawing(&s);
	assert!((r3d_2d::eval::strokes_at(&d.layers[0], 2.0)[0].points[0].x - 0.25).abs() < 1e-5);
	run(&mut s, "frame.exposure", json!({ "step": 2 }));
	assert_eq!(frames(&s), [1, 3, 5]);
	run(&mut s, "frame.hold", json!({ "frame": 3, "frames": 6 }));
	assert_eq!(frames(&s), [1, 3, 9]);
	run(&mut s, "frame.reverse", json!({}));
	s.doc.active_scene_mut().frame = 1.0;
	assert_eq!(strokes(&s)[0].points[0].x, 2.0);
	run(&mut s, "frame.move", json!({ "frame": 9, "to": 4 }));
	assert_eq!(frames(&s), [1, 3, 4]);
	run(&mut s, "frame.copy", json!({ "which": "all" }));
	s.doc.active_scene_mut().frame = 21.0;
	run(&mut s, "frame.paste", json!({}));
	assert_eq!(frames(&s), [1, 3, 4, 21, 23, 24]);
	run(&mut s, "frame.select", json!({ "range": [20, 30] }));
	run(&mut s, "frame.delete", json!({ "which": "selected" }));
	assert_eq!(frames(&s), [1, 3, 4]);
	run(&mut s, "frame.duplicate", json!({ "frame": 1, "to": 30 }));
	run(&mut s, "frame.duplicate", json!({ "frame": 1, "to": 31 }));
	assert_eq!(run(&mut s, "frame.clean", json!({}))["deleted"], 1);
	// curves stay with their drawing when others are put before it
	let id = s.doc.objects.get(s.active().unwrap()).unwrap().data_id::<Drawing>().unwrap();
	r3d_2d::keys::set(&mut s.doc, id, "layers/Layer/frames/1/strokes/k/width", &[(1.0, 1.0, "linear")]);
	run(&mut s, "frame.insert", json!({ "frame": 2 }));
	assert_eq!(s.doc.actions.get(drawing(&s).anim.action).unwrap().curves[0].path, "layers/Layer/frames/2/strokes/k/width");
	// several layers go back to their names, the distances between them stay
	run(&mut s, "layer.add", json!({ "name": "Ink" }));
	run(&mut s, "frame.insert", json!({ "layers": ["Ink"], "frame": 7 }));
	let r = run(&mut s, "frame.copy", json!({ "layers": ["*"], "which": "all" }));
	assert_eq!(r["layers"].as_array().unwrap().len(), 2);
	let r = run(&mut s, "frame.paste", json!({ "frame": 101 }));
	let of = |n: &str| r["layers"].as_array().unwrap().iter().find(|l| l["layer"] == n).unwrap()["frames"].as_array().unwrap().iter().filter_map(|f| f.as_i64()).filter(|f| *f > 100).collect::<Vec<_>>();
	assert!(of("Layer")[0] == 101 && of("Ink").contains(&107), "{r}");
	s.undo();
	run(&mut s, "layer.delete", json!({ "layers": ["Ink"] }));
	run(&mut s, "layer.activate", json!({ "layers": ["Layer"] }));
	// copies of strokes into every drawing
	run(&mut s, "stroke.copy", json!({ "frame": 1, "strokes": ["*"] }));
	run(&mut s, "stroke.paste", json!({ "frames": "all" }));
	assert!(drawing(&s).layers[0].frames.iter().all(|f| !f.strokes.is_empty()));
	s.doc.active_scene_mut().frame = 1.0;
	assert_eq!(run(&mut s, "frame.jump", json!({}))["frame"], 2.0);
}

#[test]
fn lips_and_time() {
	let mut s = session();
	for (f, n) in [(1, "rest"), (2, "open"), (3, "wide")] {
		run(&mut s, "frame.insert", json!({ "frame": f, "name": n }));
		run(&mut s, "drawing.add_stroke", json!({ "frame": f, "points": [[f, 0], [f, 1]] }));
	}
	let j = run(&mut s, "layer.lip_sync", json!({ "text": "0.00\tX\n0.20\tD\n0.50\tB\n", "map": { "X": "rest", "D": "wide", "B": "open" }, "start": 1 }));
	assert_eq!((j["cues"].as_u64(), j["missing_drawings"].as_array().unwrap().len()), (Some(3), 0));
	let l = drawing(&s).layers[0].clone();
	let at = |t: f64| r3d_2d::eval::strokes_at(&l, t)[0].points[0].x;
	assert_eq!([at(1.0), at(6.0), at(7.0), at(15.0), at(16.0), at(99.0)], [1.0, 1.0, 3.0, 3.0, 2.0, 2.0]);
	run(&mut s, "layer.lip_sync", json!({ "text": "MohoSwitch1\n1 rest\n5 open\n", "start": 1 }));
	assert_eq!(drawing(&s).layers[0].cues[1].frame, 5.0);
	s.doc.set_json("drawings/D/layers/Layer/cues", &json!([])).unwrap();
	run(&mut s, "layer.time", json!({ "repeat": "loop" }));
	let l = drawing(&s).layers[0].clone();
	assert_eq!((1..8).map(|t| r3d_2d::eval::strokes_at(&l, t as f64)[0].points[0].x).collect::<Vec<_>>(), [1.0, 2.0, 3.0, 1.0, 2.0, 3.0, 1.0]);
	run(&mut s, "layer.time", json!({ "remap": [[1, 3], [10, 1]], "repeat": "none" }));
	let mut doc = s.doc.clone();
	r3d_anim::Plan::new(&doc).apply(&mut doc, 10.0);
	let d = doc.drawings.iter().next().unwrap().1;
	assert_eq!(r3d_2d::eval::strokes_at(&d.layers[0], 10.0)[0].points[0].x, 1.0);
}

#[test]
fn text() {
	let mut s = session();
	let j = run(&mut s, "text.add", json!({ "text": "ışık iğne", "size": 1, "color": "red", "align": "center", "case": "upper" }));
	let p = j["path"].as_str().unwrap().to_string();
	assert_eq!(run(&mut s, "text.measure", json!({}))["texts"][0]["text"], "IŞIK İĞNE");
	run(&mut s, "text.set", json!({ "case": "none", "text": "kilo watt", "weight": 700, "color": "#00ff00" }));
	run(&mut s, "text.style", json!({ "from": 5, "to": 9, "color": "blue", "underline": true }));
	assert_eq!(run(&mut s, "text.edit", json!({ "from": 0, "to": 4, "insert": "Giga" }))["text"], "Giga watt");
	run(&mut s, "text.edit", json!({ "from": 0, "insert": "x " }));
	assert_eq!(s.doc.get_json(&format!("{p}/params/styles/0/from")).unwrap(), json!(7));
	run(&mut s, "text.count", json!({ "to": 1234, "duration": 10, "text": "{value:,.0} km", "ease": "linear" }));
	let mut doc = s.doc.clone();
	r3d_anim::Plan::new(&doc).apply(&mut doc, 11.0);
	assert_eq!(doc.get_value(&format!("{p}/params/value")).unwrap(), Value::Float(1234.0));
	for e in ["rise", "pop", "blur", "type", "decode", "wave", "spread"] {
		run(&mut s, "text.animate", json!({ "preset": e, "start": 5, "duration": 20 }));
	}
	assert!(fails(&mut s, "text.animate", json!({ "preset": "explode" })).contains("rise"));
	assert!(fails(&mut s, "text.add", json!({ "txt": "a" })).contains("no setting 'txt'"));
	run(&mut s, "text.on_path", json!({ "path": "Curve" }));
	assert!(run(&mut s, "text.fonts", json!({}))["count"].as_u64().unwrap() > 0);
	run(&mut s, "text.font_info", json!({ "font": "sans-serif" }));
}

#[test]
fn rigs() {
	let mut s = session();
	run(&mut s, "drawing.add_stroke", json!({ "points": (0..=20).map(|i| [i as f32 * 0.1, 0.0]).collect::<Vec<_>>() }));
	run(&mut s, "drawing.add_pins", json!({ "at": [[0, 0], [1, 0], [2, 0]] }));
	run(&mut s, "drawing.move_pin", json!({ "index": 2, "to": [2, 1], "key": true }));
	let shown = |s: &Session, i: usize| {
		let d = drawing(s);
		r3d_2d::eval::pieces(&r3d_2d::eval::Ctx::new(&s.doc, d, 1.0), &d.layers[0])[0].s.points.to_vec()[i]
	};
	let n = { let d = drawing(&s); r3d_2d::eval::pieces(&r3d_2d::eval::Ctx::new(&s.doc, d, 1.0), &d.layers[0])[0].s.points.len() };
	assert!(shown(&s, n - 1).abs_diff_eq(glam::Vec3::new(2.0, 1.0, 0.0), 0.05) && shown(&s, 0).length() < 0.05);
	assert_eq!(s.doc.actions.iter().next().unwrap().1.curves.len(), 2);
	run(&mut s, "layer.remove_item", json!({ "name": "Pins" }));
	run(&mut s, "drawing.add_cage", json!({ "points": [[-1, -1], [3, -1], [3, 1], [-1, 1]] }));
	run(&mut s, "drawing.move_pin", json!({ "index": 2, "to": [3, 3] }));
	run(&mut s, "layer.remove_item", json!({ "name": "Cage" }));
	run(&mut s, "drawing.add_cage", json!({ "kind": "lattice" }));
	assert_eq!(s.doc.lattices.iter().next().unwrap().1.points_u, 4);
	run(&mut s, "stroke.weights", json!({ "strokes": ["*"], "group": "Tip", "weight": 0.5 }));
	assert_eq!(strokes(&s)[0].groups["Tip"][3], 0.5);
	assert!(fails(&mut s, "drawing.bind_armature", json!({ "armature": "D" })).contains("armature"));
}

#[test]
fn to_objects_and_back() {
	let mut s = session();
	run(&mut s, "shape.rectangle", json!({ "width": 2, "height": 1, "fill": "red" }));
	run(&mut s, "drawing.to_mesh", json!({ "name": "M" }));
	let m = s.doc.objects.get(s.active().unwrap()).unwrap().data_id::<Mesh>().unwrap();
	assert!(s.doc.meshes.get(m).unwrap().faces() > 0);
	run(&mut s, "drawing.from_objects", json!({}));
	assert!(!strokes(&s).is_empty());
	run(&mut s, "drawing.to_curve", json!({ "name": "C" }));
	run(&mut s, "drawing.from_objects", json!({}));
	assert_eq!(strokes(&s).len(), 1);
	run(&mut s, "drawing.use_surface", json!({}));
	assert_eq!(drawing(&s).shading, DrawingShading::Surface);
}

/// A camera at (0, -10, 0) that looks along +y.
fn camera(s: &mut Session) {
	let c = s.doc.add(Camera::default());
	let mut o = Object::new("Cam", Some(c.into()));
	o.location = glam::Vec3::new(0.0, -10.0, 0.0);
	o.rotation_euler = glam::Vec3::new(std::f32::consts::FRAC_PI_2, 0.0, 0.0);
	let id = s.doc.spawn(o, None);
	s.doc.active_scene_mut().camera = id;
}
fn cube(s: &mut Session, name: &str, at: [f32; 3]) {
	let m = Mesh { positions: vec![glam::Vec3::splat(-1.0), glam::Vec3::splat(1.0)].into(), ..Default::default() };
	let m = s.doc.add(m);
	let mut o = Object::new(name, Some(m.into()));
	o.location = at.into();
	s.doc.spawn(o, None);
}

#[test]
fn callouts() {
	let mut s = session();
	camera(&mut s);
	cube(&mut s, "Cube", [0.0, 0.0, 0.0]);
	assert!(fails(&mut s, "callout.add", json!({ "text": "x" })).contains("point at"));
	let j = run(&mut s, "callout.add", json!({ "at": "Cube", "text": "Würfel", "look": "technical", "offset": [120, 80] }));
	assert_eq!((j["drawing"].as_str(), j["name"].as_str()), (Some("Labels"), Some("Würfel")));
	let d = drawing(&s);
	assert!(d.screen_space && d.canvas == Vec2::new(1920.0, 1080.0));
	let k = &strokes(&s)[0];
	assert_eq!((k.params["box"].as_str(), k.params["offset"].vec4().x), (Some("outline"), 120.0));
	assert!(fails(&mut s, "callout.add", json!({ "at": "Cube", "look": "loud" })).contains("technical"));
	assert!(fails(&mut s, "callout.add", json!({ "at": { "object": "Cube", "vertex": 7 } })).contains("2 vertices"));
	assert!(fails(&mut s, "callout.add", json!({ "at": "Cube", "colour": 1 })).contains("no setting"));
	run(&mut s, "callout.badge", json!({ "at": [1, 0, 1], "text": "3" }));
	run(&mut s, "callout.highlight", json!({ "at": "Cube", "form": "corners" }));
	run(&mut s, "callout.dimension", json!({ "a": [-1, 0, 0], "b": { "object": "Cube", "point": [1, 0, 0] }, "text": "{length:.1} m" }));
	assert!(fails(&mut s, "callout.dimension", json!({ "a": [-1, 0, 0] })).contains("second point"));
	run(&mut s, "callout.angle", json!({ "a": [1, 0, 0], "corner": [0, 0, 0], "b": [0, 0, 1] }));
	assert_eq!(strokes(&s).len(), 5);
	// what is seen through the camera
	let shown = |s: &Session, t: f64| {
		let world = r3d_eval::World::new(&s.doc);
		let lens = r3d_eval::lens(&s.doc, &world, r3d_eval::camera_at(&s.doc, t), 16.0 / 9.0).unwrap();
		r3d_2d::paint(&s.doc, t, &r3d_2d::View::of(&lens, 480, 270), None)
	};
	let p = shown(&s, 1.0);
	assert!(p.px.iter().all(|c| c.is_finite()) && p.px.iter().filter(|c| c.w > 0.5).count() > 200);
	// the marker sits on the cube's middle, which is the middle of the picture
	assert!(p.get(240, 135).w > 0.9);
	// write-on
	let j = run(&mut s, "callout.animate", json!({ "strokes": ["*"], "in": 10, "out": 60, "duration": 10, "stagger": 2, "style": "draw" }));
	assert_eq!(j["callouts"].as_array().unwrap().len(), 5);
	let at = |s: &Session, t: f64| {
		let mut d = s.doc.clone();
		r3d_anim::Plan::new(&s.doc).apply(&mut d, t);
		let id = d.drawings.ids().into_iter().find(|i| d.drawings.get(*i).unwrap().screen_space).unwrap();
		d.drawings.get(id).unwrap().layers[0].frames[0].strokes.iter().map(|s| s.params["progress"].f32()).collect::<Vec<_>>()
	};
	assert_eq!((at(&s, 10.0)[0], at(&s, 20.0)[0], at(&s, 20.0)[1]), (0.0, 1.0, 0.8));
	assert_eq!((at(&s, 45.0)[4], at(&s, 80.0)[4]), (1.0, 0.0));
	// looks
	run(&mut s, "callout.save_style", json!({ "strokes": [0], "look": "mine" }));
	assert_eq!(run(&mut s, "callout.styles", json!({}))["saved"], json!(["mine"]));
	run(&mut s, "callout.add", json!({ "at": [2, 0, 0], "text": "Two", "look": "mine" }));
	assert_eq!(strokes(&s)[5].params["box"].as_str(), Some("outline"));
	assert!(!strokes(&s)[5].params.contains_key("bone") || strokes(&s)[5].params["bone"].as_str() == Some(""));
	run(&mut s, "callout.apply_style", json!({ "strokes": ["Two"], "look": "tag" }));
	assert_eq!((strokes(&s)[5].params["box"].as_str(), strokes(&s)[5].params["text"].as_str()), (Some("fill"), Some("Two")));
}

#[test]
fn labels_make_room_for_each_other() {
	let mut s = session();
	camera(&mut s);
	for (i, x) in [0.0, 0.15, 0.3, 0.45, 0.6, 3.4].iter().enumerate() {
		run(&mut s, "callout.add", json!({ "at": [x, 0, 0.1 * i as f32], "text": format!("Label number {i}"), "progress": 1 }));
	}
	let boxes = |s: &Session| -> Vec<(Vec2, Vec2)> {
		let world = r3d_eval::World::new(&s.doc);
		let lens = r3d_eval::lens(&s.doc, &world, r3d_eval::camera_at(&s.doc, 1.0), 16.0 / 9.0).unwrap();
		let v = r3d_2d::View::of(&lens, 1920, 1080);
		let d = drawing(s);
		let c = r3d_2d::eval::Ctx { world: Some(&world), view: Some(&v), ..r3d_2d::eval::Ctx::new(&s.doc, d, 1.0) };
		let def = r3d_2d::shape::def("callout").unwrap();
		strokes(s)
			.iter()
			.map(|k| {
				let g = r3d_2d::shape::Get { def: &def, p: &k.params };
				let p = r3d_2d::callout::spot(&c, &d.layers[0], r3d_2d::callout::place(&c, &g, "").unwrap()).unwrap().0.truncate();
				let b = r3d_2d::callout::label_box(&c, k, g.v2("offset"));
				(b.0 + p, b.1 + p)
			})
			.collect()
	};
	let overlaps = |b: &[(Vec2, Vec2)]| (0..b.len()).flat_map(|i| (0..i).map(move |j| (i, j))).filter(|(i, j)| b[*i].0.cmplt(b[*j].1).all() && b[*j].0.cmplt(b[*i].1).all()).count();
	assert!(overlaps(&boxes(&s)) > 3);
	let j = run(&mut s, "callout.arrange", json!({}));
	assert_eq!((j["still_crowded"].as_u64(), overlaps(&boxes(&s))), (Some(0), 0), "{j}");
	let half = Vec2::new(960.0, 540.0);
	assert!(boxes(&s).iter().all(|b| b.0.cmpge(-half).all() && b.1.cmple(half).all()));
	// doing it again leaves them where they are
	let old = boxes(&s);
	run(&mut s, "callout.arrange", json!({}));
	assert_eq!(old, boxes(&s));
}

#[test]
fn files() {
	let dir = std::env::temp_dir().join(format!("r3d_2d_files_{}", std::process::id()));
	let at = |n: &str| dir.join(n).to_string_lossy().into_owned();
	let mut s = session();
	run(&mut s, "shape.rectangle", json!({ "width": 2, "height": 1, "fill": "red", "name": "Box" }));
	let j = run(&mut s, "drawing.export_image", json!({ "path": at("one.png"), "height": 50 }));
	assert_eq!(j["size"], json!([100, 50]));
	let p = ::image::open(at("one.png")).unwrap().into_rgba8();
	assert_eq!((p.get_pixel(50, 25).0, p.get_pixel(0, 0).0[3]), ([255, 0, 0, 255], 0));
	let j = run(&mut s, "drawing.export_image", json!({ "path": at("s/f_##.webp"), "start": 1, "end": 5, "step": 2, "width": 40 }));
	assert_eq!(j["frames"], 3);
	assert!(::image::open(at("s/f_05.webp")).unwrap().into_rgba8().get_pixel(20, 10).0 == [255, 0, 0, 255]);
	assert!(fails(&mut s, "drawing.export_image", json!({ "path": at("s.png"), "end": 5 })).contains("####"));
	run(&mut s, "drawing.export_image", json!({ "path": at("m.apng"), "end": 4, "width": 20 }));
	run(&mut s, "svg.export", json!({ "path": at("d.svg"), "canvas": false }));
	let j = run(&mut s, "svg.import", json!({ "path": at("d.svg"), "height": 1 }));
	assert_eq!((j["name"].as_str(), j["strokes"].as_u64()), (Some("d"), Some(1)));
	assert!(pixel(&s, Vec2::new(0.9, 0.4)).abs_diff_eq(Vec4::new(1.0, 0.0, 0.0, 1.0), 1e-3) && pixel(&s, Vec2::new(1.1, 0.0)).w == 0.0);
	// again into the same drawing: names stay apart
	run(&mut s, "svg.import", json!({ "path": at("d.svg"), "into": "active", "at": [0, 3] }));
	let d = drawing(&s);
	assert_eq!(d.layers.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), ["Layer", "Layer.001"]);
	assert!(fails(&mut s, "svg.import", json!({ "text": "<svg>" })).contains("SVG"));
	let j = run(&mut s, "lottie.export", json!({ "start": 1, "end": 3 }));
	assert_eq!((j["layers"].as_u64(), j["lottie"]["op"].as_u64()), (Some(2), Some(3)));
	std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn every_command_explains_itself() {
	let mut bad = Vec::new();
	let mut n = 0;
	for c in REG.iter().filter(|c| ["drawing.", "layer.", "frame.", "stroke.", "shape.", "text.", "callout.", "svg.", "lottie.", "motion."].iter().any(|p| c.id.starts_with(p))) {
		n += 1;
		if c.doc.len() < 12 {
			bad.push(format!("{}: no description", c.id));
		}
		for (k, p) in c.schema["properties"].as_object().into_iter().flatten() {
			// names that say it all need no sentence
			if p["description"].as_str().is_none_or(str::is_empty) {
				bad.push(format!("{}.{k}", c.id));
			}
		}
	}
	assert!(n > 150, "{n}");
	assert!(bad.is_empty(), "{}", bad.join(", "));
}

#[test]
fn files_keep_drawings_and_old_ones_load() {
	let mut s = session();
	run(&mut s, "drawing.add_stroke", json!({ "points": [[0, 0], [1, 1], [2, 0]], "pressure": [0.2, 1, 0.4], "name": "Line" }));
	run(&mut s, "shape.star", json!({ "gradient": { "colors": ["red", "blue"] } }));
	run(&mut s, "layer.add_effect", json!({ "kind": "glow" }));
	let d = drawing(&s).clone();
	let read = r3d_core::file::from_bytes(&r3d_core::file::to_bytes(&s.doc).unwrap()).unwrap();
	assert_eq!(read.drawings.iter().next().unwrap().1.layers, d.layers);
	// what was written before there were live shapes, gradients and layer modifiers
	let mut j = serde_json::to_value(&d).unwrap();
	let keep = |j: &mut Json, names: &[&str]| j.as_object_mut().unwrap().retain(|k, _| names.contains(&k.as_str()));
	let l = &mut j["layers"][0];
	keep(l, &["name", "parent", "visible", "locked", "opacity", "blend", "location", "rotation", "scale", "pivot", "frames", "effects"]);
	keep(&mut l["frames"][0], &["frame", "kind", "strokes", "selected"]);
	keep(&mut l["frames"][0]["strokes"][0], &["name", "points", "pressure", "opacity", "colors", "handles", "contours", "cyclic", "width", "cap", "join", "hardness", "stroke", "stroke_color", "fill", "fill_color", "dash", "trim_start", "trim_end", "material", "params"]);
	let old: Drawing = serde_json::from_value(j).unwrap();
	let (a, b) = (&old.layers[0].frames[0].strokes[0], &d.layers[0].frames[0].strokes[0]);
	assert_eq!((&a.points, &a.pressure, a.visible, a.alpha, a.scale), (&b.points, &b.pressure, true, 1.0, Vec2::ONE));
	assert_eq!((old.layers[0].time_scale, old.layers[0].time_offset), (1.0, 0.0));
}

#[test]
fn single_points() {
	let mut s = session();
	run(&mut s, "drawing.add_stroke", json!({ "points": [[0, 0], [1, 0], [2, 0]], "handles": [[0, 0, 0.3, 0], [0.7, -0.3, 1.3, 0.3], [1.7, 0, 2, 0]], "select": true }));
	run(&mut s, "stroke.move_point", json!({ "point": 1, "to": [1, 0.5] }));
	let k = &strokes(&s)[0];
	assert!(k.points[1].truncate() == Vec2::new(1.0, 0.5) && (k.handles[1][1] - 0.2).abs() < 1e-6 && (k.handles[1][4] - 0.8).abs() < 1e-6);
	// the handle on the other side turns along and keeps its length
	run(&mut s, "stroke.move_point", json!({ "point": 1, "to": [1, 1.5], "handle": "right" }));
	let h = strokes(&s)[0].handles[1];
	let len = (0.3f32 * 0.3 * 2.0).sqrt();
	assert!((h[0] - 1.0).abs() < 1e-5 && (h[1] - (0.5 - len)).abs() < 1e-5, "{h:?}");
	run(&mut s, "stroke.move_point", json!({ "point": 1, "to": [1.2, 0.5], "handle": "right", "other": "free" }));
	assert_eq!(strokes(&s)[0].handles[1][0], h[0]);
	assert!(fails(&mut s, "stroke.move_point", json!({ "point": 9 })).contains("3"));
	// a new point leaves the form as it was
	let before: Vec<Vec4> = (0..20).map(|i| pixel(&s, Vec2::new(i as f32 * 0.1, 0.1))).collect();
	let j = run(&mut s, "stroke.add_point", json!({ "at": [1.6, 0.2] }));
	assert_eq!(j["point"], 2);
	let k = &strokes(&s)[0];
	assert_eq!((k.points.len(), k.point_selected.to_vec()), (4, vec![0, 0, 1, 0]));
	let after: Vec<Vec4> = (0..20).map(|i| pixel(&s, Vec2::new(i as f32 * 0.1, 0.1))).collect();
	assert!(before.iter().zip(&after).all(|(a, b)| a.abs_diff_eq(*b, 0.02)));
	assert!(fails(&mut s, "stroke.add_point", json!({ "at": [50, 0], "radius": 0.1 })).contains("no line"));
}

#[test]
fn spaces_of_a_transform() {
	let mut s = session();
	run(&mut s, "drawing.add_stroke", json!({ "points": [[0, 0], [1, 0]], "select": true }));
	run(&mut s, "layer.set", json!({ "rotation": [0, 0, 90], "scale": [2, 2, 2] }));
	// to the right in the drawing is down in a layer that is turned
	run(&mut s, "stroke.transform", json!({ "translate": [1, 0, 0], "space": "drawing" }));
	assert!(strokes(&s)[0].points[0].truncate().abs_diff_eq(Vec2::new(0.0, -0.5), 1e-5), "{:?}", strokes(&s)[0].points[0]);
	// up in the world is up in the drawing, which stands upright
	run(&mut s, "drawing.transform", json!({ "translate": [0, 0, 2] }));
	assert!(strokes(&s)[0].points[0].truncate().abs_diff_eq(Vec2::new(1.0, -0.5), 1e-5), "{:?}", strokes(&s)[0].points[0]);
	run(&mut s, "stroke.transform", json!({ "axis": [0, 0, 1], "angle": 90, "center": [0, 0, 0], "space": "drawing" }));
	assert!(strokes(&s)[0].points[0].truncate().abs_diff_eq(Vec2::new(0.5, 1.0), 1e-5), "{:?}", strokes(&s)[0].points[0]);
	assert!(fails(&mut s, "stroke.transform", json!({ "space": "moon" })).contains("world"));
}

#[test]
fn picking_what_is_seen() {
	let mut s = session();
	run(&mut s, "text.add", json!({ "text": "i   i", "size": 1.0, "name": "T" }));
	run(&mut s, "layer.add", json!({ "name": "Top" }));
	run(&mut s, "shape.add", json!({ "kind": "rectangle", "at": [0, 3], "fill": "red", "name": "R" }));
	// between two letters, in another layer than the active one: that layer becomes active
	let b = run(&mut s, "text.measure", json!({ "layer": "Layer", "strokes": ["T"] }))["texts"][0]["box"].clone();
	let mid = |i: usize| (b[0][i].as_f64().unwrap() + b[1][i].as_f64().unwrap()) / 2.0;
	let j = run(&mut s, "stroke.pick", json!({ "at": [mid(0), mid(1)] }));
	assert_eq!((j["name"].as_str(), drawing(&s).active_layer.as_str()), (Some("T"), "Layer"));
	// pins bend the drawing: it is picked where it went
	run(&mut s, "drawing.add_pins", json!({ "layer": "Top", "at": [[-0.9, 2.1], [0.9, 2.1], [-0.9, 3.9], [0.9, 3.9]] }));
	for i in 0..4 {
		let p = [[-0.9, 2.1], [0.9, 2.1], [-0.9, 3.9], [0.9, 3.9]][i];
		run(&mut s, "drawing.move_pin", json!({ "layer": "Top", "index": i, "to": [p[0] + 5.0, p[1]] }));
	}
	assert_eq!(run(&mut s, "stroke.pick", json!({ "at": [5, 3] }))["name"], "R");
	assert!(run(&mut s, "stroke.pick", json!({ "at": [0, 3.05] })).is_null());
	run(&mut s, "drawing.remove_pin", json!({ "layer": "Top", "index": 1 }));
	assert!(fails(&mut s, "drawing.remove_pin", json!({ "layer": "Top", "index": 3 })).contains("3"));
	run(&mut s, "stroke.select", json!({ "layer": "Layer", "strokes": ["T"], "alone": true }));
	assert!(drawing(&s).layers.iter().flat_map(|l| &l.frames).flat_map(|f| f.strokes.iter()).filter(|k| k.selected).all(|k| k.name == "T"));
}

#[test]
fn palettes_and_guides() {
	let mut s = session();
	run(&mut s, "palette.add", json!({ "name": "Warm", "colors": ["red", "#ff8800"] }));
	assert_eq!(run(&mut s, "palette.add_color", json!({ "palette": "Warm", "color": "red" }))["index"], 0);
	run(&mut s, "palette.add_color", json!({ "palette": "Warm", "color": "blue" }));
	run(&mut s, "palette.remove_color", json!({ "palette": "Warm", "index": 1 }));
	assert_eq!(run(&mut s, "palette.list", json!({}))["Warm"].as_array().unwrap().len(), 2);
	assert_eq!(s.doc.get_value("scene/props/palettes/Warm/1").unwrap(), Value::Vec4(Vec4::new(0.0, 0.0, 1.0, 1.0)));
	for c in ["red", "red", "green"] {
		run(&mut s, "drawing.add_stroke", json!({ "points": [[0, 0], [1, 0]], "color": c }));
	}
	assert_eq!(run(&mut s, "palette.from_drawing", json!({}))["colors"], 2);
	run(&mut s, "palette.delete", json!({ "name": "Warm" }));
	assert!(fails(&mut s, "palette.delete", json!({ "name": "Warm" })).contains("D"));
	run(&mut s, "drawing.guides", json!({ "x": [0.5], "y": [1, 2] }));
	assert_eq!(run(&mut s, "drawing.guides", json!({ "x": [] })), json!({ "x": [], "y": [1.0, 2.0] }));
}

#[test]
fn brushes_fit_the_size_of_the_canvas() {
	let mut s = session();
	run(&mut s, "drawing.add", json!({ "name": "S", "screen": true }));
	run(&mut s, "drawing.add_stroke", json!({ "points": [[0, 0], [300, 0], [600, 10]], "brush": "ink" }));
	assert!((strokes(&s)[0].width - 0.03 * 216.0).abs() < 1e-3);
	run(&mut s, "drawing.add_stroke", json!({ "points": [[0, 0], [300, 0]], "brush": "ink", "brush_settings": { "width": 3 } }));
	assert_eq!(strokes(&s)[1].width, 3.0);
}
#[test]
fn eraser_through_all_layers() {
	let mut s = session();
	run(&mut s, "drawing.add_stroke", json!({ "points": [[-1, 0], [1, 0]] }));
	run(&mut s, "layer.add", json!({ "name": "Moved" }));
	run(&mut s, "layer.set", json!({ "layers": ["Moved"], "location": [5, 0, 0], "scale": [2, 2, 1] }));
	// in the drawing it lies where the first one does
	run(&mut s, "drawing.add_stroke", json!({ "points": [[-3, 0], [-2, 0]] }));
	run(&mut s, "drawing.erase", json!({ "path": [[0, 1], [0, -1]], "radius": 0.1, "all_layers": true }));
	let d = drawing(&s);
	for l in &d.layers {
		assert_eq!(l.frames[0].strokes.len(), 2, "{}", l.name);
	}
	let gap = d.layer("Moved").unwrap().frames[0].strokes[0].points.last().unwrap().x;
	assert!((gap + 2.55).abs() < 0.01, "half as wide in a layer twice as large: {gap}");
}
#[test]
fn drawings_pulled_apart_in_time() {
	let mut s = session();
	for f in [1, 3, 5] {
		run(&mut s, "frame.insert", json!({ "frame": f }));
	}
	run(&mut s, "frame.scale", json!({ "which": "all", "time": 2, "pivot": 1 }));
	assert_eq!(frames(&s), [1, 5, 9]);
	run(&mut s, "frame.scale", json!({ "which": "all", "time": 0.1, "pivot": 1 }));
	assert_eq!(frames(&s), [1, 2, 3], "every one keeps a frame");
}
/// The 3D view evaluates the same document again and again; every edit has to show.
#[test]
fn the_scene_follows_every_edit() {
	let mut s = Session::new(REG.clone());
	let e = r3d_eval::Evaluator::new();
	run(&mut s, "drawing.add", json!({ "name": "S" }));
	let mut last = 0;
	for (id, p) in [("shape.add", json!({ "kind": "star", "fill": "white" })), ("text.add", json!({ "text": "In space", "size": 0.5 })), ("shape.add", json!({ "kind": "rectangle", "fill": "red" }))] {
		run(&mut s, id, p);
		let q = e.scene(&s.doc, &r3d_eval::Options { time: 1.0, render: false, aspect: 1.0, camera: Id::NONE });
		let n: usize = q.instances.iter().map(|i| i.mesh.positions.len()).sum();
		assert_ne!(n, last, "{id} does not show");
		last = n;
	}
}
/// The typing mark: one place per character, spaces and line ends included.
#[test]
fn the_typing_mark() {
	let mut s = session();
	run(&mut s, "drawing.add", json!({ "name": "S" }));
	for (t, w) in [("ab cd ", 0.0), ("ab\n\ncd\n", 0.0), ("office fi", 0.0), ("one two three four", 1.0), ("שלום ab", 0.0)] {
		run(&mut s, "text.add", json!({ "text": t, "size": 0.5, "box": [w, 0] }));
		let k = strokes(&s).last().unwrap().clone();
		let b = r3d_2d::text::block(&s.doc, &k.params, 1.0, 24.0).unwrap();
		let n = t.chars().count();
		assert_eq!(b.layout.stops.len(), n, "{t:?}");
		for i in 0..=n {
			let (x, top, bottom) = r3d_2d::text::caret(&b, i);
			assert!(x.is_finite() && top > bottom, "{t:?} {i}");
			let j = r3d_2d::text::letter_at(&b, Vec2::new(x, (top + bottom) * 0.5));
			let (y, at, _) = r3d_2d::text::caret(&b, j);
			// where writing directions meet one place belongs to two characters
			assert!(t.starts_with('ש') || (x - y).abs() < 1e-4 && (at == top || w > 0.0), "{t:?}: {i} at {x} gives {j} at {y}");
		}
	}
	let b = |t: &str| r3d_2d::text::block(&s.doc, &[("text".to_string(), Value::from(t)), ("size".to_string(), Value::from(0.5))].into_iter().collect(), 1.0, 24.0).unwrap();
	assert!(r3d_2d::text::caret(&b("a "), 2).0 > r3d_2d::text::caret(&b("a"), 1).0 + 0.05, "a space at the end moves the mark");
	assert!(r3d_2d::text::caret(&b("a\n"), 2).1 < r3d_2d::text::caret(&b("a"), 1).1 - 0.3, "a line end begins a new line");
}
