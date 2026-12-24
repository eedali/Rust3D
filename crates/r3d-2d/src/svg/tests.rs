use super::export::{hex, number};
use super::*;
use crate::{Canvas, Picture, paint_drawing};
use r3d_core::glam::{Vec2, Vec3, Vec4};
use r3d_core::*;

fn load(svg: &str, o: &Import) -> (Document, Id<Drawing>, Imported) {
	crate::init();
	let mut doc = Document::new();
	let mut i = import(&mut doc, svg.as_bytes(), o).unwrap();
	let layers = std::mem::take(&mut i.layers);
	let id = doc.add(Drawing { layers, screen_mixing: true, ..Default::default() });
	(doc, id, i)
}
/// Painted at the size of the file: pixel for pixel.
fn show(doc: &Document, id: Id<Drawing>, w: usize, h: usize) -> Picture {
	paint_drawing(doc, id, Id::NONE, 1.0, &Canvas::new(w, h, Vec2::ZERO, 1.0))
}
fn read(svg: &str, w: usize, h: usize) -> Picture {
	let (d, id, i) = load(svg, &Import { scale: Some(1.0), ..Default::default() });
	assert!(i.lost.is_empty(), "{:?}", i.lost);
	show(&d, id, w, h)
}
fn far(a: &Picture, b: &Picture) -> f32 {
	assert_eq!((a.width, a.height), (b.width, b.height));
	a.px.iter().zip(&b.px).map(|(a, b)| (*a - *b).abs().max_element()).sum::<f32>() / a.px.len() as f32
}
fn save(name: &str, p: &Picture) {
	let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/look");
	let _ = std::fs::create_dir_all(&dir);
	let _ = std::fs::write(dir.join(format!("{name}.png")), png(p.width, p.height, &p.rgba8()));
}

const HEAD: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" "##;

#[test]
fn shapes_transforms_and_viewbox() {
	let p = read(&format!(r##"{HEAD} width="40" height="20" viewBox="0 0 80 40"><rect x="0" y="0" width="40" height="40" fill="#f00"/><g transform="translate(40 0) scale(2)"><path d="M0 0h20v20h-20z" fill="lime"/></g></svg>"##), 40, 20);
	assert!(p.get(5, 5).abs_diff_eq(Vec4::new(1.0, 0.0, 0.0, 1.0), 1e-4) && p.get(30, 15).abs_diff_eq(Vec4::new(0.0, 1.0, 0.0, 1.0), 1e-4));
	assert!(p.px.iter().all(|c| c.w > 0.999));
}
#[test]
fn holes_opacity_and_css() {
	let p = read(&format!(r##"{HEAD} width="40" height="40"><style>.a {{ fill: #fff; fill-rule: evenodd }}</style><path class="a" d="M0 0H40V40H0ZM10 10H30V30H10Z"/><rect x="10" y="10" width="20" height="20" opacity=".5"/></svg>"##), 40, 40);
	assert_eq!(p.get(5, 5), Vec4::ONE);
	assert!((p.get(20, 20).w - 0.5).abs() < 1e-3);
}
#[test]
fn group_opacity_does_not_add_up() {
	let p = read(&format!(r##"{HEAD} width="30" height="10"><g opacity=".5"><rect width="20" height="10" fill="red"/><rect x="10" width="20" height="10" fill="red"/></g></svg>"##), 30, 10);
	for x in [5, 15, 25] {
		assert!((p.get(x, 5).w - 0.5).abs() < 1e-3, "{x}");
	}
}
#[test]
fn clips_masks_and_gradients() {
	let p = read(
		&format!(
			r##"{HEAD} width="40" height="40"><defs>
			<clipPath id="c"><circle cx="20" cy="20" r="10"/></clipPath>
			<linearGradient id="g"><stop offset="0" stop-color="#fff"/><stop offset="1" stop-color="#000"/></linearGradient>
			<mask id="m"><rect width="40" height="40" fill="url(#g)"/></mask></defs>
			<rect width="40" height="40" fill="blue" clip-path="url(#c)"/>
			<rect width="40" height="8" fill="red" mask="url(#m)"/></svg>"##
		),
		40,
		40,
	);
	assert!(p.get(20, 20).z > 0.99 && p.get(12, 12).w < 0.01 && p.get(35, 35).w == 0.0);
	// brightness of the sRGB numbers: half way it is a half
	assert!((p.get(20, 4).w - 0.49).abs() < 0.02, "{}", p.get(20, 4));
	assert!(p.get(1, 4).w > 0.94 && p.get(38, 4).w < 0.05);
	let g = read(&format!(r##"{HEAD} width="41" height="10"><linearGradient id="g" gradientUnits="userSpaceOnUse" x2="41"><stop offset="0" stop-color="#000"/><stop offset="1" stop-color="#fff"/></linearGradient><rect width="41" height="10" fill="url(#g)"/></svg>"##), 41, 10);
	assert!((crate::raster::ink::srgb(g.get(20, 5).x) - 0.5).abs() < 0.01);
}
#[test]
fn uneven_strokes_patterns_and_pictures() {
	let p = read(&format!(r##"{HEAD} width="80" height="40"><g transform="scale(4 1)"><path d="M10 5V35" stroke="#000" stroke-width="2"/></g></svg>"##), 80, 40);
	let wide = (0..80).map(|x| p.get(x, 20).w).sum::<f32>();
	assert!((wide - 8.0).abs() < 0.05, "{wide}");
	let p = read(&format!(r##"{HEAD} width="40" height="20"><pattern id="p" width="10" height="10" patternUnits="userSpaceOnUse"><rect width="5" height="10" fill="red"/></pattern><rect width="40" height="20" fill="url(#p)"/></svg>"##), 40, 20);
	assert!(p.get(2, 5).w > 0.99 && p.get(7, 5).w < 0.01 && p.get(22, 15).x > 0.99 && p.get(27, 15).w < 0.01);
	let dot = uri_of(2, 1, &[255, 0, 0, 255, 0, 0, 255, 255]);
	let p = read(&format!(r##"{HEAD} width="40" height="20"><image width="40" height="20" preserveAspectRatio="none" xlink:href="{dot}"/></svg>"##), 40, 20);
	assert!(p.get(3, 10).x > 0.99 && p.get(36, 10).z > 0.99);
}
fn uri_of(w: usize, h: usize, rgba: &[u8]) -> String {
	use base64::Engine;
	format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(png(w, h, rgba)))
}
#[test]
fn texts_live_and_as_outlines() {
	let svg = format!(r##"{HEAD} width="200" height="60"><text x="100" y="40" text-anchor="middle" font-family="sans-serif" font-size="30">I<tspan fill="red" font-weight="bold">ğı</tspan>İ</text></svg>"##);
	let a = read(&svg, 200, 60);
	let (d, id, i) = load(&svg, &Import { scale: Some(1.0), live_text: true, ..Default::default() });
	assert!(i.lost.is_empty());
	let s = &d.drawings.get(id).unwrap().layers[0].frames[0].strokes[0];
	assert_eq!((s.kind.as_str(), s.params["text"].as_str().unwrap()), ("text", "Iğıİ"));
	let b = show(&d, id, 200, 60);
	assert!(a.px.iter().any(|c| c.w > 0.9));
	assert!(far(&a, &b) < 0.004, "{}", far(&a, &b));
}
#[test]
fn blur_and_shadow() {
	let (d, id, i) = load(
		&format!(
			r##"{HEAD} width="60" height="60"><filter id="b"><feGaussianBlur stdDeviation="3"/></filter><filter id="s"><feOffset in="SourceAlpha" dx="4" dy="5"/><feGaussianBlur stdDeviation="2"/><feColorMatrix values="0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 .25 0"/><feMerge><feMergeNode/><feMergeNode in="SourceGraphic"/></feMerge></filter>
			<g id="one" filter="url(#b)"><rect x="20" y="20" width="20" height="20"/></g><rect id="two" width="20" height="20" filter="url(#s)"/></svg>"##
		),
		&Import { scale: Some(1.0), ..Default::default() },
	);
	assert!(i.lost.is_empty(), "{:?}", i.lost);
	let l = &d.drawings.get(id).unwrap().layers;
	assert_eq!((l[0].name.as_str(), l[0].effects[0].kind.as_str(), l[0].effects[0].params["size"].f32()), ("one", "blur", 3.0));
	let e = &l[1].effects[0];
	assert_eq!((e.kind.as_str(), e.params["x"].f32(), e.params["y"].f32(), e.params["size"].f32(), e.params["color"].vec4().w), ("shadow", 4.0, -5.0, 2.0, 0.25));
}
#[test]
fn nonsense_is_an_error() {
	let mut d = Document::new();
	for s in ["", "hello", "<svg", "<html/>"] {
		assert!(import(&mut d, s.as_bytes(), &Import::default()).is_err(), "{s}");
	}
}

/// One of everything, in pixels of a 240 x 160 canvas.
fn scene() -> (Document, Id<Drawing>) {
	crate::init();
	let mut d = Document::new();
	let p = |k: &str, at: (f32, f32), set: &[(&str, Value)]| Stroke { kind: k.into(), location: Vec3::new(at.0, at.1, 0.0), params: set.iter().map(|(k, v)| (k.to_string(), v.clone())).collect(), width: 4.0, ..Default::default() };
	let red = Vec4::new(0.8, 0.05, 0.02, 1.0);
	let stops = |a: Vec4, b: Vec4| vec![GradientStop { position: 0.0, color: a }, GradientStop { position: 1.0, color: b }];
	let plain = vec![
		Stroke { fill: true, fill_color: red, ..p("rectangle", (-80.0, 40.0), &[("width", 50.0.into()), ("height", 40.0.into()), ("radius", 8.0.into())]) },
		Stroke { fill: true, stroke: false, fill_paint: Paint { kind: PaintKind::Radial, stops: stops(Vec4::ONE, Vec4::new(0.0, 0.1, 0.8, 1.0)), start: Vec2::splat(0.5), end: Vec2::new(1.0, 0.5), focus: Vec2::new(0.3, 0.2), ..Default::default() }, ..p("ellipse", (-20.0, 40.0), &[("width", 50.0.into()), ("height", 40.0.into())]) },
		Stroke { dash: vec![10.0, 7.0], cap: CapStyle::Butt, ..p("star", (40.0, 40.0), &[("radius", 26.0.into())]) },
		Stroke { trim_end: 0.6, stroke_color: red, alpha: 0.7, ..p("ellipse", (90.0, 40.0), &[("width", 40.0.into()), ("height", 40.0.into())]) },
		Stroke { points: vec![Vec3::new(-100.0, -40.0, 0.0), Vec3::new(-60.0, -10.0, 0.0), Vec3::new(-30.0, -50.0, 0.0)].into(), pressure: vec![0.2, 1.5, 0.4].into(), width: 8.0, ..Default::default() },
	];
	let text = vec![Stroke { stroke: false, fill: true, fill_color: Vec4::new(0.0, 0.2, 0.1, 1.0), ..p("text", (0.0, -30.0), &[("text", "Poem 42".into()), ("size", 28.0.into()), ("tracking", 20.0.into())]) }];
	let soft = vec![Stroke { points: vec![Vec3::new(60.0, -60.0, 0.0), Vec3::new(105.0, -60.0, 0.0)].into(), width: 14.0, hardness: 0.2, ..Default::default() }];
	let masked = vec![Stroke { fill: true, stroke: false, fill_paint: Paint { kind: PaintKind::Linear, stops: stops(red, Vec4::new(0.9, 0.8, 0.0, 0.5)), ..Default::default() }, ..p("rectangle", (-70.0, -65.0), &[("width", 90.0.into()), ("height", 24.0.into())]) }];
	let hole = vec![Stroke { fill: true, stroke: false, ..p("ellipse", (-70.0, -65.0), &[("width", 50.0.into()), ("height", 40.0.into())]) }];
	let layer = |n: &str, s: Vec<Stroke>| DrawingLayer { name: n.into(), frames: vec![DrawingFrame { strokes: s.into(), ..Default::default() }], ..Default::default() };
	let layers = vec![
		layer("plain", plain),
		DrawingLayer { parent: "up".into(), ..layer("text", text) },
		DrawingLayer { group: true, opacity: 0.8, rotation: Vec3::new(0.0, 0.0, 0.1), ..layer("up", Vec::new()) },
		layer("soft", soft),
		DrawingLayer { mask_only: true, ..layer("hole", hole) },
		DrawingLayer { masks: vec!["hole".into()], blend: BlendMode::Multiply, ..layer("masked", masked) },
	];
	let id = d.add(Drawing { layers, screen_space: true, screen_mixing: true, canvas: Vec2::new(240.0, 160.0), ..Default::default() });
	(d, id)
}
#[test]
fn there_and_back() {
	let (d, id) = scene();
	let a = show(&d, id, 240, 160);
	assert!(a.px.iter().filter(|c| c.w > 0.5).count() > 6000);
	for live in [false, true] {
		let (svg, lost) = export(&d, id, &Export { live_text: live, ..Default::default() }).unwrap();
		assert_eq!(lost.len(), 1, "{lost:?}");
		assert!(svg.contains("<text") == live && svg.contains("mix-blend-mode:multiply") && svg.contains("mask-type:alpha"));
		let (e, back, i) = load(&svg, &Import { scale: Some(1.0), live_text: live, ..Default::default() });
		assert!(i.lost.is_empty() && i.size == Vec2::new(240.0, 160.0));
		let b = show(&e, back, 240, 160);
		let f = far(&a, &b);
		if f > 0.004 {
			save("svg_a", &a);
			save("svg_b", &b);
		}
		assert!(f < 0.004, "live {live}: {f}");
	}
}
#[test]
fn numbers() {
	assert_eq!([number(1.0), number(0.5), number(-0.00001), number(1234.5678), number(f32::NAN), number(100.0)], ["1", "0.5", "0", "1234.568", "0", "100"]);
	assert_eq!(hex(Vec4::new(1.0, 0.0, 0.2158605, 1.0)), "#ff0080");
}
