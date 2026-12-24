//! shape.*: live shapes. Their settings stay editable: `.../strokes/<name>/params/<setting>`.
use super::*;
use crate::shape;
use r3d_core::command::Drag;
use serde_json::json;

/// Place and look of a new shape.
#[derive(Deserialize, JsonSchema, Default, Clone)]
#[serde(default)]
pub struct New {
	#[serde(flatten)]
	pub on: On,
	/// Name of the stroke; empty = numbered after its kind
	pub name: String,
	/// Place of the middle (or of the start of text)
	pub at: Option<Vec<f32>>,
	/// Degrees, counter-clockwise
	pub turn: f32,
	/// Drawn as a box from this corner ...
	pub corner_a: Option<[f32; 2]>,
	/// ... to this one; sets the size and the place
	pub corner_b: Option<[f32; 2]>,
	#[serde(flatten)]
	pub style: Style,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Add {
	/// See defs.list {kind: shape}: rectangle, ellipse, polygon, star, arrow, bubble, ...
	kind: String,
	/// Settings by name
	params: Settings,
	#[serde(flatten)]
	new: New,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct AddKind {
	#[serde(flatten)]
	new: New,
	/// Settings of the shape
	#[serde(flatten)]
	settings: Settings,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Set {
	#[serde(flatten)]
	pick: Pick,
	/// Settings by name
	params: Settings,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Picture {
	#[serde(flatten)]
	new: New,
	/// Width; with neither width nor height the picture gets a height of 2
	width: Option<f32>,
	/// Height
	height: Option<f32>,
}

/// How much bigger things are on a screen measured in pixels than in the scene.
pub fn unit(s: &Session, on: &On) -> f32 {
	drawing_of(s, &on.object).ok().and_then(|x| s.doc.drawings.get(x.1)).filter(|d| d.screen_space).map_or(1.0, |d| (d.canvas.y / 5.0).max(1.0))
}

/// A live shape with settings, size taken from a box when one is given.
pub fn make(s: &Session, kind: &str, given_: &Settings, n: &New) -> Result<Stroke> {
	let d = shape::def(kind).ok_or_else(|| anyhow!("no shape '{kind}'; there are {}", shape::definitions().iter().map(|d| d.id.clone()).collect::<Vec<_>>().join(", ")))?;
	let mut p = given(&s.doc, &d, given_)?;
	let k = unit(s, &n.on);
	if k != 1.0 {
		for x in d.props.iter().filter(|x| x.unit == "length" && !p.contains_key(&x.name)).collect::<Vec<_>>() {
			let v = match &x.default {
				Value::Float(v) => Value::Float(v * k as f64),
				Value::Vec2(v) => Value::Vec2(*v * k),
				Value::Vec3(v) => Value::Vec3(*v * k),
				_ => continue,
			};
			p.insert(x.name.clone(), v);
		}
		if kind == "polyline" && !p.contains_key("points") {
			p.insert("points".into(), Value::List([(-1.0, 0.0), (0.0, 0.5), (1.0, 0.0)].iter().map(|q| Value::Vec2(Vec2::new(q.0, q.1) * k)).collect()));
		}
	}
	let mut at = match &n.at {
		Some(v) => points(std::slice::from_ref(v))?[0],
		None => Vec3::ZERO,
	};
	let mut turn = n.turn.to_radians();
	if let (Some(a), Some(b)) = (n.corner_a, n.corner_b) {
		let (a, b) = (Vec2::from(a), Vec2::from(b));
		let (mid, size) = ((a + b) * 0.5, (b - a).abs());
		at = mid.extend(at.z);
		let mut set = |k: &str, v: Value| { p.insert(k.into(), v); };
		let has = |n: &str| d.prop(n).is_some();
		if size.max_element() > 0.0 {
			if has("from") && has("to") {
				set("from", Value::Vec2(a - mid));
				set("to", Value::Vec2(b - mid));
				if kind == "line" {
					set("from", Value::Vec3((a - mid).extend(0.0)));
					set("to", Value::Vec3((b - mid).extend(0.0)));
				}
			} else if has("wavelength") {
				set("length", size.length().into());
				turn = (b - a).to_angle();
			} else if has("width") && has("height") {
				set("width", size.x.into());
				set("height", size.y.into());
			} else if has("radius") {
				set("radius", (size.min_element() * 0.5).into());
			} else if has("box") {
				set("box", Value::Vec2(size));
				at = Vec3::new(a.x.min(b.x), a.y.max(b.y), at.z);
				set("valign", "top".into());
			} else if has("size") {
				set("size", size.min_element().into());
			}
		}
	}
	let mut t = Stroke { name: if n.name.is_empty() { d.label.clone() } else { n.name.clone() }, kind: kind.into(), params: p, location: at, rotation: turn, width: 0.02 * k, ..Default::default() };
	// a fill alone means no line
	let st = &n.style;
	if (st.fill.is_some() || st.gradient.is_some() || !st.image.is_empty()) && st.color.is_none() && st.line_width.is_none() && st.line_gradient.is_none() {
		t.stroke = false;
	}
	st.apply(&s.doc, &mut t)?;
	Ok(t)
}
fn added(s: &mut Session, kind: &str, given: &Settings, n: &New) -> Result<Json> {
	let t = make(s, kind, given, n)?;
	let (name, path) = put(s, &n.on, t)?;
	Ok(json!({ "name": name, "path": path }))
}

pub fn register(r: &mut Registry) {
	r.add::<Add, _, _>("shape.add", "Add Shape", "Add a live shape; its settings can be changed and keyed later.", |s, a| {
		if a.kind.is_empty() {
			bail!("name the shape in `kind`: {}", shape::definitions().iter().map(|d| d.id.clone()).collect::<Vec<_>>().join(", "));
		}
		added(s, &a.kind, &a.params, &a.new)
	})
	.drag(Drag::Point("corner_b"))
	.poll(has_drawing);
	for d in shape::definitions() {
		// text and callouts have commands that fit them better
		if d.category == "callout" || d.id == "text" {
			continue;
		}
		let kind = d.id.clone();
		let id: &'static str = Box::leak(format!("shape.{kind}").into_boxed_str());
		let label: &'static str = Box::leak(d.label.clone().into_boxed_str());
		let desc: &'static str = Box::leak(format!("Add a live shape: {}.", d.desc.to_lowercase()).into_boxed_str());
		let def = d.clone();
		r.add::<AddKind, _, _>(id, label, desc, move |s, a| {
			let set = own(a.settings, &def, &[])?;
			added(s, &kind, &set, &a.new)
		})
		.settings(&d)
		.menu("Shape")
		.drag(Drag::Point("corner_b"))
		.poll(has_drawing);
	}
	r.add::<Set, _, _>("shape.set", "Shape Settings", "Change settings of live shapes, text and callouts.", |s, a| {
		if a.params.is_empty() {
			bail!("give the settings in `params`");
		}
		let doc = s.doc.clone();
		let n = edit(s, &a.pick, |t| {
			let d = shape::def(&t.kind).ok_or_else(|| anyhow!("'{}' is a plain stroke, not a live shape", if t.name.is_empty() { "the stroke" } else { &t.name }))?;
			t.params.extend(given(&doc, &d, &a.params)?);
			Ok(true)
		})?;
		Ok(json!({ "shapes": n }))
	})
	.menu("Shape")
	.poll(has_drawing);
	r.add::<Picture, _, _>("shape.image", "Image", "Place a picture in the drawing.", |s, a| {
		let name = &a.new.style.image;
		let id = s.doc.images.find(name).ok_or_else(|| anyhow!("no image '{name}'; name one in `image`"))?;
		let (w, h, _) = crate::raster::ink::load(s.doc.images.get(id).unwrap()).ok_or_else(|| anyhow!("'{name}' cannot be read"))?;
		let ratio = w as f32 / h.max(1) as f32;
		let k = unit(s, &a.new.on);
		let (w, h) = match (a.width, a.height) {
			(Some(w), Some(h)) => (w, h),
			(Some(w), None) => (w, w / ratio),
			(None, h) => { let h = h.unwrap_or(2.0 * k); (h * ratio, h) }
		};
		let mut n = a.new.clone();
		if n.name.is_empty() {
			n.name = name.clone();
		}
		added(s, "rectangle", &[("width".to_string(), json!(w)), ("height".to_string(), json!(h))].into(), &n)
	})
	.menu("Shape")
	.poll(has_drawing);
}
