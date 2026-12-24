//! Titles, lists, moving words, transitions.
use super::*;

#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct LowerThird {
	#[serde(flatten)]
	common: Common,
	/// First line: a name
	title: String,
	/// Second line: what the person does
	subtitle: String,
	/// bar, box, line, plain
	style: String,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct TitleCard {
	#[serde(flatten)]
	common: Common,
	/// Words in *stars* get the accent colour
	title: String,
	/// Smaller line below
	subtitle: String,
	/// center, left, frame, split
	style: String,
	/// How the letters come: rise, drop, fade, pop, blur, zoom, slide_left, slide_right, spread, type
	enter: String,
	/// Cover the picture behind with the panel colour
	backdrop: bool,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct List {
	#[serde(flatten)]
	common: Common,
	/// Words above the list
	title: String,
	/// The lines of the list
	items: Vec<String>,
	/// dot, number, check, dash, none
	marker: String,
	/// Panel behind the list (default true)
	backdrop: Option<bool>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Kinetic {
	#[serde(flatten)]
	common: Common,
	/// Words in *stars* get the accent colour
	text: String,
	/// flash (one word at a time), slam, stack, rise, pop, wave, bounce, blur, type, decode, spread, swing
	style: String,
	/// Size of the letters
	size: Option<f32>,
	/// 100 thin, 400 regular, 700 bold, 900 black
	weight: Option<i64>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Quote {
	#[serde(flatten)]
	common: Common,
	/// The words, without quotation marks
	text: String,
	/// Who said it
	author: String,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Transition {
	#[serde(flatten)]
	common: Common,
	/// wipe, iris, clock, blinds, push, fade
	style: String,
	/// left, right, up, down: where it moves to
	direction: String,
	/// Layer that goes; with `to` the transition is between layers, else colour covers the picture and clears it again
	from: String,
	/// Layer that comes
	to: String,
}

fn cap(words: &str, fallback: &str) -> String {
	if words.is_empty() { fallback.into() } else { words.into() }
}

fn lower_third(k: &mut Kit, a: &LowerThird) -> Result<()> {
	let title = cap(&a.title, "Name Surname");
	if a.common.at.is_none() {
		k.at = Vec2::new(-k.canvas.x * 0.5 + 110.0, -k.canvas.y * 0.5 + 190.0);
	}
	let big = Set { size: 54.0, weight: 700, color: k.color, align: "left", valign: "baseline", wrap: 0.0 };
	let small = Set { size: 32.0, weight: 400, color: fade(k.color, 0.75), ..big };
	let (t, u) = (k.measure(&title, &big, &[]).1, if a.subtitle.is_empty() { Vec2::ZERO } else { k.measure(&a.subtitle, &small, &[]).1 });
	let wide = t.x.max(u.x);
	let two = !a.subtitle.is_empty();
	let (y1, y2) = if two { (8.0, -42.0) } else { (-18.0, 0.0) };
	let x = match a.style.as_str() {
		"" | "bar" => {
			let h = if two { 112.0 } else { 70.0 };
			let b = k.shape("Bar", "rectangle", Vec2::new(4.0, 0.0), &[("width", 8.0.into()), ("height", h.into()), ("radius", 4.0.into())], filled(k.accent))?;
			k.length(&b, "height", (0.0, 0.5), 0.0, h, "expo_out");
			34.0
		}
		"box" => {
			let (w, h) = (wide + 76.0, if two { 136.0 } else { 88.0 });
			let b = k.shape("Panel", "rectangle", Vec2::ZERO, &[("width", w.into()), ("height", h.into()), ("radius", 10.0.into()), ("anchor", v2(0.0, 0.5))], filled(k.panel))?;
			k.length(&b, "width", (0.0, 0.6), 0.0, w, "expo_out");
			let e = k.shape("Edge", "rectangle", Vec2::ZERO, &[("width", 10.0.into()), ("height", h.into()), ("radius", 10.0.into()), ("anchor", v2(0.0, 0.5)), ("corners", Value::Vec4(Vec4::new(1.0, 0.0, 0.0, 1.0)))], filled(k.accent))?;
			k.length(&e, "height", (0.0, 0.4), 0.0, h, "expo_out");
			40.0
		}
		"line" => {
			let y = if two { -8.0 } else { -36.0 };
			let l = k.shape("Line", "line", Vec2::ZERO, &[("from", v3(0.0, y)), ("to", v3(wide + 40.0, y))], lined(k.accent, 5.0))?;
			k.draw(&l, (0.0, 0.7));
			0.0
		}
		"plain" => 0.0,
		x => bail!("style: '{x}' is not one of bar, box, line, plain"),
	};
	let (y1, y2) = if a.style == "line" && two { (14.0, -52.0) } else { (y1, y2) };
	let n = k.text("Title", &title, Vec2::new(x, y1), &big, &[])?;
	k.come(&n, "slide_right", "all", (0.2, 0.8));
	if two {
		let n = k.text("Subtitle", &a.subtitle, Vec2::new(x, y2), &small, &[])?;
		k.come(&n, "slide_right", "all", (0.35, 1.0));
	}
	Ok(())
}

fn title_card(k: &mut Kit, a: &TitleCard) -> Result<()> {
	let title = cap(&a.title, "Title");
	let left = matches!(a.style.as_str(), "left" | "split");
	if a.backdrop {
		let size = k.canvas;
		let b = k.shape("Backdrop", "rectangle", -k.at, &[("width", size.x.into()), ("height", size.y.into())], filled(k.panel.truncate().extend(1.0)))?;
		k.fade(&b, (0.0, 0.3));
	}
	let wrap = k.canvas.x * 0.8;
	let big = Set { size: 110.0, weight: 800, color: k.color, align: if left { "left" } else { "center" }, valign: "middle", wrap };
	let small = Set { size: 42.0, weight: 400, color: fade(k.color, 0.75), valign: "top", ..big };
	let b = k.measure(&title, &big, &[]);
	let (w, h) = ((b.1 - b.0).x, (b.1 - b.0).y);
	let x0 = if left { -wrap * 0.5 } else { 0.0 };
	let text_w = {
		let one = k.measure(&title, &Set { wrap: 0.0, ..big }, &[]);
		(one.1 - one.0).x.min(w.max(1.0))
	};
	let y = if a.subtitle.is_empty() { 0.0 } else { 34.0 };
	match a.style.as_str() {
		"" | "center" => {
			let l = k.shape("Line", "line", Vec2::new(0.0, y - h * 0.5 - 14.0), &[("from", v3(-60.0, 0.0)), ("to", v3(60.0, 0.0))], lined(k.accent, 7.0))?;
			k.draw(&l, (0.3, 0.8));
		}
		"left" => {
			let l = k.shape("Bar", "rectangle", Vec2::new(x0 - 40.0, y - if a.subtitle.is_empty() { 0.0 } else { 36.0 }), &[("width", 12.0.into()), ("height", (h + if a.subtitle.is_empty() { 0.0 } else { 90.0 }).into()), ("radius", 6.0.into())], filled(k.accent))?;
			k.length(&l, "height", (0.0, 0.5), 0.0, h + if a.subtitle.is_empty() { 0.0 } else { 90.0 }, "expo_out");
		}
		"frame" => {
			let (fw, fh) = (text_w + 180.0, h + if a.subtitle.is_empty() { 120.0 } else { 220.0 });
			let f = k.shape("Frame", "rectangle", Vec2::new(0.0, if a.subtitle.is_empty() { 0.0 } else { -4.0 }), &[("width", fw.into()), ("height", fh.into())], lined(k.accent, 6.0))?;
			k.draw(&f, (0.0, 0.7));
		}
		"split" => {
			let size = k.canvas;
			let p = k.shape("Panel", "rectangle", Vec2::new(-size.x * 0.5, 0.0) - k.at, &[("width", (size.x * 0.62).into()), ("height", size.y.into()), ("anchor", v2(0.0, 0.5))], filled(k.panel))?;
			k.length(&p, "width", (0.0, 0.5), 0.0, size.x * 0.62, "expo_in_out");
			let e = k.shape("Edge", "rectangle", Vec2::new(-size.x * 0.5 + size.x * 0.62, 0.0) - k.at, &[("width", 14.0.into()), ("height", size.y.into()), ("anchor", v2(0.0, 0.5))], filled(k.accent))?;
			k.length(&e, "height", (0.25, 0.6), 0.0, size.y, "expo_out");
		}
		x => bail!("style: '{x}' is not one of center, left, frame, split"),
	}
	let t = k.text("Title", &title, Vec2::new(x0, y), &big, &[])?;
	k.come(&t, if a.enter.is_empty() { "rise" } else { &a.enter }, "", (0.15, 0.85));
	if !a.subtitle.is_empty() {
		let t = k.text("Subtitle", &a.subtitle, Vec2::new(x0, y - h * 0.5 - 40.0), &small, &[])?;
		k.come(&t, "fade", "word", (0.5, 1.0));
	}
	Ok(())
}

fn list(k: &mut Kit, a: &List) -> Result<()> {
	if a.items.is_empty() {
		bail!("give the lines of the list in `items`");
	}
	let marker = if a.marker.is_empty() { "dot" } else { &a.marker };
	if !matches!(marker, "dot" | "number" | "check" | "dash" | "none") {
		bail!("marker: '{marker}' is not one of dot, number, check, dash, none");
	}
	let head = Set { size: 62.0, weight: 800, color: k.color, align: "left", valign: "middle", wrap: 0.0 };
	let item = Set { size: 42.0, weight: 500, ..head };
	let n = a.items.len();
	let wide = a.items.iter().map(|i| k.measure(i, &item, &[]).1.x).fold(0.0, f32::max) + if marker == "none" { 0.0 } else { 62.0 };
	let wide = wide.max(if a.title.is_empty() { 0.0 } else { k.measure(&a.title, &head, &[]).1.x });
	let step = 74.0;
	let top = if a.title.is_empty() { 0.0 } else { 104.0 };
	let h = top + step * n as f32;
	let (x0, y0) = (-wide * 0.5, h * 0.5);
	if a.backdrop.unwrap_or(true) {
		let (w, h) = (wide + 120.0, h + 84.0);
		let p = k.shape("Panel", "rectangle", Vec2::ZERO, &[("width", w.into()), ("height", h.into()), ("radius", 22.0.into())], filled(k.panel))?;
		k.length(&p, "height", (0.0, 0.35), 0.0, h, "expo_out");
		k.fade(&p, (0.0, 0.15));
	}
	if !a.title.is_empty() {
		let t = k.text("Title", &a.title, Vec2::new(x0, y0 - 36.0), &head, &[])?;
		k.come(&t, "rise", "all", (0.1, 0.4));
		let l = k.shape("Line", "line", Vec2::new(x0, y0 - 84.0), &[("from", v3(0.0, 0.0)), ("to", v3(90.0, 0.0))], lined(k.accent, 6.0))?;
		k.draw(&l, (0.2, 0.5));
	}
	for (i, words) in a.items.iter().enumerate() {
		let y = y0 - top - step * (i as f32 + 0.5);
		let part = turn(i, n, 0.25, 1.0);
		let mid = (part.0 + part.1) * 0.5;
		match marker {
			"dot" => {
				let m = k.shape(&format!("Dot {}", i + 1), "ellipse", Vec2::new(x0 + 12.0, y), &[("width", 16.0.into()), ("height", 16.0.into())], filled(k.accent))?;
				k.pop(&m, (part.0, mid));
			}
			"check" => {
				let m = k.shape(&format!("Check {}", i + 1), "check", Vec2::new(x0 + 16.0, y), &[("size", 34.0.into())], lined(k.accent, 6.0))?;
				k.draw(&m, (part.0, part.1));
			}
			"dash" => {
				let m = k.shape(&format!("Dash {}", i + 1), "line", Vec2::new(x0, y), &[("from", v3(0.0, 0.0)), ("to", v3(30.0, 0.0))], lined(k.accent, 6.0))?;
				k.draw(&m, (part.0, mid));
			}
			"number" => {
				let m = k.text(&format!("Number {}", i + 1), &format!("{}", i + 1), Vec2::new(x0 + 16.0, y), &Set { weight: 800, color: k.accent, align: "center", ..item }, &[])?;
				k.come(&m, "pop", "all", (part.0, mid));
			}
			_ => {}
		}
		let t = k.text(&format!("Item {}", i + 1), words, Vec2::new(x0 + if marker == "none" { 0.0 } else { 62.0 }, y), &item, &[])?;
		k.come(&t, "slide_left", "all", part);
	}
	Ok(())
}

fn kinetic(k: &mut Kit, a: &Kinetic) -> Result<()> {
	let words = cap(&a.text, "Words that *move*");
	let set = Set { size: a.size.unwrap_or(150.0), weight: a.weight.unwrap_or(900), color: k.color, align: "center", valign: "middle", wrap: 0.0 };
	let style = if a.style.is_empty() { "rise" } else { &a.style };
	let list: Vec<&str> = words.split_whitespace().collect();
	let n = list.len();
	match style {
		"flash" => {
			for (i, w) in list.iter().enumerate() {
				let t = k.text(&format!("Word {}", i + 1), w, Vec2::ZERO, &set, &[])?;
				let (a, b) = (i as f64 / n as f64, (i + 1) as f64 / n as f64);
				k.track(&t, "scale", (a, a + (b - a) * 0.5), Vec2::splat(1.35), Vec2::ONE, "expo_out");
				// on and off at once; the last one stays
				let path = format!("{}/alpha", keys::stroke(&k.layer, 0, &t));
				let (s, e) = (k.start + a * k.dur, k.start + b * k.dur);
				let mut on = vec![(k.start - 1.0, 0.0, "hold"), (s, 1.0, "hold")];
				if i + 1 < n {
					on.push((e, 0.0, "hold"));
				} else if let Some(h) = k.hold {
					on.push((k.start + k.dur + h, 0.0, "hold"));
				}
				keys::set(&mut k.s.doc, k.id, &path, &on);
			}
		}
		"slam" | "stack" => {
			// each word a line of its own, all as wide as the widest
			let sizes: Vec<Vec2> = list.iter().map(|w| { let b = k.measure(w, &set, &[]); b.1 - b.0 }).collect();
			let wide = sizes.iter().map(|s| s.x).fold(1.0, f32::max);
			let scale: Vec<f32> = sizes.iter().map(|s| if style == "stack" { (wide / s.x.max(1.0)).min(3.0) } else { 1.0 }).collect();
			let heights: Vec<f32> = scale.iter().map(|k| set.size * k * 0.92).collect();
			let mut y = heights.iter().sum::<f32>() * 0.5;
			for (i, w) in list.iter().enumerate() {
				y -= heights[i] * 0.5;
				let t = k.text(&format!("Word {}", i + 1), w, Vec2::new(0.0, y), &Set { size: set.size * scale[i], ..set }, &[])?;
				y -= heights[i] * 0.5;
				let part = turn(i, n, 0.0, 1.0);
				if style == "slam" {
					k.track(&t, "scale", part, Vec2::splat(2.6), Vec2::ONE, "expo_out");
					k.track(&t, "alpha", (part.0, part.0 + (part.1 - part.0) * 0.4), 0.0, 1.0, "linear");
				} else {
					k.come(&t, "rise", "letter", part);
				}
			}
		}
		_ => {
			let t = k.text("Text", &words, Vec2::ZERO, &Set { wrap: k.canvas.x * 0.9, ..set }, &[])?;
			k.come(&t, style, if matches!(style, "blur" | "swing") { "word" } else { "" }, (0.0, 1.0));
			if style == "wave" {
				k.come(&t, "fade", "", (0.0, 1.0));
			}
		}
	}
	Ok(())
}

fn quote(k: &mut Kit, a: &Quote) -> Result<()> {
	let words = cap(&a.text, "A sentence worth reading twice.");
	let set = Set { size: 64.0, weight: 500, color: k.color, align: "left", valign: "middle", wrap: 1150.0 };
	let b = k.measure(&words, &set, &[]);
	let h = (b.1 - b.0).y;
	let x0 = -575.0;
	let m = k.text("Mark", "\u{201c}", Vec2::new(x0 - 20.0, h * 0.5 + 34.0), &Set { size: 220.0, weight: 800, color: k.accent, valign: "middle", wrap: 0.0, ..set }, &[])?;
	k.come(&m, "pop", "all", (0.0, 0.4));
	let t = k.text("Quote", &words, Vec2::new(x0, 0.0), &set, &[])?;
	k.come(&t, "fade", "word", (0.15, 0.85));
	if !a.author.is_empty() {
		let y = -h * 0.5 - 56.0;
		let l = k.shape("Line", "line", Vec2::new(x0, y), &[("from", v3(0.0, 0.0)), ("to", v3(60.0, 0.0))], lined(k.accent, 5.0))?;
		k.draw(&l, (0.6, 0.9));
		let t = k.text("Author", &a.author, Vec2::new(x0 + 84.0, y), &Set { size: 38.0, weight: 600, color: fade(k.color, 0.8), wrap: 0.0, ..set }, &[])?;
		k.come(&t, "slide_right", "all", (0.65, 1.0));
	}
	Ok(())
}

fn transition(s: &mut Session, a: Transition) -> Result<Json> {
	let way = match a.direction.as_str() {
		"" | "right" => Vec2::X,
		"left" => Vec2::NEG_X,
		"up" => Vec2::Y,
		"down" => Vec2::NEG_Y,
		x => bail!("direction: '{x}' is not one of left, right, up, down"),
	};
	let style = if a.style.is_empty() { "wipe" } else { a.style.as_str() };
	if !matches!(style, "wipe" | "iris" | "clock" | "blinds" | "push" | "fade") {
		bail!("style: '{style}' is not one of wipe, iris, clock, blinds, push, fade");
	}
	if !a.from.is_empty() || !a.to.is_empty() {
		return between_layers(s, &a, style, way);
	}
	let mut kit = Kit::new(s, &a.common, "Transition", 24.0)?;
	let k = &mut kit;
	// a cover comes and goes by itself
	k.hold = None;
	let size = k.canvas;
	let far = size.length();
	let half = (0.0, 0.5);
	let color = k.accent;
	match style {
		"wipe" | "push" => {
			// two sheets, the second a little later
			for (i, c) in [color, k.panel.truncate().extend(1.0)].into_iter().enumerate().take(if style == "push" { 1 } else { 2 }) {
				let b = k.shape(&format!("Sheet {}", i + 1), "rectangle", Vec2::ZERO, &[("width", (size.x * 1.02).into()), ("height", (size.y * 1.02).into())], filled(c))?;
				let path = format!("{}/location", keys::stroke(&k.layer, 0, &b));
				let at = |p: Vec2| Value::Vec3(k.to(p).extend(0.0));
				let (s, d) = (k.start + i as f64 * k.dur * 0.12, k.dur * 0.88);
				let go = way * size * 1.04;
				let list = [(s, at(-go), "ease_in_out"), (s + d * 0.5, at(Vec2::ZERO), "ease_in_out"), (s + d, at(go), "linear")];
				keys::set_value(&mut k.s.doc, k.id, &path, &list);
			}
		}
		"iris" => {
			let r = k.shape("Iris", "ring", Vec2::ZERO, &[("radius", (far * 0.52).into()), ("inner", 0.0.into())], filled(color))?;
			k.length(&r, "radius", half, 0.0, far * 0.52, "ease_in_out");
			k.track(&r, "params/inner", (0.5, 1.0), 0.0, 1.0, "ease_in_out");
		}
		"clock" => {
			let tau = std::f64::consts::TAU;
			let r = k.shape("Clock", "pie", Vec2::ZERO, &[("radius", (far * 0.52).into())], filled(color))?;
			let p = keys::stroke(&k.layer, 0, &r);
			let (a, m, b) = (k.start, k.start + k.dur * 0.5, k.start + k.dur);
			keys::set(&mut k.s.doc, k.id, &format!("{p}/params/sweep"), &[(a, 0.0, "ease_in_out"), (m, -tau, "ease_in_out"), (b, 0.0, "linear")]);
			keys::set(&mut k.s.doc, k.id, &format!("{p}/params/start"), &[(m, tau * 0.25, "ease_in_out"), (b, tau * 0.25 - tau, "linear")]);
		}
		"blinds" => {
			let n = 8;
			let across = way.x != 0.0;
			let (along, total) = if across { (size.x, size.y) } else { (size.y, size.x) };
			for i in 0..n {
				let w = along / n as f32;
				let place = (i as f32 + 0.5) * w - along * 0.5;
				let at = if across { Vec2::new(place, 0.0) } else { Vec2::new(0.0, place) };
				let (thin, long) = if across { ("width", "height") } else { ("height", "width") };
				let b = k.shape(&format!("Blind {}", i + 1), "rectangle", at, &[(thin, w.into()), (long, (total * 1.02).into())], filled(color))?;
				let u = k.u as f64;
				let j = if way.x + way.y > 0.0 { i } else { n - 1 - i } as f64 / n as f64;
				let (s, d) = (k.start + j * k.dur * 0.3, k.dur * 0.7);
				// they overlap, so that no light shines through in a small preview
				let full = (w as f64 + 16.0) * u;
				keys::set(&mut k.s.doc, k.id, &format!("{}/params/{thin}", keys::stroke(&k.layer, 0, &b)), &[(s, 0.0, "ease_out"), (s + d * 0.45, full, "linear"), (s + d * 0.55, full, "ease_in"), (s + d, 0.0, "linear")]);
			}
		}
		_ => {
			let b = k.shape("Cover", "rectangle", Vec2::ZERO, &[("width", (size.x * 1.02).into()), ("height", (size.y * 1.02).into())], filled(color))?;
			let p = format!("{}/alpha", keys::stroke(&k.layer, 0, &b));
			keys::set(&mut k.s.doc, k.id, &p, &[(k.start, 0.0, "smooth"), (k.start + k.dur * 0.5, 1.0, "smooth"), (k.start + k.dur, 0.0, "linear")]);
		}
	}
	let (cut, end) = (k.start + k.dur * 0.5, k.start + k.dur);
	let (id, layer) = (k.id, k.layer.clone());
	let mut j = kit.finish()?;
	let d = s.doc.drawings.get_mut(id).unwrap();
	let i = d.layer_index(&layer).unwrap();
	d.layers[i].frames.push(DrawingFrame { frame: end.ceil() as i32 + 1, ..Default::default() });
	// when everything is covered: the moment to change what lies behind
	j["cut"] = json!(cut);
	j["end"] = json!(end);
	Ok(j)
}
fn between_layers(s: &mut Session, a: &Transition, style: &str, way: Vec2) -> Result<Json> {
	let (_, id) = drawing_of(s, &a.common.drawing)?;
	let d = s.doc.drawings.get(id).unwrap();
	for n in [&a.from, &a.to].into_iter().filter(|n| !n.is_empty()) {
		if d.layer(n).is_none() {
			bail!("no layer '{n}'; there are {}", d.layers.iter().map(|l| l.name.as_str()).collect::<Vec<_>>().join(", "));
		}
	}
	let size = if d.screen_space { d.canvas } else { d.canvas * (5.0 / d.canvas.y.max(1.0)) };
	let (start, dur) = (a.common.start.unwrap_or(now(s)), a.common.duration.unwrap_or(20.0).max(1.0));
	let end = start + dur;
	let go = (way * size * 1.05).extend(0.0);
	let doc = &mut s.doc;
	for (n, comes) in [(&a.from, false), (&a.to, true)] {
		if n.is_empty() {
			continue;
		}
		let p = keys::layer(n);
		let i = doc.drawings.get(id).unwrap().layer_index(n).unwrap();
		match style {
			"push" => {
				let home = doc.drawings.get(id).unwrap().layers[i].location;
				let k = if comes { [(start, Value::Vec3(home - go), "expo_in_out"), (end, Value::Vec3(home), "linear")] } else { [(start, Value::Vec3(home), "expo_in_out"), (end, Value::Vec3(home + go), "linear")] };
				keys::set_value(doc, id, &format!("{p}/location"), &k);
			}
			"fade" => keys::set(doc, id, &format!("{p}/opacity"), &if comes { [(start, 0.0, "smooth"), (end, 1.0, "linear")] } else { [(start, 1.0, "smooth"), (end, 0.0, "linear")] }),
			_ => {
				let def = defs::def(DefKind::Effect, "wipe").ok_or_else(|| anyhow!("the layer effects are not registered; call r3d_2d::init first"))?;
				let l = &mut doc.drawings.get_mut(id).unwrap().layers[i];
				let name = unique("Transition", l.effects.iter().map(|m| m.name.as_str()));
				let mut params = def.defaults();
				params.insert("kind".into(), match style { "iris" => "iris", "clock" => "clock", _ => "linear" }.into());
				params.insert("angle".into(), (way.to_angle() as f64).into());
				// the one that goes uncovers from the same side as the other comes
				params.insert("invert".into(), (!comes).into());
				l.effects.push(Modifier { name: name.clone(), kind: "wipe".into(), params, ..Default::default() });
				keys::set(doc, id, &format!("{p}/effects/{}/params/progress", reflect::seg(&name)), &[(start, if comes { 0.0 } else { 1.0 }, "ease_in_out"), (end, if comes { 1.0 } else { 0.0 }, "linear")]);
			}
		}
	}
	Ok(json!({ "from": a.from, "to": a.to, "start": start, "end": end }))
}

pub fn register(r: &mut Registry) {
	r.add::<LowerThird, _, _>("motion.lower_third", "Lower Third", "Name and function of a person at the lower left.", |s, a| {
		let mut k = Kit::new(s, &a.common, "Lower Third", 24.0)?;
		lower_third(&mut k, &a)?;
		k.finish()
	})
	.menu("Motion/Titles");
	r.add::<TitleCard, _, _>("motion.title_card", "Title Card", "Large title with a line below.", |s, a| {
		let mut k = Kit::new(s, &a.common, "Title Card", 36.0)?;
		title_card(&mut k, &a)?;
		k.finish()
	})
	.menu("Motion/Titles");
	r.add::<List, _, _>("motion.list_reveal", "List", "Points that come one after another.", |s, a| {
		let n = a.items.len() as f64;
		let mut k = Kit::new(s, &a.common, "List", 24.0 + n * 8.0)?;
		list(&mut k, &a)?;
		k.finish()
	})
	.menu("Motion/Titles");
	r.add::<Kinetic, _, _>("motion.kinetic_text", "Kinetic Text", "Words that move: flash, slam, stack, rise, wave and others.", |s, a| {
		let n = a.text.split_whitespace().count().max(3) as f64;
		let mut k = Kit::new(s, &a.common, "Kinetic Text", 12.0 * n)?;
		kinetic(&mut k, &a)?;
		k.finish()
	})
	.menu("Motion/Titles");
	r.add::<Quote, _, _>("motion.quote", "Quote", "A sentence with its author.", |s, a| {
		let mut k = Kit::new(s, &a.common, "Quote", 48.0)?;
		quote(&mut k, &a)?;
		k.finish()
	})
	.menu("Motion/Titles");
	r.add::<Transition, _, _>("motion.transition", "Transition", "Wipe, iris, clock, blinds, push or fade: over the whole picture, or from one layer to another.", transition).menu("Motion");
}
