//! palette.*: colours kept with the scene; drawing.guides: lines to snap to.
use super::*;
use serde_json::json;

#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Add {
	/// Name of the palette; one that exists is replaced
	name: String,
	/// Colours: #rrggbb, colour names, or linear numbers
	colors: Vec<Color>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct AddColor {
	/// Palette; made when it is missing
	palette: String,
	/// The colour
	color: Option<Color>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct RemoveColor {
	/// Palette
	palette: String,
	/// Number of the colour, from 0
	index: usize,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Named {
	/// Palette
	name: String,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Collect {
	/// Drawing object; empty = the active one
	object: String,
	/// Name of the palette; empty = that of the drawing
	name: String,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Guides {
	/// Drawing object; empty = the active one
	object: String,
	/// Places of all upright guides; leave out to keep them
	x: Option<Vec<f32>>,
	/// Places of all level guides; leave out to keep them
	y: Option<Vec<f32>>,
}

/// Palettes of the scene by name.
pub fn palettes(doc: &Document) -> BTreeMap<String, Vec<Vec4>> {
	let Some(Value::Map(m)) = doc.active_scene().props.get("palettes") else { return BTreeMap::new() };
	m.iter().filter_map(|(k, v)| if let Value::List(l) = v { Some((k.clone(), l.iter().map(|c| c.vec4()).collect())) } else { None }).collect()
}
fn map(s: &mut Session) -> &mut BTreeMap<String, Value> {
	let e = s.doc.active_scene_mut().props.entry("palettes".into()).or_insert(Value::Map(Default::default()));
	if !matches!(e, Value::Map(_)) {
		*e = Value::Map(Default::default());
	}
	let Value::Map(m) = e else { unreachable!() };
	m
}
fn list<'a>(s: &'a mut Session, name: &str) -> Result<&'a mut Vec<Value>> {
	let m = map(s);
	let names = m.keys().cloned().collect::<Vec<_>>().join(", ");
	match m.get_mut(name) {
		Some(Value::List(l)) => Ok(l),
		_ => bail!("no palette '{name}'; there are: {names}"),
	}
}
/// Guides of a drawing: upright, level.
pub fn guides(d: &Drawing) -> (Vec<f32>, Vec<f32>) {
	let get = |k: &str| if let Some(Value::List(l)) = d.props.get(k) { l.iter().map(|v| v.f32()).filter(|v| v.is_finite()).collect() } else { Vec::new() };
	(get("guides_x"), get("guides_y"))
}

pub fn register(r: &mut Registry) {
	r.add::<Add, _, _>("palette.add", "New Palette", "Keep colours under a name in the scene.", |s, a| {
		let l = a.colors.iter().map(|c| Ok(Value::Vec4(c.need()?))).collect::<Result<Vec<_>>>()?;
		let name = if a.name.is_empty() { unique("Palette", map(s).keys().map(|k| k.as_str())) } else { a.name };
		let n = l.len();
		map(s).insert(name.clone(), Value::List(l));
		Ok(json!({ "name": name, "colors": n }))
	});
	r.add::<AddColor, _, _>("palette.add_color", "Add to Palette", "Put a colour into a palette.", |s, a| {
		let c = a.color.ok_or_else(|| anyhow!("give a color"))?.need()?;
		let name = if a.palette.is_empty() { "Palette".to_string() } else { a.palette };
		let e = map(s).entry(name.clone()).or_insert(Value::List(Vec::new()));
		let Value::List(l) = e else { bail!("'{name}' is not a palette") };
		let i = l.iter().position(|x| x.vec4().distance(c) < 1e-3).unwrap_or_else(|| {
			l.push(Value::Vec4(c));
			l.len() - 1
		});
		Ok(json!({ "palette": name, "index": i, "colors": l.len() }))
	});
	r.add::<RemoveColor, _, _>("palette.remove_color", "Take out of Palette", "Take a colour out of a palette.", |s, a| {
		let l = list(s, &a.palette)?;
		if a.index >= l.len() {
			bail!("there are only {} colours", l.len());
		}
		l.remove(a.index);
		Ok(json!({ "colors": l.len() }))
	});
	r.add::<Named, _, _>("palette.delete", "Delete Palette", "Remove a palette from the scene.", |s, a| {
		list(s, &a.name)?;
		map(s).remove(&a.name);
		Ok(json!({}))
	});
	r.add::<Collect, _, _>("palette.from_drawing", "Palette from Drawing", "Collect the colours a drawing uses, the most frequent first.", |s, a| {
		let (_, id) = drawing_of(s, &a.object)?;
		let d = s.doc.drawings.get(id).unwrap();
		let mut found: Vec<(Vec4, usize)> = Vec::new();
		for t in d.layers.iter().flat_map(|l| &l.frames).flat_map(|f| f.strokes.iter()) {
			for c in [t.stroke.then_some(t.stroke_color), t.fill.then_some(t.fill_color)].into_iter().flatten() {
				let i = found.iter().position(|x| x.0.distance(c) < 0.004);
				match i {
					Some(i) => found[i].1 += 1,
					None if found.len() < 4096 => found.push((c, 1)),
					None => {}
				}
			}
		}
		if found.is_empty() {
			bail!("the drawing has no colours yet");
		}
		found.sort_by_key(|x| std::cmp::Reverse(x.1));
		found.truncate(64);
		let name = if a.name.is_empty() { d.name.clone() } else { a.name };
		let n = found.len();
		map(s).insert(name.clone(), Value::List(found.into_iter().map(|c| Value::Vec4(c.0)).collect()));
		Ok(json!({ "name": name, "colors": n }))
	})
	.poll(has_drawing);
	r.add::<NoParams, _, _>("palette.list", "List Palettes", "Palettes of the scene and their colours.", |s, _| {
		Ok(json!(palettes(&s.doc).into_iter().map(|(k, v)| (k, v.into_iter().map(|c| Value::Vec4(c).to_json()).collect())).collect::<BTreeMap<_, Vec<Json>>>()))
	})
	.no_undo();
	r.add::<Guides, _, _>("drawing.guides", "Guides", "Set the lines a drawing snaps to.", |s, a| {
		let (_, id) = drawing_of(s, &a.object)?;
		let d = s.doc.drawings.get_mut(id).unwrap();
		for (k, v) in [("guides_x", a.x), ("guides_y", a.y)] {
			if let Some(v) = v {
				d.props.insert(k.into(), Value::List(v.into_iter().filter(|x| x.is_finite()).map(Value::from).collect()));
			}
		}
		let (x, y) = guides(d);
		Ok(json!({ "x": x, "y": y }))
	})
	.poll(has_drawing);
}
