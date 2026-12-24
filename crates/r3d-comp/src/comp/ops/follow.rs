//! What a film's own movement does to a picture: held still, or handed on to whatever is to move with it. The way of the
//! points is found by `comp.track` and kept in the node.
use super::super::commands::Desk;
use super::super::kinds::{Kind, passes_with};
use super::super::nodes::{EDGES, SAMPLING, image, num, out, pick, relative};
use super::super::run::Exec;
use super::super::track::{Grey, Levels, Point, corners, similarity};
use super::super::{Fmt, Inputs, Plate, Want};
use super::input::{lay, sampling};
use anyhow::{Context, Result, bail};
use glam::{DMat2, DMat3, DVec2, Vec2};
use r3d_core::defs::{Def, DefKind, PropDef, SocketDef as S, SocketKind as K};
use r3d_core::{Node, PropMap, Registry, Session, Value, defs};
use r3d_nodes::commands::edit;
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value as Json, json};
use std::collections::BTreeMap;

const KIND: &str = "motion_track";
/// These are long lists that only the command writes.
const NEVER: &str = "fill=hidden";
/// Points of every frame: shares of the frame, y up; None where one is not seen.
type Marks = BTreeMap<i64, Vec<Option<DVec2>>>;

fn points(v: &Value) -> Vec<Option<DVec2>> {
	let Value::List(l) = v else { return Vec::new() };
	l.iter().map(|p| (!matches!(p, Value::None | Value::Bool(_))).then(|| p.vec2().as_dvec2())).collect()
}
fn marks(p: &PropMap) -> Marks {
	let Some(Value::List(l)) = p.get("marks") else { return Marks::new() };
	l.iter()
		.filter_map(|r| {
			let Value::List(r) = r else { return None };
			Some((r.first()?.as_f64()?.round() as i64, points(&Value::List(r[1..].to_vec()))))
		})
		.collect()
}
/// The points at any time, between two frames too; before the first and after the last they stand still.
fn at(m: &Marks, t: f64) -> Vec<Option<DVec2>> {
	let (a, b) = (m.range(..=t.floor() as i64).next_back(), m.range(t.floor() as i64 + 1..).next());
	match (a, b) {
		(Some(a), Some(b)) => {
			let k = (t - *a.0 as f64) / (b.0 - a.0) as f64;
			if k < 1e-6 { a.1.clone() } else { a.1.iter().zip(b.1).map(|(a, b)| Some(a.as_ref()?.lerp(*b.as_ref()?, k))).collect() }
		}
		(Some(x), None) | (None, Some(x)) => x.1.clone(),
		_ => Vec::new(),
	}
}
/// What happened since the frame the points were set in, as a map of the frame onto itself: pixels, y down.
struct Way {
	rows: BTreeMap<i64, [f64; 4]>,
	size: DVec2,
}
impl Way {
	/// `from`: where the points were in the beginning, if it is not said by the marks; `keep`: turn and scale count, too.
	fn new(m: &Marks, from: Vec<Option<DVec2>>, start: i64, size: DVec2, keep: (bool, bool)) -> Way {
		let px = |p: DVec2| DVec2::new(p.x, 1.0 - p.y) * size;
		let first = if from.is_empty() { at(m, start as f64) } else { from };
		let rows = m
			.iter()
			.map(|(f, l)| {
				let (a, b): (Vec<DVec2>, Vec<DVec2>) = first.iter().zip(l).filter_map(|(a, b)| Some((px((*a)?), px((*b)?)))).unzip();
				let k = if a.is_empty() { DMat3::IDENTITY } else { similarity(&a, &b) };
				let (turn, grow) = (k.x_axis.y.atan2(k.x_axis.x), k.x_axis.truncate().length().max(1e-6).ln());
				let (turn, grow) = (if keep.0 { turn } else { 0.0 }, if keep.1 { grow } else { 0.0 });
				// what is left out turns and grows round the points, so they stay in place in the mean
				let mid = a.iter().sum::<DVec2>() / a.len().max(1) as f64;
				let s = k.transform_point2(mid) - mid - (DMat2::from_angle(turn) * grow.exp() - DMat2::IDENTITY) * (mid - size * 0.5);
				(*f, [s.x, s.y, turn, grow])
			})
			.collect();
		let mut p = Way { rows, size };
		// a turn goes on, it does not jump round
		let mut last = 0.0;
		for v in p.rows.values_mut() {
			v[2] += ((last - v[2]) / std::f64::consts::TAU).round() * std::f64::consts::TAU;
			last = v[2];
		}
		p
	}
	fn at(&self, t: f64) -> [f64; 4] {
		let (a, b) = (self.rows.range(..=t.floor() as i64).next_back(), self.rows.range(t.floor() as i64 + 1..).next());
		match (a, b) {
			(Some((i, a)), Some((j, b))) => {
				let k = (t - *i as f64) / (j - i) as f64;
				std::array::from_fn(|c| a[c] + (b[c] - a[c]) * k)
			}
			(Some((_, x)), None) | (None, Some((_, x))) => *x,
			_ => [0.0; 4],
		}
	}
	/// Without its shake: the mean of the frames round it.
	fn calm(&self, t: f64, frames: f64) -> [f64; 4] {
		if frames <= 0.0 {
			return [0.0; 4];
		}
		let (mut s, mut all) = ([0.0; 4], 0.0);
		let reach = (frames * 3.0).ceil() as i64;
		for i in -reach..=reach {
			let w = (-0.5 * (i as f64 / frames).powi(2)).exp();
			let v = self.at(t + i as f64);
			(0..4).for_each(|c| s[c] += v[c] * w);
			all += w;
		}
		s.map(|v| v / all)
	}
	fn matrix(&self, v: [f64; 4]) -> DMat3 {
		let mid = self.size * 0.5;
		DMat3::from_translation(mid + DVec2::new(v[0], v[1])) * DMat3::from_angle(v[2]) * DMat3::from_scale(DVec2::splat(v[3].exp())) * DMat3::from_translation(-mid)
	}
	/// Where the picture has to go to stand still, or to move calmly.
	fn still(&self, t: f64, frames: f64) -> DMat3 {
		self.matrix(self.calm(t, frames)) * self.matrix(self.at(t)).inverse()
	}
	/// How much larger it has to be so that no edge is ever seen.
	fn zoom(&self, frames: f64) -> f64 {
		let mid = self.size * 0.5;
		// from the middle of the outermost pixels on, colours are mixed with what lies outside
		let (lo, hi) = (DVec2::splat(0.499), self.size - 0.499);
		let inside = |z: f64, b: &DMat3| {
			[(0.5, 0.5), (self.size.x - 0.5, 0.5), (0.5, self.size.y - 0.5), (self.size.x - 0.5, self.size.y - 0.5)].iter().all(|c| {
				let q = b.transform_point2(mid + (DVec2::new(c.0, c.1) - mid) / z);
				q.cmpge(lo).all() && q.cmple(hi).all()
			})
		};
		self.rows
			.keys()
			.map(|f| {
				let b = self.still(*f as f64, frames).inverse();
				let (mut lo, mut hi) = (1.0, 4.0);
				if inside(1.0, &b) {
					return 1.0;
				}
				for _ in 0..24 {
					let m = (lo + hi) * 0.5;
					if inside(m, &b) { hi = m } else { lo = m }
				}
				hi
			})
			.fold(1.0, f64::max)
	}
}

fn work(x: &mut Exec, op: usize) -> Result<()> {
	let node = x.ops[op].node.clone();
	let m = marks(&node.params);
	let start = x.ops[op].pi("start");
	let r = x.i.rect.map(|v| v as f64);
	let size = DVec2::new(r[2], r[3]);
	let t = x.i.frame;
	if m.is_empty() {
		x.note(op, "nothing has been tracked yet: Track Motion (comp.track) follows the points of this node");
	}
	let d = &x.ops[op];
	let p = Way::new(&m, points(&d.def.get(&node.params, "points")), start, size, (d.pb("turn"), d.pb("grow")));
	let v = p.at(t);
	let unit = x.px(op, 1.0).max(1e-9);
	let fill = |x: &mut Exec, name: &str, v: [f32; 4]| -> Result<()> {
		let t = x.tex(1, 1, Fmt::Full)?;
		x.run("cw_fill", &v, &[], &[&t])?;
		x.set(op, name, t);
		Ok(())
	};
	for (n, v) in [("X", v[0] as f32 / unit), ("Y", -v[1] as f32 / unit), ("Angle", -v[2] as f32), ("Scale", v[3].exp() as f32)] {
		fill(x, n, [v, 0.0, 0.0, 1.0])?;
	}
	let now = at(&m, t);
	for i in 0..4 {
		let q = now.get(i).copied().flatten().unwrap_or(DVec2::ZERO).as_vec2();
		fill(x, &format!("Point {}", i + 1), [q.x, q.y, 0.0, 1.0])?;
	}
	if x.wanted(op, "Image") {
		let src = x.whole(op, "Image")?;
		let frames = x.num(op, "Smooth")?.max(0.0) as f64;
		let amount = x.num(op, "Fac")? as f64;
		let still = p.still(t, frames);
		let z = if x.ops[op].pb("fill") { p.zoom(frames) } else { 1.0 };
		// a part of it is a part of its way
		let k = still.x_axis.truncate();
		let s = still.transform_point2(size * 0.5) - size * 0.5;
		let still = p.matrix([s.x * amount * z, s.y * amount * z, k.y.atan2(k.x) * amount, k.length().ln() * amount + z.ln()]);
		let place = DMat3::from_translation(DVec2::new(r[0], r[1]));
		let (how, edge) = (sampling(x, op), pick(&EDGES, &x.ops[op].ps("edges")));
		let t = if m.is_empty() { src } else { lay(x, &src, place * still * place.inverse(), edge, how)? };
		x.set(op, "Image", t);
	}
	Ok(())
}

#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Track {
	/// The Track Motion node. Empty: the selected one, or the only one
	node: String,
	/// `[[x, y], ...]` on the frame the scene stands at: shares of the frame, y up. Empty: the points the node has, or places that are easy to follow
	points: Vec<[f64; 2]>,
	/// How many points are looked for when none are given
	count: Option<usize>,
	/// Look for new points even if the node has some
	find: bool,
	/// Frames to follow them through. Default: those of the scene
	from: Option<i32>,
	to: Option<i32>,
}
fn track(s: &mut Session, a: Track) -> Result<Json> {
	let doc = s.doc.clone();
	let sc = doc.active_scene();
	let tree = &sc.compositor;
	let all: Vec<&Node> = tree.nodes.iter().filter(|n| n.kind == KIND).collect();
	let node = if a.node.is_empty() { all.iter().find(|n| n.selected).or(all.first().filter(|_| all.len() == 1)).copied().context("choose a Track Motion node of the compositor")? } else { tree.find(&a.node).filter(|n| n.kind == KIND).with_context(|| format!("'{}' is no Track Motion node", a.node))? };
	let from = tree.input_link(node.id, "Image").cloned().context("nothing comes into the Image socket of the node")?;
	let def = defs::def(DefKind::Node, KIND).context("no such node")?;
	let r = (def.get(&node.params, "size").as_f64().unwrap_or(31.0) / 2.0).round().clamp(4.0, 60.0) as i32;
	// what arrives at the node, seen through a viewer
	let mut t = tree.clone();
	t.nodes.retain(|n| n.kind != "image_viewer");
	let v = t.add(Node { kind: "image_viewer".into(), name: "comp.track".into(), ..Default::default() });
	t.link(from.from, &from.from_socket, v, "Image", false);
	let c = Desk::comp(s)?;
	let root = s.path.as_ref().and_then(|p| p.parent()).map(|p| p.to_path_buf());
	let size = ((sc.render.width * sc.render.scale / 100).max(1) as u32, (sc.render.height * sc.render.scale / 100).max(1) as u32);
	let plates: FxHashMap<String, Plate> = FxHashMap::default();
	let reach = size.0 as f32 / 12.0;
	let see = |f: i64| -> Result<Levels> {
		let mut i = Inputs { root: root.clone(), keep: false, ..Inputs::new(&doc, size, &plates) };
		i.frame = f as f64;
		let o = c.run(&t, &i, &Want { viewer: true, ..Default::default() })?;
		if let Some(n) = o.notes.iter().find(|n| n.error) {
			bail!("{}: {}", n.node, n.text);
		}
		let p = o.viewer.context("nothing to follow: a film or numbered pictures have to come into the node")?;
		let px = c.read(&p)?;
		Ok(Levels::new(Grey::of(&px, p.w as usize, p.h as usize), reach))
	};
	let now = sc.frame.round() as i64;
	let old = points(&def.get(&node.params, "points"));
	let (w, h) = (size.0 as f64, size.1 as f64);
	let inner = |p: DVec2| Vec2::new((p.x * w) as f32, ((1.0 - p.y) * h) as f32);
	let outer = |p: Vec2| DVec2::new(p.x as f64 / w, 1.0 - p.y as f64 / h);
	let given: Vec<DVec2> = a.points.iter().map(|p| DVec2::from_array(*p)).collect();
	let (start, start_points, first) = if !given.is_empty() {
		(now, given, see(now)?)
	} else if !a.find && !old.is_empty() {
		let f = def.get(&node.params, "start").as_f64().unwrap_or(now as f64) as i64;
		(f, old.into_iter().flatten().collect(), see(f)?)
	} else {
		let l = see(now)?;
		let p = corners(l.sharp(), a.count.unwrap_or(24).clamp(1, 200), r);
		if p.is_empty() {
			bail!("nothing in the picture can be told from its surroundings; give `points`");
		}
		(now, p.into_iter().map(outer).collect(), l)
	};
	if start_points.iter().any(|p| !(0.0..=1.0).contains(&p.x) || !(0.0..=1.0).contains(&p.y)) {
		bail!("points are shares of the frame, 0 to 1");
	}
	let (lo, hi) = (a.from.map_or(sc.frame_start as i64, i64::from).min(start), a.to.map_or(sc.frame_end as i64, i64::from).max(start));
	let mut m = Marks::from([(start, start_points.iter().map(|p| Some(*p)).collect())]);
	let begin = |l: &Levels| -> Vec<Option<Point>> { start_points.par_iter().map(|p| Some(Point::new(l, inner(*p), r))).collect() };
	let (up, down): (Vec<i64>, Vec<i64>) = ((start + 1..=hi).collect(), (lo..start).rev().collect());
	let mut first = Some(first);
	for frames in [up, down] {
		if frames.is_empty() {
			continue;
		}
		let mut last = match first.take() { Some(l) => l, None => see(start)? };
		let mut p = begin(&last);
		for f in frames {
			let next = see(f)?;
			p.par_iter_mut().for_each(|p| {
				if p.as_mut().is_some_and(|p| p.go(&last, &next).is_none()) {
					*p = None;
				}
			});
			if p.iter().all(Option::is_none) {
				break;
			}
			m.insert(f, p.iter().map(|p| Some(outer(p.as_ref()?.at))).collect());
			last = next;
		}
	}
	let row = |l: &[Option<DVec2>]| l.iter().map(|p| p.map_or(Value::None, |p| Value::Vec2(p.as_vec2()))).collect::<Vec<_>>();
	let list = Value::List(m.iter().map(|(f, l)| Value::List([Value::Int(*f)].into_iter().chain(row(l)).collect())).collect());
	let (id, name) = (node.id, node.name.clone());
	let begun = Value::List(row(&m[&start]));
	edit(s, "scene", |_, t| {
		let n = t.node_mut(id).context("the node is gone")?;
		n.params.extend([("marks".to_string(), list), ("points".into(), begun), ("start".into(), Value::Int(start))]);
		Ok(())
	})?;
	let seen = |i: usize| m.iter().filter(|(_, l)| l[i].is_some()).map(|(f, _)| *f).collect::<Vec<_>>();
	let each: Vec<Json> = (0..start_points.len()).map(|i| { let f = seen(i); json!({ "point": start_points[i].to_array(), "from": f.first(), "to": f.last() }) }).collect();
	let whole = each.iter().filter(|e| e["from"] == lo && e["to"] == hi).count();
	Ok(json!({ "node": name, "start": start, "from": m.keys().next(), "to": m.keys().next_back(), "all_the_way": whole, "points": each }))
}
pub(crate) fn commands(r: &mut Registry) {
	r.add::<Track, _, _>("comp.track", "Track Motion", "Follow points through a film that comes into a Track Motion node of the compositor. The node then holds the picture still, or gives its movement to other pictures.", track).menu("Render");
}

pub(super) fn register() {
	passes_with(
		Def::new(KIND, "Track Motion", "transform")
			.desc("Holds a shaking film still, or gives the movement of its points to other pictures. Track Motion in the Render menu (comp.track) finds the way of the points")
			.props([
				PropDef::new("fill", true).desc("Enlarge the picture so far that its edges are never seen"),
				PropDef::new("turn", true).label("Rotation").desc("The turn of the points counts, not only the way they go"),
				PropDef::new("grow", true).label("Scale").desc("The points coming apart or together counts, too"),
				relative(),
				PropDef::new("size", 31i64).range(9.0, 121.0).desc("Pixels round a point that are looked at"),
				PropDef::choice("interpolation", &SAMPLING),
				PropDef::choice("edges", &EDGES),
				PropDef::new("start", 1i64).desc("The frame in which the points were set"),
				PropDef::new("points", Value::List(Vec::new())).desc("[[x, y], ...] in that frame: shares of the frame, y up").show_if(NEVER),
				PropDef::new("marks", Value::List(Vec::new())).desc("[[frame, [x, y], ...], ...]: found by Track Motion").show_if(NEVER),
			])
			.inputs([S::factor("Fac", 1.0).desc("How much of the movement is taken out"), image("Image"), S::float("Smooth", 0.0).min(0.0).desc("0 holds the picture where it was; above that only shaking within this many frames goes, and the camera moves on calmly")])
			.outputs([out("Image"), num("X").desc("For the X of a Transform node: what it moves stays with the points"), num("Y"), num("Angle"), num("Scale")])
			.outputs((1..=4).map(|i| S::plain(&format!("Point {i}"), K::Vector).desc("For a corner of Corner Pin"))),
		Kind { timed: true, ..Default::default() },
		work,
	);
}
