//! Pictures to look at: `cargo test -p r3d-2d --test look -- --ignored`, files land in `target/look`.
use r3d_2d::{Canvas, paint_drawing};
use r3d_core::glam::{Vec2, Vec3, Vec4};
use r3d_core::*;

fn save(name: &str, p: &r3d_2d::Picture) {
	let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/look");
	std::fs::create_dir_all(&dir).unwrap();
	::image::save_buffer(dir.join(format!("{name}.png")), &p.rgba8(), p.width as u32, p.height as u32, ::image::ExtendedColorType::Rgba8).unwrap();
}
fn doc(layers: Vec<DrawingLayer>) -> (Document, Id<Drawing>) {
	r3d_2d::init();
	let mut d = Document::new();
	let id = d.add(Drawing { layers, ..Default::default() });
	(d, id)
}
fn layer(name: &str, s: Vec<Stroke>) -> DrawingLayer {
	DrawingLayer { name: name.into(), frames: vec![DrawingFrame { strokes: s.into(), ..Default::default() }], ..Default::default() }
}
fn shape(kind: &str, at: (f32, f32), color: [f32; 3], set: &[(&str, Value)]) -> Stroke {
	Stroke {
		kind: kind.into(),
		location: Vec3::new(at.0, at.1, 0.0),
		fill: true,
		stroke: false,
		width: 0.03,
		fill_color: Vec4::new(color[0], color[1], color[2], 1.0),
		params: set.iter().map(|(k, v)| (k.to_string(), v.clone())).collect(),
		..Default::default()
	}
}
fn modifier(kind: &str, set: &[(&str, Value)]) -> Modifier {
	Modifier { name: kind.into(), kind: kind.into(), params: set.iter().map(|(k, v)| (k.to_string(), v.clone())).collect(), ..Default::default() }
}

#[test]
#[ignore]
fn shapes() {
	let mut v = Vec::new();
	for (n, d) in r3d_2d::shape::definitions().iter().filter(|d| d.category == "shape").enumerate() {
		let at = ((n % 6) as f32 * 1.6, -((n / 6) as f32) * 1.4);
		let mut s = shape(&d.id, at, [0.05, 0.35, 0.8], &[]);
		s.stroke = true;
		s.fill = matches!(d.id.as_str(), "rectangle" | "ellipse" | "pie" | "ring" | "polygon" | "star" | "bubble" | "cross" | "heart" | "gear");
		s.scale = Vec2::splat(match d.id.as_str() {
			"rectangle" | "bubble" | "line" | "arrow" | "polyline" => 0.6,
			"wave" => 0.45,
			"grid" => 0.33,
			_ => 1.0,
		});
		v.push(s);
	}
	let (d, id) = doc(vec![layer("a", v)]);
	let mut c = Canvas::fit(&d, id, 0.0, 1400, 700);
	c.paper = true;
	save("shapes", &paint_drawing(&d, id, Id::NONE, 0.0, &c));
}
#[test]
#[ignore]
fn text() {
	let t = |y: f32, size: f32, text: &str, more: &[(&str, Value)]| {
		let mut s = shape("text", (0.0, y), [0.02, 0.02, 0.03], &[("text", text.into()), ("size", size.into())]);
		s.params.extend(more.iter().map(|(k, v)| (k.to_string(), v.clone())));
		s
	};
	let mut grad = t(-3.2, 1.0, "Gradient Title", &[("weight", 800.into())]);
	grad.fill_paint = Paint { kind: PaintKind::Linear, stops: vec![GradientStop { position: 0.0, color: Vec4::new(1.0, 0.1, 0.05, 1.0) }, GradientStop { position: 1.0, color: Vec4::new(0.1, 0.1, 1.0, 1.0) }], ..Default::default() };
	let mut anim = t(-4.4, 0.8, "Animated letters", &[("weight", 700.into())]);
	anim.modifiers.push(modifier("draw_animator", &[("progress", 0.55.into()), ("offset", Vec3::new(0.0, -0.6, 0.0).into()), ("opacity", 0.0.into()), ("rotation", 0.6.into()), ("blur", 0.08.into())]));
	let mut outline = t(-5.5, 0.9, "Outline", &[("weight", 900.into())]);
	(outline.fill, outline.stroke, outline.width) = (false, true, 0.02);
	let (d, id) = doc(vec![layer(
		"a",
		vec![
			t(0.0, 0.8, "Accents: ÀÉÎÕÜŞĞÇ àéîõüşğç", &[]),
			t(-0.9, 0.5, "Kerning AV To, fi ffi; {value:,.2} 😀 שלום 日本語", &[("value", 1234567.891.into())]),
			t(-1.9, 0.4, "A paragraph in a box: words wrap at the width of the box and are justified on both sides.", &[("box", Vec2::new(6.0, 0.0).into()), ("align", "justify".into())]),
			grad,
			anim,
			outline,
			t(-5.5, 0.5, "Label", &[("background", "box".into()), ("align", "right".into()), ("cursor", "bar".into())]),
		],
	)]);
	let mut c = Canvas::fit(&d, id, 0.0, 1400, 900);
	c.paper = true;
	save("text", &paint_drawing(&d, id, Id::NONE, 0.0, &c));
}
#[test]
#[ignore]
fn effects() {
	let blob = |x: f32, c: [f32; 3]| shape("ellipse", (x, 0.0), c, &[]);
	let mut v = Vec::new();
	for (i, (k, set)) in [
		("blur", vec![]),
		("glow", vec![]),
		("shadow", vec![]),
		("rim", vec![]),
		("outline", vec![]),
		("pixelate", vec![]),
		("wave", vec![]),
		("swirl", vec![]),
		("ripple", vec![]),
		("turbulence", vec![]),
		("motion_blur", vec![]),
		("wipe", vec![("progress", Value::from(0.5))]),
	]
	.into_iter()
	.enumerate()
	{
		let mut l = layer(k, vec![blob(0.0, [0.9, 0.3, 0.05]), shape("star", (0.1, 0.1), [0.1, 0.5, 0.9], &[])]);
		l.location = Vec3::new((i % 6) as f32 * 1.6, -((i / 6) as f32) * 1.6, 0.0);
		l.effects.push(modifier(k, &set));
		v.push(l);
	}
	let (d, id) = doc(v);
	let mut c = Canvas::fit(&d, id, 0.0, 1400, 500);
	c.paper = true;
	save("effects", &paint_drawing(&d, id, Id::NONE, 0.0, &c));
}
#[test]
#[ignore]
fn modifiers() {
	let mut v = Vec::new();
	let hand = |i: i32| Stroke {
		points: (0..60).map(|k| k as f32 / 59.0).map(|t| Vec3::new(t * 1.2 - 0.6, (t * 9.0 + i as f32).sin() * 0.2, 0.0)).collect(),
		pressure: (0..60).map(|k| (k as f32 / 59.0 * std::f32::consts::PI).sin()).collect(),
		width: 0.06,
		..Default::default()
	};
	for (n, d) in r3d_2d::modify::definitions().into_iter().enumerate() {
		let set: &[(&str, Value)] = &match d.id.as_str() {
			"draw_build" => vec![("progress", 0.6.into())],
			"draw_trim" => vec![("end", 0.6.into())],
			"draw_repeat" => vec![("count", 4.into()), ("offset", Vec3::new(0.15, 0.1, 0.0).into()), ("end_opacity", 0.2.into())],
			"draw_offset" => vec![("rotation", 0.5.into())],
			"draw_thickness" => vec![("taper_end", 0.8.into())],
			"draw_opacity" => vec![("factor", 0.4.into())],
			"draw_color" => vec![("hue", 2.0.into())],
			"draw_animator" => vec![("progress", 0.3.into()), ("offset", Vec3::new(0.0, 0.3, 0.0).into()), ("by", "stroke".into())],
			"draw_length" => vec![("end", 0.3.into())],
			"draw_subdivide" => vec![("levels", 3.into())],
			_ => vec![],
		};
		let at = Vec3::new((n % 8) as f32 * 1.6, -((n / 8) as f32) * 1.5, 0.0);
		let mut l = layer(&d.id, vec![shape("rectangle", (0.0, -0.1), [0.9, 0.5, 0.1], &[("width", 0.7.into()), ("height", 0.5.into())]), hand(0)]);
		l.location = at;
		l.modifiers.push(modifier(&d.id, set));
		v.push(l);
	}
	let (d, id) = doc(v);
	let mut c = Canvas::fit(&d, id, 5.0, 1500, 800);
	c.paper = true;
	save("modifiers", &paint_drawing(&d, id, Id::NONE, 5.0, &c));
}
#[test]
#[ignore]
fn callouts() {
	use serde_json::json;
	let mut r = Registry::default();
	commands::register(&mut r);
	r3d_2d::register(&mut r);
	let mut s = Session::new(std::sync::Arc::new(r));
	let c = s.doc.active_scene_mut();
	(c.render.width, c.render.height) = (1920, 1080);
	let mut run = |id: &str, p: serde_json::Value| s.run(id, p).unwrap_or_else(|e| panic!("{id}: {e:#}"));
	run("object.add_camera", json!({ "location": [0, -10, 3], "look_at": [0, 0, 0] }));
	for (i, look) in ["clean", "minimal", "technical", "tag", "blueprint", "light"].iter().enumerate() {
		run("callout.add", json!({ "at": [i as f32 * 0.9 - 3.5, 0, 1.0 - i as f32 * 0.45], "text": format!("{look} éüşç"), "look": look, "offset": [130, 70] }));
	}
	for i in 0..5 {
		run("callout.badge", json!({ "at": [i as f32 * 0.7 - 3.5, 0, -1.8], "text": format!("{}", i + 1) }));
	}
	run("callout.dimension", json!({ "a": [1.5, 0, -1.5], "b": [3.8, 0, -0.5], "text": "{length:.2} m" }));
	run("callout.angle", json!({ "a": [3.5, 0, 1], "corner": [2, 0, 1], "b": [2.8, 0, 2.3] }));
	for (i, form) in ["ellipse", "rectangle", "corners"].iter().enumerate() {
		run("callout.highlight", json!({ "at": [i as f32 * 1.2 - 1.0, 0, 1.9], "form": form }));
	}
	let world = r3d_eval::World::new(&s.doc);
	let lens = r3d_eval::lens(&s.doc, &world, r3d_eval::camera_at(&s.doc, 1.0), 16.0 / 9.0).unwrap();
	let mut p = r3d_2d::paint(&s.doc, 1.0, &r3d_2d::View::of(&lens, 1920, 1080), None);
	p.px.iter_mut().for_each(|c| *c += Vec4::new(0.12, 0.13, 0.15, 1.0) * (1.0 - c.w));
	save("callouts", &p);
}
