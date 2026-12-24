//! Keys in time: one row for every channel. The timeline is the same sheet with nothing but the summary.
use super::Editor;
use crate::widgets::RightMenu as _;
use super::channels::{Cel, Channels, Filter, Level, Line, Mode, ROW, scroll_bar};
use super::timeline::{self, Scale};
use super::view3d::Region;
use crate::cx::Cx;
use crate::flat::{self, Band, Begin, Caught, Flat, Ground, Plane, has};
use crate::i18n::{tr, tr_in};
use crate::menus;
use crate::theme;
use egui::epaint::{Mesh, Vertex, WHITE_UV};
use egui::{Align2, Color32, FontId, PointerButton, Pos2, Rect, ScrollArea, Sense, Shape, Stroke, Ui, Vec2};
use egui_phosphor::regular as icon;
use r3d_core::{DataKind, DataRef, Document, FrameKind, Interp, KeyKind, Value};
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use serde_json::{Value as Json, json};
use std::collections::BTreeMap;

/// Keys that lie on one place of the screen.
#[derive(Clone, Copy, Debug)]
pub struct Col {
	pub x: f32,
	pub sel: bool,
	pub kind: KeyKind,
}
#[derive(Clone, Debug, Default)]
pub struct Cols {
	pub cols: Vec<Col>,
	/// where nothing moves between two keys: from, to, selected
	pub bars: Vec<(f32, f32, bool)>,
}
/// The keys of some lines, by place on the screen. Works on all cores and never looks at keys outside the picture.
pub fn columns(d: &Document, lines: &[Line], s: &Scale, r: Rect) -> Cols {
	let n = r.width().max(1.0) as usize + 14;
	let (t0, t1) = (s.frame(r, r.left() - 6.0), s.frame(r, r.right() + 6.0));
	let x0 = r.left() - 6.0;
	let still = |a: &r3d_core::Keyframe, b: &r3d_core::Keyframe| a.value == b.value && (a.interp != Interp::Bezier || a.right_y == 0.0 && b.left_y == 0.0);
	let ends = |l: &Line| (l.frame(t0).min(l.frame(t1)), l.frame(t0).max(l.frame(t1)));
	if let [l] = lines {
		let Some(c) = l.curve(d) else { return Cols::default() };
		let (a, b) = ends(l);
		let (i, j) = (c.keys.partition_point(|k| k.frame < a), c.keys.partition_point(|k| k.frame <= b));
		let mut o = Cols { cols: Vec::with_capacity((j - i).min(n)), bars: Vec::new() };
		for k in &c.keys[i..j] {
			let x = s.x(r, l.time(k.frame));
			match o.cols.last_mut() {
				Some(p) if (p.x - x).abs() < 0.6 => {
					p.sel |= k.selected;
				}
				_ => o.cols.push(Col { x, sel: k.selected, kind: k.kind }),
			}
		}
		// too tight to see anything of them
		if j - i < n {
			for w in i.saturating_sub(1)..j.min(c.keys.len().saturating_sub(1)) {
				let (p, q) = (&c.keys[w], &c.keys[w + 1]);
				if still(p, q) {
					o.bars.push((s.x(r, l.time(p.frame)).max(r.left()), s.x(r, l.time(q.frame)).min(r.right()), p.selected && q.selected));
				}
			}
		}
		if let Some(m) = c.samples.as_ref().filter(|m| !m.grid.is_empty()) {
			o.bars.push((s.x(r, l.time(m.grid[0])).max(r.left()), s.x(r, l.time(m.grid[m.grid.len() - 1])).min(r.right()), c.selected));
		}
		return o;
	}
	// ---- many curves: a cell per pixel
	#[derive(Clone)]
	struct Cells {
		x: Vec<f32>,
		flag: Vec<u8>,
		/// curves that begin to move here less those that stop, and the same for holds
		moving: Vec<i32>,
		held: Vec<i32>,
	}
	let new = || Cells { x: vec![0.0; n], flag: vec![0; n], moving: vec![0; n + 1], held: vec![0; n + 1] };
	let add = |mut m: Cells, l: &Line| {
		let Some(c) = l.curve(d) else { return m };
		let (a, b) = ends(l);
		let (i, j) = (c.keys.partition_point(|k| k.frame < a), c.keys.partition_point(|k| k.frame <= b));
		let cell = |f: f64| ((s.x(r, l.time(f)) - x0).max(0.0) as usize).min(n - 1);
		for k in &c.keys[i..j] {
			let q = cell(k.frame);
			let f = &mut m.flag[q];
			if *f == 0 {
				m.x[q] = s.x(r, l.time(k.frame));
				*f = 1 | (k.kind as u8) << 2;
			}
			*f |= (k.selected as u8) << 1;
		}
		for w in i.saturating_sub(1)..j.min(c.keys.len().saturating_sub(1)) {
			let (p, q) = (&c.keys[w], &c.keys[w + 1]);
			let (u, v) = (cell(p.frame), cell(q.frame));
			let t = if still(p, q) { &mut m.held } else { &mut m.moving };
			t[u] += 1;
			t[v] -= 1;
		}
		m
	};
	let join = |mut a: Cells, b: Cells| {
		for i in 0..n {
			if b.flag[i] != 0 {
				if a.flag[i] == 0 {
					a.x[i] = b.x[i];
				}
				a.flag[i] |= b.flag[i];
			}
			a.moving[i] += b.moving[i];
			a.held[i] += b.held[i];
		}
		a
	};
	let m = if lines.len() < 64 { lines.iter().fold(new(), add) } else { lines.par_iter().with_min_len(64).fold(new, add).reduce(new, join) };
	let mut o = Cols::default();
	let (mut moving, mut held) = (0, 0);
	let mut open: Option<(f32, bool)> = None;
	const KINDS: [KeyKind; 6] = [KeyKind::Keyframe, KeyKind::Breakdown, KeyKind::Extreme, KeyKind::Jitter, KeyKind::MovingHold, KeyKind::Generated];
	for i in 0..n {
		moving += m.moving[i];
		held += m.held[i];
		let f = m.flag[i];
		if f != 0 {
			o.cols.push(Col { x: m.x[i], sel: f & 2 != 0, kind: *KINDS.get((f >> 2) as usize).unwrap_or(&KeyKind::Keyframe) });
		}
		let on = held > 0 && moving == 0;
		match (on, open) {
			(true, None) => open = Some((x0 + i as f32, f & 2 != 0)),
			(false, Some((a, s))) => {
				o.bars.push((a.max(r.left()), x0 + i as f32, s && f & 2 != 0));
				open = None;
			}
			_ => {}
		}
	}
	if let Some((a, s)) = open {
		o.bars.push((a.max(r.left()), r.right(), s));
	}
	o
}
/// The drawings of some layers, by place on the screen. In the row of one layer a bar shows how long a drawing is held.
pub fn cels(d: &Document, l: &[Cel], s: &Scale, r: Rect) -> Cols {
	let (t0, t1) = (s.frame(r, r.left() - 6.0), s.frame(r, r.right() + 6.0));
	let mut o = Cols::default();
	for c in l {
		let Some(x) = c.layer(d) else { continue };
		let (a, b) = (c.frame(t0), c.frame(t1));
		let (i, j) = (x.frames.partition_point(|f| (f.frame as f64) < a), x.frames.partition_point(|f| f.frame as f64 <= b));
		let at = |f: i32| s.x(r, c.time(f as f64));
		let kind = |k: FrameKind| match k {
			FrameKind::Keyframe => KeyKind::Keyframe,
			FrameKind::Breakdown => KeyKind::Breakdown,
			FrameKind::Extreme => KeyKind::Extreme,
			FrameKind::Jitter => KeyKind::Jitter,
			_ => KeyKind::MovingHold,
		};
		o.cols.extend(x.frames[i..j].iter().map(|f| Col { x: at(f.frame), sel: f.selected, kind: kind(f.kind) }));
		if l.len() == 1 {
			for k in i.saturating_sub(1)..j {
				let f = &x.frames[k];
				if !f.strokes.is_empty() {
					let end = x.frames.get(k + 1).map_or(r.right(), |n| at(n.frame));
					o.bars.push((at(f.frame).max(r.left()), end.min(r.right()), f.selected));
				}
			}
		}
	}
	if l.len() > 1 { together(o, Cols::default()) } else { o }
}
/// Two rows in one.
fn together(mut a: Cols, b: Cols) -> Cols {
	a.cols.extend(b.cols);
	a.bars.extend(b.bars);
	a.cols.sort_by(|a, b| a.x.total_cmp(&b.x));
	a.cols.dedup_by(|b, a| {
		let same = (b.x - a.x).abs() < 0.6;
		a.sel |= same && b.sel;
		same
	});
	a
}
/// Colour and size of a key.
pub fn look(k: KeyKind, sel: bool) -> (Color32, f32) {
	let (c, r) = match k {
		KeyKind::Keyframe => (theme::TEXT, 4.6),
		KeyKind::Breakdown => (Color32::from_rgb(112, 178, 214), 3.8),
		KeyKind::Extreme => (Color32::from_rgb(230, 122, 142), 5.2),
		KeyKind::Jitter => (Color32::from_rgb(110, 186, 104), 3.6),
		KeyKind::MovingHold => (Color32::from_rgb(140, 140, 150), 4.2),
		KeyKind::Generated => (Color32::from_rgb(120, 104, 150), 3.4),
	};
	(if sel { if k == KeyKind::Keyframe { theme::ACTIVE } else { crate::props::blend(c, theme::ACTIVE, 0.72) } } else { c }, r)
}
/// A diamond with a dark edge and soft borders.
pub fn gem(m: &mut Mesh, c: Pos2, r: f32, k: Color32) {
	const D: [Vec2; 4] = [Vec2::new(0.0, -1.0), Vec2::new(1.0, 0.0), Vec2::new(0.0, 1.0), Vec2::new(-1.0, 0.0)];
	let b = m.vertices.len() as u32;
	let edge = theme::BG;
	for (r, k) in [(r - 0.4, k), (r + 0.7, edge), (r + 1.7, Color32::TRANSPARENT)] {
		m.vertices.extend(D.iter().map(|d| Vertex { pos: c + *d * r, uv: WHITE_UV, color: k }));
	}
	m.indices.extend([b, b + 1, b + 2, b, b + 2, b + 3]);
	for ring in 0..2 {
		for i in 0..4 {
			let (p, q) = (b + ring * 4 + i, b + ring * 4 + (i + 1) % 4);
			m.indices.extend([p, q, q + 4, p, q + 4, p + 4]);
		}
	}
}
pub fn quad(m: &mut Mesh, r: Rect, k: Color32) {
	m.add_colored_rect(r, k);
}
/// Draw the keys of one row.
pub fn draw(m: &mut Mesh, c: &Cols, y: f32, small: f32) {
	for (a, b, s) in &c.bars {
		if b > a {
			quad(m, Rect::from_min_max(Pos2::new(*a, y - 2.5), Pos2::new(*b, y + 2.5)), if *s { Color32::from_rgba_unmultiplied(89, 244, 203, 80) } else { Color32::from_white_alpha(46) });
		}
	}
	let l = &c.cols;
	let mut i = 0;
	while i < l.len() {
		// keys that touch each other become a band
		let mut j = i;
		while j + 1 < l.len() && l[j + 1].x - l[j].x < 2.6 && l[j + 1].sel == l[i].sel {
			j += 1;
		}
		let (k, r) = look(l[i].kind, l[i].sel);
		if j - i > 3 {
			quad(m, Rect::from_min_max(Pos2::new(l[i].x - 2.0, y - 4.0), Pos2::new(l[j].x + 2.0, y + 4.0)), theme::BG);
			quad(m, Rect::from_min_max(Pos2::new(l[i].x - 1.0, y - 3.0), Pos2::new(l[j].x + 1.0, y + 3.0)), crate::props::blend(k, theme::PANEL, 0.25));
		} else {
			l[i..=j].iter().for_each(|c| {
				let (k, r) = look(c.kind, c.sel);
				gem(m, Pos2::new(c.x, y), r * small, k);
			});
		}
		let _ = r;
		i = j + 1;
	}
}

/// Rows of keys with everything the mouse and the keys do to them.
pub struct Sheet {
	pub scale: Scale,
	pub scroll: f32,
	pub list: f32,
	pub filter: Filter,
	pub ch: Channels,
	/// one row for all, no list
	pub small: bool,
	fitted: Option<(i32, i32)>,
	cache: FxHashMap<u64, Cols>,
	seen: (u64, u64, u64, u64),
	band: Band,
	/// times and hovered marker, for the tests and the header
	pub body: Rect,
}
impl Sheet {
	pub fn new(small: bool) -> Sheet {
		Sheet {
			scale: Scale { left: 0.0, px: 4.0 },
			scroll: 0.0,
			list: 210.0,
			filter: Filter { cels: true, ..Filter::default() },
			ch: Channels::default(),
			small,
			fitted: None,
			cache: FxHashMap::default(),
			seen: Default::default(),
			band: Band::default(),
			body: Rect::NOTHING,
		}
	}
	/// First and last frame of the keys: of the selected ones, or of all.
	fn reach(&self, d: &Document, sel: bool) -> Option<(f64, f64)> {
		self.ch
			.lines
			.par_iter()
			.with_min_len(64)
			.filter_map(|l| {
				let k = &l.curve(d)?.keys;
				let (a, b) = if sel { (k.iter().find(|k| k.selected)?, k.iter().rev().find(|k| k.selected)?) } else { (k.first()?, k.last()?) };
				let (a, b) = (l.time(a.frame), l.time(b.frame));
				Some((a.min(b), a.max(b)))
			})
			.chain(self.ch.cels.par_iter().with_min_len(64).filter_map(|c| {
				let f = &c.layer(d)?.frames;
				let (a, b) = if sel { (f.iter().find(|k| k.selected)?, f.iter().rev().find(|k| k.selected)?) } else { (f.first()?, f.last()?) };
				Some((c.time(a.frame as f64), c.time(b.frame as f64)))
			}))
			.reduce_with(|a, b| (a.0.min(b.0), a.1.max(b.1)))
	}
	fn row_at(&self, y: f32) -> Option<usize> {
		if self.small {
			return (!self.ch.rows.is_empty() && (y - self.body.top() - 13.0).abs() < 12.0).then_some(0);
		}
		let i = (y - self.body.top() + self.scroll) / ROW;
		(i >= 0.0 && (i as usize) < self.ch.rows.len()).then_some(i as usize)
	}
	fn row_y(&self, i: usize) -> f32 {
		if self.small { self.body.top() + 13.0 } else { self.body.top() + (i as f32 + 0.5) * ROW - self.scroll }
	}
	/// Row and frame of the key under the pointer.
	fn hit(&self, d: &Document, p: Pos2) -> Option<(usize, f64, bool)> {
		let i = self.row_at(p.y)?;
		let near = 7.0 / self.scale.px;
		let t = self.scale.frame(self.body, p.x);
		let drawn = self.ch.cels[self.ch.rows[i].cels.clone()].iter().filter_map(|c| {
			let l = c.layer(d)?;
			let j = l.frames.partition_point(|k| (k.frame as f64) < c.frame(t));
			[j.checked_sub(1), Some(j)].into_iter().flatten().filter_map(|j| l.frames.get(j)).map(|k| (c.time(k.frame as f64), k.selected)).filter(|x| (x.0 - t).abs() <= near).min_by(|a, b| (a.0 - t).abs().total_cmp(&(b.0 - t).abs()))
		});
		let drawn = drawn.min_by(|a, b| (a.0 - t).abs().total_cmp(&(b.0 - t).abs()).then(b.1.cmp(&a.1)));
		self.ch.lines[self.ch.rows[i].lines.clone()]
			.par_iter()
			.with_min_len(256)
			.filter_map(|l| {
				let c = l.curve(d)?;
				let f = l.frame(t);
				let j = c.keys.partition_point(|k| k.frame < f);
				[j.checked_sub(1), Some(j)].into_iter().flatten().filter_map(|j| c.keys.get(j)).map(|k| (l.time(k.frame), k.selected)).filter(|x| (x.0 - t).abs() <= near).min_by(|a, b| (a.0 - t).abs().total_cmp(&(b.0 - t).abs()))
			})
			.reduce_with(|a, b| match (a.0 - t).abs().total_cmp(&(b.0 - t).abs()) {
				std::cmp::Ordering::Less => a,
				std::cmp::Ordering::Greater => b,
				_ => (a.0, a.1 || b.1),
			})
			.into_iter()
			.chain(drawn)
			.min_by(|a, b| (a.0 - t).abs().total_cmp(&(b.0 - t).abs()))
			.map(|x| (i, x.0, x.1))
	}
	fn marker_at(&self, cx: &Cx, p: Pos2) -> Option<String> {
		if p.y < self.body.bottom() - 17.0 {
			return None;
		}
		let l = &cx.s.doc.active_scene().markers;
		l.iter().map(|m| (m, (self.scale.x(self.body, m.frame) - p.x).abs())).filter(|x| x.1 < 9.0).min_by(|a, b| a.1.total_cmp(&b.1)).map(|x| x.0.name.clone())
	}
	/// Select drawings of these layers between two times; `set` takes the selection away from all others.
	fn pick_cels(&self, d: &Document, l: &[usize], from: f64, to: f64, mode: &str) -> Vec<Json> {
		let mut o = Vec::new();
		let run = |mut p: Json, k: &str, v: Json| { p[k] = v; json!({ "id": "frame.select", "params": p }) };
		if matches!(mode, "set" | "none") {
			let rest = (0..self.ch.cels.len()).filter(|i| self.ch.cels[*i].layer(d).is_some_and(|l| l.frames.iter().any(|f| f.selected)));
			o.extend(self.ch.layers(d, rest).into_iter().map(|p| run(p, "action", json!("none"))));
		}
		if matches!(mode, "all" | "invert") {
			o.extend(self.ch.layers(d, 0..self.ch.cels.len()).into_iter().map(|p| run(p, "action", json!(mode))));
		}
		if matches!(mode, "set" | "add" | "remove" | "toggle") {
			for i in l {
				let c = &self.ch.cels[*i];
				let (a, b) = ((c.frame(from) - 1e-6).ceil() as i32, (c.frame(to) + 1e-6).floor() as i32);
				let Some(x) = c.layer(d) else { continue };
				let there: Vec<bool> = x.frames.iter().filter(|f| (a..=b).contains(&f.frame)).map(|f| f.selected).collect();
				if there.is_empty() {
					continue;
				}
				let how = match mode { "remove" => "remove", "toggle" if there.iter().all(|s| *s) => "remove", _ => "add" };
				o.extend(self.ch.layers(d, std::iter::once(*i)).into_iter().map(|p| json!({ "id": "frame.select", "params": { "object": p["object"], "layers": p["layers"], "action": how, "range": [a, b] } })));
			}
		}
		o
	}
	/// Select keys and drawings in one step.
	fn choose(&self, cx: &mut Cx, keys: Option<Json>, mut l: Vec<Json>) {
		if let Some(k) = keys {
			if l.is_empty() {
				cx.run("anim.select_keys", k);
				return;
			}
			l.insert(0, json!({ "id": "anim.select_keys", "params": k }));
		}
		if !l.is_empty() {
			cx.batch(tr("Select Keys"), l);
		}
	}
	/// Deselect everything, if there is anything to deselect.
	fn nothing(&self, d: &Document) -> Option<Json> {
		(!self.ch.lines.is_empty()).then(|| {
			let mut n = self.ch.pick(d, 0..self.ch.lines.len());
			n["mode"] = json!("none");
			n
		})
	}
	fn select(&self, cx: &mut Cx, r: &Region, mode: &str) {
		let d = &cx.s.doc;
		let b = r.bounds();
		let drawn = {
			let l: Vec<usize> = (0..self.ch.rows.len()).filter(|i| (b.top()..=b.bottom()).contains(&self.row_y(*i))).flat_map(|i| self.ch.rows[i].cels.clone()).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
			match r {
				Region::Box(_) => self.pick_cels(d, &l, self.scale.frame(self.body, b.left()), self.scale.frame(self.body, b.right()), mode),
				_ => {
					let mut o = Vec::new();
					for i in (0..self.ch.rows.len()).filter(|i| self.ch.rows[*i].level == Level::Cel) {
						let c = &self.ch.cels[self.ch.rows[i].cels.start];
						let y = self.row_y(i);
						let hit: Vec<f64> = c.layer(d).into_iter().flat_map(|l| &l.frames).map(|f| c.time(f.frame as f64)).filter(|t| r.has(Pos2::new(self.scale.x(self.body, *t), y))).collect();
						for t in hit {
							o.extend(self.pick_cels(d, &[self.ch.rows[i].cels.start], t, t, mode));
						}
					}
					o
				}
			}
		};
		let mut p = match r {
			Region::Box(_) => {
				// rows whose middle is inside; one command does it
				let l: Vec<usize> = (0..self.ch.rows.len()).filter(|i| (b.top()..=b.bottom()).contains(&self.row_y(*i))).collect();
				if l.is_empty() {
					json!({})
				} else {
					let all = l.iter().any(|i| self.ch.rows[*i].lines.len() == self.ch.lines.len());
					let mut p = if all {
						self.ch.pick(d, 0..self.ch.lines.len())
					} else {
						let mut lines: Vec<usize> = l.iter().flat_map(|i| self.ch.rows[*i].lines.clone()).collect();
						lines.sort_unstable();
						lines.dedup();
						json!({ "paths": lines.into_iter().map(|i| self.ch.path(d, i)).collect::<Vec<_>>() })
					};
					p["from"] = json!(self.scale.frame(self.body, b.left()));
					p["to"] = json!(self.scale.frame(self.body, b.right()));
					p
				}
			}
			_ => {
				let mut o: BTreeMap<String, Vec<f64>> = BTreeMap::new();
				for i in 0..self.ch.rows.len() {
					let y = self.row_y(i);
					if y < b.top() || y > b.bottom() {
						continue;
					}
					for n in self.ch.rows[i].lines.clone() {
						let l = &self.ch.lines[n];
						let Some(c) = l.curve(d) else { continue };
						let f: Vec<f64> = c.keys.iter().map(|k| l.time(k.frame)).filter(|t| r.has(Pos2::new(self.scale.x(self.body, *t), y))).collect();
						if !f.is_empty() {
							o.entry(self.ch.path(d, n)).or_default().extend(f);
						}
					}
				}
				if o.is_empty() { json!({}) } else { json!({ "points": o }) }
			}
		};
		if p.as_object().is_some_and(|p| p.is_empty()) || mode == "set" && p.get("from").is_some() && !self.any_in(d, &p) {
			// no curve there
			let n = if mode == "set" { self.nothing(d) } else { None };
			return self.choose(cx, n, drawn);
		}
		p["mode"] = json!(mode);
		let there = self.any_in(d, &p) || p.get("points").is_some();
		self.choose(cx, there.then_some(p), drawn);
	}
	/// Is there a key between these frames?
	fn any_in(&self, d: &Document, p: &Json) -> bool {
		let (Some(a), Some(b)) = (p["from"].as_f64(), p["to"].as_f64()) else { return false };
		let names: Option<rustc_hash::FxHashSet<&str>> = p["paths"].as_array().map(|l| l.iter().filter_map(|x| x.as_str()).collect());
		self.ch.lines.iter().enumerate().any(|(i, l)| {
			let Some(c) = l.curve(d) else { return false };
			let (x, y) = (l.frame(a).min(l.frame(b)), l.frame(a).max(l.frame(b)));
			c.keys.partition_point(|k| k.frame <= y) > c.keys.partition_point(|k| k.frame < x) && names.as_ref().is_none_or(|n| n.contains(self.ch.path(d, i).as_str()))
		})
	}
	/// What the commands of the dope sheet work on.
	fn scope(ch: &Channels, only: bool) -> impl Fn(&mut Cx, &r3d_core::Command) -> Json + '_ {
		move |cx, c| {
			let d = &cx.s.doc;
			match c.id {
				"anim.insert_key" => json!({ "paths": ch.chosen(d).into_iter().map(|i| ch.path(d, i)).collect::<Vec<_>>() }),
				"anim.set_curve" | "anim.set_extrapolation" | "anim.add_modifier" | "anim.remove_modifier" | "anim.delete_curves" | "anim.bake_curves" | "anim.samples_to_keys" | "anim.euler_filter" => ch.curves(d),
				"anim.select_keys" => {
					let mut p = ch.pick(d, 0..ch.lines.len());
					p["mode"] = json!("all");
					p
				}
				"anim.retime" | "anim.jump_key" => json!({}),
				i if i.starts_with("frame.") => match ch.held(d).into_iter().next() {
					Some(p) if has(c, "which") => p,
					_ => json!({}),
				},
				_ if has(c, "actions") && has(c, "selected") && !only => ch.selected_keys(d),
				_ => json!({}),
			}
		}
	}
	/// Commands about keys when drawings are selected: they do the same to the drawings.
	fn own(ch: &Channels, g: &Ground, cx: &mut Cx, c: &r3d_core::Command) -> bool {
		let d = &cx.s.doc;
		if c.id == "anim.paste_keys" && ch.lines.is_empty() && !ch.cels.is_empty() {
			cx.run("frame.paste", json!({}));
			return true;
		}
		let held = ch.held(d);
		let to = match c.id {
			"anim.move_keys" | "anim.duplicate_keys" => ("frame.move", "by"),
			"anim.scale_keys" => ("frame.scale", "time"),
			"anim.delete_keys" => ("frame.delete", ""),
			"anim.copy_keys" => ("frame.copy", ""),
			_ => return false,
		};
		if held.is_empty() {
			return false;
		}
		let curves = ch.lines.iter().any(|l| l.curve(d).is_some_and(|c| c.keys.iter().any(|k| k.selected)));
		let mut l: Vec<(&'static str, Json, &'static str)> = held.into_iter().map(|mut p| {
			if c.id == "anim.duplicate_keys" {
				p["copy"] = json!(true);
			}
			(to.0, p, to.1)
		}).collect();
		if to.1.is_empty() {
			let mut l: Vec<Json> = l.into_iter().map(|x| json!({ "id": x.0, "params": x.1 })).collect();
			if curves {
				l.push(json!({ "id": c.id, "params": ch.selected_keys(d) }));
			}
			cx.batch(tr_in("command", c.label), l);
			return true;
		}
		let b = if curves {
			Begin { also: l, ..Begin::new(c.id, ch.selected_keys(d)) }
		} else {
			let (id, p, k) = l.remove(0);
			Begin { edge: if k == "by" { vec![("by", 0.0, 1.0)] } else { Vec::new() }, also: l, ..Begin::new(id, p) }
		};
		let pivot = (g.pivot)(&cx.s.doc);
		Flat::start(cx, g.owner, &g.plane, g.at, Begin { pivot, ..b });
		true
	}
	/// Keys that need no pointer over the rows.
	fn keys(&mut self, cx: &mut Cx, over_markers: bool) {
		let all = |s: &Sheet, cx: &Cx| s.ch.pick(&cx.s.doc, 0..s.ch.lines.len());
		let some = !self.ch.lines.is_empty();
		if cx.press("Home") {
			self.frame(cx, false);
		}
		if cx.press("Numpad.") || cx.press(".") {
			self.frame(cx, true);
		}
		if cx.press("Numpad0") || cx.press("0") {
			let w = self.body.width() as f64 / self.scale.px;
			self.scale.left = cx.time() - w * 0.5;
		}
		if cx.press("B") {
			self.band.box_next();
		}
		if cx.press("C") {
			self.band.circle();
		}
		if cx.press("P") {
			self.band.span_next();
		}
		if cx.press("Alt+P") {
			cx.run("prop.set", json!({ "path": "scene/use_preview_range", "value": false }));
		}
		if cx.press("Ctrl+Tab") {
			cx.show_editor = Some("graph");
		}
		if over_markers && !cx.s.doc.active_scene().markers.is_empty() {
			if cx.press("A") {
				cx.run("marker.set", json!({ "names": ["*"], "select": true }));
			}
			if cx.press("Alt+A") {
				cx.run("marker.set", json!({ "names": ["*"], "select": false }));
			}
			if (cx.press("X") || cx.press("Delete")) && cx.s.doc.active_scene().markers.iter().any(|m| m.selected) {
				cx.run("marker.delete", json!({}));
			}
			return;
		}
		if !self.ch.cels.is_empty() {
			for (k, m, a, b) in [("A", "all", 0.0, 0.0), ("Alt+A", "none", 0.0, 0.0), ("Ctrl+I", "invert", 0.0, 0.0), ("[", "set", -1e6, cx.time()), ("]", "set", cx.time(), 1e6)] {
				if cx.press(k) {
					let l: Vec<usize> = (0..self.ch.cels.len()).collect();
					let drawn = self.pick_cels(&cx.s.doc, &l, a, b, m);
					let mut p = some.then(|| all(self, cx));
					if let Some(p) = &mut p {
						p["mode"] = json!(m);
						if m == "set" {
							(p["from"], p["to"]) = (json!(a), json!(b));
						}
					}
					self.choose(cx, p, drawn);
				}
			}
		}
		if !some {
			return;
		}
		let t = cx.time();
		for (k, v) in [("A", json!({ "mode": "all" })), ("Alt+A", json!({ "mode": "none" })), ("Ctrl+I", json!({ "mode": "invert" })), ("[", json!({ "mode": "set", "to": t })), ("]", json!({ "mode": "set", "from": t })), ("Numpad+", json!({ "more": 1 })), ("Numpad-", json!({ "more": -1 }))] {
			if cx.press(k) {
				let mut p = all(self, cx);
				Cx::map(&v).into_iter().for_each(|(k, v)| p[k] = v);
				cx.run("anim.select_keys", p);
			}
		}
		if cx.press("K") {
			// every key at the frames of the selected ones
			let d = &cx.s.doc;
			let mut f: Vec<i64> = self.ch.lines.par_iter().flat_map_iter(|l| l.curve(d).into_iter().flat_map(move |c| c.keys.iter().filter(|k| k.selected).map(move |k| (l.time(k.frame) * 1000.0).round() as i64))).collect();
			f.par_sort_unstable();
			f.dedup();
			let p: Vec<Json> = f
				.into_iter()
				.map(|f| {
					let mut p = all(self, cx);
					(p["from"], p["to"], p["mode"]) = (json!(f as f64 / 1000.0 - 0.001), json!(f as f64 / 1000.0 + 0.001), json!("add"));
					json!({ "id": "anim.select_keys", "params": p })
				})
				.collect();
			if !p.is_empty() {
				cx.batch(tr("Select Columns"), p);
			}
		}
	}
	fn frame(&mut self, cx: &Cx, sel: bool) {
		let (a, b) = cx.range();
		let r = self.reach(&cx.s.doc, sel).or_else(|| (!sel).then_some((a as f64, b as f64)));
		if let Some((x, y)) = r {
			let (x, y) = if y - x < 1e-6 { (x - 10.0, y + 10.0) } else { (x, y) };
			self.scale.fit(self.body, x, y);
		}
	}

	pub fn ui(&mut self, cx: &mut Cx, ui: &mut Ui) {
		let owner = ui.scope_id().with("sheet");
		let rect = ui.available_rect_before_wrap();
		if rect.height() < 12.0 || rect.width() < 40.0 {
			return;
		}
		let left = if self.small { 0.0 } else { self.list.min(rect.width() * 0.7) };
		let ruler = Rect::from_min_max(Pos2::new(rect.left() + left, rect.top()), Pos2::new(rect.right(), rect.top() + 19.0));
		let body = Rect::from_min_max(ruler.left_bottom(), rect.max);
		let list = Rect::from_min_max(Pos2::new(rect.left(), ruler.bottom()), Pos2::new(body.left(), rect.bottom()));
		self.body = body;
		let range = cx.range();
		if self.fitted.is_none() || self.small && self.fitted != Some(range) {
			self.fitted = Some(range);
			self.scale.fit(body, range.0 as f64, range.1 as f64);
		}
		let plane = Plane::flat(self.scale, body);
		cx.planes.push((if self.small { "timeline" } else { "dopesheet" }, Plane { row: ROW, ..plane }));
		let mine = flat::update(cx, ui.ctx(), owner, &plane);
		let filter = Filter { no_summary: false, ..self.filter.clone() };
		self.ch.update(cx, &filter);

		// ---- the mouse
		let resp = ui.interact(body.union(ruler), ui.scope_id().with("time"), Sense::click_and_drag());
		let at = ui.input(|i| i.pointer.latest_pos()).unwrap_or(body.center());
		let start = ui.input(|i| i.pointer.press_origin()).unwrap_or(at);
		let m = ui.input(|i| i.modifiers);
		let content = self.ch.rows.len() as f32 * ROW + 40.0;
		if !self.band.is_circle() && !cx.busy() {
			self.scale.navigate(ui, &resp);
			if resp.dragged_by(PointerButton::Middle) || resp.contains_pointer() && m.shift {
				let w = ui.input(|i| i.smooth_scroll_delta());
				self.scroll -= if resp.dragged_by(PointerButton::Middle) { resp.drag_delta().y } else { w.y + w.x };
			}
			if !self.small && ui.rect_contains_pointer(list) {
				self.scroll -= ui.input(|i| i.smooth_scroll_delta().y);
			}
		}
		let over_markers = resp.contains_pointer() && at.y > body.bottom() - 17.0;
		let free = !mine && !cx.busy() && cx.choices.is_none();
		let now = cx.time();
		let g = Ground { owner, plane: Plane::flat(self.scale, body), at, pivot: &|_| [now, 0.0], normalized: false, scope: &|_, _| json!({}), own: &|_, _| false };
		if free && (resp.contains_pointer() || ui.rect_contains_pointer(list)) && !ui.text_edit_focused() {
			self.keys(cx, over_markers);
			if over_markers && !cx.s.doc.active_scene().markers.is_empty() {
				for (k, p) in [("G", json!({})), ("Shift+D", json!({ "copy": true }))] {
					if cx.press(k) {
						Flat::start(cx, owner, &g.plane, at, Begin::new("marker.set", p));
					}
				}
			}
		}
		{
			let scope = Self::scope(&self.ch, !self.filter.all && self.filter.query.is_empty() && self.filter.mode == Mode::All);
			let keys = free && !cx.busy() && (resp.contains_pointer() || ui.rect_contains_pointer(list)) && !ui.text_edit_focused();
			let own = |cx: &mut Cx, c: &r3d_core::Command| Self::own(&self.ch, &g, cx, c);
			flat::asked(cx, &Ground { scope: &scope, own: &own, ..g }, if self.small { &["timeline", "dope"] } else { &["dope"] }, keys);
		}
		if free {
			self.mouse(cx, ui, &resp, owner, ruler, at, start, m);
		}
		self.ch.update(cx, &filter);
		self.paint(cx, ui, ruler, body, range);
		if let Some(t) = cx.flat.as_ref().filter(|t| t.owner == owner)
			&& let Some([a, b]) = t.rope(&Plane::flat(self.scale, body))
		{
			ui.painter_at(body).extend(Shape::dashed_line(&[a, b], Stroke::new(1.0, Color32::from_white_alpha(170)), 5.0, 4.0));
		}
		if !self.small {
			self.ch.ui(cx, ui, list, self.scroll, false);
			ui.painter().rect_filled(Rect::from_min_max(rect.min, Pos2::new(body.left(), ruler.bottom())), 0.0, theme::HEADER);
			let n = self.ch.lines.len() + self.ch.cels.len();
			ui.painter().text(Pos2::new(rect.left() + 6.0, ruler.center().y), Align2::LEFT_CENTER, format!("{}: {}", tr("Channels"), super::view3d::thousands(n)), FontId::proportional(10.5), theme::DIM);
			splitter(ui, Rect::from_min_max(Pos2::new(body.left() - 3.0, rect.top()), Pos2::new(body.left() + 3.0, rect.bottom())), &mut self.list);
			scroll_bar(ui, body, &mut self.scroll, content);
		}
	}
	#[allow(clippy::too_many_arguments)]
	fn mouse(&mut self, cx: &mut Cx, ui: &Ui, resp: &egui::Response, owner: egui::Id, ruler: Rect, at: Pos2, start: Pos2, m: egui::Modifiers) {
		match self.band.mouse(cx, ui, resp) {
			Some(Caught::Region(r, mode)) => return self.select(cx, &r, mode),
			Some(Caught::Span(a, b)) => return flat::preview(cx, self.scale.frame(self.body, a), self.scale.frame(self.body, b)),
			Some(Caught::Busy) => return,
			None => {}
		}
		let cursor = m.shift && !m.command && (resp.dragged_by(PointerButton::Secondary) || resp.clicked_by(PointerButton::Secondary));
		if ruler.contains(start) && (resp.is_pointer_button_down_on() || resp.clicked() || resp.dragged()) || cursor {
			timeline::scrub(cx, ui, resp, &self.scale, cursor);
			return;
		}
		if resp.drag_started_by(PointerButton::Primary) {
			let plane = Plane::flat(self.scale, self.body);
			if let Some(n) = self.marker_at(cx, start) {
				if !cx.s.doc.active_scene().markers.iter().any(|m| m.name == n && m.selected) {
					self.pick_marker(cx, &n, m.shift);
				}
				Flat::start(cx, owner, &plane, start, Begin::new("marker.set", json!({})).held());
			} else if let Some((row, f, sel)) = self.hit(&cx.s.doc, start) {
				if !sel {
					self.pick_key(cx, row, f, if m.shift { "add" } else { "set" });
				}
				let g = Ground { owner, plane, at: start, pivot: &|_| [0.0; 2], normalized: false, scope: &|_, _| json!({}), own: &|_, _| false };
				let reg = cx.s.reg.clone();
				if reg.get("anim.move_keys").is_some_and(|c| Self::own(&self.ch, &g, cx, c)) {
					cx.flat.iter_mut().for_each(|t| t.hold = true);
				} else {
					let p = self.ch.selected_keys(&cx.s.doc);
					Flat::start(cx, owner, &plane, start, Begin::new("anim.move_keys", p).held());
				}
			} else {
				self.band.begin(start);
			}
			return;
		}
		if resp.double_clicked()
			&& let Some(n) = self.marker_at(cx, at)
		{
			cx.ask = Some(crate::cx::Ask { id: "marker.set", params: json!({ "names": [n], "rename": n }) });
			return;
		}
		if resp.clicked() {
			if let Some(n) = self.marker_at(cx, at) {
				self.pick_marker(cx, &n, m.shift);
			} else if let Some((row, f, _)) = self.hit(&cx.s.doc, at) {
				self.pick_key(cx, row, f, if m.shift { "toggle" } else { "set" });
			} else if !m.shift {
				let (n, l) = (self.nothing(&cx.s.doc), self.pick_cels(&cx.s.doc, &[], 0.0, 0.0, "none"));
				self.choose(cx, n, l);
			}
		}
		if !m.shift && !m.command && !cx.muted {
			let marks = at.y > self.body.bottom() - 17.0;
			cx.area = Some(owner);
			resp.right_menu(|ui| {
				ScrollArea::vertical().max_height(560.0).show(ui, |ui| menus::menu(cx, ui, if marks { "Marker" } else { "Key" }));
			});
			cx.area = None;
		}
	}
	fn pick_key(&self, cx: &mut Cx, row: usize, f: f64, mode: &str) {
		let r = &self.ch.rows[row];
		let l: Vec<usize> = r.cels.clone().collect();
		let drawn = self.pick_cels(&cx.s.doc, &l, f - 1e-3, f + 1e-3, mode);
		if r.lines.is_empty() {
			let n = if mode == "set" { self.nothing(&cx.s.doc) } else { None };
			return self.choose(cx, n, drawn);
		}
		let mut p = self.ch.pick(&cx.s.doc, r.lines.clone());
		(p["from"], p["to"], p["mode"]) = (json!(f - 1e-3), json!(f + 1e-3), json!(mode));
		self.choose(cx, Some(p), drawn);
	}
	fn pick_marker(&self, cx: &mut Cx, n: &str, more: bool) {
		let on = cx.s.doc.active_scene().markers.iter().any(|m| m.name == n && m.selected);
		if more {
			cx.run("marker.set", json!({ "names": [n], "select": !on }));
		} else {
			cx.batch(tr("Select Marker"), vec![json!({ "id": "marker.set", "params": { "names": ["*"], "select": false } }), json!({ "id": "marker.set", "params": { "names": [n], "select": true } })]);
		}
	}

	fn paint(&mut self, cx: &mut Cx, ui: &Ui, ruler: Rect, body: Rect, range: (i32, i32)) {
		let p = ui.painter_at(body);
		p.rect_filled(body, 0.0, theme::WELL);
		let first = if self.small { 0 } else { (self.scroll / ROW).floor().max(0.0) as usize };
		let last = if self.small { self.ch.rows.len().min(1) } else { (((self.scroll + body.height()) / ROW).ceil() as usize).min(self.ch.rows.len()) };
		let d = &cx.s.doc;
		if !self.small {
			for i in first..last {
				let w = &self.ch.rows[i];
				let y = self.row_y(i) - ROW * 0.5;
				let sel = w.level == Level::Curve && self.ch.lines[w.lines.start].curve(d).is_some_and(|c| c.selected);
				let k = match w.level {
					Level::Summary => Color32::from_rgb(27, 32, 38),
					Level::Block => Color32::from_rgb(23, 30, 37),
					Level::Group => Color32::from_rgb(20, 24, 28),
					Level::Curve if sel => Color32::from_rgb(17, 41, 37),
					Level::Curve | Level::Cel => theme::PANEL,
				};
				p.rect_filled(Rect::from_min_size(Pos2::new(body.left(), y + 0.5), Vec2::new(body.width(), ROW - 1.0)), 0.0, k);
			}
		}
		self.scale.ruler(ui, ruler, body, range);
		super::physics::strip(cx, ui, ruler, |f| self.scale.x(ruler, f));
		// ---- the keys: counted once, drawn from memory until something changes
		let seen = (self.ch.stamp(), self.scale.left.to_bits(), self.scale.px.to_bits(), (body.width().to_bits() as u64) << 32 | body.left().to_bits() as u64);
		if self.seen != seen {
			self.seen = seen;
			self.cache.clear();
		}
		let new: Vec<usize> = (first..last).filter(|i| !self.cache.contains_key(&self.ch.rows[*i].key)).collect();
		let made: Vec<(u64, Cols)> = new.par_iter().map(|i| { let w = &self.ch.rows[*i]; 
				let l = &self.ch.cels[w.cels.clone()];
				let c = if w.lines.is_empty() { Cols::default() } else { columns(d, &self.ch.lines[w.lines.clone()], &self.scale, body) };
				(w.key, if l.is_empty() { c } else if w.lines.is_empty() { cels(d, l, &self.scale, body) } else { together(c, cels(d, l, &self.scale, body)) })
			}).collect();
		self.cache.extend(made);
		let mut mesh = Mesh::default();
		for i in first..last {
			if let Some(c) = self.cache.get(&self.ch.rows[i].key) {
				draw(&mut mesh, c, self.row_y(i), if self.small { 1.1 } else { 1.0 });
			}
		}
		p.add(Shape::mesh(mesh));
		if self.ch.lines.is_empty() && self.ch.cels.is_empty() && !self.small {
			let t = if self.filter.mode == Mode::Cels { "Select a drawing: its layers and drawings are shown here" } else if self.filter.mode == Mode::Shapes { "No shape key is animated. Set the value of a shape key and press I over its field" } else if cx.s.doc.animated().is_empty() { "Nothing is animated yet. Press I in the 3D view, or over any field, to set a keyframe" } else { "No keys on what is selected. Turn off the arrow button to see everything" };
			hint(&p, body, tr(t));
		}
		markers(cx, &p, body, &self.scale);
		self.scale.playhead(ui, ruler, body, cx.time());
		self.band.draw(ui, body);
	}
}
/// A line of advice in an empty editor.
pub fn hint(p: &egui::Painter, r: Rect, t: &str) {
	let g = p.layout(t.into(), FontId::proportional(12.5), theme::DIM, (r.width() - 24.0).clamp(60.0, 420.0));
	let at = Rect::from_center_size(r.center(), g.size());
	p.rect(at.expand2(Vec2::new(14.0, 9.0)), theme::ROUND_CARD, theme::PANEL, Stroke::new(1.0, theme::LINE), egui::StrokeKind::Outside);
	p.galley(at.min, g, theme::DIM);
}
/// A border that can be moved.
pub fn splitter(ui: &Ui, r: Rect, w: &mut f32) {
	let s = ui.interact(r, ui.scope_id().with("split"), Sense::drag()).on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
	if s.dragged() {
		*w = (*w + s.drag_delta().x).clamp(80.0, 700.0);
	}
	if s.hovered() || s.dragged() {
		ui.painter().vline(r.center().x, r.y_range(), Stroke::new(2.0, theme::ACCENT));
	}
}
/// Markers along the bottom.
pub fn markers(cx: &Cx, p: &egui::Painter, body: Rect, s: &Scale) {
	let l = &cx.s.doc.active_scene().markers;
	if l.is_empty() {
		return;
	}
	p.rect_filled(Rect::from_min_max(Pos2::new(body.left(), body.bottom() - 17.0), body.max), 0.0, Color32::from_black_alpha(90));
	for m in l {
		let x = s.x(body, m.frame);
		if x < body.left() - 200.0 || x > body.right() + 10.0 {
			continue;
		}
		let c = if m.selected { Color32::WHITE } else { theme::DIM };
		p.vline(x, body.y_range(), Stroke::new(1.0, Color32::from_white_alpha(if m.selected { 60 } else { 26 })));
		p.add(Shape::convex_polygon(vec![Pos2::new(x, body.bottom() - 14.0), Pos2::new(x + 4.5, body.bottom() - 5.0), Pos2::new(x - 4.5, body.bottom() - 5.0)], c, Stroke::NONE));
		let t = match cx.s.doc.objects.get(m.camera) {
			Some(o) => format!("{} {} {}", m.name, icon::VIDEO_CAMERA, o.name),
			None => m.name.clone(),
		};
		p.text(Pos2::new(x + 7.0, body.bottom() - 9.0), Align2::LEFT_CENTER, t, FontId::proportional(10.5), c);
	}
}

/// Header button that keeps on and off.
pub fn toggle(ui: &mut Ui, on: &mut bool, i: &str, tip: &str) -> bool {
	crate::widgets::flip(ui, on, i).on_hover_text(tr(tip)).clicked()
}
/// Menus of an editor that runs commands its own way.
pub fn menu_bar(cx: &mut Cx, ui: &mut Ui, owner: egui::Id, l: &[(&str, &str)]) {
	cx.area = Some(owner);
	for (path, title) in l {
		if menus::exists(cx, path) {
			crate::widgets::menu(ui, tr(title), |ui| ScrollArea::vertical().max_height(560.0).show(ui, |ui| menus::menu(cx, ui, path)));
		}
	}
	cx.area = None;
}
pub fn header(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
	crate::widgets::bar(ui, add);
}
/// Search field and the switches of the channel list.
pub fn filters(cx: &mut Cx, ui: &mut Ui, f: &mut Filter) {
	let mut only = !f.all;
	if toggle(ui, &mut only, icon::CURSOR, "Only what is selected") {
		f.all = !only;
	}
	crate::widgets::search(ui, &mut f.query, 120.0);
	if !f.query.is_empty() && crate::widgets::icon_button(ui, icon::X, false).clicked() {
		f.query.clear();
	}
	let mut on = cx.prefs.snap_frames;
	if toggle(ui, &mut on, icon::MAGNET, "Snap to whole frames (hold Ctrl to invert)") {
		cx.prefs.snap_frames = on;
	}
}
/// The action of a datablock: choose, new, copy, put away. `w` is the room for all of it.
pub fn action_field(cx: &mut Cx, ui: &mut Ui, of: DataRef, w: f32) {
	let now = cx.s.doc.anim(of).map(|a| a.action).unwrap_or_default();
	let path = cx.s.doc.path_of(of);
	let v = if cx.s.doc.actions.get(now).is_some() { Value::Ref(now.into()) } else { Value::None };
	let (r, n) = crate::props::reference(cx, ui, "action", DataKind::Action, &v, (w - 30.0).max(60.0));
	let name = cx.s.doc.actions.get(now).map_or("", |a| a.name.as_str());
	r.on_hover_text(format!("{name}\n{}", tr("The action that is played")).trim_start().to_string());
	match n {
		Some(Value::Str(n)) => {
			cx.run("action.assign", json!({ "action": n, "paths": [path] }));
		}
		Some(_) => {
			cx.run("action.unlink", json!({ "path": path }));
		}
		None => {}
	}
	if v == Value::None {
		if crate::widgets::icon_button(ui, icon::PLUS, false).on_hover_text(tr("New Action")).clicked() {
			cx.run("action.new", json!({ "path": path }));
		}
		return;
	}
	crate::widgets::dots(ui, |ui| {
		for (i, t, id, p) in [
			(icon::PLUS, "New Action", "action.new", json!({ "path": path })),
			(icon::COPY, "Duplicate Action", "action.duplicate", json!({ "path": path })),
			(icon::ARROW_LINE_DOWN, "Push Down Action", "action.push_down", json!({ "path": path })),
			(icon::SNOWFLAKE, "Stash Action", "action.push_down", json!({ "path": path, "stash": true })),
		] {
			if ui.button(format!("{i}  {}", tr(t))).clicked() {
				cx.run(id, p);
				ui.close();
			}
		}
	});
}

pub struct DopeSheet {
	sheet: Sheet,
}
impl Default for DopeSheet {
	fn default() -> Self {
		DopeSheet { sheet: Sheet::new(false) }
	}
}
impl Editor for DopeSheet {
	fn ui(&mut self, cx: &mut Cx, ui: &mut Ui) {
		let owner = ui.scope_id().with("sheet");
		let drawings = !self.sheet.ch.cels.is_empty();
		header(ui, |ui| {
			let f = &mut self.sheet.filter;
			let names = [(Mode::All, "All Keys"), (Mode::Action, "One Action"), (Mode::Shapes, "Shape Keys"), (Mode::Cels, "Drawings")];
			crate::widgets::combo("mode").width(116.0).selected_text(tr(names.iter().find(|n| n.0 == f.mode).unwrap().1)).show_ui(ui, |ui| {
				for (m, n) in names {
					ui.selectable_value(&mut f.mode, m, tr(n));
				}
			});
			menu_bar(cx, ui, owner, &[("Key/Select", "Select"), ("Marker", "Marker"), ("Channel", "Channel"), ("Key", "Key")]);
			if drawings {
				menu_bar(cx, ui, owner, &[("Frame", "Frame")]);
			}
			ui.separator();
			filters(cx, ui, f);
			if f.mode == Mode::Action
				&& let Some(a) = cx.active()
			{
				ui.separator();
				action_field(cx, ui, a.into(), 150.0);
			}
		});
		self.sheet.ui(cx, ui);
	}
	fn save(&self) -> Json {
		json!({ "list": self.sheet.list, "all": self.sheet.filter.all, "mode": self.sheet.filter.mode as u8 })
	}
	fn load(&mut self, j: &Json) {
		self.sheet.list = j["list"].as_f64().map_or(self.sheet.list, |v| v as f32);
		self.sheet.filter.all = j["all"].as_bool().unwrap_or(false);
		self.sheet.filter.mode = match j["mode"].as_u64() { Some(1) => Mode::Action, Some(2) => Mode::Shapes, Some(3) => Mode::Cels, _ => Mode::All };
	}
}
