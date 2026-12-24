//! The list of animated channels on the left of the dope sheet and the graph editor: datablocks, groups, curves.
use crate::cx::Cx;
use crate::i18n::{fold, tr};
use crate::props::nice;
use crate::theme;
use egui::{Align2, Color32, FontId, Pos2, Rect, Sense, Stroke, Ui, Vec2};
use egui_phosphor::regular as icon;
use r3d_core::reflect::split;
use r3d_core::{Action, DataRef, Document, Drawing, DrawingLayer, FCurve, Id, Mesh, Object};
use r3d_rig::keys;
use rustc_hash::{FxHashMap, FxHashSet, FxHasher};
use serde_json::{Value as Json, json};
use std::hash::{Hash, Hasher};
use std::ops::Range;

pub const ROW: f32 = 19.0;

/// One curve, and how frames of the timeline become frames of its action.
#[derive(Clone, Copy, Debug)]
pub struct Line {
	pub of: DataRef,
	pub action: Id<Action>,
	pub index: usize,
	pub slope: f64,
	pub shift: f64,
}
impl Line {
	pub fn curve<'a>(&self, d: &'a Document) -> Option<&'a FCurve> {
		d.actions.get(self.action)?.curves.get(self.index)
	}
	pub fn frame(&self, t: f64) -> f64 {
		t * self.slope + self.shift
	}
	pub fn time(&self, f: f64) -> f64 {
		(f - self.shift) / self.slope
	}
}
/// A layer of a drawing: its drawings are keys without a curve.
#[derive(Clone, Copy, Debug)]
pub struct Cel {
	pub object: Id<Object>,
	pub drawing: Id<Drawing>,
	pub index: usize,
	pub slope: f64,
	pub shift: f64,
}
impl Cel {
	pub fn new(object: Id<Object>, drawing: Id<Drawing>, index: usize, l: &DrawingLayer) -> Cel {
		let k = if l.use_time || l.time_scale <= 0.0 { 1.0 } else { l.time_scale as f64 };
		let first = l.frames.first().map_or(0.0, |f| f.frame as f64);
		Cel { object, drawing, index, slope: k, shift: first * (1.0 - k) - l.time_offset as f64 * k }
	}
	pub fn layer<'a>(&self, d: &'a Document) -> Option<&'a DrawingLayer> {
		d.drawings.get(self.drawing)?.layers.get(self.index)
	}
	pub fn frame(&self, t: f64) -> f64 {
		t * self.slope + self.shift
	}
	pub fn time(&self, f: f64) -> f64 {
		(f - self.shift) / self.slope
	}
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
	Summary,
	Block,
	Group,
	Curve,
	/// a layer of a drawing
	Cel,
}
#[derive(Clone, Debug)]
pub struct Row {
	pub level: Level,
	pub depth: u8,
	/// name of a datablock or group; curves get theirs when they are drawn
	pub name: String,
	/// the lines it stands for
	pub lines: Range<usize>,
	/// and the layers of drawings
	pub cels: Range<usize>,
	pub key: u64,
	pub open: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Mode {
	/// everything animated
	#[default]
	All,
	/// the action of the active object
	Action,
	/// shape keys of the active mesh
	Shapes,
	/// layers of the active drawing
	Cels,
}
#[derive(Clone, Debug, Default)]
pub struct Filter {
	pub all: bool,
	pub query: String,
	pub mode: Mode,
	pub no_summary: bool,
	/// layers of drawings too
	pub cels: bool,
}
#[derive(Default)]
pub struct Channels {
	seen: Option<u64>,
	pub lines: Vec<Line>,
	pub cels: Vec<Cel>,
	pub rows: Vec<Row>,
	pub closed: FxHashSet<u64>,
	/// all curves of the actions are in the list, so that commands can be told the actions alone
	whole: bool,
}
fn hash(f: impl FnOnce(&mut FxHasher)) -> u64 {
	let mut h = FxHasher::default();
	f(&mut h);
	h.finish()
}

impl Channels {
	/// Follow the document. Cheap when nothing changed.
	pub fn update(&mut self, cx: &Cx, f: &Filter) {
		let d = &cx.s.doc;
		let seen = hash(|h| {
			d.stamp().hash(h);
			cx.s.mode.as_str().hash(h);
			(f.all, &f.query, f.mode as u8, f.no_summary, f.cels).hash(h);
			self.closed.iter().fold(self.closed.len() as u64, |a, b| a ^ b).hash(h);
		});
		if self.seen == Some(seen) {
			return;
		}
		self.seen = Some(seen);
		self.lines.clear();
		self.cels.clear();
		self.rows.clear();
		self.whole = true;
		let act = cx.s.active().ok();
		let mesh = act.and_then(|a| d.objects.get(a)).and_then(|o| o.data_id::<Mesh>());
		let blocks: Vec<(DataRef, Option<Vec<String>>)> = match f.mode {
			Mode::Action => act.map(|a| vec![(a.into(), None)]).unwrap_or_default(),
			Mode::Shapes => mesh.map(|m| vec![(m.into(), None)]).unwrap_or_default(),
			Mode::Cels => Vec::new(),
			Mode::All if f.all => d.animated().into_iter().map(|r| (r, None)).collect(),
			Mode::All => keys::shown(&cx.s),
		};
		let q = fold(&f.query);
		if !f.no_summary {
			self.rows.push(Row { level: Level::Summary, depth: 0, name: tr("Summary").into(), lines: 0..0, cels: 0..0, key: 1, open: !self.closed.contains(&1) });
		}
		for (of, bones) in blocks {
			let Some(x) = d.anim(of) else { continue };
			let Some(a) = d.actions.get(x.action) else { continue };
			let (slope, shift) = keys::timing(x);
			let title = format!("{}  {}", d.name_of(of).unwrap_or(""), a.name);
			let named = !q.is_empty() && fold(&title).contains(&q);
			// groups in the order they turn up in, loose curves last
			let mut order: Vec<&str> = Vec::new();
			let mut groups: FxHashMap<&str, Vec<usize>> = FxHashMap::default();
			for (i, c) in a.curves.iter().enumerate() {
				let ok = bones.as_ref().is_none_or(|b| !c.path.starts_with("pose/") || split(&c.path).get(1).is_some_and(|n| b.contains(n)))
					&& (f.mode != Mode::Shapes || c.path.starts_with("shape_keys/"))
					&& (q.is_empty() || named || fold(&c.group).contains(&q) || fold(&c.path).contains(&q) || fold(&label(&c.path)).contains(&q));
				if !ok {
					self.whole = false;
					continue;
				}
				groups.entry(&c.group).or_insert_with(|| { order.push(&c.group); Vec::new() }).push(i);
			}
			if groups.is_empty() {
				continue;
			}
			order.sort_by_key(|g| g.is_empty());
			let key = hash(|h| (of.kind as u8, of.idx).hash(h));
			let start = self.lines.len();
			let open = !self.closed.contains(&key);
			let at = self.rows.len();
			let depth = !f.no_summary as u8;
			self.rows.push(Row { level: Level::Block, depth, name: title, lines: start..start, cels: 0..0, key, open });
			for g in order {
				let l = &groups[g];
				let first = self.lines.len();
				self.lines.extend(l.iter().map(|i| Line { of, action: x.action, index: *i, slope, shift }));
				let k = hash(|h| (key, g).hash(h));
				let go = !self.closed.contains(&k);
				if open && !g.is_empty() {
					self.rows.push(Row { level: Level::Group, depth: depth + 1, name: g.to_string(), lines: first..self.lines.len(), cels: 0..0, key: k, open: go });
				}
				if open && (go || g.is_empty()) {
					let deep = depth + 1 + !g.is_empty() as u8;
					self.rows.extend((first..self.lines.len()).map(|i| Row { level: Level::Curve, depth: deep, name: String::new(), lines: i..i + 1, cels: 0..0, key: hash(|h| (key, self.lines[i].index, 7u8).hash(h)), open: false }));
				}
			}
			self.rows[at].lines = start..self.lines.len();
		}
		if f.cels {
			self.drawings(cx, f, &q);
		}
		if !f.no_summary {
			let n = self.lines.len();
			self.rows[0].lines = 0..n;
			self.rows[0].cels = 0..self.cels.len();
			if !self.rows[0].open {
				self.rows.truncate(1);
			}
			if n == 0 && self.cels.is_empty() {
				self.rows.clear();
			}
		}
	}
	/// Rows for the layers of drawings, the upper ones first.
	fn drawings(&mut self, cx: &Cx, f: &Filter, q: &str) {
		let d = &cx.s.doc;
		let act = cx.s.active().ok();
		let l: Vec<Id<Object>> = match f.mode {
			Mode::Action | Mode::Shapes => return,
			Mode::Cels => act.into_iter().collect(),
			Mode::All if f.all => d.objects.iter().map(|o| o.0).collect(),
			Mode::All => {
				let mut l = d.selected();
				l.extend(act.filter(|a| !l.contains(a)));
				l
			}
		};
		let mut seen = FxHashSet::default();
		for object in l {
			let Some(o) = d.objects.get(object) else { continue };
			let Some(id) = o.data_id::<Drawing>() else { continue };
			let Some(x) = d.drawings.get(id).filter(|_| seen.insert(id)) else { continue };
			let named = q.is_empty() || fold(&o.name).contains(q);
			let key = hash(|h| (id.idx, 11u8).hash(h));
			let start = self.cels.len();
			self.cels.extend((0..x.layers.len()).rev().filter(|i| { let l = &x.layers[*i]; !l.group && !l.frames.is_empty() && (named || fold(&l.name).contains(q)) }).map(|i| Cel::new(object, id, i, &x.layers[i])));
			let all = start..self.cels.len();
			if all.is_empty() {
				continue;
			}
			let open = !self.closed.contains(&key);
			let depth = !f.no_summary as u8;
			self.rows.push(Row { level: Level::Block, depth, name: format!("{} {}", icon::PENCIL, o.name), lines: 0..0, cels: all.clone(), key, open });
			if open {
				self.rows.extend(all.map(|i| { let n = &x.layers[self.cels[i].index].name; Row { level: Level::Cel, depth: depth + 1, name: n.clone(), lines: 0..0, cels: i..i + 1, key: hash(|h| (key, n).hash(h)), open: false } }));
			}
		}
	}
	/// Parameters that name these layers, for each object.
	pub fn layers(&self, d: &Document, l: impl Iterator<Item = usize>) -> Vec<Json> {
		let mut o: Vec<(Id<Object>, Vec<&str>)> = Vec::new();
		for i in l {
			let c = &self.cels[i];
			let Some(x) = c.layer(d) else { continue };
			match o.iter_mut().find(|x| x.0 == c.object) {
				Some(v) => v.1.push(&x.name),
				None => o.push((c.object, vec![&x.name])),
			}
		}
		o.into_iter().map(|(id, l)| json!({ "object": d.objects.get(id).map_or("", |o| &o.name), "layers": l })).collect()
	}
	/// Layers with selected drawings that may be changed.
	pub fn held(&self, d: &Document) -> Vec<Json> {
		let mut l = self.layers(d, (0..self.cels.len()).filter(|i| self.cels[*i].layer(d).is_some_and(|l| !l.locked && l.frames.iter().any(|f| f.selected))));
		l.iter_mut().for_each(|p| p["which"] = json!("selected"));
		l
	}
	pub fn stamp(&self) -> u64 {
		self.seen.unwrap_or(0)
	}
	/// Path of a curve from its datablock on.
	pub fn path(&self, d: &Document, i: usize) -> String {
		let l = &self.lines[i];
		keys::full(d, l.of, l.curve(d).map_or("", |c| c.path.as_str()))
	}
	/// Parameters that name these lines.
	pub fn pick(&self, d: &Document, l: Range<usize>) -> Json {
		if l.len() == self.lines.len() && self.whole {
			let mut a: Vec<Id<Action>> = self.lines.iter().map(|l| l.action).collect();
			a.dedup();
			return json!({ "actions": a.iter().filter_map(|a| d.actions.get(*a)).map(|a| a.name.as_str()).collect::<Vec<_>>() });
		}
		json!({ "paths": l.map(|i| self.path(d, i)).collect::<Vec<_>>() })
	}
	/// The selected keys of what is shown here.
	pub fn selected_keys(&self, d: &Document) -> Json {
		let mut p = self.pick(d, 0..self.lines.len());
		p["selected"] = json!(true);
		p
	}
	/// Lines of the selected curves, or all.
	pub fn chosen(&self, d: &Document) -> Vec<usize> {
		let l: Vec<usize> = (0..self.lines.len()).filter(|i| self.lines[*i].curve(d).is_some_and(|c| c.selected)).collect();
		if l.is_empty() { (0..self.lines.len()).collect() } else { l }
	}
	/// Parameters for commands about whole curves: the selected ones, else all.
	pub fn curves(&self, d: &Document) -> Json {
		let l = self.chosen(d);
		if l.len() == self.lines.len() { self.pick(d, 0..l.len()) } else { json!({ "paths": l.into_iter().map(|i| self.path(d, i)).collect::<Vec<_>>() }) }
	}

	/// Draw the list and deal with clicks on it. `eyes` = show whether curves are drawn.
	pub fn ui(&mut self, cx: &mut Cx, ui: &mut Ui, rect: Rect, scroll: f32, eyes: bool) {
		let p = ui.painter_at(rect);
		p.rect_filled(rect, 0.0, theme::PANEL);
		let resp = ui.interact(rect, ui.scope_id().with("channels"), Sense::click());
		let hover = resp.hover_pos();
		let first = (scroll / ROW).floor().max(0.0) as usize;
		let last = (((scroll + rect.height()) / ROW).ceil() as usize).min(self.rows.len());
		let mut act: Option<(usize, u8)> = None;
		let font = FontId::proportional(11.5);
		for i in first..last {
			let w = &self.rows[i];
			let r = Rect::from_min_size(Pos2::new(rect.left(), rect.top() + i as f32 * ROW - scroll), Vec2::new(rect.width(), ROW));
			let d = &cx.s.doc;
			let c = self.lines.get(w.lines.start).and_then(|l| l.curve(d));
			let one = w.level == Level::Curve;
			let cel = self.cels.get(w.cels.start).filter(|_| w.level == Level::Cel);
			let sel = one && c.is_some_and(|c| c.selected) || cel.is_some_and(|c| d.drawings.get(c.drawing).is_some_and(|x| c.layer(d).is_some_and(|l| l.name == x.active_layer)));
			let over = hover.is_some_and(|h| r.contains(h));
			let mut fill = match w.level {
				Level::Summary => theme::FIELD,
				Level::Block => Color32::from_rgb(31, 41, 50),
				Level::Group => theme::CARD,
				Level::Curve | Level::Cel => theme::PANEL,
			};
			if sel {
				fill = theme::TINT;
			}
			if over {
				fill = crate::props::blend(fill, Color32::WHITE, 0.06);
			}
			p.rect_filled(r.shrink2(Vec2::new(0.0, 0.5)), 0.0, fill);
			let mut x = r.left() + 4.0 + w.depth as f32 * 10.0;
			if let Some(c) = cel {
				let k = c.layer(d).map_or(Color32::GRAY, |l| color(&l.name));
				p.rect_filled(Rect::from_min_size(Pos2::new(x, r.top() + 5.0), Vec2::new(3.0, ROW - 10.0)), 1.0, k);
				x += 8.0;
			} else if !one {
				p.text(Pos2::new(x + 5.0, r.center().y), Align2::CENTER_CENTER, if w.open { icon::CARET_DOWN } else { icon::CARET_RIGHT }, FontId::proportional(11.0), theme::DIM);
				if over && hover.is_some_and(|h| h.x < x + 12.0) {
					act = Some((i, 1));
				}
				x += 14.0;
			} else if let Some(c) = c {
				p.rect_filled(Rect::from_min_size(Pos2::new(x, r.top() + 5.0), Vec2::new(3.0, ROW - 10.0)), 1.0, color(&c.path));
				x += 8.0;
			}
			// ---- marks at the right end: seen, muted, locked
			let mut right = r.right() - 3.0;
			if !w.cels.is_empty() && w.level != Level::Summary {
				let all = |f: fn(&DrawingLayer) -> bool| self.cels[w.cels.clone()].iter().all(|c| c.layer(d).is_some_and(f));
				for (k, t, on) in [(2u8, icon::LOCK, all(|l| l.locked)), (4, icon::EYE_SLASH, all(|l| !l.visible))] {
					let b = Rect::from_min_max(Pos2::new(right - 15.0, r.top()), Pos2::new(right, r.bottom()));
					let hot = over && hover.is_some_and(|h| b.contains(h));
					if hot {
						act = Some((i, k));
					}
					let t = if on { t } else if k == 2 { icon::LOCK_OPEN } else { icon::EYE };
					p.text(b.center(), Align2::CENTER_CENTER, t, FontId::proportional(12.0), if hot { Color32::WHITE } else if on { theme::ACTIVE } else if over { theme::DIM } else { theme::EDGE });
					right -= 16.0;
				}
			} else if w.level != Level::Summary {
				let l = &self.lines[w.lines.clone()];
				let all = |f: fn(&FCurve) -> bool| l.iter().take(4000).all(|x| x.curve(d).is_some_and(f));
				let (locked, muted, hidden) = (all(|c| c.locked), all(|c| c.mute), all(|c| c.hidden));
				let mut l = vec![(2u8, if locked { icon::LOCK } else { icon::LOCK_OPEN }, locked), (3, if muted { icon::SQUARE } else { icon::CHECK_SQUARE }, muted)];
				if eyes {
					l.push((4, if hidden { icon::EYE_SLASH } else { icon::EYE }, hidden));
				}
				for (k, t, on) in l {
					let b = Rect::from_min_max(Pos2::new(right - 15.0, r.top()), Pos2::new(right, r.bottom()));
					let hot = over && hover.is_some_and(|h| b.contains(h));
					if hot {
						act = Some((i, k));
					}
					let shown = on || over;
					p.text(b.center(), Align2::CENTER_CENTER, t, FontId::proportional(12.0), if hot { Color32::WHITE } else if on { theme::ACTIVE } else if shown { theme::DIM } else { theme::EDGE });
					right -= 16.0;
				}
			}
			let dim = one && c.is_some_and(|c| c.mute || c.hidden && eyes);
			let t = if one { c.map(|c| full_label(&c.path, w.depth)).unwrap_or_default() } else { w.name.clone() };
			let k = if dim { theme::FAINT } else if sel || w.level == Level::Summary { Color32::WHITE } else { theme::TEXT };
			let g = {
				let mut j = egui::text::LayoutJob::single_section(t.clone(), egui::TextFormat::simple(font.clone(), k));
				j.wrap = egui::text::TextWrapping::truncate_at_width((right - 2.0 - x).max(8.0));
				p.layout_job(j)
			};
			let room = Rect::from_min_max(Pos2::new(x, r.top()), Pos2::new(right - 2.0, r.bottom()));
			let cut = g.elided;
			p.with_clip_rect(room.intersect(rect)).galley(Pos2::new(x, r.center().y - g.size().y * 0.5), g, k);
			if cut && over && act.is_none() {
				let tip = if let Some(c) = c.filter(|_| one) { format!("{t}\n{}", c.path) } else { t };
				resp.clone().on_hover_text_at_pointer(tip);
			}
		}
		p.vline(rect.right(), rect.y_range(), Stroke::new(1.0, theme::BG));
		if !resp.clicked() && !resp.double_clicked() {
			return;
		}
		let Some(i) = hover.map(|h| ((h.y - rect.top() + scroll) / ROW) as usize).filter(|i| *i < self.rows.len()) else {
			// an empty place: nothing selected
			if resp.clicked() && !self.lines.is_empty() {
				let mut p = self.pick(&cx.s.doc, 0..self.lines.len());
				p["select"] = json!(false);
				cx.run("anim.set_curve", p);
			}
			return;
		};
		let w = self.rows[i].clone();
		let m = ui.input(|i| i.modifiers);
		let what = act.map_or(0, |a| a.1);
		if what == 1 || what == 0 && resp.double_clicked() && w.level != Level::Curve {
			if m.command || m.shift {
				// everything below too
				let keys: Vec<u64> = if w.level == Level::Summary { self.all_keys(cx) } else { self.rows.iter().filter(|r| r.level != Level::Curve && r.lines.start >= w.lines.start && r.lines.end <= w.lines.end && r.cels.is_empty() == w.cels.is_empty()).map(|r| r.key).collect() };
				keys.into_iter().filter(|k| *k != 1).for_each(|k| { if w.open { self.closed.insert(k); } else { self.closed.remove(&k); } });
			} else if w.open {
				self.closed.insert(w.key);
			} else {
				self.closed.remove(&w.key);
			}
			return;
		}
		if !w.cels.is_empty() && (w.lines.is_empty() || w.level != Level::Summary) {
			let d = &cx.s.doc;
			let all = |f: fn(&DrawingLayer) -> bool| self.cels[w.cels.clone()].iter().all(|c| c.layer(d).is_some_and(f));
			let (id, k, v) = match what {
				2 => ("layer.set", "locked", !all(|l| l.locked)),
				4 => ("layer.set", "visible", !all(|l| l.visible)),
				_ if w.level == Level::Cel => ("layer.activate", "", true),
				_ => return,
			};
			let l: Vec<Json> = self
				.layers(d, w.cels.clone())
				.into_iter()
				.map(|mut p| {
					if !k.is_empty() {
						p[k] = json!(v);
					}
					json!({ "id": id, "params": p })
				})
				.collect();
			return cx.batch(tr("Layers"), l);
		}
		let mut p = self.pick(&cx.s.doc, w.lines.clone());
		let all = |cx: &Cx, f: fn(&FCurve) -> bool| self.lines[w.lines.clone()].iter().all(|x| x.curve(&cx.s.doc).is_some_and(f));
		match what {
			2 => p["locked"] = json!(!all(cx, |c| c.locked)),
			3 => p["mute"] = json!(!all(cx, |c| c.mute)),
			4 => p["hidden"] = json!(!all(cx, |c| c.hidden)),
			_ => {
				if m.shift || m.command {
					p["select"] = json!(!all(cx, |c| c.selected));
				} else {
					let mut none = self.pick(&cx.s.doc, 0..self.lines.len());
					none["select"] = json!(false);
					p["select"] = json!(true);
					return cx.batch(tr("Select Channels"), vec![json!({ "id": "anim.set_curve", "params": none }), json!({ "id": "anim.set_curve", "params": p })]);
				}
			}
		}
		cx.run("anim.set_curve", p);
	}
	fn all_keys(&self, cx: &Cx) -> Vec<u64> {
		let mut o = Vec::new();
		for l in &self.lines {
			let key = hash(|h| (l.of.kind as u8, l.of.idx).hash(h));
			let k = hash(|h| (key, l.curve(&cx.s.doc).map_or("", |c| c.group.as_str())).hash(h));
			if o.last() != Some(&k) {
				o.push(k);
			}
		}
		o
	}
}

/// `pose/arm.L/rotation_euler/0` becomes `X Euler Rotation`.
pub fn label(path: &str) -> String {
	let s = split(path);
	let mut n = s.len();
	let mut axis = "";
	if n > 1
		&& let Ok(i) = s[n - 1].parse::<usize>()
	{
		n -= 1;
		axis = if s[n - 1].contains("color") { ["R", "G", "B", "A"].get(i) } else { ["X", "Y", "Z", "W"].get(i) }.copied().unwrap_or("");
	}
	let name = match s[n - 1].as_str() {
		"rotation_euler" => "Euler Rotation".to_string(),
		"rotation_quaternion" => "Quaternion Rotation".into(),
		"rotation_axis_angle" => "Axis Angle Rotation".into(),
		// a shape key is known by its name
		"value" if s[0] == "shape_keys" && n > 2 => s[1].clone(),
		x if n > 1 && s[n - 2] == "props" => x.into(),
		x => nice(x),
	};
	let name = tr(&name);
	if axis.is_empty() { name.to_string() } else { format!("{axis} {name}") }
}
/// The label, with the thing it belongs to when no group row says so.
fn full_label(path: &str, depth: u8) -> String {
	let s = split(path);
	let l = label(path);
	let own = matches!(s[0].as_str(), "pose") && depth > 2 || s[0] == "shape_keys";
	if s.len() > 2 && !own && s[1].parse::<usize>().is_err() { format!("{l} ({})", s[1]) } else { l }
}
/// Colour of a curve: red, green and blue for the axes, any other one for the rest.
pub fn color(path: &str) -> Color32 {
	let last = path.rsplit('/').next().unwrap_or("");
	match last.parse::<usize>() {
		Ok(i) if i < 3 && path.contains('/') => theme::AXES[i],
		Ok(3) => Color32::from_rgb(214, 186, 82),
		_ => {
			let h = (hash(|h| path.hash(h)) % 997) as f32 / 997.0;
			egui::ecolor::Hsva::new(h, 0.55, 0.85, 1.0).into()
		}
	}
}
/// Scroll bar of the list and the rows beside it.
pub fn scroll_bar(ui: &Ui, rect: Rect, scroll: &mut f32, content: f32) {
	let most = (content - rect.height()).max(0.0);
	*scroll = scroll.clamp(0.0, most);
	if most <= 0.0 {
		return;
	}
	let track = Rect::from_min_max(Pos2::new(rect.right() - 7.0, rect.top()), rect.max);
	let h = (rect.height() * rect.height() / content).max(20.0);
	let r = ui.interact(track, ui.scope_id().with("scroll"), Sense::click_and_drag());
	if r.dragged() {
		*scroll = (*scroll + r.drag_delta().y / (rect.height() - h).max(1.0) * most).clamp(0.0, most);
	}
	let y = rect.top() + (rect.height() - h) * *scroll / most;
	ui.painter_at(rect).rect_filled(Rect::from_min_size(Pos2::new(track.left() + 1.5, y), Vec2::new(4.0, h)), 2.0, Color32::from_white_alpha(if r.hovered() || r.dragged() { 120 } else { 60 }));
}
