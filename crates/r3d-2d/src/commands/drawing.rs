//! drawing.*: making drawings, putting strokes into them, filling, turning them into other things and back.
use super::*;
use crate::{boolean, fill as bucket, geo, mesh, modify, pen};
use r3d_core::command::Drag;
use rustc_hash::FxHashSet;
use serde_json::json;

#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Add {
	/// Name of the object
	name: String,
	/// Place in the scene
	location: [f32; 3],
	/// Euler angles in degrees; default: upright, facing the front view
	rotation: Option<[f32; 3]>,
	/// Lie flat on the screen instead of in the scene: units are pixels of `canvas`, the middle is 0, 0
	screen: bool,
	/// Width and height of the canvas
	canvas: Option<[f32; 2]>,
	/// Draw in front of 3D objects
	in_front: bool,
	/// Name of the first layer
	layer: String,
}

#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct LineArt {
	/// Only the lines of these objects, by name; * and ? stand for anything, commas between names; empty = everything
	objects: String,
	/// Name of the new drawing
	name: String,
	/// Also draw the lines that are behind something, dashed and thin, on a layer of their own
	hidden: bool,
	/// Line width in pixels of a picture 1080 pixels high (default 3)
	width: Option<f32>,
	/// Line colour (default black)
	color: Option<Color>,
	/// Other settings of the modifier draw_line_art, see defs.list {kind: modifier}
	settings: Settings,
}

/// One stroke from points.
#[derive(Deserialize, JsonSchema, Default, Clone)]
#[serde(default)]
pub struct Line {
	/// Name of the stroke; empty = numbered
	name: String,
	/// [x, y] or [x, y, z] for each point
	points: Vec<Vec<f32>>,
	/// Pen pressure from 0 to 1 for each point
	pressure: Vec<f32>,
	/// Opacity for each point
	alphas: Vec<f32>,
	/// Colour for each point
	colors: Vec<Color>,
	/// Bezier handles for each point: [left x, y, right x, y]
	handles: Vec<[f32; 4]>,
	/// Close the line into a shape
	closed: bool,
	/// Brush: pen, ink, pencil, marker, airbrush, calligraphy, vector; empty = the points exactly as given
	brush: String,
	/// Settings of the brush, see defs.list {kind: brush}
	brush_settings: Settings,
	/// Line width, the same as line_width
	width: Option<f32>,
	#[serde(flatten)]
	style: Style,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct AddStroke {
	#[serde(flatten)]
	on: On,
	#[serde(flatten)]
	line: Line,
	/// Points are places in the world instead of the drawing plane
	world: bool,
	/// Behind the strokes that are there
	behind: bool,
	/// Start a new drawing at the present frame instead of adding to the one showing; default: the auto-keying setting
	new_frame: Option<bool>,
	/// Select the new stroke alone
	select: Option<bool>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct AddStrokes {
	#[serde(flatten)]
	on: On,
	/// Strokes from back to front, each with points and looks as in drawing.add_stroke
	strokes: Vec<Line>,
	/// Points are places in the world
	world: bool,
	/// Behind the strokes that are there
	behind: bool,
	/// Start a new drawing at the present frame
	new_frame: Option<bool>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Info {
	/// Drawing object; empty = the active one
	object: String,
	/// List the strokes of the drawings showing, at most 200 a layer
	strokes: bool,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Fill {
	#[serde(flatten)]
	on: On,
	/// Point inside the area
	at: [f32; 2],
	/// Openings up to this width count as closed
	gap: f32,
	/// Size of the smallest detail; 0 = 1/1500 of the drawing
	precision: f32,
	/// Layers whose lines bound the area; empty = all that show
	boundary: Vec<String>,
	/// Grow (or shrink) the fill by this much
	expand: f32,
	/// Fill islands inside the area as well
	solid: bool,
	/// Fill colour
	color: Option<Color>,
	/// Name of the new stroke
	name: String,
	/// Behind the other strokes (default true)
	behind: Option<bool>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Trace {
	#[serde(flatten)]
	on: On,
	/// Image to trace
	image: String,
	/// Darker than this is drawn, from 0 to 1 as on the screen
	threshold: Option<f32>,
	/// Draw the bright parts instead
	invert: bool,
	/// Height of the picture in the drawing
	size: Option<f32>,
	/// Specks smaller than this many pixels are left out
	ignore: Option<usize>,
	/// How closely the curves follow the pixels, in pixels
	tolerance: Option<f32>,
	#[serde(flatten)]
	style: Style,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Convert {
	/// Drawing objects; empty = the selected ones
	objects: Vec<String>,
	/// Name of the new object
	name: String,
	/// Keep the drawing (default true)
	keep: Option<bool>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct From3d {
	/// Curves or meshes; empty = the selected objects other than the drawing
	objects: Vec<String>,
	/// Drawing that takes the strokes; empty = a new one
	drawing: String,
	/// mesh: outlines (borders and sharp edges) or edges (all)
	edges: String,
	/// mesh: edges sharper than this many degrees count
	angle: Option<f32>,
	#[serde(flatten)]
	style: Style,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Surface {
	/// The mesh or other object to draw on
	object: String,
	/// true: a surface that takes light and casts shadows; false: ink over the picture
	surface: Option<bool>,
	/// Material for the surface; empty = one that shows the colours of the drawing
	material: String,
}

/// `unit`: how much larger lengths are than in the scene, for drawings measured in pixels.
pub fn build(doc: &Document, a: &Line, unit: f32) -> Result<Stroke> {
	let pts = points(&a.points)?;
	if pts.is_empty() {
		bail!("give at least one point");
	}
	let n = pts.len();
	for (what, len) in [("pressure", a.pressure.len()), ("alphas", a.alphas.len()), ("colors", a.colors.len()), ("handles", a.handles.len())] {
		if len != 0 && len != n {
			bail!("{what}: {len} values for {n} points");
		}
	}
	let mut s = if a.brush.is_empty() {
		Stroke { points: pts.into(), pressure: a.pressure.iter().map(|p| if p.is_finite() { p.max(0.0) } else { 1.0 }).collect(), cyclic: a.closed, ..Default::default() }
	} else {
		let d = pen::definition(&a.brush).ok_or_else(|| anyhow!("no brush '{}'; there are {}", a.brush, pen::definitions().iter().map(|d| d.id.trim_start_matches("draw_").to_string()).collect::<Vec<_>>().join(", ")))?;
		let mut p = fill(doc, &d, &a.brush_settings)?;
		for x in d.props.iter().filter(|x| unit != 1.0 && x.unit == "length" && !a.brush_settings.contains_key(&x.name)) {
			p.insert(x.name.clone(), Value::from(x.default.f32() * unit));
		}
		if let Some(w) = a.style.line_width.or(a.width) {
			p.insert("width".into(), Value::from(w));
		}
		pen::stroke(&d, &p, &pts, &a.pressure, a.closed)
	};
	// per-point extras fit only when the brush kept the points
	if a.brush.is_empty() {
		s.opacity = a.alphas.iter().map(|x| x.clamp(0.0, 1.0)).collect();
		s.colors = a.colors.iter().map(|c| c.need()).collect::<Result<_>>()?;
		s.handles = a.handles.iter().zip(&s.points).map(|(h, p)| [h[0], h[1], p.z, h[2], h[3], p.z]).collect();
	}
	a.style.apply(doc, &mut s)?;
	if let (None, Some(w)) = (a.style.line_width, a.width) {
		s.width = w.max(0.0);
	}
	s.name = a.name.clone();
	Ok(s)
}

fn insert(s: &mut Session, on: &On, lines: &[Line], world: bool, behind: bool, new: Option<bool>, select: bool) -> Result<Json> {
	let (o, id) = drawing_of(s, &on.object)?;
	let k = shape::unit(s, on);
	let mut made = lines.iter().map(|l| build(&s.doc, l, k)).collect::<Result<Vec<_>>>()?;
	let (t, new) = (now(s), new.unwrap_or(auto_key(s)));
	let d = s.doc.drawings.get_mut(id).unwrap();
	if d.layers.is_empty() {
		add_layer(d, if on.layer.is_empty() { "Layer" } else { &on.layer });
	}
	let li = writable(d, &on.layer)?;
	let fi = frame_for(&mut d.layers[li], on.frame, t, new);
	if world {
		let m = to_layer(s, o, id, li);
		made.iter_mut().for_each(|s| eval::transform(s, &m));
	}
	let l = &mut s.doc.drawings.get_mut(id).unwrap().layers[li];
	let f = &mut l.frames[fi];
	if select {
		f.strokes.iter_mut().filter(|s| s.selected).for_each(|s| s.selected = false);
		made.iter_mut().for_each(|s| s.selected = true);
	}
	if made.iter().any(|m| !m.name.is_empty()) {
		for i in 0..made.len() {
			if !made[i].name.is_empty() {
				let n = unique(&made[i].name, f.strokes.iter().map(|s| s.name.as_str()).chain(made[..i].iter().map(|s| s.name.as_str())));
				made[i].name = n;
			}
		}
	}
	let count = made.len();
	let first = if behind { 0 } else { f.strokes.len() };
	if behind {
		f.strokes.splice(0..0, made);
	} else {
		f.strokes.extend(made);
	}
	let points: usize = f.strokes[first..first + count].iter().map(|s| s.points.len()).sum();
	Ok(json!({ "layer": l.name, "frame": l.frames[fi].frame, "first": first, "strokes": count, "points": points }))
}

fn stroke_json(i: usize, s: &Stroke) -> Json {
	let mut j = json!({ "index": i, "points": s.points.len(), "closed": s.cyclic });
	if !s.name.is_empty() {
		j["name"] = json!(s.name);
	}
	if !s.kind.is_empty() {
		j["shape"] = json!(s.kind);
	}
	if s.selected {
		j["selected"] = json!(true);
	}
	if let Some((a, b)) = geo::tight(&settled(s)) {
		j["box"] = json!([v2(a.truncate()), v2(b.truncate())]);
	}
	for (k, on, c) in [("color", s.stroke, s.stroke_color), ("fill", s.fill, s.fill_color)] {
		if on {
			j[k] = Value::Vec4(c).to_json();
		}
	}
	j
}

pub fn register(r: &mut Registry) {
	r.add::<Add, _, _>("drawing.add", "Drawing", "Add an empty drawing: strokes, shapes, text and labels go into its layers.", |s, a| {
		let layer = if a.layer.is_empty() { "Layer".to_string() } else { a.layer.clone() };
		let f = now(s).round() as i32;
		let mut d = Drawing {
			name: if a.name.is_empty() { "Drawing".into() } else { a.name.clone() },
			screen_space: a.screen,
			in_front: a.in_front,
			// screen graphics mix like those of design programs
			screen_mixing: a.screen,
			active_layer: layer.clone(),
			layers: vec![DrawingLayer { name: layer, frames: vec![DrawingFrame { frame: f.min(s.doc.active_scene().frame_start), ..Default::default() }], ..Default::default() }],
			..Default::default()
		};
		if let Some(c) = a.canvas {
			d.canvas = Vec2::from(c).max(Vec2::ONE);
		}
		let name = d.name.clone();
		let id = s.doc.drawings.add(d);
		let turn = a.rotation.unwrap_or(if a.screen { [0.0; 3] } else { [90.0, 0.0, 0.0] });
		let o = Object { name, data: Some(id.into()), location: a.location.into(), rotation_euler: Vec3::from(turn) * std::f32::consts::PI / 180.0, ..Default::default() };
		let o = s.doc.spawn(o, None);
		s.doc.select_only(&[o]);
		s.mode = Mode::Object;
		let x = s.doc.objects.get(o).unwrap();
		Ok(json!({ "name": x.name, "data": s.doc.path_of(id.into()) }))
	})
	.menu("Add/Drawing");

	r.add::<LineArt, _, _>("drawing.line_art", "Line Art", "Draw the lines of the 3D scene as the camera sees them: outlines, sharp edges, borders of materials and intersections. They follow every change and every frame.", line_art).menu("Add/Drawing");

	r.add::<AddStroke, _, _>("drawing.add_stroke", "Draw Stroke", "Draw a line or a shape through points, with pressure and a brush. Without a drawing at this frame one is started.", |s, a| insert(s, &a.on, std::slice::from_ref(&a.line), a.world, a.behind, a.new_frame, a.select.unwrap_or(false)))
		.poll(has_drawing);
	r.add::<AddStrokes, _, _>("drawing.add_strokes", "Draw Strokes", "Draw many strokes in one go.", |s, a| insert(s, &a.on, &a.strokes, a.world, a.behind, a.new_frame, false)).poll(has_drawing);

	r.add::<Info, _, _>("drawing.info", "Describe Drawing", "Layers, drawings on the time line, and the strokes showing now.", |s, a| {
		let (o, id) = drawing_of(s, &a.object)?;
		let d = s.doc.drawings.get(id).unwrap();
		let t = now(s);
		let layers: Vec<Json> = d
			.layers
			.iter()
			.map(|l| {
				let mut j = json!({ "name": l.name, "frames": l.frames.iter().map(|f| f.frame).collect::<Vec<_>>(), "visible": eval::shows(d, l) });
				for (k, on) in [("group", l.group), ("locked", l.locked), ("solo", l.solo), ("mask_only", l.mask_only)] {
					if on {
						j[k] = json!(true);
					}
				}
				if !l.parent.is_empty() {
					j["parent"] = json!(l.parent);
				}
				if !l.masks.is_empty() {
					j["masks"] = json!(l.masks);
				}
				for (k, v) in [("modifiers", &l.modifiers), ("effects", &l.effects)] {
					if !v.is_empty() {
						j[k] = json!(v.iter().map(|m| json!({ "name": m.name, "kind": m.kind })).collect::<Vec<_>>());
					}
				}
				if let Some(i) = frame_of(l, None, t) {
					let v = &l.frames[i].strokes;
					j["showing"] = json!({ "frame": l.frames[i].frame, "index": i, "strokes": v.len(), "points": v.iter().map(|s| s.points.len()).sum::<usize>() });
					if a.strokes {
						j["strokes"] = v.iter().take(200).enumerate().map(|(i, s)| stroke_json(i, s)).collect();
					}
				}
				j
			})
			.collect();
		let b = crate::paint::bounds(&Ctx { object: o, ..Ctx::new(&s.doc, d, t) });
		Ok(json!({ "object": s.doc.objects.get(o).unwrap().name, "data": s.doc.path_of(id.into()), "active_layer": d.active_layer, "screen_space": d.screen_space, "canvas": v2(d.canvas), "box": b.map(|b| [v2(b.0.truncate()), v2(b.1.truncate())]), "layers": layers }))
	})
	.poll(has_drawing)
	.no_undo();

	r.add::<Fill, _, _>("drawing.fill", "Fill Area", "Pour colour into an area bounded by lines. The fill reaches under the middle of the lines.", |s, a| {
		let (_, id) = drawing_of(s, &a.on.object)?;
		let t = now(s);
		let d = s.doc.drawings.get(id).unwrap();
		let li = writable(d, &a.on.layer)?;
		let c = Ctx::new(&s.doc, d, t);
		let home = eval::layer_matrix(&c, &d.layers[li]).inverse();
		let want: FxHashSet<usize> = if a.boundary.is_empty() { (0..d.layers.len()).filter(|i| eval::shows(d, &d.layers[*i])).collect() } else { a.boundary.iter().map(|n| layer_of(d, n)).collect::<Result<_>>()? };
		let mut lines = Vec::new();
		for i in 0..d.layers.len() {
			if want.contains(&i) {
				let sh = eval::sheet(&c, i);
				for p in &sh.pieces {
					let m = home * sh.m * p.m;
					let tol = boolean::extent(&p.s) * 5e-4;
					lines.extend(geo::lines(&p.s, tol).into_iter().map(|l| (l.p.iter().map(|q| m.transform_point3(*q).truncate()).collect::<Vec<_>>(), l.closed)));
				}
			}
		}
		if lines.is_empty() {
			bail!("there are no lines that could bound an area");
		}
		let o = bucket::Options { gap: a.gap.max(0.0), cell: a.precision.max(0.0), expand: a.expand, solid: a.solid };
		let paths = bucket::pour(&lines, Vec2::from(a.at), &o)?;
		let mut n = Stroke { name: a.name.clone(), fill: true, stroke: false, cyclic: true, selected: true, ..Default::default() };
		if let Some(c) = &a.color {
			n.fill_color = c.need()?;
		}
		geo::set_paths(&mut n, &paths);
		let area = boolean::total(&boolean::area_of(&n, boolean::extent(&n) * 1e-4));
		let new = auto_key(s);
		let d = s.doc.drawings.get_mut(id).unwrap();
		let l = &mut d.layers[li];
		let fi = frame_for(l, a.on.frame, t, new);
		let v = &mut l.frames[fi].strokes;
		v.iter_mut().filter(|s| s.selected).for_each(|s| s.selected = false);
		let at = if a.behind.unwrap_or(true) { 0 } else { v.len() };
		let count = n.points.len();
		v.insert(at, n);
		Ok(json!({ "layer": l.name, "index": at, "points": count, "contours": paths.len(), "area": round(area) }))
	})
	.keys(&["drawing:Alt+F"])
	.menu("Stroke")
	.drag(Drag::Length("gap"))
	.poll(has_drawing);

	r.add::<Trace, _, _>("drawing.trace_image", "Trace Image", "Turn the dark parts of a picture into filled vector shapes.", |s, a| {
		let image = s.doc.images.find(&a.image).ok_or_else(|| anyhow!("no image '{}'; load it with image.open", a.image))?;
		let (w, h, px) = crate::raster::ink::load(s.doc.images.get(image).unwrap()).ok_or_else(|| anyhow!("'{}' cannot be read", a.image))?;
		let lim = a.threshold.unwrap_or(0.5).clamp(0.0, 1.0);
		let dark: Vec<bool> = px.iter().map(|c| { let l = crate::raster::ink::srgb((c.x * 0.2126 + c.y * 0.7152 + c.z * 0.0722).clamp(0.0, 1.0)); (c.w > 0.5) && ((l < lim) != a.invert) }).collect();
		let k = a.size.unwrap_or(2.0) / h.max(1) as f32;
		let list = bucket::outlines(&dark, w, h, a.ignore.unwrap_or(4), a.tolerance.unwrap_or(0.8).max(0.01));
		if list.is_empty() {
			bail!("nothing in the picture is {} than the threshold", if a.invert { "brighter" } else { "darker" });
		}
		let mut n = Stroke { name: a.image.clone(), fill: true, stroke: false, cyclic: true, fill_color: Vec4::new(0.0, 0.0, 0.0, 1.0), ..Default::default() };
		let half = Vec3::new(w as f32 * 0.5, h as f32 * 0.5, 0.0);
		let paths: Vec<geo::Path> = list.into_iter().map(|mut p| { p.knots.iter_mut().for_each(|q| q.map(|v| (v - half) * Vec3::new(k, -k, 1.0))); p }).collect();
		geo::set_paths(&mut n, &paths);
		a.style.apply(&s.doc, &mut n)?;
		let count = n.points.len();
		let (name, path) = put(s, &a.on, n)?;
		Ok(json!({ "name": name, "path": path, "contours": paths.len(), "points": count }))
	})
	.menu("Stroke")
	.poll(has_drawing);

	r.add::<Convert, _, _>("drawing.to_mesh", "Drawing to Mesh", "Make a mesh of the drawing as it shows now: filled areas and lines become faces with vertex colours.", |s, a| {
		let mut names = Vec::new();
		for o in s.targets(&a.objects)? {
			let x = s.doc.objects.get(o).unwrap().clone();
			let m = mesh::of_object(&s.doc, o, now(s)).ok_or_else(|| anyhow!("'{}' is not a drawing", x.name))?;
			if m.faces() == 0 {
				bail!("'{}' shows nothing at this frame", x.name);
			}
			let id = s.doc.meshes.add(Mesh { name: x.name.clone(), ..m });
			names.push(replace(s, o, x, id.into(), &a)?);
		}
		Ok(json!({ "objects": names }))
	})
	.menu("Object/Convert");
	r.add::<Convert, _, _>("drawing.to_curve", "Drawing to Curve", "Make a curve object of the strokes that show now; live shapes and modifiers become points.", |s, a| {
		let mut names = Vec::new();
		for o in s.targets(&a.objects)? {
			let x = s.doc.objects.get(o).unwrap().clone();
			let id = x.data_id::<Drawing>().ok_or_else(|| anyhow!("'{}' is not a drawing", x.name))?;
			let d = s.doc.drawings.get(id).unwrap();
			let c = Ctx { object: o, ..Ctx::new(&s.doc, d, now(s)) };
			let mut out = Curve { name: x.name.clone(), flat: true, materials: d.materials.clone(), ..Default::default() };
			for sh in eval::sheets(&c) {
				for p in sh.pieces {
					let mut t = eval::plain(p);
					eval::transform(&mut t, &sh.m);
					out.splines.extend(geo::paths(&t).iter().map(|q| spline(q, &t)));
				}
			}
			if out.splines.is_empty() {
				bail!("'{}' shows nothing at this frame", x.name);
			}
			out.flat = out.splines.iter().flat_map(|s| &s.points).all(|p| p.co.z.abs() < 1e-5);
			let id = s.doc.curves.add(out);
			names.push(replace(s, o, x, id.into(), &a)?);
		}
		Ok(json!({ "objects": names }))
	})
	.menu("Object/Convert");
	r.add::<From3d, _, _>("drawing.from_objects", "Objects to Strokes", "Turn curves and the outlines of meshes into strokes.", from_objects).menu("Object/Convert");

	r.add::<Surface, _, _>("drawing.use_surface", "Ink or Surface", "Paint the drawing over the picture, or make it a surface in the scene that takes light and casts shadows.", |s, a| {
		let (_, id) = drawing_of(s, &a.object)?;
		let on = a.surface.unwrap_or(true);
		if on {
			let name = if a.material.is_empty() { "Drawing" } else { &a.material };
			let m = match s.doc.materials.find(name) {
				Some(m) => m,
				None => s.doc.materials.add(color_material(name)),
			};
			let d = s.doc.drawings.get_mut(id).unwrap();
			if d.materials.is_empty() {
				d.materials.push(m);
			} else if !a.material.is_empty() {
				d.materials[0] = m;
			}
		}
		let d = s.doc.drawings.get_mut(id).unwrap();
		d.shading = if on { DrawingShading::Surface } else { DrawingShading::Ink };
		Ok(json!({ "shading": d.shading.as_str() }))
	})
	.menu("Stroke")
	.poll(has_drawing);
}

/// A material that shows the `Color` attribute the mesh maker writes.
fn color_material(name: &str) -> Material {
	let mut m = Material { name: name.into(), ..Default::default() };
	let node = |kind: &str, x: f32| Node { kind: kind.into(), location: Vec2::new(x, 0.0), ..Default::default() };
	let t = &mut m.nodes;
	let (color, shader, out) = (t.add(node("attribute", -300.0)), t.add(node("bsdf_principled", 0.0)), t.add(node("output_material", 300.0)));
	t.node_mut(color).unwrap().params.insert("name".into(), "Color".into());
	t.link(color, "Color", shader, "Base Color", false);
	t.link(color, "Alpha", shader, "Alpha", false);
	t.link(shader, "BSDF", out, "Surface", false);
	m
}

/// The new data in a new object at the same place, or in the old one.
fn replace(s: &mut Session, o: Id<Object>, x: Object, data: DataRef, a: &Convert) -> Result<String> {
	let keep = a.keep.unwrap_or(true);
	let mods: Vec<Modifier> = x.modifiers.iter().filter(|m| !modify::known(&m.kind)).cloned().collect();
	let id = if keep {
		let name = if a.name.is_empty() { x.name.clone() } else { a.name.clone() };
		let n = s.doc.spawn(Object { name, data: Some(data), modifiers: mods, ..x }, None);
		s.doc.select_only(&[n]);
		n
	} else {
		let y = s.doc.objects.get_mut(o).unwrap();
		(y.data, y.modifiers) = (Some(data), mods);
		if !a.name.is_empty() {
			s.doc.objects.rename(o, &a.name);
		}
		o
	};
	Ok(s.doc.objects.get(id).unwrap().name.clone())
}
fn spline(q: &geo::Path, s: &Stroke) -> Spline {
	let curved = q.curved();
	let points = q
		.knots
		.iter()
		.map(|k| CurvePoint { co: k.p, left: k.l, right: k.r, left_type: if curved { CurveHandle::Free } else { CurveHandle::Vector }, right_type: if curved { CurveHandle::Free } else { CurveHandle::Vector }, radius: k.w * s.width * 0.5, selected: k.sel, ..Default::default() })
		.collect();
	Spline { kind: if curved { SplineKind::Bezier } else { SplineKind::Poly }, cyclic: q.closed, points, material: s.material, ..Default::default() }
}

fn line_art(s: &mut Session, a: LineArt) -> Result<Json> {
	let camera = s.doc.active_scene().camera;
	if s.doc.objects.get(camera).is_none() {
		bail!("the scene has no camera; lines are drawn as the camera sees them");
	}
	let j = s.quiet("drawing.add", json!({ "name": if a.name.is_empty() { "Line Art" } else { &a.name }, "in_front": true, "layer": "Lines" }))?;
	let (o, id) = drawing_of(s, j["name"].as_str().unwrap())?;
	let d = s.doc.drawings.get_mut(id).unwrap();
	if a.hidden {
		// below the lines that are seen
		d.layers.insert(0, DrawingLayer { name: "Hidden".into(), opacity: 0.5, ..Default::default() });
	}
	let def = defs::def(DefKind::Modifier, modify::LINE_ART).ok_or_else(|| anyhow!("the drawing modifiers are not registered; call r3d_2d::init first"))?;
	let base = fill(&s.doc, &def, &a.settings)?;
	let color = a.color.as_ref().map(|c| c.need()).transpose()?;
	let mut list = Vec::new();
	for show in ["visible", "hidden"].into_iter().take(1 + a.hidden as usize) {
		let mut m = Modifier { name: if show == "visible" { "Lines" } else { "Hidden Lines" }.into(), kind: def.id.clone(), params: base.clone(), ..Default::default() };
		let mut w = a.width.unwrap_or_else(|| base["width"].f32());
		let mut put = |k: &str, v: Value| m.params.insert(k.into(), v);
		put("layer", Value::Str(if show == "visible" { "Lines" } else { "Hidden" }.into()));
		put("show", Value::Str(show.into()));
		if !a.objects.is_empty() {
			put("objects", Value::Str(a.objects.clone()));
		}
		if let Some(c) = color {
			put("color", Value::Vec4(c));
		}
		if show == "hidden" {
			w *= 0.5;
			put("dash", Value::Float(8.0));
			put("outline", Value::Float(1.0));
			put("inner", Value::Float(1.0));
		}
		put("width", Value::Float(w as f64));
		list.push(m);
	}
	// in the plane of the picture, so that the lines face the camera in the viewport too
	let x = s.doc.objects.get_mut(o).unwrap();
	(x.parent, x.parent_inverse, x.location, x.rotation_euler) = (camera, r3d_core::glam::Mat4::IDENTITY, Vec3::ZERO, Vec3::ZERO);
	x.modifiers = list;
	Ok(j)
}

fn from_objects(s: &mut Session, a: From3d) -> Result<Json> {
	let target = if a.drawing.is_empty() { None } else { Some(drawing_of(s, &a.drawing)?) };
	let list: Vec<_> = s.targets(&a.objects)?.into_iter().filter(|o| target.is_none_or(|t| t.0 != *o)).collect();
	let (o, id) = match target {
		Some(t) => t,
		None => {
			let j = s.quiet("drawing.add", json!({ "name": "Strokes" }))?;
			drawing_of(s, j["name"].as_str().unwrap())?
		}
	};
	let t = now(s);
	if s.doc.drawings.get(id).unwrap().layers.is_empty() {
		add_layer(s.doc.drawings.get_mut(id).unwrap(), "Layer");
	}
	let li = writable(s.doc.drawings.get(id).unwrap(), "")?;
	let home = to_layer(s, o, id, li);
	let mut made = Vec::new();
	for o in list {
		let x = s.doc.objects.get(o).unwrap();
		let m = home * s.doc.world_matrix(o);
		let name = x.name.clone();
		if let Some(c) = x.data_id::<Curve>().and_then(|c| s.doc.curves.get(c)) {
			for k in &c.splines {
				let mut n = modify::from_spline(k);
				n.fill = c.flat && k.cyclic;
				n.width = if c.bevel_depth > 0.0 { c.bevel_depth * 2.0 } else { n.width };
				eval::transform(&mut n, &m);
				made.push(Stroke { name: name.clone(), ..n });
			}
		} else if let Some(q) = x.data_id::<Mesh>().and_then(|c| s.doc.meshes.get(c)) {
			for p in mesh_lines(q, a.edges == "edges", a.angle.unwrap_or(40.0).to_radians()) {
				let mut n = Stroke { name: name.clone(), cyclic: p.closed, ..Default::default() };
				geo::set_paths(&mut n, &[p]);
				eval::transform(&mut n, &m);
				made.push(n);
			}
		} else {
			bail!("'{name}' is neither a curve nor a mesh");
		}
	}
	if made.is_empty() {
		bail!("the objects have no lines");
	}
	for n in &mut made {
		a.style.apply(&s.doc, n)?;
	}
	let count = made.len();
	let l = &mut s.doc.drawings.get_mut(id).unwrap().layers[li];
	let fi = frame_for(l, None, t, false);
	l.frames[fi].strokes.extend(made);
	Ok(json!({ "object": s.doc.objects.get(o).unwrap().name, "layer": s.doc.drawings.get(id).unwrap().layers[li].name, "strokes": count }))
}
/// Borders and sharp edges (or all edges) of a mesh, chained into lines.
fn mesh_lines(m: &Mesh, all: bool, angle: f32) -> Vec<geo::Path> {
	let mut faces: rustc_hash::FxHashMap<(u32, u32), Vec<Vec3>> = Default::default();
	for f in 0..m.faces() {
		let v: Vec<u32> = m.face_verts(f).to_vec();
		let p: Vec<Vec3> = v.iter().map(|i| m.positions[*i as usize]).collect();
		let n = (0..p.len()).map(|i| p[i].cross(p[(i + 1) % p.len()])).sum::<Vec3>().normalize_or_zero();
		for i in 0..v.len() {
			let (a, b) = (v[i], v[(i + 1) % v.len()]);
			faces.entry((a.min(b), a.max(b))).or_default().push(n);
		}
	}
	let mut next: std::collections::BTreeMap<u32, Vec<u32>> = Default::default();
	for e in m.edges.iter() {
		let k = (e[0].min(e[1]), e[0].max(e[1]));
		let keep = all || faces.get(&k).is_none_or(|n| n.len() != 2 || n[0].dot(n[1]).clamp(-1.0, 1.0).acos() > angle);
		if keep {
			next.entry(k.0).or_default().push(k.1);
			next.entry(k.1).or_default().push(k.0);
		}
	}
	let mut out = Vec::new();
	// lines that end or branch first, then the closed ones
	let starts: Vec<u32> = next.iter().filter(|(_, v)| v.len() != 2).map(|x| *x.0).chain(next.iter().filter(|(_, v)| v.len() == 2).map(|x| *x.0)).collect();
	for a in starts {
		while let Some(b) = next.get_mut(&a).and_then(|v| v.pop()) {
			let mut line = vec![a];
			let (mut prev, mut cur) = (a, b);
			loop {
				let v = next.get_mut(&cur).unwrap();
				v.retain(|x| *x != prev);
				line.push(cur);
				if cur == a || v.len() != 1 {
					break;
				}
				prev = cur;
				cur = v.pop().unwrap();
			}
			let closed = line.len() > 3 && line[0] == line[line.len() - 1];
			if closed {
				line.pop();
			}
			out.push(geo::Path::new(line.into_iter().map(|i| m.positions[i as usize]), closed));
		}
	}
	out
}
