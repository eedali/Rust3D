//! callout.*: labels, dimensions, angles, highlights and numbers tied to points in 3D.
use super::text::each_named;
use super::*;
use crate::raster::View;
use crate::{callout, keys, shape};
use r3d_eval::World;
use serde_json::json;

/// A place: the name of an object, a point in the world, or details.
#[derive(Deserialize, Serialize, JsonSchema, Clone, Debug)]
#[serde(untagged)]
pub enum Where {
	/// Object; its origin
	Object(String),
	/// Point in the world
	Point([f32; 3]),
	Full(Target),
}
#[derive(Deserialize, Serialize, JsonSchema, Clone, Debug, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Target {
	/// Object it is on; empty = `point` is a place in the world
	pub object: String,
	/// Bone of an armature
	pub bone: String,
	/// Vertex of a mesh
	pub vertex: Option<i64>,
	/// Point in the space of the object or bone
	pub point: [f32; 3],
}
impl Default for Where {
	fn default() -> Where {
		Where::Object(String::new())
	}
}
impl Where {
	/// Settings with a prefix; None = nothing was given.
	fn settings(&self, s: &Session, pre: &str) -> Result<Option<PropMap>> {
		let t = match self {
			Where::Object(n) if n.is_empty() => return Ok(None),
			Where::Object(n) => Target { object: n.clone(), ..Default::default() },
			Where::Point(p) => Target { point: *p, ..Default::default() },
			Where::Full(t) => t.clone(),
		};
		let mut m = PropMap::new();
		if !t.object.is_empty() {
			let o = s.object(&t.object)?;
			let x = s.doc.objects.get(o).unwrap();
			if !t.bone.is_empty() {
				let a = x.data_id::<Armature>().and_then(|a| s.doc.armatures.get(a)).ok_or_else(|| anyhow!("'{}' is not an armature", x.name))?;
				if a.bone(&t.bone).is_none() {
					bail!("'{}' has no bone '{}'", x.name, t.bone);
				}
			}
			if let Some(v) = t.vertex {
				let k = x.data_id::<Mesh>().and_then(|k| s.doc.meshes.get(k)).ok_or_else(|| anyhow!("'{}' is not a mesh", x.name))?;
				if v < 0 || v as usize >= k.verts() {
					bail!("'{}' has only {} vertices", x.name, k.verts());
				}
			}
			m.insert(format!("{pre}object"), Value::Ref(o.into()));
		} else if !t.bone.is_empty() || t.vertex.is_some() {
			bail!("name the object of the bone or vertex");
		}
		m.insert(format!("{pre}bone"), t.bone.into());
		m.insert(format!("{pre}vertex"), Value::Int(t.vertex.unwrap_or(-1)));
		m.insert(format!("{pre}point"), Value::Vec3(t.point.into()));
		Ok(Some(m))
	}
}

/// Where a label goes and how it looks.
#[derive(Deserialize, JsonSchema, Default, Clone)]
#[serde(default)]
struct Base {
	/// Drawing that takes it; empty = the active one if it lies on the screen, else "Labels", which is made when missing
	drawing: String,
	/// Layer; empty = the active one
	layer: String,
	/// Name of the new stroke; default: its text or kind
	name: String,
	/// Look: clean, minimal, technical, tag, blueprint, light, or one saved with callout.save_style
	look: String,
	#[serde(flatten)]
	style: Style,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct One {
	/// What it points at: an object, [x, y, z] in the world, or {object, bone, vertex, point}
	at: Where,
	#[serde(flatten)]
	base: Base,
	#[serde(flatten)]
	settings: Settings,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Two {
	/// First point: an object, [x, y, z] in the world, or {object, bone, vertex, point}
	a: Where,
	/// Second point
	b: Where,
	#[serde(flatten)]
	base: Base,
	#[serde(flatten)]
	settings: Settings,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Three {
	/// End of the first side
	a: Where,
	/// Corner of the angle
	corner: Where,
	/// End of the second side
	b: Where,
	#[serde(flatten)]
	base: Base,
	#[serde(flatten)]
	settings: Settings,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Animate {
	#[serde(flatten)]
	pick: Pick,
	/// Frame at which it starts to appear
	#[serde(rename = "in")]
	/// Frame at which it begins to appear
	enter: Option<f64>,
	/// Frame at which it starts to go away
	out: Option<f64>,
	/// Frames each of them takes
	duration: Option<f64>,
	/// draw, type, pop, fade
	style: String,
	/// Frames between one callout and the next
	stagger: Option<f64>,
	/// linear, smooth, ease_out ...
	ease: String,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Arrange {
	/// Drawing with the labels; empty = the active one
	drawing: String,
	/// Labels to move; empty = all that show
	strokes: Vec<Which>,
	/// Look at the frames from here ...
	start: Option<f64>,
	/// ... to here, so that a moving camera brings no overlaps
	end: Option<f64>,
	/// Space between labels, in pixels of the canvas
	gap: Option<f32>,
	/// Space at the border of the picture
	margin: Option<f32>,
	/// Shape of the picture, width / height; default: that of the render
	aspect: Option<f32>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct StyleArg {
	#[serde(flatten)]
	pick: Pick,
	/// Name of the look
	look: String,
}

/// Settings and colours that make a look.
struct Look {
	params: PropMap,
	width: f32,
	color: Vec4,
	fill: Vec4,
}
pub const LOOKS: &[&str] = &["clean", "minimal", "technical", "tag", "blueprint", "light"];
fn look(s: &Session, name: &str) -> Result<Look> {
	if let Some(Value::Map(m)) = s.doc.active_scene().props.get("callout_styles")
		&& let Some(Value::Map(l)) = m.get(name)
	{
		let params = if let Some(Value::Map(p)) = l.get("params") { p.clone() } else { PropMap::new() };
		return Ok(Look { params, width: l.get("width").map_or(3.0, |v| v.f32()), color: l.get("color").map_or(Vec4::ONE, |v| v.vec4()), fill: l.get("fill").map_or(Vec4::ONE, |v| v.vec4()) });
	}
	let c = |s: &str| web(s).unwrap();
	let set = |l: &[(&str, Value)]| l.iter().map(|(k, v)| (k.to_string(), v.clone())).collect();
	let v2 = |x: f32, y: f32| Value::Vec2(Vec2::new(x, y));
	Ok(match name {
		"" | "clean" => Look { params: set(&[("box", "fill".into()), ("box_color", Value::Vec4(c("#0b0f16d9"))), ("marker", "dot".into()), ("leader", "elbow".into()), ("radius", 8.0.into())]), width: 2.5, color: c("#ffffff"), fill: c("#ffffff") },
		"minimal" => Look { params: set(&[("box", "underline".into()), ("marker", "dot".into()), ("marker_size", 9.0.into()), ("leader", "elbow".into()), ("shelf", 0.0.into()), ("weight", 500.into())]), width: 2.0, color: c("#ffffff"), fill: c("#ffffff") },
		"technical" => Look { params: set(&[("box", "outline".into()), ("box_color", Value::Vec4(c("#041019b0"))), ("marker", "target".into()), ("marker_size", 22.0.into()), ("leader", "elbow".into()), ("radius", 0.0.into()), ("font", "Cascadia Mono, Consolas, monospace".into()), ("weight", 400.into()), ("size", 24.0.into()), ("form", "corners".into())]), width: 1.8, color: c("#5fe3ff"), fill: c("#e8fbff") },
		"tag" => Look { params: set(&[("box", "fill".into()), ("box_color", Value::Vec4(c("#ffb300"))), ("marker", "ring".into()), ("leader", "straight".into()), ("radius", 100.0.into()), ("padding", v2(20.0, 8.0)), ("weight", 700.into())]), width: 3.5, color: c("#ffb300"), fill: c("#1a1200") },
		"blueprint" => Look { params: set(&[("box", "side".into()), ("box_color", Value::Vec4(c("#ffffff00"))), ("marker", "cross".into()), ("marker_size", 18.0.into()), ("leader", "elbow".into()), ("weight", 400.into()), ("ends", "open".into()), ("form", "rectangle".into())]), width: 1.6, color: c("#bfe0ff"), fill: c("#ffffff") },
		"light" => Look { params: set(&[("box", "fill".into()), ("box_color", Value::Vec4(c("#fffffff2"))), ("marker", "ring".into()), ("leader", "curve".into()), ("radius", 14.0.into()), ("padding", v2(20.0, 12.0))]), width: 3.0, color: c("#ffffff"), fill: c("#14181f") },
		n => {
			let mine: Vec<String> = if let Some(Value::Map(m)) = s.doc.active_scene().props.get("callout_styles") { m.keys().cloned().collect() } else { Vec::new() };
			bail!("no look '{n}'; there are {}", LOOKS.iter().map(|s| s.to_string()).chain(mine).collect::<Vec<_>>().join(", "))
		}
	})
}
/// Places and words belong to the callout, not to its look.
fn is_own(k: &str) -> bool {
	["object", "bone", "vertex", "point"].iter().any(|e| k == *e || k.ends_with(&format!("_{e}"))) || matches!(k, "text" | "number" | "offset" | "progress" | "styles")
}
fn dress(t: &mut Stroke, d: &Def, l: &Look) {
	// nothing of the look before stays
	t.params.extend(d.props.iter().filter(|p| !is_own(&p.name)).map(|p| (p.name.clone(), p.default.clone())));
	t.params.extend(l.params.iter().filter(|(k, v)| d.prop(k).is_some_and(|p| p.options.is_empty() || v.as_str().is_some_and(|v| p.options.iter().any(|o| o.0 == v)))).map(|(k, v)| (k.clone(), v.clone())));
	(t.width, t.stroke, t.stroke_color, t.fill, t.fill_color) = (l.width, true, l.color, true, l.fill);
}

/// The drawing on the screen that takes labels.
fn desk(s: &mut Session, name: &str) -> Result<String> {
	if !name.is_empty() {
		drawing_of(s, name)?;
		return Ok(name.into());
	}
	let flat = |s: &Session, o: Id<Object>| s.doc.objects.get(o).and_then(|x| x.data_id::<Drawing>()).and_then(|d| s.doc.drawings.get(d)).is_some_and(|d| d.screen_space);
	if let Some(o) = s.doc.active().filter(|o| flat(s, *o)).or_else(|| s.doc.find("Labels").filter(|o| flat(s, *o))) {
		return Ok(s.doc.objects.get(o).unwrap().name.clone());
	}
	let r = &s.doc.active_scene().render;
	let canvas = [r.width.max(1), r.height.max(1)];
	let j = s.quiet("drawing.add", json!({ "name": "Labels", "screen": true, "canvas": canvas }))?;
	Ok(j["name"].as_str().unwrap_or("Labels").into())
}
fn add(s: &mut Session, kind: &str, b: &Base, given_: Settings, points: PropMap, reserved: &[&str]) -> Result<Json> {
	let d = shape::def(kind).unwrap();
	let mut more = vec!["drawing", "look"];
	more.extend(reserved);
	let set = own(given_, &d, &more)?;
	let l = look(s, &b.look)?;
	let object = desk(s, &b.drawing)?;
	let mut t = Stroke { name: if b.name.is_empty() { set.get("text").and_then(|t| t.as_str()).filter(|t| !t.is_empty() && !t.contains('{')).unwrap_or(&d.label).chars().take(24).collect() } else { b.name.clone() }, kind: kind.into(), ..Default::default() };
	dress(&mut t, &d, &l);
	t.params.extend(points);
	t.params.extend(given(&s.doc, &d, &set)?);
	b.style.apply(&s.doc, &mut t)?;
	let on = On { object: object.clone(), layer: b.layer.clone(), frame: None };
	let (name, path) = put(s, &on, t)?;
	Ok(json!({ "name": name, "path": path, "drawing": object }))
}
fn need(w: &Where, s: &Session, pre: &str, what: &str) -> Result<PropMap> {
	w.settings(s, pre)?.ok_or_else(|| anyhow!("give {what}: the name of an object, a point [x, y, z], or {{object, bone, vertex, point}}"))
}
/// The point a label is about, or the selected object when none was given.
fn target(w: &Where, s: &Session) -> Result<PropMap> {
	if let Some(m) = w.settings(s, "")? {
		return Ok(m);
	}
	let o = s.doc.active().filter(|o| s.doc.objects.get(*o).unwrap().data.is_none_or(|d| d.kind != DataKind::Drawing)).ok_or_else(|| anyhow!("say what to point at in `at`: an object, or a point [x, y, z]"))?;
	Ok(PropMap::from([("object".to_string(), Value::Ref(o.into()))]))
}

/// Places for labels without overlaps: every label tries places round its point; the best for all wins after some rounds.
fn arrange(s: &mut Session, a: Arrange) -> Result<Json> {
	let (o, id) = drawing_of(s, &a.drawing)?;
	let t0 = now(s);
	let (start, end) = (a.start.unwrap_or(t0), a.end.unwrap_or(a.start.unwrap_or(t0)));
	let frames = if end > start { 9 } else { 1 };
	let r = &s.doc.active_scene().render;
	let aspect = a.aspect.unwrap_or(r.width.max(1) as f32 / r.height.max(1) as f32).max(0.01);
	let (gap, margin) = (a.gap.unwrap_or(10.0), a.margin.unwrap_or(24.0));
	// (layer, frame, stroke) and its point at each time
	let mut list: Vec<(usize, usize, usize)> = Vec::new();
	let mut points: Vec<Vec<Option<Vec2>>> = Vec::new();
	let mut sizes: Vec<Vec<(Vec2, Vec2)>> = Vec::new();
	let mut dirs: Vec<(Vec2, f32)> = Vec::new();
	let around: Vec<Vec2> = [30.0f32, 150.0, 60.0, 120.0, 0.0, 180.0, -30.0, -150.0, -60.0, -120.0, 90.0, -90.0].iter().map(|a| Vec2::from_angle(a.to_radians())).collect();
	for k in 0..frames {
		let t = if frames > 1 { start + (end - start) * k as f64 / (frames - 1) as f64 } else { start };
		let mut doc = s.doc.clone();
		r3d_anim::Plan::new(&doc).apply(&mut doc, t);
		let world = World::new(&doc);
		let cam = r3d_eval::camera_at(&doc, t);
		let lens = r3d_eval::lens(&doc, &world, cam, aspect).ok_or_else(|| anyhow!("the scene has no camera to see the points with"))?;
		let d = doc.drawings.get(id).unwrap();
		if !d.screen_space {
			bail!("labels can only be arranged on a drawing that lies on the screen");
		}
		let h = d.canvas.y.max(1.0);
		let view = View::of(&lens, (h * aspect).round() as usize, h as usize);
		let c = Ctx { object: o, world: Some(&world), view: Some(&view), ..Ctx::new(&doc, d, t) };
		for (li, l) in d.layers.iter().enumerate().filter(|x| !x.1.group && eval::shows(d, x.1)) {
			let Some((fi, _)) = eval::drawing_at(l, t) else { continue };
			for (i, x) in l.frames[fi].strokes.iter().enumerate() {
				if x.kind != "callout" || !(a.strokes.is_empty() || a.strokes.iter().any(|w| match w { Which::Number(n) => *n == i, Which::Name(n) => wild(n, &x.name) })) {
					continue;
				}
				let def = shape::def("callout").unwrap();
				let g = shape::Get { def: &def, p: &x.params };
				let at = callout::place(&c, &g, "").and_then(|w| callout::spot(&c, l, w)).map(|p| p.0.truncate());
				let n = list.iter().position(|y| *y == (li, fi, i)).unwrap_or_else(|| {
					list.push((li, fi, i));
					points.push(vec![None; frames]);
					let off = g.v2("offset");
					let len = off.length().max(40.0);
					let own = off.normalize_or(around[0]);
					// the place it has is a candidate too
					let mut v = vec![callout::label_box(&c, x, off)];
					v.extend([1.0f32, 1.6, 2.4].iter().flat_map(|k| around.iter().map(move |d| (*d, *k))).map(|(d, k)| callout::label_box(&c, x, d * len * k)));
					sizes.push(v);
					dirs.push((own, len));
					list.len() - 1
				});
				points[n][k] = at;
			}
		}
	}
	if list.is_empty() {
		bail!("no callouts show at this frame");
	}
	let n = list.len();
	let options = 1 + 3 * around.len();
	let offset = |i: usize, k: usize| if k == 0 { dirs[i].0 * dirs[i].1 } else { around[(k - 1) % around.len()] * dirs[i].1 * [1.0f32, 1.6, 2.4][(k - 1) / around.len()] };
	let half = Vec2::new(s.doc.drawings.get(id).unwrap().canvas.y * aspect, s.doc.drawings.get(id).unwrap().canvas.y) * 0.5 - margin;
	let overlap = |a: (Vec2, Vec2), b: (Vec2, Vec2)| { let d = (a.1.min(b.1) - a.0.max(b.0)).max(Vec2::ZERO); d.x * d.y };
	let mut pick = vec![0usize; n];
	let cost = |i: usize, k: usize, pick: &[usize]| -> f32 {
		let mut sum = 0.0;
		for f in 0..frames {
			let Some(p) = points[i][f] else { continue };
			let b = (sizes[i][k].0 + p - gap * 0.5, sizes[i][k].1 + p + gap * 0.5);
			let area = ((b.1 - b.0).x * (b.1 - b.0).y).max(1.0);
			let out = (-half - b.0).max(Vec2::ZERO) + (b.1 - half).max(Vec2::ZERO);
			sum += (out.x + out.y) * 0.2;
			for j in 0..n {
				let Some(q) = points[j][f] else { continue };
				if j == i {
					// not over its own point either
					sum += if p.cmpge(b.0).all() && p.cmple(b.1).all() { 10.0 } else { 0.0 };
					continue;
				}
				let o = (sizes[j][pick[j]].0 + q - gap * 0.5, sizes[j][pick[j]].1 + q + gap * 0.5);
				sum += overlap(b, o) / area * 60.0;
				sum += if q.cmpge(b.0).all() && q.cmple(b.1).all() { 12.0 } else { 0.0 };
				if crate::geo::cross(p, p + offset(i, k), q, q + offset(j, pick[j])).is_some() {
					sum += 15.0;
				}
			}
		}
		// short lines, and close to where it was
		sum / frames as f32 + (offset(i, k).length() / dirs[i].1 - 1.0) * 1.5 + (1.0 - offset(i, k).normalize_or_zero().dot(dirs[i].0)) * 0.8
	};
	for _ in 0..12 {
		let mut changed = false;
		for i in 0..n {
			let best = (0..options).map(|k| (cost(i, k, &pick), k)).min_by(|a, b| a.0.total_cmp(&b.0)).unwrap().1;
			changed |= best != pick[i];
			pick[i] = best;
		}
		if !changed {
			break;
		}
	}
	let left: f32 = (0..n).map(|i| cost(i, pick[i], &pick)).filter(|c| *c > 10.0).count() as f32;
	let d = s.doc.drawings.get_mut(id).unwrap();
	let mut out = Vec::new();
	for (i, (li, fi, k)) in list.iter().enumerate() {
		let t = &mut d.layers[*li].frames[*fi].strokes[*k];
		if pick[i] != 0 {
			t.params.insert("offset".into(), Value::Vec2(offset(i, pick[i])));
		}
		out.push(json!({ "name": t.name, "offset": v2(offset(i, pick[i])), "moved": pick[i] != 0 }));
	}
	Ok(json!({ "labels": out, "still_crowded": left as usize }))
}

/// The definition without what a command has parameters of its own for.
fn described(kind: &str, without: &[&str]) -> Def {
	let mut d = (*shape::def(kind).unwrap()).clone();
	d.props.retain(|p| !without.iter().any(|w| p.name == *w || p.name.starts_with(&format!("{w}_"))) && !matches!(p.name.as_str(), "object" | "bone" | "vertex" | "point"));
	d
}

pub fn register(r: &mut Registry) {
	r.add::<One, _, _>("callout.add", "Callout", "A label with a leader line tied to an object, bone, vertex or point in 3D. It follows the camera.", |s, a| {
		let p = target(&a.at, s)?;
		add(s, "callout", &a.base, a.settings, p, &[])
	})
	.settings(&described("callout", &[]))
	.menu("Callout");
	r.add::<One, _, _>("callout.badge", "Number Badge", "A number in a disc at a point in 3D.", |s, a| {
		let p = target(&a.at, s)?;
		add(s, "badge", &a.base, a.settings, p, &[])
	})
	.settings(&described("badge", &[]))
	.menu("Callout");
	r.add::<One, _, _>("callout.highlight", "Highlight", "A ring, frame or line round an object or point in 3D.", |s, a| {
		let p = target(&a.at, s)?;
		add(s, "highlight", &a.base, a.settings, p, &[])
	})
	.settings(&described("highlight", &[]))
	.menu("Callout");
	r.add::<Two, _, _>("callout.dimension", "Dimension", "The distance between two points in 3D with a live number.", |s, a| {
		let mut p = need(&a.a, s, "a_", "the first point in `a`")?;
		p.extend(need(&a.b, s, "b_", "the second point in `b`")?);
		add(s, "dimension", &a.base, a.settings, p, &["a", "b"])
	})
	.settings(&described("dimension", &["a", "b"]))
	.menu("Callout");
	r.add::<Three, _, _>("callout.angle", "Angle", "The angle between two directions from a corner, with a live number.", |s, a| {
		let mut p = need(&a.a, s, "a_", "the end of the first side in `a`")?;
		p.extend(need(&a.corner, s, "corner_", "the corner in `corner`")?);
		p.extend(need(&a.b, s, "b_", "the end of the second side in `b`")?);
		add(s, "angle", &a.base, a.settings, p, &["a", "b", "corner"])
	})
	.settings(&described("angle", &["a", "b", "corner"]))
	.menu("Callout");

	r.add::<Animate, _, _>("callout.animate", "Animate Callouts", "Let callouts write themselves on and off.", |s, a| {
		let dur = a.duration.unwrap_or(20.0).max(1.0);
		let ease = if a.ease.is_empty() { "linear" } else { &a.ease };
		let start = if a.enter.is_none() && a.out.is_none() { Some(now(s)) } else { a.enter };
		if !matches!(a.style.as_str(), "" | "draw" | "type" | "pop" | "fade") {
			bail!("style: '{}' is not one of draw, type, pop, fade", a.style);
		}
		let step = a.stagger.unwrap_or(4.0);
		let mut n = 0.0;
		let names = each_named(s, &a.pick, |doc, id, path, t| {
			if shape::def(&t.kind).is_none_or(|d| d.prop("progress").is_none()) {
				bail!("'{}' is not a callout", t.name);
			}
			if !a.style.is_empty() {
				t.params.insert("style".into(), a.style.as_str().into());
			}
			t.params.entry("progress".into()).or_insert(1.0.into());
			let mut k = Vec::new();
			if let Some(x) = start {
				k.extend([(x + n * step, 0.0, ease), (x + n * step + dur, 1.0, ease)]);
			}
			if let Some(x) = a.out {
				k.extend([(x + n * step, 1.0, ease), (x + n * step + dur, 0.0, ease)]);
			}
			keys::set(doc, id, &format!("{path}/params/progress"), &k);
			n += 1.0;
			Ok(())
		})?;
		Ok(json!({ "callouts": names }))
	})
	.menu("Callout")
	.poll(has_drawing);
	r.add::<Arrange, _, _>("callout.arrange", "Arrange Labels", "Find places for the labels where they cover neither each other nor their points.", arrange).menu("Callout").poll(has_drawing);
	r.add::<StyleArg, _, _>("callout.save_style", "Save Callout Look", "Keep the look of the selected callout under a name.", |s, a| {
		if a.look.is_empty() {
			bail!("give a name in `look`");
		}
		let (id, list) = sites(s, &a.pick)?;
		let t = &s.doc.drawings.get(id).unwrap().layers[list[0].layer].frames[list[0].frame].strokes[list[0].strokes[0]];
		if shape::def(&t.kind).is_none_or(|d| d.category != "callout") {
			bail!("'{}' is not a callout", t.name);
		}
		let params: PropMap = t.params.iter().filter(|(k, _)| !is_own(k)).map(|(k, v)| (k.clone(), v.clone())).collect();
		let look = Value::Map([("params".to_string(), Value::Map(params)), ("width".into(), t.width.into()), ("color".into(), Value::Vec4(t.stroke_color)), ("fill".into(), Value::Vec4(t.fill_color))].into());
		let e = s.doc.active_scene_mut().props.entry("callout_styles".into()).or_insert(Value::Map(Default::default()));
		if !matches!(e, Value::Map(_)) {
			*e = Value::Map(Default::default());
		}
		if let Value::Map(m) = e {
			m.insert(a.look.clone(), look);
		}
		Ok(json!({ "look": a.look }))
	})
	.menu("Callout")
	.poll(has_drawing);
	r.add::<StyleArg, _, _>("callout.apply_style", "Apply Callout Look", "Give callouts a look: clean, minimal, technical, tag, blueprint, light or a saved one.", |s, a| {
		let l = look(s, &a.look)?;
		let n = edit(s, &a.pick, |t| {
			let d = shape::def(&t.kind).filter(|d| d.category == "callout").ok_or_else(|| anyhow!("'{}' is not a callout", t.name))?;
			dress(t, &d, &l);
			Ok(true)
		})?;
		Ok(json!({ "callouts": n }))
	})
	.menu("Callout")
	.poll(has_drawing);
	r.add::<NoParams, _, _>("callout.styles", "List Callout Looks", "Looks that come with the program and those saved in this file.", |s, _| {
		let mine: Vec<String> = if let Some(Value::Map(m)) = s.doc.active_scene().props.get("callout_styles") { m.keys().cloned().collect() } else { Vec::new() };
		Ok(json!({ "built_in": LOOKS, "saved": mine }))
	})
	.no_undo();
}
