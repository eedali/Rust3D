//! Pictures of drawings: all of a scene over a render, or one alone on its canvas.
use crate::eval::{self, Ctx, Sheet};
use crate::raster::effects::{self, Place};
use crate::raster::encode::{Setup, encode};
use crate::raster::ink::{Tone, linear, map3};
use crate::raster::list::{self, Behind, Group, Mask, Node, Placed};
use crate::raster::{Depth, Picture, Pix, Rect, View};
use r3d_core::glam::{Mat2, Mat3, Mat4, Vec2, Vec3, Vec4, Vec4Swizzles};
use r3d_core::{BlendMode, Document, Drawing, DrawingShading, Id, Object};
use r3d_eval::World;
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use std::sync::Arc;

/// Which drawings to paint and how.
#[derive(Clone, Copy)]
pub struct Options<'a> {
	/// render visibility instead of that of the viewport
	pub render: bool,
	/// also drawings that are surfaces in the scene
	pub surfaces: bool,
	/// only drawings that are pinned to the screen
	pub screen_only: bool,
	/// can a point in the world be seen, 0 to 1? Without it the depth picture answers.
	pub sees: Option<&'a (dyn Fn(Vec3) -> f32 + Sync)>,
}
impl Default for Options<'_> {
	fn default() -> Self {
		Options { render: true, surfaces: false, screen_only: false, sees: None }
	}
}

/// All drawings of the scene at a time, on nothing. `doc` has the animation of that time in it (`EvalScene::doc`).
/// Lay the result over the render, or use `paint_over` when layers blend with what is below.
pub fn paint(doc: &Document, time: f64, view: &View, under: Option<Depth>) -> Picture {
	let mut p = Picture::new(view.width, view.height);
	paint_over(doc, &World::new(doc), time, view, under, &Options::default(), &mut p.px);
	p
}
/// The same on top of a picture: premultiplied linear light, rows from top to bottom.
pub fn paint_over(doc: &Document, world: &World, time: f64, view: &View, under: Option<Depth>, o: &Options, out: &mut [Vec4]) {
	let list = drawings(doc, world, view, o);
	if list.is_empty() || view.width == 0 || view.height == 0 {
		return;
	}
	let z = under.map(|d| d.clip(view));
	let behind = z.as_ref().map(|z| Behind { w: view.width, h: view.height, z });
	let from_depth = |p: Vec3| match (view.pixel(p), &z) {
		(Some(q), Some(z)) if q.x >= 0.0 && q.y >= 0.0 && (q.x as usize) < view.width && (q.y as usize) < view.height => {
			// the point itself lies on the surface: allow for it
			let (x, y) = (q.x as i64, q.y as i64);
			let mut n = 0;
			for (dx, dy) in [(0, 0), (-1, 0), (1, 0), (0, -1), (0, 1)] {
				let i = (y + dy).clamp(0, view.height as i64 - 1) as usize * view.width + (x + dx).clamp(0, view.width as i64 - 1) as usize;
				n += (q.z * 1.004 >= z[i]) as u32;
			}
			n as f32 / 5.0
		}
		_ => 1.0,
	};
	let sees = o.sees.unwrap_or(&from_depth);
	for id in list {
		let obj = doc.objects.get(id).unwrap();
		let d = obj.data_id::<Drawing>().and_then(|d| doc.drawings.get(d)).unwrap();
		let c = Ctx { doc, drawing: d, object: id, time, world: Some(world), view: Some(view), sees: Some(sees), render: o.render };
		let (at, m) = if d.screen_space { (screen(d, view), world.matrix(id)) } else { (*view, world.matrix(id)) };
		let test = behind.is_some() && !d.screen_space && !d.in_front && !obj.show_in_front;
		let mut nodes = Builder { c, view: &at, m, test, behind: behind.filter(|_| test), render: o.render, masks: FxHashMap::default() }.all(view.full());
		if obj.opacity < 1.0 {
			let at = list::bounds(&nodes);
			nodes = vec![Node::Group(Group { nodes, opacity: obj.opacity.max(0.0), blend: BlendMode::Normal, masks: Vec::new(), at })];
		}
		list::paint(&nodes, view.full(), behind.filter(|_| test), out);
	}
}
/// Flat view of a drawing that is sized in pixels of its canvas.
pub fn screen(d: &Drawing, v: &View) -> View {
	View::flat(Vec2::ZERO, v.height as f32 / d.canvas.y.max(1.0), v.width, v.height)
}
/// Objects that are painted, the farthest first; what lies on the screen comes last.
fn drawings(doc: &Document, world: &World, view: &View, o: &Options) -> Vec<Id<Object>> {
	let mut v: Vec<(u8, f32, Id<Object>)> = r3d_eval::visible_objects(doc, o.render)
		.into_iter()
		.filter_map(|(id, _)| {
			let x = doc.objects.get(id)?;
			let d = doc.drawings.get(x.data_id::<Drawing>()?)?;
			if d.shading == DrawingShading::Surface && !o.surfaces || !x.visible_camera || o.screen_only && !d.screen_space {
				return None;
			}
			let far = view.distance(world.matrix(id).w_axis.truncate());
			Some(if d.screen_space { (2, 0.0, id) } else { ((d.in_front || x.show_in_front) as u8, far, id) })
		})
		.collect();
	// stable: equal distances keep the order of the scene
	v.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.total_cmp(&a.1)));
	v.into_iter().map(|x| x.2).collect()
}

/// Looking straight at a drawing, as in the 2D editor.
#[derive(Clone, Copy, Debug)]
pub struct Canvas {
	pub width: usize,
	pub height: usize,
	/// point of the drawing in the middle of the picture
	pub center: Vec2,
	/// pixels per unit
	pub scale: f32,
	/// fill the background with the drawing's paper colour
	pub paper: bool,
	/// show the drawings before and after
	pub onion: bool,
	/// give callouts this view of the scene
	pub camera: Option<View>,
	/// the paper is turned counter-clockwise by these radians
	pub turn: f32,
	/// seen as in a mirror
	pub mirror: bool,
}
impl Canvas {
	pub fn new(width: usize, height: usize, center: Vec2, scale: f32) -> Canvas {
		Canvas { width, height, center, scale, paper: false, onion: false, camera: None, turn: 0.0, mirror: false }
	}
	/// All of a drawing at a time, with a margin of 5 %.
	pub fn fit(doc: &Document, id: Id<Drawing>, time: f64, width: usize, height: usize) -> Canvas {
		let b = doc.drawings.get(id).and_then(|d| bounds(&Ctx::new(doc, d, time)));
		let (a, b) = b.unwrap_or((Vec3::splat(-1.0), Vec3::splat(1.0)));
		let s = (b - a).truncate().max(Vec2::splat(1e-6));
		Canvas::new(width, height, ((a + b) * 0.5).truncate(), (width as f32 / s.x).min(height as f32 / s.y) / 1.05)
	}
	/// The `canvas` of a drawing that is sized in pixels.
	pub fn screen(d: &Drawing, width: usize, height: usize) -> Canvas {
		Canvas::new(width, height, Vec2::ZERO, height as f32 / d.canvas.y.max(1.0))
	}
	pub fn view(&self) -> View {
		View::turned(self.center, self.scale, self.turn, self.mirror, self.width, self.height)
	}
}
/// One drawing by itself. `object` (or `Id::NONE`) adds the modifiers of the object that shows it.
pub fn paint_drawing(doc: &Document, id: Id<Drawing>, object: Id<Object>, time: f64, k: &Canvas) -> Picture {
	let mut p = Picture::new(k.width, k.height);
	let Some(d) = doc.drawings.get(id) else { return p };
	let world = World::new(doc);
	let v = k.view();
	let camera = k.camera.unwrap_or(v);
	let c = Ctx { doc, drawing: d, object, time, world: Some(&world), view: Some(&camera), sees: None, render: !k.onion };
	let mut b = Builder { c, view: &v, m: Mat4::IDENTITY, test: false, behind: None, render: !k.onion, masks: FxHashMap::default() };
	if k.paper {
		p.px.fill((d.paper.xyz() * d.paper.w).extend(d.paper.w));
	}
	if k.onion {
		let ghosts = b.onion(v.full());
		list::paint(&ghosts, v.full(), None, &mut p.px);
	}
	let nodes = b.all(v.full());
	list::paint(&nodes, v.full(), None, &mut p.px);
	p
}
/// Is there a drawing that lies on the screen instead of in the scene?
pub fn has_screen(doc: &Document, render: bool) -> bool {
	r3d_eval::visible_objects(doc, render).into_iter().any(|(id, _)| doc.objects.get(id).is_some_and(|x| x.visible_camera && x.data_id::<Drawing>().and_then(|d| doc.drawings.get(d)).is_some_and(|d| d.screen_space && d.shading != DrawingShading::Surface)))
}
/// The drawings that lie on the screen, by themselves, for a window onto the picture of the camera: `k.scale` is the
/// height of the whole picture in pixels, `k.center` the point in the middle of the window, in heights from the middle.
pub fn paint_screen(doc: &Document, world: &World, time: f64, k: &Canvas, render: bool) -> Picture {
	let mut p = Picture::new(k.width, k.height);
	let any = View::flat(Vec2::ZERO, 1.0, k.width, k.height);
	for id in drawings(doc, world, &any, &Options { render, ..Default::default() }) {
		let obj = doc.objects.get(id).unwrap();
		let d = obj.data_id::<Drawing>().and_then(|d| doc.drawings.get(d)).unwrap();
		if !d.screen_space {
			continue;
		}
		let h = d.canvas.y.max(1.0);
		let v = View::flat(k.center * h, k.scale / h, k.width, k.height);
		let camera = crate::commands::sight(doc, world, d, time).unwrap_or(v);
		let c = Ctx { doc, drawing: d, object: id, time, world: Some(world), view: Some(&camera), sees: None, render };
		let mut nodes = Builder { c, view: &v, m: world.matrix(id), test: false, behind: None, render, masks: FxHashMap::default() }.all(v.full());
		if obj.opacity < 1.0 {
			let at = list::bounds(&nodes);
			nodes = vec![Node::Group(Group { nodes, opacity: obj.opacity.max(0.0), blend: BlendMode::Normal, masks: Vec::new(), at })];
		}
		list::paint(&nodes, v.full(), None, &mut p.px);
	}
	p
}
/// A single stroke as it will look in a layer, on nothing: what the pen shows while it moves. `m` takes the drawing to
/// the space of `view`.
#[allow(clippy::too_many_arguments)]
pub fn paint_stroke(doc: &Document, d: &Drawing, object: Id<Object>, layer: usize, s: r3d_core::Stroke, time: f64, view: &View, m: Mat4) -> Picture {
	let mut p = Picture::new(view.width, view.height);
	let Some(name) = d.layers.get(layer).map(|l| l.name.clone()) else { return p };
	// the other layers stay for their groups, but show nothing
	let layers = d
		.layers
		.iter()
		.enumerate()
		.map(|(i, l)| {
			let frames = if i == layer { vec![r3d_core::DrawingFrame { frame: i32::MIN / 2, strokes: vec![s.clone()].into(), ..Default::default() }] } else { Vec::new() };
			r3d_core::DrawingLayer {
				name: l.name.clone(),
				parent: l.parent.clone(),
				group: l.group,
				opacity: l.opacity,
				location: l.location,
				rotation: l.rotation,
				scale: l.scale,
				pivot: l.pivot,
				depth: l.depth,
				tint: l.tint,
				tint_factor: l.tint_factor,
				follow: l.follow,
				follow_bone: l.follow_bone.clone(),
				frames,
				..Default::default()
			}
		})
		.collect();
	let d = Drawing { name: String::new(), layers, active_layer: name, materials: d.materials.clone(), screen_space: d.screen_space, screen_mixing: d.screen_mixing, flat_lines: d.flat_lines, canvas: d.canvas, ..Default::default() };
	let world = World::new(doc);
	let c = Ctx { doc, drawing: &d, object, time, world: Some(&world), view: Some(view), sees: None, render: true };
	let nodes = Builder { c, view, m, test: false, behind: None, render: true, masks: FxHashMap::default() }.all(view.full());
	list::paint(&nodes, view.full(), None, &mut p.px);
	p
}
/// Box round everything a drawing shows at a time, line widths included.
pub fn bounds(c: &Ctx) -> Option<(Vec3, Vec3)> {
	eval::sheets(c)
		.iter()
		.flat_map(|s| s.pieces.iter().map(move |p| (s.m * p.m, p)))
		.filter_map(|(m, p)| {
			let (a, b) = crate::geo::tight(&p.s)?;
			let r = if p.s.stroke { p.s.width * 0.5 * crate::geo::plane_scale(&m) * p.s.pressure.iter().fold(1.0f32, |a, b| a.max(*b)) } else { 0.0 };
			let q = (0..8).map(|i| m.transform_point3(Vec3::new([a.x, b.x][i & 1], [a.y, b.y][i >> 1 & 1], [a.z, b.z][i >> 2])));
			let q = q.fold((Vec3::MAX, Vec3::MIN), |o, p| (o.0.min(p), o.1.max(p)));
			Some((q.0 - r, q.1 + r))
		})
		.reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
}

struct Builder<'a> {
	c: Ctx<'a>,
	view: &'a View,
	/// drawing to the space of `view`
	m: Mat4,
	test: bool,
	behind: Option<Behind<'a>>,
	render: bool,
	masks: FxHashMap<(String, Rect), Arc<Pix>>,
}
impl Builder<'_> {
	fn all(&mut self, clip: Rect) -> Vec<Node> {
		let d = self.c.drawing;
		let tone = Tone { encoded: d.screen_mixing, ..Default::default() };
		let mut sheets: Vec<Option<Sheet>> = (0..d.layers.len())
			.into_par_iter()
			.map(|i| (!d.layers[i].group && !d.layers[i].mask_only && eval::shows(d, &d.layers[i])).then(|| eval::sheet(&self.c, i)))
			.collect();
		let mut nodes = Vec::new();
		for i in 0..d.layers.len() {
			if d.layers[i].parent.is_empty() || d.layer(&d.layers[i].parent).is_none() {
				self.layer(i, &mut sheets, tone, clip, 0, &mut nodes);
			}
		}
		if d.screen_mixing && !nodes.is_empty() {
			let mut p = list::paint_alone(&nodes, clip, self.behind);
			decode(&mut p);
			return vec![Node::Picture(Placed { pix: Arc::new(p), opacity: 1.0, blend: BlendMode::Normal, masks: Vec::new(), depth: None })];
		}
		nodes
	}
	fn setup<'b>(&'b self, m: Mat4, tone: Tone, test: bool, clip: Rect) -> Setup<'b> {
		Setup { doc: self.c.doc, view: self.view, m: self.m * m, tone, test, flat_lines: self.c.drawing.flat_lines, widen: 0.0, clip }
	}
	fn layer(&mut self, i: usize, sheets: &mut [Option<Sheet>], tone: Tone, clip: Rect, depth: u32, out: &mut Vec<Node>) {
		let d = self.c.drawing;
		let l = &d.layers[i];
		if depth > 32 || !l.visible || l.mask_only || l.opacity <= 0.0 {
			return;
		}
		let tone = if l.tint_factor > 0.0 { Tone { tint: l.tint, factor: l.tint_factor.min(1.0), ..tone } } else { tone };
		let m = sheets[i].as_ref().map_or_else(|| eval::layer_matrix(&self.c, l), |s| s.m);
		let fx: Vec<_> = l.effects.iter().filter(|e| if self.render { e.show_render } else { e.show_viewport }).cloned().collect();
		if !fx.is_empty() {
			let place = self.place(m, tone.encoded);
			let far = effects::reach(&fx, &place);
			let p = match self.coarse(far) {
				None => {
					let inner = clip.grow(if effects::jumps(&fx) { place.limit } else { far } as i32 + 1);
					let mut nodes = Vec::new();
					self.inside(i, sheets, tone, false, inner, depth, &mut nodes);
					effects::run(&fx, &Place { keep: inner, ..place }, list::paint_alone(&nodes, inner, None), self.render).crop(&clip)
				}
				Some(v) => {
					let mut b = Builder { view: &v, test: false, behind: None, masks: FxHashMap::default(), ..*self };
					let place = b.place(m, tone.encoded);
					let inner = v.full().grow(place.limit as i32 + 1);
					let mut nodes = Vec::new();
					b.inside(i, sheets, tone, false, inner, depth, &mut nodes);
					enlarge(&effects::run(&fx, &Place { keep: inner, ..place }, list::paint_alone(&nodes, inner, None), self.render), &v, self.view, clip)
				}
			};
			if !p.at.empty() {
				let depth_ = if self.test { self.plane(m) } else { None };
				let masks = self.masks(l, clip, depth);
				out.push(Node::Picture(Placed { pix: Arc::new(p), opacity: l.opacity.min(1.0), blend: l.blend, masks, depth: depth_ }));
			}
			return;
		}
		let mut nodes = Vec::new();
		self.inside(i, sheets, tone, self.test, clip, depth, &mut nodes);
		if nodes.is_empty() {
			return;
		}
		let masks = self.masks(l, clip, depth);
		if l.opacity < 1.0 || l.blend != BlendMode::Normal || !masks.is_empty() {
			let at = list::bounds(&nodes);
			out.push(Node::Group(Group { nodes, opacity: l.opacity.min(1.0), blend: l.blend, masks, at }));
		} else {
			out.append(&mut nodes);
		}
	}
	/// What a layer holds, without its own opacity, masks and effects.
	#[allow(clippy::too_many_arguments)]
	fn inside(&mut self, i: usize, sheets: &mut [Option<Sheet>], tone: Tone, test: bool, clip: Rect, depth: u32, nodes: &mut Vec<Node>) {
		let d = self.c.drawing;
		let l = &d.layers[i];
		if l.group {
			for j in 0..d.layers.len() {
				if d.layers[j].parent == l.name && j != i {
					self.layer(j, sheets, tone, clip, depth + 1, nodes);
				}
			}
		} else if let Some(s) = sheets[i].take() {
			self.pieces(&s, tone, test, clip, nodes);
		}
	}
	/// Very wide blurs are made from a smaller picture: it takes bounded memory, and nobody sees the difference.
	fn coarse(&self, reach: f32) -> Option<View> {
		let k = reach / self.limit();
		let s = |n: usize| ((n as f32 / k).ceil() as usize).max(1);
		(k > 1.0).then(|| View::new(self.view.view_projection, s(self.view.width), s(self.view.height)))
	}
	fn limit(&self) -> f32 {
		self.view.width.max(self.view.height).max(1024) as f32
	}
	/// Pieces in order; those with a blur of their own become pictures.
	fn pieces(&self, s: &Sheet, tone: Tone, test: bool, clip: Rect, out: &mut Vec<Node>) {
		if s.pieces.iter().all(|p| p.blur <= 0.0) {
			let c = encode(&s.pieces, &self.setup(s.m, tone, test, clip));
			if c.iter().any(|c| !c.items.is_empty()) {
				out.push(Node::Shapes(c));
			}
			return;
		}
		let place = self.place(s.m, tone.encoded);
		let keep = clip;
		let depth = if test { self.plane(s.m) } else { None };
		// letters are independent: blur them side by side
		let mut runs: Vec<&[eval::Piece]> = Vec::new();
		let mut a = 0;
		for i in 0..s.pieces.len() {
			if s.pieces[i].blur > 0.0 {
				if i > a {
					runs.push(&s.pieces[a..i]);
				}
				runs.push(&s.pieces[i..i + 1]);
				a = i + 1;
			}
		}
		if a < s.pieces.len() {
			runs.push(&s.pieces[a..]);
		}
		let soft = |r: &[eval::Piece]| (r[0].blur * place.scale).clamp(0.0, 1e9);
		let make = |r: &&[eval::Piece]| {
			let b = soft(r);
			if b <= 0.05 {
				return Node::Shapes(encode(r, &self.setup(s.m, tone, test, clip)));
			}
			let small = self.coarse(3.0 * b);
			let (v, k) = small.as_ref().map_or((self.view, 1.0), |v| (v, v.height as f32 / self.view.height as f32));
			let b = (b * k).min(self.limit() / 3.0);
			let clip = if small.is_some() { v.full() } else { clip }.grow((3.0 * b) as i32 + 1);
			let c = encode(r, &Setup { view: v, ..self.setup(s.m, tone, false, clip) });
			let p = effects::gauss(list::paint_alone(&[Node::Shapes(c)], clip, None), b, b);
			let p = if small.is_some() { enlarge(&p, v, self.view, keep) } else { p.crop(&keep) };
			Node::Picture(Placed { pix: Arc::new(p), opacity: 1.0, blend: BlendMode::Normal, masks: Vec::new(), depth })
		};
		// thousands of letters with a wide blur would not fit into memory at once: lay them together now and then
		let bytes = |r: &[eval::Piece]| {
			let (b, s) = (soft(r).min(place.limit), crate::geo::bounds(&r[0].s).map_or(0.0, |(a, b)| (b - a).length()) * crate::geo::plane_scale(&r[0].m) * place.scale);
			if b > 0.05 { (s + 6.0 * b).min(keep.w() as f32 + 6.0 * b) as usize * (s + 6.0 * b).min(keep.h() as f32 + 6.0 * b) as usize * 16 } else { 0 }
		};
		let (mut a, mut sum) = (0, 0usize);
		let mut parts = Vec::new();
		for (i, r) in runs.iter().enumerate() {
			sum = sum.saturating_add(bytes(r));
			if sum > 1 << 28 {
				parts.push(a..i + 1);
				(a, sum) = (i + 1, 0);
			}
		}
		parts.push(a..runs.len());
		let several = parts.len() > 1;
		for r in parts {
			let made: Vec<Node> = runs[r].par_iter().map(make).collect();
			if several {
				let p = list::paint_alone(&made, keep, self.behind.filter(|_| test));
				out.push(Node::Picture(Placed { pix: Arc::new(p), opacity: 1.0, blend: BlendMode::Normal, masks: Vec::new(), depth: None }));
			} else {
				out.extend(made);
			}
		}
	}
	fn masks(&mut self, l: &r3d_core::DrawingLayer, clip: Rect, depth: u32) -> Vec<Mask> {
		let d = self.c.drawing;
		let mut out = Vec::new();
		for name in &l.masks {
			let Some(i) = d.layer_index(name).filter(|_| depth < 8 && name != &l.name) else { continue };
			let key = (name.clone(), clip);
			let pix = match self.masks.get(&key) {
				Some(p) => p.clone(),
				None => {
					let mut nodes = Vec::new();
					self.mask_layer(i, clip, depth + 1, &mut nodes);
					let p = Arc::new(list::paint_alone(&nodes, clip, None));
					self.masks.insert(key, p.clone());
					p
				}
			};
			out.push(Mask { pix, invert: l.invert_mask, luma: l.mask_luma });
		}
		out
	}
	/// A mask works whether it shows itself or not.
	fn mask_layer(&mut self, i: usize, clip: Rect, depth: u32, out: &mut Vec<Node>) {
		let d = self.c.drawing;
		let l = &d.layers[i];
		let m = eval::layer_matrix(&self.c, l);
		// the brightness a mask goes by is that of the numbers that get mixed
		let encoded = d.screen_mixing;
		let place = self.place(m, encoded);
		let inner = if l.effects.is_empty() { clip } else { clip.grow(effects::reach(&l.effects, &place).min(place.limit) as i32 + 1) };
		let place = Place { keep: inner, ..place };
		let mut nodes = Vec::new();
		if l.group {
			for j in 0..d.layers.len() {
				if d.layers[j].parent == l.name && j != i && depth < 16 {
					self.mask_layer(j, inner, depth + 1, &mut nodes);
				}
			}
		} else {
			self.pieces(&eval::sheet(&self.c, i), Tone { encoded, ..Default::default() }, false, inner, &mut nodes);
		}
		if nodes.is_empty() {
			return;
		}
		let masks = self.masks(l, inner, depth);
		if l.effects.is_empty() {
			let at = list::bounds(&nodes);
			out.push(Node::Group(Group { nodes, opacity: l.opacity.min(1.0), blend: BlendMode::Normal, masks, at }));
		} else {
			let p = effects::run(&l.effects, &place, list::paint_alone(&nodes, inner, None), self.render);
			out.push(Node::Picture(Placed { pix: Arc::new(p), opacity: l.opacity.min(1.0), blend: BlendMode::Normal, masks, depth: None }));
		}
	}
	fn place(&self, m: Mat4, encoded: bool) -> Place {
		let w = self.m * m;
		let o = w.w_axis.truncate();
		let c = self.view.view_projection * o.extend(1.0);
		let at = if c.w > 1e-6 { self.view.to_pixel(c).truncate() } else { Vec2::ZERO };
		let scale = self.view.scale / c.w.max(1e-6) * crate::geo::plane_scale(&w);
		// directions of the axes a small step away from the origin
		let way = |v: Vec3, or: Vec2| {
			let q = self.view.view_projection * (o + v.normalize_or_zero() * (8.0 * c.w.max(1e-6) / self.view.scale.max(1e-12))).extend(1.0);
			if q.w > 1e-6 { (self.view.to_pixel(q).truncate() - at).normalize_or(or) } else { or }
		};
		let limit = self.limit();
		Place { scale, origin: at, axes: Mat2::from_cols(way(w.x_axis.truncate(), Vec2::X), way(w.y_axis.truncate(), Vec2::NEG_Y)), encoded, limit, keep: self.view.full() }
	}
	/// Clip depth of a layer's plane over the screen.
	fn plane(&self, m: Mat4) -> Option<Vec3> {
		let (v, mvp) = (self.view, self.view.view_projection * self.m * m);
		let (w, h) = (v.width as f32 * 0.5, v.height as f32 * 0.5);
		let q = [mvp.w_axis, mvp.x_axis, mvp.y_axis];
		let r = q.map(|c| Vec3::new((c.x + c.w) * w, (c.w - c.y) * h, c.w));
		let a = Mat3::from_cols(r[0], r[1], r[2]).transpose();
		(a.determinant().abs() > 1e-12).then(|| a.inverse() * Vec3::new(q[0].z, q[1].z, q[2].z)).filter(|z| z.is_finite())
	}
	fn onion(&mut self, clip: Rect) -> Vec<Node> {
		let d = self.c.drawing;
		let mut out = Vec::new();
		for (i, l) in d.layers.iter().enumerate() {
			if !l.use_onion_skin || l.group || !eval::shows(d, l) {
				continue;
			}
			let Some((now, _)) = eval::drawing_at(l, self.c.time) else { continue };
			let m = eval::layer_matrix(&self.c, l);
			let mut ghost = |k: usize, n: i32, of: i32, tint: Vec3| {
				let s = eval::sheet_from(&self.c, i, &l.frames[k].strokes);
				let mut nodes = Vec::new();
				self.pieces(&Sheet { m, ..s }, Tone { tint, factor: 1.0, ..Default::default() }, false, clip, &mut nodes);
				let at = list::bounds(&nodes);
				if !at.empty() {
					let opacity = d.onion_opacity * (1.0 - (n - 1) as f32 / of.max(1) as f32);
					out.push(Node::Group(Group { nodes, opacity, blend: BlendMode::Normal, masks: Vec::new(), at }));
				}
			};
			for n in (1..=d.onion_before.max(0)).rev().filter(|n| *n as usize <= now) {
				ghost(now - n as usize, n, d.onion_before, d.onion_color_before);
			}
			for n in (1..=d.onion_after.max(0)).rev().filter(|n| now + (*n as usize) < l.frames.len()) {
				ghost(now + n as usize, n, d.onion_after, d.onion_color_after);
			}
		}
		out
	}
}
/// A picture that was painted for a smaller view, in the place it has in the larger one.
fn enlarge(p: &Pix, small: &View, v: &View, clip: Rect) -> Pix {
	let k = Vec2::new(v.width as f32 / small.width as f32, v.height as f32 / small.height as f32);
	let at = Rect::of(Vec2::new(p.at.x0 as f32, p.at.y0 as f32) * k, Vec2::new(p.at.x1 as f32, p.at.y1 as f32) * k).and(&clip);
	if p.at.empty() || at.empty() {
		return Pix::new(Rect::new(0, 0, 0, 0));
	}
	let mut o = Pix::new(at);
	o.px.par_chunks_mut(at.w()).enumerate().for_each(|(y, r)| {
		for (x, c) in r.iter_mut().enumerate() {
			*c = p.sample(Vec2::new(at.x0 as f32 + x as f32 + 0.5, at.y0 as f32 + y as f32 + 0.5) / k);
		}
	});
	o
}
/// Colours mixed as sRGB numbers back to light.
fn decode(p: &mut Pix) {
	p.px.par_iter_mut().for_each(|c| {
		if c.w > 0.0 {
			*c = (map3(c.xyz() / c.w, linear) * c.w).extend(c.w);
		}
	});
}
