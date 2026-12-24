//! Numbers as pictures: rings, bars, lines, pies, time lines, counters.
use super::*;

#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Progress {
	#[serde(flatten)]
	common: Common,
	/// How far it is: a share of `max`
	value: f64,
	/// Value of the full ring or bar
	max: Option<f64>,
	/// Words below or beside it
	label: String,
	/// How the number is written: "{value:.0%}" (share of max), "{number:,.0}", "{number:.1} km"; "none" = no number
	format: String,
	/// Radius of the ring, or length of the bar
	size: Option<f32>,
	/// Thickness of the ring or bar
	thickness: Option<f32>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Bars {
	#[serde(flatten)]
	common: Common,
	/// Words above
	title: String,
	/// Height of each bar
	values: Vec<f64>,
	/// A name for each value
	labels: Vec<String>,
	/// How the numbers are written: "{value:,.0}", "{value:.1s}", "{value:.0%}"
	format: String,
	/// Top of the scale; default: a round number above the largest value
	max: Option<f64>,
	/// Bars that lie instead of stand
	horizontal: bool,
	/// Number of the bar to point out, from 0; the others become quiet
	highlight: Option<usize>,
	/// Width of the chart in pixels
	width: Option<f32>,
	/// Height of the chart in pixels
	height: Option<f32>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Lines {
	#[serde(flatten)]
	common: Common,
	/// Words above
	title: String,
	/// Heights of one line
	values: Vec<f64>,
	/// Or several lines: [{ name, values, color }]
	series: Vec<Series>,
	/// Names along the bottom
	labels: Vec<String>,
	/// How the numbers are written
	format: String,
	/// Bottom of the scale; default: 0, or a round number below the smallest value
	min: Option<f64>,
	/// Top of the scale
	max: Option<f64>,
	/// Colour under the line (default: with a single line)
	area: Option<bool>,
	/// A curve instead of straight pieces
	smooth: bool,
	/// Dots on the points
	dots: bool,
	/// Width of the chart in pixels
	width: Option<f32>,
	/// Height of the chart in pixels
	height: Option<f32>,
}
#[derive(Deserialize, JsonSchema, Default, Clone)]
#[serde(default)]
struct Series {
	/// Name at the end of the line
	name: String,
	/// Heights from left to right
	values: Vec<f64>,
	/// Colour of the line; default: turned from the accent colour
	color: Option<Color>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Pie {
	#[serde(flatten)]
	common: Common,
	/// Words above
	title: String,
	/// Size of each slice, in any unit
	values: Vec<f64>,
	/// A name for each slice
	labels: Vec<String>,
	/// Colours of the slices; default: shades of the accent colour
	colors: Vec<Color>,
	/// Size of the hole as a share of the radius, 0 = a full pie
	hole: Option<f32>,
	/// Radius in pixels
	radius: Option<f32>,
	/// How the shares are written: "{value:.0%}"; "none" = not at all
	format: String,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Timeline {
	#[serde(flatten)]
	common: Common,
	/// [{ date, text }]
	events: Vec<Event>,
	/// Length of the line in pixels
	width: Option<f32>,
	/// Number of the event to point out, from 0
	highlight: Option<usize>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Event {
	/// Short text at the line
	date: String,
	/// What happened
	text: String,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Stats {
	#[serde(flatten)]
	common: Common,
	/// [{ value, label, format }]
	stats: Vec<Stat>,
	/// Distance from one to the next
	spacing: Option<f32>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Stat {
	/// Number at the end
	value: f64,
	/// Words below
	label: String,
	/// "{value:,.0}", "{value:.1}x", "{value:.0%}"
	format: String,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Counter {
	#[serde(flatten)]
	common: Common,
	/// Number at the start
	from: f64,
	/// Number at the end
	to: f64,
	/// "{value:,.0}", "{value:.1}%", "{value:t}" for a clock
	format: String,
	/// Words below
	label: String,
	/// Size of the digits
	size: Option<f32>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Countdown {
	#[serde(flatten)]
	common: Common,
	/// Seconds it counts down
	from: Option<u32>,
	/// Word at the end, such as Go!
	end_text: String,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Versus {
	#[serde(flatten)]
	common: Common,
	/// Name of the left side
	left: String,
	/// Name of the right side
	right: String,
	/// Number of the left side
	left_value: f64,
	/// Number of the right side
	right_value: f64,
	/// How the numbers are written
	format: String,
	/// Colour of the right side
	right_color: Option<Color>,
}

/// A round number at or above `v`, and the distance of the grid lines.
fn nice(v: f64, lines: usize) -> (f64, f64) {
	if !(v.is_finite() && v > 0.0) {
		return (1.0, 0.25);
	}
	let raw = v / lines as f64;
	let p = 10f64.powf(raw.log10().floor());
	let step = [1.0, 2.0, 2.5, 5.0, 10.0].iter().map(|k| k * p).find(|s| *s >= raw * 0.999).unwrap_or(raw);
	((v / step - 1e-9).ceil() * step, step)
}
/// The decimals of the last number for all that come before it: no flicker behind the point.
fn steady(format: &str, value: f64) -> String {
	let n = (0..3).find(|n| { let x = value * 10f64.powi(*n); (x - x.round()).abs() < 1e-6 }).unwrap_or(3);
	let Some((a, rest)) = format.split_once("{value") else { return format.into() };
	let Some((spec, b)) = rest.split_once('}') else { return format.into() };
	if spec.contains('.') || !(spec.is_empty() || spec.starts_with(':')) || spec.ends_with(|c: char| c.is_alphabetic() || c == '%') {
		return format.into();
	}
	format!("{a}{{value:{}.{n}}}{b}", spec.trim_start_matches(':'))
}
fn number(k: &mut Kit, name: &str, format: &str, at: Vec2, set: &Set, part: (f64, f64), value: f64, ease: &'static str) -> Result<String> {
	// digits of one width do not jitter while they count
	let t = k.text(name, &steady(format, value), at, set, &[("value", value.into()), ("tabular", true.into())])?;
	k.track(&t, "params/value", part, 0.0, value, ease);
	k.fade(&t, (part.0, part.0 + (part.1 - part.0) * 0.4));
	Ok(t)
}
fn finite(v: &[f64]) -> Result<()> {
	if v.is_empty() {
		bail!("give the numbers in `values`");
	}
	if let Some(i) = v.iter().position(|v| !v.is_finite()) {
		bail!("value {i} is not a finite number");
	}
	Ok(())
}
fn quiet(k: &Kit) -> Set<'static> {
	Set { size: 30.0, weight: 500, color: fade(k.color, 0.7), align: "center", valign: "middle", wrap: 0.0 }
}

fn ring(k: &mut Kit, a: &Progress) -> Result<()> {
	let max = a.max.filter(|m| *m != 0.0).unwrap_or(if a.value.abs() > 1.0 { 100.0 } else { 1.0 });
	let share = (a.value / max.abs().max(1e-12)).clamp(0.0, 1.0);
	let (r, w) = (a.size.unwrap_or(150.0), a.thickness.unwrap_or(26.0));
	k.shape("Track", "arc", Vec2::ZERO, &[("radius", r.into()), ("sweep", (-std::f64::consts::TAU).into())], lined(fade(k.color, 0.16), w))?;
	let b = k.shape("Ring", "arc", Vec2::ZERO, &[("radius", r.into()), ("sweep", (-std::f64::consts::TAU).into())], lined(k.accent, w))?;
	k.fade("Track", (0.0, 0.2));
	k.track(&b, "trim_end", (0.1, 1.0), 0.0, share, "ease_in_out");
	let set = Set { size: r * 0.46, weight: 800, color: k.color, align: "center", valign: "middle", wrap: 0.0 };
	if a.format != "none" {
		let f = if a.format.is_empty() { "{value:.0%}".to_string() } else { a.format.replace("{number", "{value") };
		let v = if a.format.contains("{number") { a.value } else { a.value / max };
		number(k, "Number", &f, Vec2::ZERO, &set, (0.1, 1.0), v, "ease_in_out")?;
	}
	if !a.label.is_empty() {
		let s = Set { size: 34.0, ..quiet(k) };
		let t = k.text("Label", &a.label, Vec2::new(0.0, -r - w - 34.0), &s, &[])?;
		k.come(&t, "rise", "all", (0.3, 0.8));
	}
	Ok(())
}
fn bar(k: &mut Kit, a: &Progress) -> Result<()> {
	let max = a.max.filter(|m| *m != 0.0).unwrap_or(if a.value.abs() > 1.0 { 100.0 } else { 1.0 });
	let share = (a.value / max.abs().max(1e-12)).clamp(0.0, 1.0) as f32;
	let (l, w) = (a.size.unwrap_or(800.0), a.thickness.unwrap_or(26.0));
	let at = Vec2::new(-l * 0.5, 0.0);
	let set = |len: f32| [("width", Value::from(len)), ("height", w.into()), ("radius", (w * 0.5).into()), ("anchor", v2(0.0, 0.5))];
	let t = k.shape("Track", "rectangle", at, &set(l), filled(fade(k.color, 0.16)))?;
	k.length(&t, "width", (0.0, 0.35), 0.0, l, "expo_out");
	let b = k.shape("Bar", "rectangle", at, &set(l * share), filled(k.accent))?;
	k.length(&b, "width", (0.2, 1.0), 0.0, l * share, "ease_in_out");
	if !a.label.is_empty() {
		let s = Set { size: 34.0, align: "left", valign: "baseline", color: k.color, ..quiet(k) };
		let t = k.text("Label", &a.label, at + Vec2::new(0.0, w * 0.5 + 20.0), &s, &[])?;
		k.come(&t, "rise", "all", (0.1, 0.5));
	}
	if a.format != "none" {
		let f = if a.format.is_empty() { "{value:.0%}".to_string() } else { a.format.replace("{number", "{value") };
		let v = if a.format.contains("{number") { a.value } else { a.value / max };
		let s = Set { size: 34.0, weight: 700, color: k.color, align: "right", valign: "baseline", wrap: 0.0 };
		number(k, "Number", &f, Vec2::new(l * 0.5, w * 0.5 + 20.0), &s, (0.2, 1.0), v, "ease_in_out")?;
	}
	Ok(())
}

fn title(k: &mut Kit, words: &str, at: Vec2) -> Result<()> {
	if !words.is_empty() {
		let s = Set { size: 48.0, weight: 700, color: k.color, align: "left", valign: "baseline", wrap: 0.0 };
		let t = k.text("Title", words, at, &s, &[])?;
		k.come(&t, "rise", "all", (0.0, 0.35));
	}
	Ok(())
}
fn bars(k: &mut Kit, a: &Bars) -> Result<()> {
	finite(&a.values)?;
	if a.values.iter().any(|v| *v < 0.0) {
		bail!("bars show numbers from 0 upwards; use motion.line_chart for negative ones");
	}
	let n = a.values.len();
	let (top, step) = nice(a.max.unwrap_or(a.values.iter().copied().fold(0.0, f64::max)), 4);
	let top = a.max.filter(|m| *m > 0.0).unwrap_or(top);
	let (w, h) = (a.width.unwrap_or(1100.0), a.height.unwrap_or(if a.horizontal { 78.0 * n as f32 } else { 480.0 }));
	let format = if a.format.is_empty() { "{value:,}" } else { &a.format };
	let (lo, hi) = (Vec2::new(-w, -h) * 0.5, Vec2::new(w, h) * 0.5);
	title(k, &a.title, Vec2::new(lo.x, hi.y + 74.0))?;
	let small = quiet(k);
	let tone = |k: &Kit, i: usize| if a.highlight.is_some_and(|h| h != i) { fade(k.color, 0.32) } else { k.accent };
	if a.horizontal {
		let gap = h / n as f32;
		let labels = a.labels.iter().map(|l| k.measure(l, &small, &[]).1.x).fold(0.0, f32::max) + 24.0;
		let x0 = lo.x + if a.labels.is_empty() { 0.0 } else { labels };
		let room = hi.x - x0 - 120.0;
		for (i, v) in a.values.iter().enumerate() {
			let y = hi.y - gap * (i as f32 + 0.5);
			let part = turn(i, n, 0.15, 1.0);
			let len = (*v / top) as f32 * room;
			let c = tone(k, i);
			let b = k.shape(&format!("Bar {}", i + 1), "rectangle", Vec2::new(x0, y), &[("width", len.into()), ("height", (gap * 0.6).into()), ("radius", 6.0.into()), ("corners", Value::Vec4(Vec4::new(0.0, 1.0, 1.0, 0.0))), ("anchor", v2(0.0, 0.5))], filled(c))?;
			k.length(&b, "width", part, 0.0, len, "expo_out");
			if let Some(l) = a.labels.get(i) {
				let t = k.text(&format!("Label {}", i + 1), l, Vec2::new(x0 - 20.0, y), &Set { align: "right", ..small }, &[])?;
				k.fade(&t, part);
			}
			let s = Set { align: "left", weight: 700, color: k.color, ..small };
			let t = number(k, &format!("Number {}", i + 1), format, Vec2::new(x0 + len + 16.0, y), &s, part, *v, "expo_out")?;
			k.slide(&t, part, Vec2::new(x0 + 16.0, y), Vec2::new(x0 + len + 16.0, y));
		}
		return Ok(());
	}
	grid(k, lo, hi, 0.0, top, step, format, &small)?;
	let gap = w / n as f32;
	for (i, v) in a.values.iter().enumerate() {
		let x = lo.x + gap * (i as f32 + 0.5);
		let part = turn(i, n, 0.15, 1.0);
		let tall = (*v / top) as f32 * h;
		let bw = (gap * 0.62).min(150.0);
		let c = tone(k, i);
		let b = k.shape(&format!("Bar {}", i + 1), "rectangle", Vec2::new(x, lo.y), &[("width", bw.into()), ("height", tall.into()), ("radius", 6.0.into()), ("corners", Value::Vec4(Vec4::new(1.0, 1.0, 0.0, 0.0))), ("anchor", v2(0.5, 0.0))], filled(c))?;
		k.length(&b, "height", part, 0.0, tall, "expo_out");
		if let Some(l) = a.labels.get(i) {
			let t = k.text(&format!("Label {}", i + 1), l, Vec2::new(x, lo.y - 34.0), &small, &[])?;
			k.fade(&t, part);
		}
		let s = Set { weight: 700, color: k.color, ..small };
		let t = number(k, &format!("Number {}", i + 1), format, Vec2::new(x, lo.y + tall + 26.0), &s, part, *v, "expo_out")?;
		k.slide(&t, part, Vec2::new(x, lo.y + 26.0), Vec2::new(x, lo.y + tall + 26.0));
	}
	Ok(())
}
#[allow(clippy::too_many_arguments)]
fn grid(k: &mut Kit, lo: Vec2, hi: Vec2, from: f64, to: f64, step: f64, format: &str, small: &Set) -> Result<()> {
	let n = ((to - from) / step + 1e-6).floor() as usize;
	for i in 0..=n.min(20) {
		let v = from + step * i as f64;
		let y = lo.y + ((v - from) / (to - from)) as f32 * (hi.y - lo.y);
		let base = i == 0;
		let l = k.shape(&format!("Grid {i}"), "line", Vec2::new(lo.x, y), &[("from", v3(0.0, 0.0)), ("to", v3(hi.x - lo.x, 0.0))], Look { flat: true, ..lined(fade(k.color, if base { 0.5 } else { 0.14 }), 2.0) })?;
		k.draw(&l, (0.0, 0.3));
		let t = k.text(&format!("Scale {i}"), format, Vec2::new(lo.x - 20.0, y), &Set { size: 26.0, align: "right", ..*small }, &[("value", v.into())])?;
		k.fade(&t, (0.1, 0.3));
	}
	Ok(())
}
/// Colours of several lines or slices: turned round the colour circle from the accent, equally light.
fn hues(accent: Vec4, n: usize) -> Vec<Vec4> {
	use crate::raster::ink::{from_oklab, to_oklab};
	let c = to_oklab(accent.truncate());
	(0..n)
		.map(|i| {
			let (s, co) = (i as f32 * 2.4).sin_cos();
			let v = Vec3::new(c.x, c.y * co - c.z * s, c.y * s + c.z * co);
			from_oklab(v).clamp(Vec3::ZERO, Vec3::ONE).extend(accent.w)
		})
		.collect()
}
fn lines(k: &mut Kit, a: &Lines) -> Result<()> {
	let mut list = a.series.clone();
	if !a.values.is_empty() {
		list.insert(0, Series { values: a.values.clone(), ..Default::default() });
	}
	if list.is_empty() {
		bail!("give the numbers in `values`, or several lines in `series`");
	}
	for s in &list {
		finite(&s.values)?;
	}
	let all = || list.iter().flat_map(|s| s.values.iter().copied());
	let (small_v, large) = (all().fold(f64::MAX, f64::min), all().fold(f64::MIN, f64::max));
	let lowest = a.min.unwrap_or(if small_v < 0.0 { let (t, _) = nice(-small_v, 2); -t } else { 0.0 });
	let (span, step) = nice(a.max.unwrap_or(large) - lowest, 4);
	let highest = a.max.filter(|m| *m > lowest).unwrap_or(lowest + span);
	let (w, h) = (a.width.unwrap_or(1100.0), a.height.unwrap_or(480.0));
	let (lo, hi) = (Vec2::new(-w, -h) * 0.5, Vec2::new(w, h) * 0.5);
	let format = if a.format.is_empty() { "{value:,}" } else { &a.format };
	let small = quiet(k);
	title(k, &a.title, Vec2::new(lo.x, hi.y + 74.0))?;
	grid(k, lo, hi, lowest, highest, step, format, &small)?;
	let n = a.labels.len();
	for (i, l) in a.labels.iter().enumerate() {
		let x = if n > 1 { lo.x + w * i as f32 / (n - 1) as f32 } else { 0.0 };
		let t = k.text(&format!("Label {}", i + 1), l, Vec2::new(x, lo.y - 34.0), &small, &[])?;
		k.fade(&t, turn(i, n, 0.05, 0.5));
	}
	let shades = hues(k.accent, list.len());
	let several = list.len() > 1;
	for (i, s) in list.iter().enumerate() {
		let color = match &s.color {
			Some(c) => c.need()?,
			None => shades[i],
		};
		let m = s.values.len();
		let pts: Vec<Vec2> = s.values.iter().enumerate().map(|(j, v)| Vec2::new(if m > 1 { lo.x + w * j as f32 / (m - 1) as f32 } else { 0.0 }, lo.y + ((v - lowest) / (highest - lowest)) as f32 * h)).collect();
		let name = |what: &str| if several { format!("{what} {}", i + 1) } else { what.to_string() };
		let list = |p: &[Vec2]| Value::List(p.iter().map(|p| Value::Vec2(*p)).collect());
		let part = (0.2 + 0.1 * i as f64, (0.9 + 0.1 * i as f64).min(1.0));
		if a.area.unwrap_or(!several) && m > 1 {
			let mut q = pts.clone();
			if a.smooth {
				// the curve of the line above, as short straight pieces
				let mut p = shape::def("polyline").unwrap().defaults();
				p.extend([("points".to_string(), list(&pts)), ("smooth".into(), true.into())]);
				q.clear();
				geo::each_line(&shape::bake(&Stroke { kind: "polyline".into(), params: p, ..Default::default() }), 0.3, &mut |l| q.extend(l.p.iter().map(|p| p.truncate())));
			}
			q.extend([Vec2::new(pts[m - 1].x, lo.y), Vec2::new(pts[0].x, lo.y)]);
			let t = k.shape(&name("Area"), "polyline", Vec2::ZERO, &[("points", list(&q)), ("closed", true.into())], filled(color))?;
			let (id, layer) = (k.id, k.layer.clone());
			let d = k.s.doc.drawings.get_mut(id).unwrap();
			let li = d.layer_index(&layer).unwrap();
			if let Some(s) = d.layers[li].frames[0].strokes.iter_mut().find(|s| s.name == t) {
				let stop = |p: f32, a: f32| GradientStop { position: p, color: color.truncate().extend(a) };
				s.fill_paint = Paint { kind: PaintKind::Linear, stops: vec![stop(0.0, 0.42), stop(1.0, 0.0)], start: Vec2::new(0.5, 1.0), end: Vec2::new(0.5, 0.0), ..Default::default() };
			}
			k.fade(&t, (part.0 + (part.1 - part.0) * 0.7, part.1));
		}
		let t = k.shape(&name("Line"), "polyline", Vec2::ZERO, &[("points", list(&pts)), ("smooth", a.smooth.into())], lined(color, 6.0))?;
		k.draw(&t, part);
		if a.dots {
			let mut way = vec![0.0; m];
			for j in 1..m {
				way[j] = way[j - 1] + pts[j].distance(pts[j - 1]) as f64;
			}
			for (j, p) in pts.iter().enumerate() {
				let d = k.shape(&format!("{} {}", name("Dot"), j + 1), "ellipse", *p, &[("width", 18.0.into()), ("height", 18.0.into())], filled(color))?;
				// when the line gets there: the inverse of its easing
				let f = way[j] / way[m - 1].max(1e-9);
				let t = if f < 0.5 { (f / 4.0).cbrt() } else { 1.0 - ((1.0 - f) / 4.0).cbrt() };
				let at = part.0 + (part.1 - part.0) * t.min(0.95);
				k.pop(&d, (at, (at + 0.15).min(1.0)));
			}
		}
		// the last number stands at the end of its line
		let last = *s.values.last().unwrap();
		let end = Set { size: 32.0, weight: 700, color, align: "left", ..small };
		if s.name.is_empty() {
			number(k, &name("Number"), format, pts[m - 1] + Vec2::new(22.0, 0.0), &end, (part.1 - 0.2, part.1), last, "ease_out")?;
		} else {
			let t = k.text(&name("Name"), &s.name, pts[m - 1] + Vec2::new(22.0, 0.0), &end, &[])?;
			k.fade(&t, (part.1 - 0.2, part.1));
		}
	}
	Ok(())
}
fn pie(k: &mut Kit, a: &Pie) -> Result<()> {
	finite(&a.values)?;
	let sum: f64 = a.values.iter().sum();
	if a.values.iter().any(|v| *v < 0.0) || sum <= 0.0 {
		bail!("slices need numbers above 0");
	}
	let (r, n) = (a.radius.unwrap_or(230.0), a.values.len());
	let tau = std::f64::consts::TAU;
	title(k, &a.title, Vec2::new(-r, r + 60.0))?;
	let mut colors = Vec::new();
	for i in 0..n {
		colors.push(match a.colors.get(i) {
			Some(c) => c.need()?,
			None => k.accent.truncate().lerp(k.color.truncate(), 0.72 * i as f32 / n.max(2) as f32).extend(1.0),
		});
	}
	let format = if a.format.is_empty() { "{value:.0%}" } else { &a.format };
	let mut at = tau * 0.25;
	for (i, v) in a.values.iter().enumerate() {
		let part = v / sum;
		let sweep = -part * tau;
		let p = k.shape(&format!("Slice {}", i + 1), "pie", Vec2::ZERO, &[("radius", r.into()), ("inner", a.hole.unwrap_or(0.58).into()), ("start", at.into()), ("sweep", sweep.into())], Look { line: Some((k.panel.truncate().extend(1.0), 3.0)), ..filled(colors[i]) })?;
		// all slices open together like a fan
		k.track(&p, "params/start", (0.0, 0.8), tau * 0.25, at, "ease_in_out");
		k.track(&p, "params/sweep", (0.0, 0.8), 0.0, sweep, "ease_in_out");
		let mid = (at + sweep * 0.5) as f32;
		let dir = Vec2::from_angle(mid);
		let time = turn(i, n, 0.5, 1.0);
		let side = if dir.x < 0.0 { "right" } else { "left" };
		let mut y = 0.0;
		if let Some(l) = a.labels.get(i) {
			let s = Set { size: 32.0, align: side, color: k.color, ..quiet(k) };
			let t = k.text(&format!("Label {}", i + 1), l, dir * (r + 34.0) + Vec2::new(0.0, if format == "none" { 0.0 } else { 18.0 }), &s, &[])?;
			k.fade(&t, time);
			y = -20.0;
		}
		if format != "none" {
			let s = Set { size: 30.0, weight: 700, align: side, ..quiet(k) };
			number(k, &format!("Share {}", i + 1), format, dir * (r + 34.0) + Vec2::new(0.0, y), &s, time, part, "ease_out")?;
		}
		at += sweep;
	}
	Ok(())
}
fn timeline(k: &mut Kit, a: &Timeline) -> Result<()> {
	if a.events.is_empty() {
		bail!("give the events: [{{ date, text }}]");
	}
	let n = a.events.len();
	let w = a.width.unwrap_or(1500.0);
	let l = k.shape("Line", "line", Vec2::ZERO, &[("from", v3(-w * 0.5, 0.0)), ("to", v3(w * 0.5, 0.0))], lined(fade(k.color, 0.35), 5.0))?;
	k.draw(&l, (0.0, 0.8));
	let gap = w / n as f32;
	for (i, e) in a.events.iter().enumerate() {
		let x = -w * 0.5 + gap * (i as f32 + 0.5);
		let part = turn(i, n, 0.1, 1.0);
		let strong = a.highlight == Some(i);
		let up = if i % 2 == 0 { 1.0 } else { -1.0 };
		let s = k.shape(&format!("Stem {}", i + 1), "line", Vec2::new(x, 0.0), &[("from", v3(0.0, 0.0)), ("to", v3(0.0, 56.0 * up))], lined(k.accent, 3.0))?;
		k.draw(&s, part);
		let size = if strong { 38.0 } else { 26.0 };
		let d = k.shape(&format!("Dot {}", i + 1), "ellipse", Vec2::new(x, 0.0), &[("width", size.into()), ("height", size.into())], Look { line: Some((k.accent, 6.0)), ..filled(if strong { k.accent } else { k.panel.truncate().extend(1.0) }) })?;
		k.pop(&d, part);
		// texts of neighbours lie on different sides, so each may be nearly two gaps wide
		let wrap = (gap * 1.8).min(520.0);
		let date = Set { size: 40.0, weight: 800, color: if strong { k.accent } else { k.color }, align: "center", valign: "middle", wrap: 0.0 };
		let text = Set { size: 28.0, weight: 400, color: fade(k.color, 0.8), align: "center", valign: if up > 0.0 { "bottom" } else { "top" }, wrap };
		let t = k.text(&format!("Date {}", i + 1), &e.date, Vec2::new(x, 84.0 * up), &date, &[])?;
		k.come(&t, "rise", "all", part);
		if !e.text.is_empty() {
			let t = k.text(&format!("Text {}", i + 1), &e.text, Vec2::new(x, 118.0 * up), &text, &[])?;
			k.come(&t, "fade", "all", part);
		}
	}
	Ok(())
}
fn stats(k: &mut Kit, a: &Stats) -> Result<()> {
	if a.stats.is_empty() {
		bail!("give the numbers: [{{ value, label }}]");
	}
	let n = a.stats.len();
	let gap = a.spacing.unwrap_or((1500.0 / n as f32).min(460.0));
	for (i, s) in a.stats.iter().enumerate() {
		let x = (i as f32 - (n - 1) as f32 * 0.5) * gap;
		let part = turn(i, n, 0.0, 1.0);
		let big = Set { size: 104.0, weight: 800, color: k.accent, align: "center", valign: "baseline", wrap: 0.0 };
		number(k, &format!("Number {}", i + 1), if s.format.is_empty() { "{value:,}" } else { &s.format }, Vec2::new(x, 0.0), &big, part, s.value, "ease_out")?;
		if !s.label.is_empty() {
			let wrap = gap * 0.9;
			let set = Set { size: 32.0, valign: "top", wrap, ..quiet(k) };
			let t = k.text(&format!("Label {}", i + 1), &s.label, Vec2::new(x, -26.0), &set, &[])?;
			k.come(&t, "rise", "all", part);
		}
		if i > 0 {
			let l = k.shape(&format!("Divider {i}"), "line", Vec2::new(x - gap * 0.5, 20.0), &[("from", v3(0.0, -70.0)), ("to", v3(0.0, 70.0))], lined(fade(k.color, 0.2), 2.0))?;
			k.draw(&l, part);
		}
	}
	Ok(())
}
fn counter(k: &mut Kit, a: &Counter) -> Result<()> {
	let set = Set { size: a.size.unwrap_or(180.0), weight: 800, color: k.color, align: "center", valign: "middle", wrap: 0.0 };
	let t = k.text("Number", if a.format.is_empty() { "{value:,.0}" } else { &a.format }, Vec2::ZERO, &set, &[("value", a.to.into()), ("tabular", true.into())])?;
	k.track(&t, "params/value", (0.0, 1.0), a.from, a.to, "ease_out");
	k.fade(&t, (0.0, 0.15));
	if !a.label.is_empty() {
		let s = Set { size: set.size * 0.24, ..quiet(k) };
		let l = k.text("Label", &a.label, Vec2::new(0.0, -set.size * 0.72), &s, &[])?;
		k.come(&l, "rise", "all", (0.1, 0.5));
	}
	Ok(())
}
fn countdown(k: &mut Kit, a: &Countdown) -> Result<()> {
	let n = a.from.unwrap_or(3).clamp(1, 600);
	let fps = k.s.doc.active_scene().fps.max(1.0);
	let set = Set { size: 260.0, weight: 800, color: k.color, align: "center", valign: "middle", wrap: 0.0 };
	let r = 210.0;
	k.shape("Track", "arc", Vec2::ZERO, &[("radius", r.into()), ("sweep", (-std::f64::consts::TAU).into())], lined(fade(k.color, 0.15), 14.0))?;
	let ring = k.shape("Ring", "arc", Vec2::ZERO, &[("radius", r.into()), ("sweep", (-std::f64::consts::TAU).into())], lined(k.accent, 14.0))?;
	let t = k.text("Number", "{value:.0}", Vec2::ZERO, &set, &[("value", (n as i64).into()), ("tabular", true.into())])?;
	let path = |k: &Kit, s: &str, p: &str| format!("{}/{p}", keys::stroke(&k.layer, 0, s));
	let (mut digits, mut trims, mut sizes) = (Vec::new(), Vec::new(), Vec::new());
	let start = k.start;
	for i in 0..n {
		let at = start + i as f64 * fps;
		digits.push((at, (n - i) as f64, "hold"));
		trims.extend([(at, 1.0, "linear"), (at + fps - 0.01, 0.0, "hold")]);
		sizes.extend([(at, Value::Vec2(Vec2::splat(1.4)), "expo_out"), (at + fps * 0.35, Value::Vec2(Vec2::ONE), "hold")]);
	}
	let end = start + n as f64 * fps;
	let id = k.id;
	let (p, q, z) = (path(k, &t, "params/value"), path(k, &ring, "trim_end"), path(k, &t, "scale"));
	keys::set(&mut k.s.doc, id, &p, &digits);
	keys::set(&mut k.s.doc, id, &q, &trims);
	keys::set_value(&mut k.s.doc, id, &z, &sizes);
	for s in [&t, &ring, "Track"] {
		let p = path(k, s, "alpha");
		keys::set(&mut k.s.doc, id, &p, &[(start, 1.0, "hold"), (end, 0.0, "hold")]);
	}
	if !a.end_text.is_empty() {
		let e = k.text("End", &a.end_text, Vec2::ZERO, &Set { color: k.accent, ..set }, &[])?;
		let (p, q) = (path(k, &e, "scale"), path(k, &e, "alpha"));
		keys::set(&mut k.s.doc, id, &q, &[(start, 0.0, "hold"), (end, 1.0, "hold")]);
		keys::set_value(&mut k.s.doc, id, &p, &[(end, Value::Vec2(Vec2::splat(0.4)), "back_out"), (end + fps * 0.4, Value::Vec2(Vec2::ONE), "hold")]);
	}
	Ok(())
}
fn versus(k: &mut Kit, a: &Versus) -> Result<()> {
	let sum = a.left_value.max(0.0) + a.right_value.max(0.0);
	if sum <= 0.0 {
		bail!("give left_value and right_value, numbers above 0");
	}
	let other = match &a.right_color {
		Some(c) => c.need()?,
		None => hues(k.accent, 2)[1],
	};
	let (w, h) = (1300.0, 74.0);
	let part = (a.left_value.max(0.0) / sum) as f32;
	let gap = 8.0;
	let format = if a.format.is_empty() { "{value:,}" } else { &a.format };
	for (side, len, color, name, value) in [(-1.0, w * part - gap * 0.5, k.accent, &a.left, a.left_value), (1.0, w * (1.0 - part) - gap * 0.5, other, &a.right, a.right_value)] {
		let what = if side < 0.0 { "Left" } else { "Right" };
		let x = side * w * 0.5;
		let ax = if side < 0.0 { 0.0 } else { 1.0 };
		let corners = if side < 0.0 { Vec4::new(1.0, 0.0, 0.0, 1.0) } else { Vec4::new(0.0, 1.0, 1.0, 0.0) };
		let len = len.max(0.0);
		let b = k.shape(what, "rectangle", Vec2::new(x, 0.0), &[("width", len.into()), ("height", h.into()), ("radius", 16.0.into()), ("corners", Value::Vec4(corners)), ("anchor", v2(ax, 0.5))], filled(color))?;
		k.length(&b, "width", (0.0, 0.8), 0.0, len, "expo_out");
		let align = if side < 0.0 { "left" } else { "right" };
		let t = k.text(&format!("{what} Name"), name, Vec2::new(x, h * 0.5 + 24.0), &Set { size: 42.0, weight: 700, color: k.color, align, valign: "baseline", wrap: 0.0 }, &[])?;
		k.come(&t, "rise", "all", (0.2, 0.7));
		let s = Set { size: 42.0, weight: 700, color, align, valign: "top", wrap: 0.0 };
		number(k, &format!("{what} Number"), format, Vec2::new(x, -h * 0.5 - 20.0), &s, (0.2, 1.0), value, "ease_out")?;
	}
	Ok(())
}

pub fn register(r: &mut Registry) {
	macro_rules! add {
		($t:ty, $id:literal, $label:literal, $desc:literal, $dur:expr, $f:expr) => {
			r.add::<$t, _, _>($id, $label, $desc, |s, a| {
				let dur: fn(&$t, &Session) -> f64 = $dur;
				let d = dur(&a, s);
				let mut k = Kit::new(s, &a.common, $label, d)?;
				$f(&mut k, &a)?;
				k.finish()
			})
			.menu("Motion/Charts");
		};
	}
	add!(Progress, "motion.progress_ring", "Progress Ring", "A ring that fills, with a number that counts.", |_, _| 36.0, ring);
	add!(Progress, "motion.progress_bar", "Progress Bar", "A bar that fills, with its name and number.", |_, _| 36.0, bar);
	add!(Bars, "motion.bar_chart", "Bar Chart", "Bars that grow, standing or lying, with grid, names and numbers.", |a, _| 30.0 + a.values.len() as f64 * 3.0, bars);
	add!(Lines, "motion.line_chart", "Line Chart", "One or several lines that draw themselves over a grid.", |_, _| 48.0, lines);
	add!(Pie, "motion.pie_chart", "Pie Chart", "Slices or a ring that open like a fan.", |_, _| 40.0, pie);
	add!(Timeline, "motion.timeline", "Timeline", "Events along a line, texts above and below in turn.", |a, _| 24.0 + a.events.len() as f64 * 8.0, timeline);
	add!(Stats, "motion.stats", "Numbers", "Large numbers side by side that count up.", |_, _| 40.0, stats);
	add!(Counter, "motion.counter", "Counter", "A large number that counts.", |_, _| 48.0, counter);
	add!(Countdown, "motion.countdown", "Countdown", "3, 2, 1 in a ring that empties every second.", |a, s| a.from.unwrap_or(3).max(1) as f64 * s.doc.active_scene().fps, countdown);
	add!(Versus, "motion.versus", "Comparison", "Two sides that share one bar.", |_, _| 36.0, versus);
}
