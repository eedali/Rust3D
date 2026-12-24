//! Emphasis: arrows, circles, underlines, highlighters, bursts, clicks, keys, bubbles; and drawing anything on.
use super::*;
use crate::commands::Pick;
use crate::commands::text::{Timing, each_named};

#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Arrow {
	#[serde(flatten)]
	common: Common,
	/// Where it starts
	from: Option<[f32; 2]>,
	/// Where it points
	to: Option<[f32; 2]>,
	/// How far it bows out, as a share of its length
	bend: Option<f32>,
	/// Words at its start
	label: String,
	/// Width of the line
	thickness: Option<f32>,
	/// triangle, open, barbed, circle ...
	head: String,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Mark {
	#[serde(flatten)]
	common: Common,
	/// Name of a text or stroke to mark; else give `at`, width and height
	target: String,
	/// Width of what is marked
	width: Option<f32>,
	/// Height of what is marked
	height: Option<f32>,
	/// Width of the line
	thickness: Option<f32>,
	/// circle: rough, clean, double. underline: rough, clean, double, wave
	style: String,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Burst {
	#[serde(flatten)]
	common: Common,
	/// Rays
	count: Option<i64>,
	/// Distance the rays reach
	radius: Option<f32>,
	/// Width of the lines
	thickness: Option<f32>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Keys {
	#[serde(flatten)]
	common: Common,
	/// Keys pressed together: ["Ctrl", "S"]
	keys: Vec<String>,
	/// Words beside them
	label: String,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Say {
	#[serde(flatten)]
	common: Common,
	/// Words in the bubble
	text: String,
	/// End of the tail, from the middle of the bubble
	tip: Option<[f32; 2]>,
	/// Longest line
	width: Option<f32>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct DrawOn {
	#[serde(flatten)]
	pick: Pick,
	#[serde(flatten)]
	time: Timing,
	/// Frames from one stroke to the next; default: one after another within the time
	stagger: Option<f64>,
}

fn arrow(k: &mut Kit, a: &Arrow) -> Result<()> {
	let (p, q) = (a.from.map_or(Vec2::new(-260.0, 140.0), Vec2::from), a.to.map_or(Vec2::ZERO, Vec2::from));
	let w = a.thickness.unwrap_or(9.0);
	let head = if a.head.is_empty() { "triangle" } else { &a.head };
	let def = shape::def("arrow").unwrap();
	let options = &def.prop("head").unwrap().options;
	if !options.iter().any(|o| o.0 == head) {
		bail!("head: '{head}' is not one of {}", options.iter().map(|o| o.0.as_str()).collect::<Vec<_>>().join(", "));
	}
	let n = k.shape("Arrow", "arrow", Vec2::ZERO, &[("from", v2(p.x, p.y)), ("to", v2(q.x, q.y)), ("bend", a.bend.unwrap_or(0.22).into()), ("head", head.into()), ("head_size", 5.0.into())], lined(k.accent, w))?;
	k.draw(&n, (0.0, 0.75));
	if !a.label.is_empty() {
		let d = (p - q).normalize_or(Vec2::Y);
		let set = Set { size: 44.0, weight: 700, color: k.color, align: if d.x.abs() < 0.4 { "center" } else if d.x < 0.0 { "right" } else { "left" }, valign: "middle", wrap: 0.0 };
		let t = k.text("Label", &a.label, p + d * 26.0 + Vec2::new(0.0, if d.x.abs() < 0.4 { 18.0 * d.y.signum() } else { 0.0 }), &set, &[])?;
		k.come(&t, "pop", "all", (0.0, 0.5));
	}
	Ok(())
}
/// Middle and size of what is to be marked.
fn aim(k: &mut Kit, a: &Mark, w: f32, h: f32) -> Result<(Vec2, Vec2)> {
	if a.target.is_empty() {
		return Ok((Vec2::ZERO, Vec2::new(a.width.unwrap_or(w), a.height.unwrap_or(h))));
	}
	let (lo, hi) = box_of(k, &a.target)?;
	// what is found stands on the canvas, everything here grows with `scale`; `at` only shifts it
	let px = 1.0 / a.common.scale.unwrap_or(1.0).max(1e-6);
	Ok((((lo + hi) * 0.5) * px, Vec2::new(a.width.unwrap_or((hi - lo).x * px), a.height.unwrap_or((hi - lo).y * px))))
}
/// Points of a line drawn by hand: a little off, and never the same twice.
fn rough(p: impl Iterator<Item = Vec2>, much: f32, seed: u32) -> Value {
	Value::List(
		p.enumerate()
			.map(|(i, p)| {
				let d = geo::noise3(i as f32 * 0.37, seed) * much;
				Value::Vec2(p + d.truncate())
			})
			.collect(),
	)
}
fn circle(k: &mut Kit, a: &Mark) -> Result<()> {
	let (mid, size) = aim(k, a, 320.0, 160.0)?;
	let r = if a.target.is_empty() { size * 0.5 } else { size * 0.5 * Vec2::new(1.18, 1.45) + 14.0 };
	let w = a.thickness.unwrap_or(8.0);
	match a.style.as_str() {
		"" | "rough" | "double" => {
			let rounds = if a.style == "double" { 2.0 } else { 1.0 };
			let n = (22.0 * rounds) as usize;
			let around = (0..=n + 2).map(|i| {
				let t = i as f32 / n as f32;
				let g = 1.0 + 0.05 * t * rounds;
				mid + Vec2::from_angle(2.0 - t * rounds * std::f32::consts::TAU) * r * g
			});
			let c = k.shape("Circle", "polyline", Vec2::ZERO, &[("points", rough(around, r.min_element() * 0.05, 5)), ("smooth", true.into())], lined(k.accent, w))?;
			k.draw(&c, (0.0, 1.0));
		}
		"clean" => {
			let c = k.shape("Circle", "ellipse", mid, &[("width", (r.x * 2.0).into()), ("height", (r.y * 2.0).into())], lined(k.accent, w))?;
			k.draw(&c, (0.0, 1.0));
		}
		x => bail!("style: '{x}' is not one of rough, clean, double"),
	}
	Ok(())
}
fn underline(k: &mut Kit, a: &Mark) -> Result<()> {
	let (mid, size) = aim(k, a, 400.0, 0.0)?;
	let w = a.thickness.unwrap_or(9.0);
	let y = mid.y - size.y * 0.5 - if a.target.is_empty() { 0.0 } else { 12.0 + w };
	let (x0, x1) = (mid.x - size.x * 0.5, mid.x + size.x * 0.5);
	match a.style.as_str() {
		"clean" | "" => {
			let l = k.shape("Underline", "line", Vec2::ZERO, &[("from", v3(x0, y)), ("to", v3(x1, y))], lined(k.accent, w))?;
			k.track(&l, "trim_end", (0.0, 1.0), 0.0, 1.0, "expo_out");
		}
		"double" => {
			for (i, short) in [0.0, 0.18].into_iter().enumerate() {
				let l = k.shape(&format!("Underline {}", i + 1), "line", Vec2::ZERO, &[("from", v3(x0 + size.x * short, y - i as f32 * w * 2.2)), ("to", v3(x1 - size.x * short, y - i as f32 * w * 2.2))], lined(k.accent, w))?;
				k.draw(&l, (i as f64 * 0.3, 0.7 + i as f64 * 0.3));
			}
		}
		"rough" => {
			let line = (0..=10).map(|i| Vec2::new(x0 + size.x * i as f32 / 10.0, y + (i as f32 * 0.31).sin() * 5.0));
			let l = k.shape("Underline", "polyline", Vec2::ZERO, &[("points", rough(line, 4.0, 9)), ("smooth", true.into())], lined(k.accent, w))?;
			k.draw(&l, (0.0, 1.0));
		}
		"wave" => {
			let l = k.shape("Underline", "wave", Vec2::new(mid.x, y - 6.0), &[("length", size.x.into()), ("amplitude", (w * 0.8).into()), ("wavelength", (w * 5.0).into())], lined(k.accent, w * 0.7))?;
			k.draw(&l, (0.0, 1.0));
		}
		x => bail!("style: '{x}' is not one of clean, rough, double, wave"),
	}
	Ok(())
}
fn highlighter(k: &mut Kit, a: &Mark) -> Result<()> {
	let (mid, size) = aim(k, a, 400.0, 60.0)?;
	let h = a.thickness.unwrap_or(if a.target.is_empty() { size.y } else { size.y * 1.35 });
	let w = size.x + h * 0.4;
	let c = if a.common.accent.is_some() { k.accent } else { Color::from("#ffd400").need()? };
	let l = k.shape("Marker", "line", Vec2::ZERO, &[("from", v3(mid.x - w * 0.5, mid.y - h * 0.04)), ("to", v3(mid.x + w * 0.5, mid.y + h * 0.04))], Look { flat: true, ..lined(fade(c, if a.target.is_empty() { 0.8 } else { 1.0 }), h) })?;
	k.track(&l, "trim_end", (0.0, 1.0), 0.0, 1.0, "ease_out");
	if !a.target.is_empty() {
		// behind the words, not over them
		let (id, name) = (k.id, k.layer.clone());
		let target = a.target.clone();
		let d = k.s.doc.drawings.get_mut(id).unwrap();
		let at = d.layers.iter().position(|l| l.name != name && l.frames.iter().any(|f| f.strokes.iter().any(|s| s.name == target)));
		let own = d.layer_index(&name).unwrap();
		if let Some(at) = at.filter(|a| *a < own) {
			let l = d.layers.remove(own);
			d.layers.insert(at, l);
		}
	}
	Ok(())
}
fn burst(k: &mut Kit, a: &Burst) -> Result<()> {
	let (n, r) = (a.count.unwrap_or(12).clamp(1, 360), a.radius.unwrap_or(150.0));
	let l = k.shape("Rays", "line", Vec2::ZERO, &[("from", v3(r * 0.45, 0.0)), ("to", v3(r, 0.0))], lined(k.accent, a.thickness.unwrap_or(9.0)))?;
	let def = defs::def(DefKind::Modifier, "draw_repeat").ok_or_else(|| anyhow!("the drawing modifiers are not registered; call r3d_2d::init first"))?;
	let mut params = def.defaults();
	for (key, v) in [("mode", Value::from("circle")), ("count", n.into()), ("radius", 0.0.into())] {
		params.insert(key.into(), v);
	}
	let (id, layer) = (k.id, k.layer.clone());
	let d = k.s.doc.drawings.get_mut(id).unwrap();
	let li = d.layer_index(&layer).unwrap();
	if let Some(s) = d.layers[li].frames[0].strokes.iter_mut().find(|s| s.name == l) {
		s.modifiers.push(Modifier { name: "Repeater".into(), kind: "draw_repeat".into(), params, ..Default::default() });
	}
	// the front of the rays runs ahead of their tail until nothing is left
	k.track(&l, "trim_end", (0.0, 0.6), 0.0, 1.0, "ease_out");
	k.track(&l, "trim_start", (0.3, 1.0), 0.0, 1.0, "ease_in_out");
	Ok(())
}
fn click(k: &mut Kit, a: &Burst) -> Result<()> {
	let r = a.radius.unwrap_or(70.0);
	for (i, delay) in [0.0, 0.25].into_iter().enumerate() {
		let c = k.shape(&format!("Ripple {}", i + 1), "ellipse", Vec2::ZERO, &[("width", (r * 2.0).into()), ("height", (r * 2.0).into())], lined(k.accent, a.thickness.unwrap_or(6.0)))?;
		k.track(&c, "scale", (delay, delay + 0.75), Vec2::ZERO, Vec2::ONE, "expo_out");
		k.track(&c, "alpha", (delay + 0.2, delay + 0.75), 1.0, 0.0, "smooth");
	}
	let d = k.shape("Dot", "ellipse", Vec2::ZERO, &[("width", (r * 0.4).into()), ("height", (r * 0.4).into())], filled(k.accent))?;
	k.track(&d, "scale", (0.0, 0.3), Vec2::ZERO, Vec2::ONE, "back_out");
	k.track(&d, "alpha", (0.5, 1.0), 1.0, 0.0, "smooth");
	Ok(())
}
fn key_press(k: &mut Kit, a: &Keys) -> Result<()> {
	if a.keys.is_empty() {
		bail!("name the keys: [\"Ctrl\", \"S\"]");
	}
	let set = Set { size: 46.0, weight: 600, color: k.color, align: "center", valign: "middle", wrap: 0.0 };
	let h = 92.0;
	let widths: Vec<f32> = a.keys.iter().map(|w| { let b = k.measure(w, &set, &[]); ((b.1 - b.0).x + 48.0).max(h) }).collect();
	let gap = 58.0;
	let label = if a.label.is_empty() { 0.0 } else { k.measure(&a.label, &set, &[]).1.x + 40.0 };
	let total = widths.iter().sum::<f32>() + gap * (a.keys.len() - 1) as f32 + label;
	let mut x = -total * 0.5;
	let n = a.keys.len();
	for (i, w) in a.keys.iter().enumerate() {
		let part = turn(i, n, 0.0, 0.6);
		let at = Vec2::new(x + widths[i] * 0.5, 0.0);
		let b = [("width", Value::from(widths[i])), ("height", h.into()), ("radius", 16.0.into())];
		let s = k.shape(&format!("Side {}", i + 1), "rectangle", at - Vec2::new(0.0, 9.0), &b, filled(k.accent))?;
		k.pop(&s, part);
		let f = k.shape(&format!("Key {}", i + 1), "rectangle", at, &b, Look { line: Some((fade(k.color, 0.25), 2.0)), ..filled(k.panel.truncate().extend(1.0)) })?;
		let t = k.text(&format!("Name {}", i + 1), w, at, &set, &[])?;
		for n in [&f, &t] {
			k.pop(n, part);
			// pressed down and up again when all are there
			let p = format!("{}/location", keys::stroke(&k.layer, 0, n));
			let place = |k: &Kit, y: f32| Value::Vec3(k.to(at - Vec2::new(0.0, y)).extend(0.0));
			let (s, e) = (k.start + k.dur * 0.72, k.start + k.dur);
			let list = [(s, place(k, 0.0), "ease_in"), ((s + e) * 0.5, place(k, 8.0), "ease_out"), (e, place(k, 0.0), "linear")];
			keys::set_value(&mut k.s.doc, k.id, &p, &list);
		}
		x += widths[i];
		if i + 1 < n {
			let t = k.text(&format!("Plus {}", i + 1), "+", Vec2::new(x + gap * 0.5, 0.0), &Set { color: fade(k.color, 0.6), ..set }, &[])?;
			k.fade(&t, part);
			x += gap;
		}
	}
	if !a.label.is_empty() {
		let t = k.text("Label", &a.label, Vec2::new(x + 40.0, 0.0), &Set { align: "left", ..set }, &[])?;
		k.come(&t, "slide_left", "all", (0.4, 1.0));
	}
	Ok(())
}
fn say(k: &mut Kit, a: &Say) -> Result<()> {
	let words = if a.text.is_empty() { "Hello!" } else { &a.text };
	// dark on light, as in comics
	let (paper, ink) = (k.color, k.panel.truncate().extend(1.0));
	let one = Set { size: 48.0, weight: 600, color: ink, align: "center", valign: "middle", wrap: 0.0 };
	let b = k.measure(words, &one, &[]);
	let wrap = (b.1 - b.0).x.min(a.width.unwrap_or(620.0)) + 2.0;
	let set = Set { wrap, ..one };
	let b = k.measure(words, &set, &[]);
	let (w, h) = (wrap + 90.0, (b.1 - b.0).y + 64.0);
	let tip = a.tip.map_or(Vec2::new(-w * 0.28, -h * 0.5 - 70.0), Vec2::from);
	let s = k.shape("Bubble", "bubble", Vec2::ZERO, &[("width", w.into()), ("height", h.into()), ("radius", 34.0.into()), ("tip", v2(tip.x, tip.y)), ("tail_width", 54.0.into())], filled(paper))?;
	let (id, layer) = (k.id, k.layer.clone());
	let pivot = (tip * k.u).extend(0.0);
	let d = k.s.doc.drawings.get_mut(id).unwrap();
	let li = d.layer_index(&layer).unwrap();
	if let Some(s) = d.layers[li].frames[0].strokes.iter_mut().find(|x| x.name == s) {
		// it grows out of the mouth
		s.pivot = pivot;
	}
	k.pop(&s, (0.0, 0.55));
	let t = k.text("Text", words, Vec2::ZERO, &set, &[])?;
	k.come(&t, "fade", "word", (0.35, 1.0));
	Ok(())
}

pub fn register(r: &mut Registry) {
	macro_rules! add {
		($t:ty, $id:literal, $label:literal, $desc:literal, $dur:expr, $f:expr) => {
			r.add::<$t, _, _>($id, $label, $desc, |s, a| {
				let mut k = Kit::new(s, &a.common, $label, $dur)?;
				$f(&mut k, &a)?;
				k.finish()
			})
			.menu("Motion/Emphasis");
		};
	}
	add!(Arrow, "motion.arrow", "Drawn Arrow", "An arrow that draws itself to its target.", 18.0, arrow);
	add!(Mark, "motion.circle", "Circle Emphasis", "A ring drawn round a text, a stroke or a place.", 20.0, circle);
	add!(Mark, "motion.underline", "Underline", "A line that sweeps under a text or place.", 14.0, underline);
	add!(Mark, "motion.highlighter", "Highlighter", "A felt pen over words; behind them when the text is named.", 14.0, highlighter);
	add!(Burst, "motion.burst", "Burst", "Rays that shoot out from a point.", 16.0, burst);
	add!(Burst, "motion.click", "Click", "Ripples of a click or tap.", 20.0, click);
	add!(Keys, "motion.key_press", "Key Press", "Keys of a keyboard that are pressed.", 24.0, key_press);
	add!(Say, "motion.speech", "Speech Bubble", "A bubble that pops out of a mouth, with its words.", 24.0, say);
	r.add::<DrawOn, _, _>("motion.draw_on", "Draw On", "Let strokes draw themselves one after another; fills fade in at the end.", |s, a| {
		let (start, end) = a.time.span(s, 30.0);
		let ease = a.time.ease("ease_in_out")?.to_string();
		let (_, list) = crate::commands::sites(s, &a.pick)?;
		let n = list.iter().map(|x| x.strokes.len()).sum::<usize>().max(1);
		// so that the last one is finished when the time is over
		let step = a.stagger.unwrap_or((end - start) / (n + 1) as f64);
		let len = if a.stagger.is_some() { end - start } else { step * 2.0 };
		let len = if n == 1 { end - start } else { len };
		let (from, to) = if a.time.out { (1.0, 0.0) } else { (0.0, 1.0) };
		let mut i = 0.0;
		let mut last = end;
		let names = each_named(s, &a.pick, |doc, id, path, t| {
			let (x, y) = (start + i * step, start + i * step + len);
			if t.stroke {
				keys::set(doc, id, &format!("{path}/trim_end"), &[(x, from, &ease), (y, to, "linear")]);
			}
			if t.fill {
				let full = t.fill_color.w as f64;
				let (p, q) = if t.stroke && !a.time.out { (x + len * 0.6, y) } else if t.stroke { (x, x + len * 0.4) } else { (x, y) };
				if t.fill_paint.kind == PaintKind::Solid {
					keys::set(doc, id, &format!("{path}/fill_color/3"), &[(p, full * from, "smooth"), (q, full * to, "linear")]);
				} else if !t.stroke {
					keys::set(doc, id, &format!("{path}/alpha"), &[(p, from, "smooth"), (q, to, "linear")]);
				}
			}
			last = last.max(y);
			i += 1.0;
			Ok(())
		})?;
		Ok(json!({ "strokes": names, "start": start, "end": last }))
	})
	.menu("Motion/Emphasis")
	.poll(crate::commands::has_drawing);
}
