//! text.*: live text in drawings: typing, styles of parts, fonts, letter animation, counters.
use super::shape::{New, make};
use super::*;
use crate::text::{self, font};
use crate::{keys, tween};
use serde_json::json;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Add {
	#[serde(flatten)]
	new: New,
	/// Colour of the outline of the letters
	outline: Option<Color>,
	/// Width of the outline
	outline_width: Option<f32>,
	/// Settings of the text
	#[serde(flatten)]
	settings: Settings,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Set {
	#[serde(flatten)]
	pick: Pick,
	/// Colour of the letters
	color: Option<Color>,
	/// Colour of the outline, or none
	outline: Option<Color>,
	/// Width of the outline
	outline_width: Option<f32>,
	/// Settings of the text
	#[serde(flatten)]
	settings: Settings,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Edit {
	#[serde(flatten)]
	pick: Pick,
	/// First letter to replace, counted from 0; default: the end
	from: Option<usize>,
	/// Letter after the last one to replace; the same as `from` = insert only
	to: Option<usize>,
	/// What to put there
	insert: String,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Styled {
	#[serde(flatten)]
	pick: Pick,
	/// Every place with these letters
	find: String,
	/// First letter, counted from 0
	from: Option<usize>,
	/// Letter after the last one
	to: Option<usize>,
	/// Number of a line, from 0
	line: Option<usize>,
	/// Number of a word, from 0
	word: Option<usize>,
	/// Colour of the letters
	color: Option<Color>,
	/// Factor for the size
	size: Option<f32>,
	/// 100 to 900
	weight: Option<f32>,
	/// Slanted letters
	italic: Option<bool>,
	/// Font family; empty = as it is
	font: String,
	/// Space between letters, in thousandths
	tracking: Option<f32>,
	/// Line below
	underline: Option<bool>,
	/// Line through the middle
	strike: Option<bool>,
	/// Above the base line, in sizes: 0.35 for x squared
	shift: Option<f32>,
	/// Take all styles of parts off first
	clear: bool,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct OnPath {
	#[serde(flatten)]
	pick: Pick,
	/// Name of a stroke in the same drawing; empty = off
	path: String,
	/// Or a curve or drawing object
	path_object: String,
	/// Start along the path, in lengths of it
	offset: f32,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Animate {
	#[serde(flatten)]
	pick: Pick,
	/// rise, drop, fade, pop, slide_left, slide_right, blur, zoom, spin, flip, swing, bounce, spread, type, decode; for ever: wave, shake, float
	preset: String,
	#[serde(flatten)]
	time: Timing,
	/// letter, word, line, all
	by: String,
	/// forward, reverse, center, edges, random
	order: String,
	/// How much neighbours move at the same time, 0 to 1
	overlap: Option<f32>,
	/// Strength of the movement
	amount: Option<f32>,
}
/// When something comes and goes.
#[derive(Deserialize, JsonSchema, Default, Clone)]
#[serde(default)]
pub struct Timing {
	/// First frame; default: the present one
	pub start: Option<f64>,
	/// Frames it takes
	pub duration: Option<f64>,
	/// Disappear instead of appear
	pub out: bool,
	/// linear, smooth, ease_out, ease_in_out, expo_out, back_out, bounce_out, elastic_out ...
	pub ease: String,
}
impl Timing {
	pub fn span(&self, s: &Session, default: f64) -> (f64, f64) {
		let a = self.start.unwrap_or(now(s));
		(a, a + self.duration.unwrap_or(default).max(1.0))
	}
	pub fn ease<'a>(&'a self, default: &'a str) -> Result<&'a str> {
		if self.ease.is_empty() {
			return Ok(default);
		}
		if !tween::CURVES.contains(&self.ease.as_str()) {
			bail!("ease: '{}' is not one of {}", self.ease, tween::CURVES.join(", "));
		}
		Ok(&self.ease)
	}
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Count {
	#[serde(flatten)]
	pick: Pick,
	/// Number at the start
	from: f64,
	/// Number at the end
	to: f64,
	#[serde(flatten)]
	time: Timing,
	/// Text with the number in braces: "{value:,.0} km", "{value:.1%}", "{value:time}"; empty = keep the text
	text: String,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Fonts {
	/// Part of a name
	search: String,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct FontArg {
	/// Family
	font: String,
	/// 100 thin, 400 regular, 700 bold, 900 black
	weight: Option<f32>,
	/// The slanted member of the family
	italic: bool,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct LoadFont {
	/// Font file: ttf, otf, ttc
	path: String,
	/// Name in the project; default: the family
	name: String,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Measure {
	#[serde(flatten)]
	pick: Pick,
}

fn text_def() -> std::sync::Arc<Def> {
	crate::shape::def("text").unwrap()
}
fn checked(given: Settings) -> Result<Settings> {
	own(given, &text_def(), &[])
}
fn need_text(t: &Stroke) -> Result<()> {
	if t.kind != "text" {
		bail!("'{}' is not text", if t.name.is_empty() { "the stroke" } else { &t.name });
	}
	Ok(())
}
fn outline(t: &mut Stroke, c: &Option<Color>, w: Option<f32>) -> Result<()> {
	if let Some(c) = c {
		match c.get()? {
			None => t.stroke = false,
			Some(c) => (t.stroke, t.stroke_color, t.stroke_paint) = (true, c, r3d_core::Paint::default()),
		}
	}
	if let Some(w) = w {
		(t.width, t.stroke) = (w, true);
	}
	Ok(())
}

/// Ways for letters to come in: how they look before, and what makes them move.
pub const ENTRANCES: &[&str] = &["rise", "drop", "fade", "pop", "slide_left", "slide_right", "blur", "zoom", "spin", "flip", "swing", "bounce", "spread", "type", "decode", "wave", "shake", "float"];
pub struct Entrance<'a> {
	pub preset: &'a str,
	pub by: &'a str,
	pub order: &'a str,
	pub overlap: Option<f32>,
	pub amount: f32,
	pub start: f64,
	pub end: f64,
	pub out: bool,
	pub ease: &'a str,
}
/// Put an animator with keys on a text (or any stroke). `path` is that of the stroke inside the drawing.
pub fn enter(doc: &mut Document, id: Id<Drawing>, path: &str, t: &mut Stroke, e: &Entrance) -> Result<String> {
	let em = if t.kind == "text" { text_def().get(&t.params, "size").f32() } else { crate::geo::tight(&settled(t)).map_or(1.0, |b| (b.1 - b.0).y.max(0.01)) };
	let k = em * e.amount;
	let v3 = |x: f32, y: f32| Value::Vec3(Vec3::new(x * k, y * k, 0.0));
	let v2 = |x: f32, y: f32| Value::Vec2(Vec2::new(x, y));
	let (a, b) = if e.out { (1.0, 0.0) } else { (0.0, 1.0) };
	let (mut set, mut ease): (Vec<(&str, Value)>, &str) = match e.preset {
		"" | "rise" => (vec![("offset", v3(0.0, -0.6)), ("opacity", 0.0.into())], "ease_out"),
		"drop" => (vec![("offset", v3(0.0, 0.7)), ("opacity", 0.0.into())], "back_out"),
		"fade" => (vec![("opacity", 0.0.into())], "smooth"),
		"pop" => (vec![("scale", v2(0.0, 0.0)), ("opacity", 0.0.into())], "back_out"),
		"slide_left" => (vec![("offset", v3(1.5, 0.0)), ("opacity", 0.0.into())], "expo_out"),
		"slide_right" => (vec![("offset", v3(-1.5, 0.0)), ("opacity", 0.0.into())], "expo_out"),
		"blur" => (vec![("blur", (k * 0.25).into()), ("opacity", 0.0.into()), ("scale", v2(1.25, 1.25))], "ease_out"),
		"zoom" => (vec![("scale", v2(1.0 + 2.0 * e.amount, 1.0 + 2.0 * e.amount)), ("opacity", 0.0.into())], "expo_out"),
		"spin" => (vec![("rotation", (-1.9 * e.amount).into()), ("scale", v2(0.2, 0.2)), ("opacity", 0.0.into())], "back_out"),
		"flip" => (vec![("scale", v2(1.0, 0.0))], "back_out"),
		"swing" => (vec![("skew", (0.7 * e.amount).into()), ("offset", v3(-0.5, 0.0)), ("opacity", 0.0.into())], "elastic_out"),
		"bounce" => (vec![("offset", v3(0.0, 1.4)), ("opacity", 0.0.into())], "bounce_out"),
		"wave" => (vec![("mode", "wave".into()), ("offset", v3(0.0, 0.16)), ("speed", 1.0.into())], "linear"),
		"shake" => (vec![("mode", "random".into()), ("random_offset", v3(0.05, 0.05)), ("random_rotation", (0.06 * e.amount).into()), ("speed", 8.0.into())], "linear"),
		"float" => (vec![("mode", "random".into()), ("random_offset", v3(0.05, 0.12)), ("random_rotation", (0.05 * e.amount).into()), ("speed", 0.4.into())], "linear"),
		"spread" | "type" | "decode" => {
			need_text(t)?;
			let p = format!("{path}/params");
			match e.preset {
				"spread" => {
					let base = text_def().get(&t.params, "tracking").as_f64().unwrap_or(0.0);
					let wide = base + 700.0 * e.amount as f64;
					let how = if e.ease.is_empty() { "expo_out" } else { e.ease };
					let (x, y) = if e.out { (base, wide) } else { (wide, base) };
					t.params.insert("tracking".into(), base.into());
					keys::set(doc, id, &format!("{p}/tracking"), &[(e.start, x, how), (e.end, y, how)]);
					keys::set(doc, id, &format!("{path}/alpha"), &[(e.start, a, "smooth"), (e.end, b, "smooth")]);
				}
				how => {
					t.params.insert("reveal".into(), 1.0.into());
					if how == "decode" {
						t.params.insert("scramble".into(), Value::Int(6));
					} else {
						t.params.insert("cursor".into(), "bar".into());
					}
					let ease = if e.ease.is_empty() { "linear" } else { e.ease };
					keys::set(doc, id, &format!("{p}/reveal"), &[(e.start, a, ease), (e.end, b, ease)]);
				}
			}
			return Ok(String::new());
		}
		p => bail!("preset: '{p}' is not one of {}", ENTRANCES.join(", ")),
	};
	if !e.ease.is_empty() {
		ease = e.ease;
	}
	let ever = matches!(e.preset, "wave" | "shake" | "float");
	let by = if e.by.is_empty() { if t.kind == "text" { "letter" } else { "all" } } else { e.by };
	let d = defs::def(DefKind::Modifier, "draw_animator").ok_or_else(|| anyhow!("the drawing modifiers are not registered; call r3d_2d::init first"))?;
	let choose = |what: &str, v: &str| -> Result<Value> {
		let p = d.prop(what).unwrap();
		if !p.options.iter().any(|o| o.0 == v) {
			bail!("{what}: '{v}' is not one of {}", p.options.iter().map(|o| o.0.as_str()).collect::<Vec<_>>().join(", "));
		}
		Ok(v.into())
	};
	set.push(("by", choose("by", by)?));
	set.push(("order", choose("order", if e.order.is_empty() { "forward" } else { e.order })?));
	set.push(("ease", ease.into()));
	if let Some(o) = e.overlap {
		set.push(("overlap", o.clamp(0.0, 1.0).into()));
	}
	let mut params = d.defaults();
	params.extend(set.into_iter().map(|(k, v)| (k.to_string(), v)));
	if !ever {
		params.insert("progress".into(), 1.0.into());
	}
	let name = unique(if ever { "Loop" } else if e.out { "Out" } else { "In" }, t.modifiers.iter().map(|m| m.name.as_str()));
	t.modifiers.push(Modifier { name: name.clone(), kind: "draw_animator".into(), params, ..Default::default() });
	if !ever {
		keys::set(doc, id, &format!("{path}/modifiers/{}/params/progress", reflect::seg(&name)), &[(e.start, a, "linear"), (e.end, b, "linear")]);
	}
	Ok(name)
}
/// Give strokes without a name one, so that curves can find them, and run a function on each with its path.
pub fn each_named(s: &mut Session, p: &Pick, mut f: impl FnMut(&mut Document, Id<Drawing>, &str, &mut Stroke) -> Result<()>) -> Result<Vec<String>> {
	let (id, list) = sites(s, p)?;
	let mut names = Vec::new();
	for x in list {
		for i in x.strokes {
			let l = &mut s.doc.drawings.get_mut(id).unwrap().layers[x.layer];
			let (layer, v) = (l.name.clone(), &mut l.frames[x.frame].strokes);
			if v[i].name.is_empty() || v[i].name.parse::<usize>().is_ok() {
				let want = crate::shape::def(&v[i].kind).map_or("Stroke".to_string(), |d| d.label.clone());
				v[i].name = unique(&want, v.iter().map(|s| s.name.as_str()));
			}
			let mut t = v[i].clone();
			let path = keys::stroke(&layer, x.frame, &t.name);
			f(&mut s.doc, id, &path, &mut t)?;
			names.push(t.name.clone());
			s.doc.drawings.get_mut(id).unwrap().layers[x.layer].frames[x.frame].strokes[i] = t;
		}
	}
	Ok(names)
}

pub fn register(r: &mut Registry) {
	let d = text_def();
	r.add::<Add, _, _>("text.add", "Text", "Add live text. Font, size, box and all other settings can be changed and keyed later.", |s, a| {
		let set = checked(a.settings)?;
		let mut n = a.new.clone();
		// what is a line colour elsewhere colours the letters here
		let color = n.style.color.take();
		if n.name.is_empty() {
			let words: String = set.get("text").and_then(|t| t.as_str()).unwrap_or("Text").chars().take(24).collect::<String>().split_whitespace().take(3).collect::<Vec<_>>().join(" ");
			n.name = if words.is_empty() { "Text".into() } else { words };
		}
		let mut t = make(s, "text", &set, &n)?;
		t.fill = true;
		if n.style.fill.is_none() {
			t.fill_color = Vec4::new(0.0, 0.0, 0.0, 1.0);
		}
		if let Some(c) = &color {
			t.fill_color = c.need()?;
		}
		t.stroke = false;
		t.width = text_def().get(&t.params, "size").f32() * 0.04;
		outline(&mut t, &a.outline, a.outline_width)?;
		let f = text_def().get(&t.params, "font");
		let missing = f.as_str().is_some_and(|f| !f.is_empty() && !f.split(',').any(|f| font::exists(&s.doc, f.trim())));
		let (lo, hi) = text::measure(&s.doc, &t.params, now(s), s.doc.active_scene().fps);
		let (name, path) = put(s, &n.on, t)?;
		let mut j = json!({ "name": name, "path": path, "box": [v2(lo), v2(hi)] });
		if missing {
			j["note"] = json!(format!("the font '{}' is not installed; another one is used", f.as_str().unwrap_or_default()));
		}
		Ok(j)
	})
	.settings(&d)
	.menu("Shape")
	.poll(has_drawing);
	r.add::<Set, _, _>("text.set", "Text Settings", "Change the words, font, size, colour and all other settings of text.", |s, a| {
		let doc = s.doc.clone();
		let set = given(&doc, &text_def(), &checked(a.settings)?)?;
		let n = edit(s, &a.pick, |t| {
			need_text(t)?;
			t.params.extend(set.clone());
			if let Some(c) = &a.color {
				(t.fill, t.fill_color, t.fill_paint) = (true, c.need()?, r3d_core::Paint::default());
			}
			outline(t, &a.outline, a.outline_width)?;
			Ok(true)
		})?;
		Ok(json!({ "texts": n }))
	})
	.settings(&d)
	.menu("Text")
	.poll(has_drawing);
	r.add::<Edit, _, _>("text.edit", "Edit Text", "Type into a text: replace the letters from .. to. Styles of parts move along.", |s, a| {
		let mut out = Json::Null;
		edit(s, &a.pick, |t| {
			need_text(t)?;
			let old = text_def().get(&t.params, "text").as_str().unwrap_or_default().to_string();
			let g: Vec<&str> = old.graphemes(true).collect();
			let from = a.from.unwrap_or(g.len()).min(g.len());
			let to = a.to.unwrap_or(from).clamp(from, g.len());
			let new = format!("{}{}{}", g[..from].concat(), a.insert, g[to..].concat());
			let (add, cut) = (a.insert.graphemes(true).count() as i64, (to - from) as i64);
			if let Some(Value::List(l)) = t.params.get_mut("styles") {
				for m in l.iter_mut() {
					let Value::Map(m) = m else { continue };
					for (k, end) in [("from", false), ("to", true)] {
						if let Some(v) = m.get(k).and_then(Value::as_i64) {
							let (x, y) = (from as i64, to as i64);
							// typing at the end of a style goes on with it
							let v = if v > y || (v == y && (cut > 0 || end)) { v + add - cut } else if v > x { if end { x + add } else { x } } else { v };
							m.insert(k.into(), Value::Int(v));
						}
					}
				}
				l.retain(|m| !matches!(m, Value::Map(m) if m.get("from").zip(m.get("to")).is_some_and(|(a, b)| a.as_i64() >= b.as_i64())));
			}
			t.params.insert("text".into(), new.clone().into());
			out = json!({ "text": new, "cursor": from as i64 + add });
			Ok(true)
		})?;
		Ok(out)
	})
	.poll(has_drawing);
	r.add::<Styled, _, _>("text.style", "Style Part of Text", "Colour, size, weight, font and more for a part of a text: a word, a line, a range of letters.", |s, a| {
		let mut m = BTreeMap::new();
		let mut put = |k: &str, v: Option<Value>| if let Some(v) = v { m.insert(k.to_string(), v); };
		put("find", (!a.find.is_empty()).then(|| a.find.as_str().into()));
		put("from", a.from.map(|v| Value::Int(v as i64)));
		put("to", a.to.map(|v| Value::Int(v as i64)));
		put("line", a.line.map(|v| Value::Int(v as i64)));
		put("word", a.word.map(|v| Value::Int(v as i64)));
		put("color", a.color.as_ref().map(|c| c.need()).transpose()?.map(Value::Vec4));
		put("size", a.size.map(Value::from));
		put("weight", a.weight.map(Value::from));
		put("italic", a.italic.map(Value::from));
		put("font", (!a.font.is_empty()).then(|| a.font.as_str().into()));
		put("tracking", a.tracking.map(Value::from));
		put("underline", a.underline.map(Value::from));
		put("strike", a.strike.map(Value::from));
		put("shift", a.shift.map(Value::from));
		let looks = m.keys().any(|k| !matches!(k.as_str(), "find" | "from" | "to" | "line" | "word"));
		if !looks && !a.clear {
			bail!("say how the part should look: color, size, weight, italic, font, tracking, underline, strike or shift");
		}
		let n = edit(s, &a.pick, |t| {
			need_text(t)?;
			let e = t.params.entry("styles".into()).or_insert(Value::List(Vec::new()));
			if !matches!(e, Value::List(_)) || a.clear {
				*e = Value::List(Vec::new());
			}
			if let Value::List(l) = e
				&& looks
			{
				l.push(Value::Map(m.clone()));
			}
			Ok(true)
		})?;
		Ok(json!({ "texts": n }))
	})
	.menu("Text")
	.poll(has_drawing);
	r.add::<OnPath, _, _>("text.on_path", "Text on Path", "Let text run along a stroke or a curve object.", |s, a| {
		let o = if a.path_object.is_empty() { None } else { Some(s.object(&a.path_object)?) };
		let n = edit(s, &a.pick, |t| {
			need_text(t)?;
			t.params.insert("path".into(), a.path.as_str().into());
			t.params.insert("path_object".into(), o.map_or(Value::None, |o| Value::Ref(o.into())));
			t.params.insert("path_offset".into(), a.offset.into());
			Ok(true)
		})?;
		Ok(json!({ "texts": n }))
	})
	.menu("Text")
	.poll(has_drawing);

	r.add::<Animate, _, _>("text.animate", "Animate Text", "Let letters, words or lines come in or go out one after another. Works on other strokes too.", |s, a| {
		let long = if matches!(a.preset.as_str(), "type" | "decode") { 45.0 } else { 30.0 };
		let (start, end) = a.time.span(s, long);
		let ease = a.time.ease("")?.to_string();
		let mut made = Vec::new();
		let names = each_named(s, &a.pick, |doc, id, path, t| {
			made.push(enter(doc, id, path, t, &Entrance { preset: &a.preset, by: &a.by, order: &a.order, overlap: a.overlap, amount: a.amount.unwrap_or(1.0), start, end, out: a.time.out, ease: &ease })?);
			Ok(())
		})?;
		Ok(json!({ "strokes": names, "modifiers": made, "start": start, "end": end }))
	})
	.menu("Text")
	.poll(has_drawing);
	r.add::<Count, _, _>("text.count", "Count Up", "Let the number in a text run from one value to another.", |s, a| {
		let (start, end) = a.time.span(s, 60.0);
		let ease = a.time.ease("ease_out")?.to_string();
		let names = each_named(s, &a.pick, |doc, id, path, t| {
			need_text(t)?;
			if !a.text.is_empty() {
				t.params.insert("text".into(), a.text.as_str().into());
			} else if !text_def().get(&t.params, "text").as_str().unwrap_or_default().contains("{value") {
				t.params.insert("text".into(), "{value:,.0}".into());
			}
			t.params.insert("tabular".into(), true.into());
			t.params.insert("value".into(), a.to.into());
			keys::set(doc, id, &format!("{path}/params/value"), &[(start, a.from, &ease), (end, a.to, &ease)]);
			Ok(())
		})?;
		Ok(json!({ "texts": names, "start": start, "end": end }))
	})
	.menu("Text")
	.poll(has_drawing);

	r.add::<Fonts, _, _>("text.fonts", "List Fonts", "Font families that can be used.", |s, a| {
		let q = a.search.to_lowercase();
		let v: Vec<String> = font::families(&s.doc).into_iter().filter(|f| f.to_lowercase().contains(&q)).collect();
		Ok(json!({ "count": v.len(), "fonts": v }))
	})
	.no_undo();
	r.add::<FontArg, _, _>("text.font_info", "Describe Font", "The face used for a family, and the axes of a variable font.", |s, a| {
		let w = font::Wish { family: a.font.clone(), weight: a.weight.unwrap_or(400.0), italic: a.italic, ..Default::default() };
		let f = font::find(&s.doc, &w).ok_or_else(|| anyhow!("no fonts were found on this computer"))?;
		Ok(json!({ "found": font::exists(&s.doc, &a.font), "family": f.family, "axes": f.axes().into_iter().map(|(t, lo, def, hi)| json!({ "tag": t, "min": lo, "default": def, "max": hi })).collect::<Vec<_>>() }))
	})
	.no_undo();
	r.add::<LoadFont, _, _>("text.load_font", "Load Font", "Take a font file into the project, so that it looks the same on every computer.", |s, a| {
		let p = s.abs_path(&a.path);
		let data = std::fs::read(&p).map_err(|e| anyhow!("{}: {e}", p.display()))?;
		let family = font::name_of(&data).ok_or_else(|| anyhow!("{} is not a font", p.display()))?;
		let name = if a.name.is_empty() { family.clone() } else { a.name.clone() };
		if let Some(id) = s.doc.fonts.find(&name) {
			let f = s.doc.fonts.get_mut(id).unwrap();
			(f.path, f.data) = (a.path.clone(), data.into());
			return Ok(json!({ "name": name, "family": family }));
		}
		let id = s.doc.fonts.add(Font { name, path: a.path.clone(), data: data.into(), ..Default::default() });
		Ok(json!({ "name": s.doc.fonts.get(id).unwrap().name, "family": family }))
	});
	r.add::<Measure, _, _>("text.measure", "Measure Text", "Size, lines and letters of a text as it is set now.", |s, a| {
		let (id, list) = sites(s, &a.pick)?;
		let (t, fps) = (now(s), s.doc.active_scene().fps);
		let d = s.doc.drawings.get(id).unwrap();
		let mut out = Vec::new();
		for x in list {
			for i in x.strokes {
				let k = &d.layers[x.layer].frames[x.frame].strokes[i];
				need_text(k)?;
				let b = text::block(&s.doc, &k.params, t, fps).ok_or_else(|| anyhow!("no font was found"))?;
				let l = &b.layout;
				out.push(json!({ "name": k.name, "text": b.text, "box": [v2(l.lo), v2(l.hi)], "size": round(b.size), "lines": l.rows.len(), "words": l.words, "letters": l.letters }));
			}
		}
		Ok(json!({ "texts": out }))
	})
	.poll(has_drawing)
	.no_undo();
}
