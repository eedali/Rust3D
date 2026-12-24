//! Lottie import. Layers keep their own moves as F-curves with the same easing. Shapes are looked at frame by frame:
//! where only numbers change they become one drawing with keys, where points change as well a drawing for each frame.
//! Format: https://lottiefiles.github.io/lottie-docs/
use crate::eval;
use crate::geo::{self, Knot, Path};
use crate::raster::ink::{decode, linear};
use anyhow::{Result, anyhow, bail};
use r3d_core::glam::{Mat4, Vec2, Vec3, Vec4};
use r3d_core::*;
use rayon::prelude::*;
use serde_json::Value as Json;
use std::collections::{BTreeMap, BTreeSet};
use std::f32::consts::PI;
use std::path::PathBuf;

pub struct Import {
	/// where pictures beside the file are looked for
	pub folder: Option<PathBuf>,
	/// units per pixel, or a height for the whole picture
	pub scale: Option<f32>,
	pub height: f32,
	pub at: Vec2,
	/// frame of the scene the file starts at
	pub start: f64,
	pub fps: f64,
}
pub struct Imported {
	pub layers: Vec<DrawingLayer>,
	/// layer, rest of the path, keys
	pub curves: Vec<(usize, String, Vec<Keyframe>)>,
	pub size: Vec2,
	/// first frame after the end
	pub end: f64,
	pub lost: Vec<String>,
}

// ---- numbers that change
#[derive(Clone, Debug, Default)]
struct Key {
	t: f64,
	v: Vec<f32>,
	/// easing to the next key: handles of a curve in a unit square, for each number or for all
	out: Vec<[f32; 2]>,
	into: Vec<[f32; 2]>,
	hold: bool,
	/// handles of a curved way
	to: Vec<f32>,
	ti: Vec<f32>,
}
#[derive(Clone, Debug, Default)]
struct Prop {
	keys: Vec<Key>,
}
fn floats(j: &Json) -> Vec<f32> {
	match j {
		Json::Number(n) => vec![n.as_f64().unwrap_or(0.0) as f32],
		Json::Bool(b) => vec![*b as u8 as f32],
		Json::Array(a) => a.iter().flat_map(floats).collect(),
		// a shape: closed, then point, handle before, handle after of each corner
		Json::Object(o) if o.contains_key("v") => {
			let pair = |k: &str, i: usize| [0, 1].map(|c| j[k][i][c].as_f64().unwrap_or(0.0) as f32);
			let n = j["v"].as_array().map_or(0, Vec::len);
			std::iter::once((j["c"].as_bool() == Some(true) || j["c"].as_f64() == Some(1.0)) as u8 as f32).chain((0..n).flat_map(|i| [pair("v", i), pair("i", i), pair("o", i)].concat())).collect()
		}
		_ => Vec::new(),
	}
}
/// Speed of a movement: how far it is when the share `u` of its time is over.
fn ease(p: [f32; 2], q: [f32; 2], u: f32) -> f32 {
	if (p[0] - p[1]).abs() < 1e-6 && (q[0] - q[1]).abs() < 1e-6 {
		return u;
	}
	let bez = |a: f32, b: f32, s: f32| { let r = 1.0 - s; 3.0 * r * r * s * a + 3.0 * r * s * s * b + s * s * s };
	let (mut lo, mut hi) = (0.0, 1.0);
	for _ in 0..24 {
		let mid = (lo + hi) * 0.5;
		if bez(p[0].clamp(0.0, 1.0), q[0].clamp(0.0, 1.0), mid) < u { lo = mid } else { hi = mid }
	}
	bez(p[1], q[1], (lo + hi) * 0.5)
}
impl Key {
	fn handles(&self, c: usize) -> ([f32; 2], [f32; 2]) {
		let get = |l: &[[f32; 2]], d| l.get(c).or(l.last()).copied().unwrap_or(d);
		(get(&self.out, [0.0, 0.0]), get(&self.into, [1.0, 1.0]))
	}
	fn curved(&self) -> bool {
		self.to.iter().chain(&self.ti).any(|v| v.abs() > 1e-4)
	}
}
impl Prop {
	fn new(j: &Json) -> Option<Prop> {
		let k = j.get("k")?;
		let keyed = k.as_array().is_some_and(|a| a.first().is_some_and(|f| f.get("t").is_some()));
		if !keyed {
			return Some(Prop { keys: vec![Key { v: floats(k), ..Default::default() }] });
		}
		let mut keys: Vec<Key> = Vec::new();
		// older files say where a movement ends in the key where it starts
		let mut end: Option<Vec<f32>> = None;
		for x in k.as_array().unwrap() {
			let pairs = |h: &Json| -> Vec<[f32; 2]> { floats(&h["x"]).into_iter().zip(floats(&h["y"])).map(|(x, y)| [x, y]).collect() };
			let v = x.get("s").map(floats).or(end.take()).unwrap_or_default();
			end = x.get("e").map(floats);
			let hold = x["h"].as_f64() == Some(1.0) || x["h"].as_bool() == Some(true);
			keys.push(Key { t: x["t"].as_f64().unwrap_or(0.0), v, out: pairs(&x["o"]), into: pairs(&x["i"]), hold, to: floats(&x["to"]), ti: floats(&x["ti"]) });
		}
		keys.retain(|k| !k.v.is_empty());
		(!keys.is_empty()).then_some(Prop { keys })
	}
	fn of(v: &[f32]) -> Prop {
		Prop { keys: vec![Key { v: v.to_vec(), ..Default::default() }] }
	}
	fn moves(&self) -> bool {
		self.keys.len() > 1
	}
	fn curved(&self) -> bool {
		self.keys.iter().any(Key::curved)
	}
	fn at(&self, t: f64) -> Vec<f32> {
		let k = &self.keys;
		let i = k.partition_point(|k| k.t <= t);
		if i == 0 || i == k.len() {
			return k[i.saturating_sub(1)].v.clone();
		}
		let (a, b) = (&k[i - 1], &k[i]);
		if a.hold || a.v.len() != b.v.len() {
			return a.v.clone();
		}
		let u = ((t - a.t) / (b.t - a.t).max(1e-9)) as f32;
		if a.curved() && a.v.len() >= 2 {
			let (p, q) = a.handles(0);
			let at = |i: usize, l: &[f32]| l.get(i).copied().unwrap_or(0.0);
			let bez = |s: f32| -> Vec<f32> {
				let r = 1.0 - s;
				(0..a.v.len()).map(|c| { let (x, y) = (a.v[c], b.v[c]); r * r * r * x + 3.0 * r * r * s * (x + at(c, &a.to)) + 3.0 * r * s * s * (y + at(c, &a.ti)) + s * s * s * y }).collect()
			};
			// even speed along the way
			const N: usize = 48;
			let l: Vec<Vec<f32>> = (0..=N).map(|i| bez(i as f32 / N as f32)).collect();
			let step: Vec<f32> = l.windows(2).map(|w| w[0].iter().zip(&w[1]).map(|(a, b)| (a - b) * (a - b)).sum::<f32>().sqrt()).collect();
			let mut left = step.iter().sum::<f32>() * ease(p, q, u);
			for (i, s) in step.iter().enumerate() {
				if left <= *s || i == N - 1 {
					return bez((i as f32 + left / s.max(1e-9)) / N as f32);
				}
				left -= s;
			}
		}
		a.v.iter().zip(&b.v).enumerate().map(|(c, (x, y))| { let (p, q) = a.handles(c); x + (y - x) * ease(p, q, u) }).collect()
	}
	fn one(&self, t: f64, or: f32) -> f32 {
		self.at(t).first().copied().unwrap_or(or)
	}
}

// ---- places. Everything is turned upwards and scaled as soon as it is read
fn up(v: &[f32], k: f32) -> Vec2 {
	Vec2::new(v.first().copied().unwrap_or(0.0), -v.get(1).copied().unwrap_or(0.0)) * k
}
#[derive(Clone, Debug, Default)]
struct Place {
	a: Prop,
	p: Prop,
	/// x and y by themselves
	split: Option<(Prop, Prop)>,
	s: Prop,
	r: Prop,
	o: Prop,
	sk: Option<(Prop, Prop)>,
}
impl Place {
	fn new(j: &Json) -> Place {
		let get = |k: &str, d: &[f32]| j.get(k).and_then(Prop::new).filter(|p| !p.keys[0].v.is_empty()).unwrap_or(Prop::of(d));
		let split = j["p"].get("x").and_then(Prop::new).zip(j["p"].get("y").and_then(Prop::new));
		let sk = get("sk", &[0.0]);
		Place {
			a: get("a", &[0.0, 0.0]),
			p: get("p", &[0.0, 0.0]),
			split,
			s: get("s", &[100.0, 100.0]),
			r: if j.get("r").is_some() { get("r", &[0.0]) } else { get("rz", &[0.0]) },
			o: get("o", &[100.0]),
			sk: (sk.moves() || sk.keys[0].v[0] != 0.0).then(|| (sk, get("sa", &[0.0]))),
		}
	}
	fn position(&self, t: f64, k: f32) -> Vec2 {
		match &self.split {
			Some((x, y)) => up(&[x.one(t, 0.0), y.one(t, 0.0)], k),
			None => up(&self.p.at(t), k),
		}
	}
	fn scale(&self, t: f64) -> Vec2 {
		let s = self.s.at(t);
		Vec2::new(s.first().copied().unwrap_or(100.0), s.get(1).or(s.first()).copied().unwrap_or(100.0)) / 100.0
	}
	fn turn(&self, t: f64) -> f32 {
		-self.r.one(t, 0.0).to_radians()
	}
	fn opacity(&self, t: f64) -> f32 {
		(self.o.one(t, 100.0) / 100.0).clamp(0.0, 1.0)
	}
	fn matrix(&self, t: f64, k: f32) -> Mat4 {
		let mut m = Mat4::from_translation(self.position(t, k).extend(0.0)) * Mat4::from_rotation_z(self.turn(t));
		if let Some((sk, sa)) = &self.sk {
			let (s, a) = (sk.one(t, 0.0).to_radians(), sa.one(t, 0.0).to_radians());
			let mut x = Mat4::IDENTITY;
			x.y_axis.x = s.tan();
			m = m * Mat4::from_rotation_z(-a) * x * Mat4::from_rotation_z(a);
		}
		m * Mat4::from_scale(self.scale(t).extend(1.0)) * Mat4::from_translation(-up(&self.a.at(t), k).extend(0.0))
	}
	fn moves(&self) -> bool {
		[&self.p, &self.s, &self.r, &self.a].iter().any(|p| p.moves()) || self.split.as_ref().is_some_and(|s| s.0.moves() || s.1.moves())
	}
}

// ---- shapes as they are written
#[derive(Clone, Debug, Default)]
struct Item {
	ty: String,
	name: String,
	p: BTreeMap<String, Prop>,
	n: BTreeMap<String, f64>,
	dash: Vec<(char, Prop)>,
	place: Option<Place>,
	items: Vec<Item>,
	/// a line of it is shown in part: where it begins matters
	cut: bool,
}
fn items(j: &Json, cut: bool) -> Vec<Item> {
	let Some(l) = j.as_array() else { return Vec::new() };
	let cut = cut || l.iter().any(|i| i["ty"] == "tm" && i["hd"] != true);
	l.iter()
		.filter(|i| i["hd"] != true)
		.map(|i| {
			let ty = i["ty"].as_str().unwrap_or("").to_string();
			let mut x = Item { name: i["nm"].as_str().unwrap_or("").into(), cut, items: items(&i["it"], cut), ..Default::default() };
			for (k, v) in i.as_object().into_iter().flatten() {
				if let Some(n) = v.as_f64() {
					x.n.insert(k.clone(), n);
				} else if k == "d" {
					x.dash = v.as_array().into_iter().flatten().filter_map(|d| Some((d["n"].as_str()?.chars().next()?, Prop::new(&d["v"])?))).collect();
				} else if k == "g" {
					x.n.insert("stops".into(), v["p"].as_f64().unwrap_or(0.0));
					x.p.extend(Prop::new(&v["k"]).map(|p| ("g".into(), p)));
				} else if let Some(p) = Prop::new(v) {
					x.p.insert(k.clone(), p);
				}
			}
			if ty == "tr" || ty == "rp" {
				x.place = Some(Place::new(if ty == "tr" { i } else { &i["tr"] }));
			}
			if ty == "rp" {
				x.p.extend(["so", "eo"].iter().filter_map(|k| Some((k.to_string(), Prop::new(&i["tr"][*k])?))));
			}
			x.ty = ty;
			x
		})
		.collect()
}
impl Item {
	fn v(&self, k: &str, t: f64) -> Vec<f32> {
		self.p.get(k).map_or(Vec::new(), |p| p.at(t))
	}
	fn f(&self, k: &str, t: f64, or: f32) -> f32 {
		self.p.get(k).map_or(or, |p| p.one(t, or))
	}
	fn num(&self, k: &str, or: f64) -> f64 {
		self.n.get(k).copied().unwrap_or(or)
	}
}
fn outline(v: &[f32], k: f32) -> Path {
	let knots = v.get(1..).unwrap_or(&[]).as_chunks::<6>().0.iter().map(|c| { let p = up(&c[..2], k); Knot { l: (p + up(&c[2..4], k)).extend(0.0), r: (p + up(&c[4..], k)).extend(0.0), ..Knot::new(p.extend(0.0)) } }).collect();
	Path { knots, closed: v.first().is_some_and(|c| *c > 0.5) }
}
/// Mean distance of the corners.
fn side(p: &Path) -> f32 {
	let k = &p.knots;
	let n = k.len() - (!p.closed && !k.is_empty()) as usize;
	(0..n).map(|i| k[i].p.distance(k[(i + 1) % k.len()].p)).sum::<f32>() / n.max(1) as f32
}
fn knot(p: Vec2, l: Vec2, r: Vec2) -> Knot {
	Knot { l: (p + l).extend(0.0), r: (p + r).extend(0.0), ..Knot::new(p.extend(0.0)) }
}
/// Length of a handle for a quarter of a circle.
const ROUND: f32 = 0.552_284_8;
/// The corners begin at the upper right and go round clockwise, as players draw them.
fn rectangle(c: Vec2, s: Vec2, r: f32) -> Path {
	let h = s.abs() * 0.5;
	let r = r.clamp(0.0, h.x.min(h.y));
	let mut knots = Vec::new();
	for (x, y) in [(1.0, 1.0), (1.0, -1.0), (-1.0, -1.0), (-1.0, 1.0)] {
		let q = c + h * Vec2::new(x, y);
		if r <= 0.0 {
			knots.push(knot(q, Vec2::ZERO, Vec2::ZERO));
			continue;
		}
		// from the side before the corner to the one after it
		let (a, b) = if x * y > 0.0 { (Vec2::new(-x * r, 0.0), Vec2::new(0.0, -y * r)) } else { (Vec2::new(0.0, -y * r), Vec2::new(-x * r, 0.0)) };
		knots.push(knot(q + a, Vec2::ZERO, -a * ROUND));
		knots.push(knot(q + b, -b * ROUND, Vec2::ZERO));
	}
	if r > 0.0 {
		// the upper right corner ends the way
		knots.rotate_left(1);
	}
	Path { knots, closed: true }
}
fn ellipse(c: Vec2, s: Vec2) -> Path {
	let h = s * 0.5;
	let k = h * ROUND;
	let knots = vec![
		knot(c + Vec2::new(0.0, h.y), Vec2::new(-k.x, 0.0), Vec2::new(k.x, 0.0)),
		knot(c + Vec2::new(h.x, 0.0), Vec2::new(0.0, k.y), Vec2::new(0.0, -k.y)),
		knot(c - Vec2::new(0.0, h.y), Vec2::new(k.x, 0.0), Vec2::new(-k.x, 0.0)),
		knot(c - Vec2::new(h.x, 0.0), Vec2::new(0.0, -k.y), Vec2::new(0.0, k.y)),
	];
	Path { knots, closed: true }
}
fn star(i: &Item, t: f64, k: f32) -> Path {
	let c = up(&i.v("p", t), k);
	let n = i.f("pt", t, 5.0).round().clamp(2.0, 2000.0) as usize;
	let turn = i.f("r", t, 0.0).to_radians();
	let (ro, ri) = (i.f("or", t, 0.0) * k, i.f("ir", t, 0.0) * k);
	let star = i.num("sy", 1.0) == 1.0;
	let round = |r: f32, by: f32| r * by / 100.0 * 2.0 * PI / (n as f32 * 4.0);
	let mut knots = Vec::new();
	for j in 0..if star { n * 2 } else { n } {
		let (r, by) = if star && j % 2 == 1 { (ri, i.f("is", t, 0.0)) } else { (ro, i.f("os", t, 0.0)) };
		let a = PI / 2.0 - turn - j as f32 * PI * if star { 1.0 } else { 2.0 } / n as f32;
		let d = Vec2::from_angle(a);
		let along = d.perp() * round(r, by);
		knots.push(knot(c + d * r, along, -along));
	}
	Path { knots, closed: true }
}

// ---- shapes at one time
struct Shape {
	name: String,
	path: Path,
	/// kind, settings, place
	live: Option<(&'static str, PropMap, Vec2)>,
	mods: Vec<Modifier>,
	trim: Option<[f32; 3]>,
	/// in the group that is looked at
	own: bool,
}
struct Made {
	s: Stroke,
	m: Mat4,
	pivot: Vec2,
	/// which shapes it paints, to join line and fill
	of: usize,
	whole: bool,
}
struct Read<'a> {
	k: f32,
	lost: &'a parking_lot::Mutex<BTreeSet<String>>,
}
fn modifier(kind: &str, v: &[(&str, Value)]) -> Modifier {
	let label = defs::def(DefKind::Modifier, kind).map_or(kind.to_string(), |d| d.label.clone());
	Modifier { name: label, kind: kind.into(), params: v.iter().map(|(k, v)| (k.to_string(), v.clone())).collect(), ..Default::default() }
}
fn add(l: &mut Vec<Modifier>, mut m: Modifier) {
	m.name = crate::commands::unique(&m.name, l.iter().map(|m| m.name.as_str()));
	l.push(m);
}
impl Read<'_> {
	fn lose(&self, s: &str) {
		self.lost.lock().insert(s.into());
	}
	/// Read a group: `m` is its place, `pivot` the point its shapes turn about. Strokes come out from top to bottom.
	fn group(&self, l: &[Item], t: f64, m: Mat4, pivot: Vec2, alpha: f32, name: &str, out: &mut Vec<Made>) -> Vec<(Shape, Mat4)> {
		let place = l.iter().find_map(|i| i.place.as_ref().filter(|_| i.ty == "tr"));
		let (mut m, mut pivot, mut alpha) = (m, pivot, alpha);
		if let Some(p) = place {
			let own = p.matrix(t, self.k);
			pivot = if p.moves() { up(&p.a.keys[0].v, self.k) } else { own.inverse().transform_point3(pivot.extend(0.0)).truncate() };
			m *= own;
			alpha *= p.opacity(t);
		}
		let start = out.len();
		let mut shapes: Vec<(Shape, Mat4)> = Vec::new();
		for i in l {
			let shape = |path: Path, live| (Shape { name: if i.name.is_empty() { name.into() } else { i.name.clone() }, path, live, mods: Vec::new(), trim: None, own: true }, Mat4::IDENTITY);
			let back = i.num("d", 1.0) == 3.0;
			match i.ty.as_str() {
				"gr" => {
					let n = if i.name.is_empty() { name } else { &i.name };
					let inner = self.group(&i.items, t, m, pivot, alpha, n, out);
					shapes.extend(inner.into_iter().map(|(mut s, x)| { s.own = false; (s, x) }));
				}
				"sh" => {
					let mut p = outline(&i.v("ks", t), self.k);
					if back {
						p.reverse();
					}
					shapes.push(shape(p, None));
				}
				"rc" => {
					let (c, s, r) = (up(&i.v("p", t), self.k), up(&i.v("s", t), self.k).abs(), i.f("r", t, 0.0) * self.k);
					let live = (!i.cut).then(|| ("rectangle", [("width", s.x), ("height", s.y), ("radius", r)].map(|(k, v)| (k.to_string(), Value::Float(v as f64))).into(), c));
					let mut p = rectangle(c, s, r);
					if back {
						p.reverse();
					}
					shapes.push(shape(p, live));
				}
				"el" => {
					let (c, s) = (up(&i.v("p", t), self.k), up(&i.v("s", t), self.k).abs());
					let live = (!i.cut).then(|| ("ellipse", [("width", s.x), ("height", s.y)].map(|(k, v)| (k.to_string(), Value::Float(v as f64))).into(), c));
					let mut p = ellipse(c, s);
					if back {
						p.reverse();
					}
					shapes.push(shape(p, live));
				}
				"sr" => {
					let mut p = star(i, t, self.k);
					if back {
						p.reverse();
					}
					shapes.push(shape(p, None));
				}
				"fl" | "st" | "gf" | "gs" => self.style(i, t, &shapes, m, pivot, alpha, name, start, out),
				"tm" => {
					let (a, b, o) = (i.f("s", t, 0.0) / 100.0, i.f("e", t, 100.0) / 100.0, i.f("o", t, 0.0) / 360.0);
					let (a, b) = (a.min(b).clamp(0.0, 1.0), a.max(b).clamp(0.0, 1.0));
					if i.num("m", 1.0) == 2.0 && shapes.len() + out.len() - start > 1 {
						self.lose("trimming several lines one after another");
					}
					shapes.iter_mut().for_each(|s| s.0.trim = Some([a, b, o]));
					for s in &mut out[start..] {
						(s.s.trim_start, s.s.trim_end, s.s.trim_offset) = (a, b, o);
					}
				}
				"rd" | "pb" | "zz" | "op" | "tw" | "mm" => {
					let x = match i.ty.as_str() {
						"rd" => modifier("draw_round", &[("radius", (i.f("r", t, 0.0) as f64 * self.k as f64).into())]),
						"pb" => modifier("draw_pucker", &[("amount", (i.f("a", t, 0.0) as f64 / 100.0).into())]),
						"zz" => {
							let (size, n) = (i.f("s", t, 0.0) * self.k, i.f("r", t, 1.0).max(1.0));
							let len = shapes.iter().map(|s| side(&s.0.path)).fold(0.0, f32::max);
							modifier("draw_zigzag", &[("amplitude", (size as f64).into()), ("length", ((len / n).max(1e-4) as f64).into()), ("smooth", (i.f("pt", t, 1.0) == 2.0).into())])
						}
						"op" => modifier("draw_offset_path", &[("amount", (i.f("a", t, 0.0) as f64 * self.k as f64).into()), ("join", ["miter", "round", "bevel"][(i.num("lj", 1.0) as usize).clamp(1, 3) - 1].into())]),
						"tw" => modifier("draw_twist", &[("angle", (-i.f("a", t, 0.0).to_radians() as f64).into())]),
						_ => {
							if i.num("mm", 1.0) <= 1.0 {
								continue;
							}
							modifier("draw_merge", &[("mode", ["union", "union", "subtract", "intersect", "exclude"][(i.num("mm", 1.0) as usize).clamp(1, 5) - 1].into())])
						}
					};
					shapes.iter_mut().for_each(|s| add(&mut s.0.mods, x.clone()));
				}
				"rp" => {
					let p = i.place.clone().unwrap_or_default();
					let by = p.position(t, self.k);
					let x = modifier("draw_repeat", &[
						("count", (i.f("c", t, 1.0).round() as i64).into()),
						("offset", by.extend(0.0).into()),
						("rotation", (p.turn(t) as f64).into()),
						("scale", p.scale(t).into()),
						("pivot", up(&p.a.at(t), self.k).extend(0.0).into()),
						("start_opacity", (i.f("so", t, 100.0) as f64 / 100.0).into()),
						("end_opacity", (i.f("eo", t, 100.0) as f64 / 100.0).into()),
						("shift", (i.f("o", t, 0.0) as f64).into()),
						("below", (i.num("m", 1.0) == 2.0).into()),
					]);
					// the copies go by the axes of this group
					let back = m.inverse();
					for s in &mut out[start..] {
						if s.m != m {
							let p = eval::placement(&s.s);
							if !s.s.kind.is_empty() {
								unlive(&mut s.s);
							}
							eval::transform(&mut s.s, &(back * s.m * p));
							(s.s.location, s.s.rotation, s.s.scale, s.s.pivot) = (Vec3::ZERO, 0.0, Vec2::ONE, Vec3::ZERO);
							(s.m, s.pivot) = (m, pivot);
						}
						add(&mut s.s.modifiers, x.clone());
					}
					shapes.iter_mut().for_each(|s| add(&mut s.0.mods, x.clone()));
				}
				"tr" | "no" => {}
				x => self.lose(&format!("shapes of the kind '{x}'")),
			}
		}
		// for a style further out the places of this group count
		if let Some(p) = place {
			let own = p.matrix(t, self.k);
			shapes.iter_mut().for_each(|s| s.1 = own * s.1);
		}
		shapes
	}
	#[allow(clippy::too_many_arguments)]
	fn style(&self, i: &Item, t: f64, shapes: &[(Shape, Mat4)], m: Mat4, pivot: Vec2, alpha: f32, name: &str, start: usize, out: &mut Vec<Made>) {
		if shapes.is_empty() {
			return;
		}
		let line = matches!(i.ty.as_str(), "st" | "gs");
		let o = i.f("o", t, 100.0) / 100.0;
		let mut c = i.v("c", t);
		if c.iter().any(|v| *v > 1.001) {
			c.iter_mut().for_each(|v| *v /= 255.0);
		}
		let c = |k: usize| linear(c.get(k).copied().unwrap_or(0.0).clamp(0.0, 1.0));
		let color = Vec4::new(c(0), c(1), c(2), o);
		let mut paint = Paint::default();
		if matches!(i.ty.as_str(), "gf" | "gs") {
			let (a, b) = (up(&i.v("s", t), self.k), up(&i.v("e", t), self.k));
			let radial = i.num("t", 1.0) == 2.0;
			let focus = if radial { Vec2::from_angle(i.f("a", t, 0.0).to_radians()) * (i.f("h", t, 0.0) / 100.0).clamp(-0.99, 0.99) } else { Vec2::ZERO };
			paint = Paint { kind: if radial { PaintKind::Radial } else { PaintKind::Linear }, stops: stops(&i.v("g", t), i.num("stops", 0.0) as usize, o), start: a, end: b, focus, relative: false, mix: ColorMix::Srgb, ..Default::default() };
		}
		let trim = shapes.iter().find_map(|s| s.0.trim);
		// a line over a fill of the same shapes is one stroke
		if !line
			&& let Some(l) = out[start..].last_mut()
			&& l.whole
			&& l.of == shapes.len()
			&& l.s.stroke
			&& !l.s.fill
			&& trim.is_none()
			&& l.m == m
		{
			(l.s.fill, l.s.fill_color, l.s.fill_paint) = (true, color, paint);
			l.s.fill_rule = if i.num("r", 1.0) == 2.0 { FillRule::EvenOdd } else { FillRule::NonZero };
			return;
		}
		if !line && trim.is_some_and(|t| t[0] > 0.0 || t[1] < 1.0) {
			self.lose("trimmed fills");
		}
		let mut s = Stroke { name: if name.is_empty() { shapes[0].0.name.clone() } else { name.into() }, alpha, stroke: line, fill: !line, ..Default::default() };
		match (shapes, &shapes[0].0.live) {
			([(x, _)], Some((kind, params, at))) if x.own && x.mods.is_empty() => {
				(s.kind, s.params, s.location) = (kind.to_string(), params.clone(), at.extend(0.0));
			}
			_ => {
				let l: Vec<Path> = shapes
					.iter()
					.filter(|s| s.0.path.knots.len() > 1)
					.map(|(x, m)| { let mut p = x.path.clone(); p.knots.iter_mut().for_each(|k| (k.p, k.l, k.r) = (m.transform_point3(k.p), m.transform_point3(k.l), m.transform_point3(k.r))); p })
					.collect();
				if l.is_empty() {
					return;
				}
				geo::set_paths(&mut s, &l);
				s.cyclic = l[0].closed;
			}
		}
		s.modifiers = shapes[0].0.mods.clone();
		if let Some([a, b, o]) = trim.filter(|_| line) {
			(s.trim_start, s.trim_end, s.trim_offset) = (a, b, o);
		}
		if line {
			(s.stroke_color, s.stroke_paint) = (color, paint);
			s.width = i.f("w", t, 1.0).max(0.0) * self.k;
			s.cap = [CapStyle::Butt, CapStyle::Round, CapStyle::Square][(i.num("lc", 2.0) as usize).clamp(1, 3) - 1];
			s.join = [JoinStyle::Miter, JoinStyle::Round, JoinStyle::Bevel][(i.num("lj", 2.0) as usize).clamp(1, 3) - 1];
			s.miter_limit = i.num("ml", 4.0).max(1.0) as f32;
			s.dash = i.dash.iter().filter(|d| d.0 != 'o').map(|d| d.1.one(t, 0.0).max(0.0) * self.k).collect();
			if s.dash.len() % 2 == 1 {
				s.dash.extend(s.dash.clone());
			}
			s.dash_offset = i.dash.iter().find(|d| d.0 == 'o').map_or(0.0, |d| d.1.one(t, 0.0) * self.k);
		} else {
			(s.fill_color, s.fill_paint) = (color, paint);
			s.fill_rule = if i.num("r", 1.0) == 2.0 { FillRule::EvenOdd } else { FillRule::NonZero };
		}
		out.push(Made { s, m, pivot, of: shapes.len(), whole: true });
	}
	/// All strokes of a list of shapes, from bottom to top, with their places in them.
	fn strokes(&self, l: &[Item], t: f64) -> Vec<Stroke> {
		let mut out = Vec::new();
		self.group(l, t, Mat4::IDENTITY, Vec2::ZERO, 1.0, "", &mut out);
		out.reverse();
		let mut v = Vec::with_capacity(out.len());
		for Made { mut s, m, pivot, .. } in out {
			set_place(&mut s, &m, pivot);
			v.push(s);
		}
		v
	}
}
/// Points instead of a shape with settings.
fn unlive(s: &mut Stroke) {
	*s = crate::commands::settled(s);
	s.kind.clear();
	s.params.clear();
}
/// Give a stroke its place: as shift, turn and scale where that is possible.
fn set_place(s: &mut Stroke, m: &Mat4, pivot: Vec2) {
	if *m == Mat4::IDENTITY {
		return;
	}
	let (x, y) = (m.x_axis.truncate().truncate(), m.y_axis.truncate().truncate());
	let k = x.length();
	if k < 1e-9 || x.dot(y).abs() > 1e-3 * k * y.length() {
		// slanted, or squeezed to nothing
		if !s.kind.is_empty() {
			let p = eval::placement(s);
			unlive(s);
			if s.location != Vec3::ZERO {
				eval::transform(s, &p);
				s.location = Vec3::ZERO;
			}
		}
		eval::transform(s, m);
		return;
	}
	let pivot = pivot.extend(0.0);
	(s.rotation, s.scale) = (x.y.atan2(x.x), Vec2::new(k, x.perp_dot(y) / k));
	if s.kind.is_empty() {
		s.pivot = pivot;
		s.location = m.transform_point3(pivot) - pivot;
	} else {
		// a live shape has its middle at its place
		s.location = m.transform_point3(s.location);
	}
}
fn stops(g: &[f32], n: usize, o: f32) -> Vec<GradientStop> {
	let n = n.min(g.len() / 4);
	let (c, a) = (g[..n * 4].as_chunks::<4>().0, g[n * 4..].as_chunks::<2>().0);
	let mix = |t: f32, l: &[(f32, Vec4)]| -> Vec4 {
		let i = l.partition_point(|x| x.0 <= t);
		match (i.checked_sub(1).map(|i| l[i]), l.get(i)) {
			(Some(a), Some(b)) => a.1.lerp(b.1, (t - a.0) / (b.0 - a.0).max(1e-6)),
			(Some(a), None) => a.1,
			(None, Some(b)) => b.1,
			_ => Vec4::ONE,
		}
	};
	let colors: Vec<(f32, Vec4)> = c.iter().map(|c| (c[0], Vec4::new(c[1], c[2], c[3], 1.0))).collect();
	let alphas: Vec<(f32, Vec4)> = a.iter().map(|a| (a[0], Vec4::splat(a[1]))).collect();
	let mut at: Vec<f32> = colors.iter().map(|c| c.0).chain(alphas.iter().map(|a| a.0).filter(|a| colors.iter().all(|c| (c.0 - a).abs() > 1e-4))).collect();
	at.sort_by(f32::total_cmp);
	at.into_iter()
		.map(|t| {
			let c = mix(t, &colors);
			let a = if alphas.is_empty() { 1.0 } else { mix(t, &alphas).x };
			GradientStop { position: t.clamp(0.0, 1.0), color: Vec4::new(linear(c.x.clamp(0.0, 1.0)), linear(c.y.clamp(0.0, 1.0)), linear(c.z.clamp(0.0, 1.0)), (a * o).clamp(0.0, 1.0)) }
		})
		.collect()
}

// ---- time
/// From frames of the scene to those of a composition in the file.
#[derive(Clone)]
struct Time {
	steps: Vec<Step>,
}
#[derive(Clone)]
enum Step {
	/// frame * a + b
	Even(f64, f64),
	/// seconds given by a property
	Map(Prop, f64),
}
impl Time {
	fn at(&self, f: f64) -> f64 {
		self.steps.iter().fold(f, |t, s| match s {
			Step::Even(a, b) => t * a + b,
			Step::Map(p, fps) => p.one(t, 0.0) as f64 * fps,
		})
	}
	/// (slope, shift) when time runs evenly.
	fn even(&self) -> Option<(f64, f64)> {
		self.steps.iter().try_fold((1.0, 0.0), |(k, d), s| match s {
			Step::Even(a, b) => Some((k * a, d * a + b)),
			_ => None,
		})
	}
	fn with(&self, s: Step) -> Time {
		let mut t = self.clone();
		t.steps.push(s);
		t
	}
}

/// Places to keep so that straight lines between them stay within `tol`.
fn corners(v: &[f64], tol: f64) -> Vec<usize> {
	if v.iter().all(|x| (x - v[0]).abs() <= tol * 0.2) {
		return vec![0];
	}
	let mut keep = vec![false; v.len()];
	(keep[0], keep[v.len() - 1]) = (true, true);
	let mut stack = vec![(0, v.len() - 1)];
	while let Some((a, b)) = stack.pop() {
		let mut worst = (tol, 0);
		for i in a + 1..b {
			let e = (v[i] - (v[a] + (v[b] - v[a]) * (i - a) as f64 / (b - a) as f64)).abs();
			if e > worst.0 {
				worst = (e, i);
			}
		}
		if worst.1 > 0 {
			keep[worst.1] = true;
			stack.extend([(a, worst.1), (worst.1, b)]);
		}
	}
	(0..v.len()).filter(|i| keep[*i]).collect()
}
/// A movement between two keys of the file, in places of a row of numbers.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Way {
	from: usize,
	to: usize,
	out: [f32; 2],
	into: [f32; 2],
	hold: bool,
}
impl Way {
	/// Do the numbers go this way?
	fn fits(&self, v: &[f64], tol: f64) -> bool {
		let (a, b) = (v[self.from], v[self.to]);
		let n = (self.to - self.from) as f32;
		(self.from + 1..self.to).all(|i| (v[i] - if self.hold { a } else { a + (b - a) * ease(self.out, self.into, (i - self.from) as f32 / n) as f64 }).abs() <= tol)
	}
}
/// All movements in a list of shapes that begin and end on whole frames of the scene.
fn ways(l: &[Item], time: &Time, first: i32, n: usize) -> Vec<Way> {
	fn each<'a>(l: &'a [Item], f: &mut dyn FnMut(&'a Prop)) {
		for i in l {
			i.p.values().chain(i.dash.iter().map(|d| &d.1)).for_each(&mut *f);
			if let Some(p) = &i.place {
				[&p.p, &p.s, &p.r, &p.a, &p.o].into_iter().chain(p.split.iter().flat_map(|s| [&s.0, &s.1])).for_each(&mut *f);
			}
			each(&i.items, f);
		}
	}
	let Some((k, d)) = time.even().filter(|t| t.0 > 1e-9) else { return Vec::new() };
	let place = |t: f64| {
		let f = (t - d) / k - first as f64;
		((f - f.round()).abs() < 1e-3 && f > -0.5 && f < n as f64 - 0.5).then(|| f.round() as usize)
	};
	let mut o: Vec<Way> = Vec::new();
	each(l, &mut |p| {
		for w in p.keys.windows(2) {
			let (Some(from), Some(to)) = (place(w[0].t), place(w[1].t)) else { continue };
			for c in 0..w[0].out.len().max(1) {
				let (out, into) = w[0].handles(c);
				let x = Way { from, to, out, into, hold: w[0].hold };
				if to > from && !o.contains(&x) {
					o.push(x);
				}
			}
		}
	});
	o
}
/// Keys for a row of numbers, one for each frame from `first` on; None when nothing changes. Movements of the file stay
/// one curve each, everything else becomes straight lines.
fn fit(v: &[f64], first: i32, tol: f64, ways: &[Way]) -> Option<Vec<Keyframe>> {
	if v.iter().all(|x| (x - v[0]).abs() <= tol * 0.2) {
		return None;
	}
	let mut o: Vec<Keyframe> = Vec::new();
	let mut i = 0;
	// the last key waits for what comes after it
	let mut next = Keyframe::with(first as f64, v[0], Interp::Linear);
	let straight = |a: usize, b: usize| (a + 1..b).all(|i| (v[i] - (v[a] + (v[b] - v[a]) * (i - a) as f64 / (b - a) as f64)).abs() <= tol);
	while i + 1 < v.len() {
		// a straight way needs no handles
		let way = ways.iter().filter(|w| w.from == i && w.fits(v, tol)).max_by_key(|w| (w.to, w.hold));
		let to = way.map_or_else(|| ways.iter().flat_map(|w| [w.from, w.to]).filter(|x| *x > i).min().unwrap_or(v.len() - 1), |w| w.to);
		let mut end = Keyframe::with(first as f64 + to as f64, v[to], Interp::Linear);
		match way {
			Some(w) if !straight(i, to) => {
				let (dt, dv) = ((to - i) as f64, v[to] - v[i]);
				if w.hold {
					next.interp = Interp::Constant;
				} else {
					(next.interp, next.right_type, end.left_type) = (Interp::Bezier, HandleType::Free, HandleType::Free);
					(next.right_x, next.right_y) = (w.out[0] as f64 * dt, w.out[1] as f64 * dv);
					(end.left_x, end.left_y) = ((w.into[0] as f64 - 1.0) * dt, (w.into[1] as f64 - 1.0) * dv);
				}
				o.push(next);
			}
			_ => {
				let c = corners(&v[i..=to], tol);
				o.push(next);
				o.extend(c.into_iter().filter(|c| *c > 0 && i + c < to).map(|c| Keyframe::with((first as f64) + (i + c) as f64, v[i + c], Interp::Linear)));
			}
		}
		(i, next) = (to, end);
	}
	o.push(next);
	// keys between two that rest say nothing
	let rests = |a: &Keyframe, b: &Keyframe| a.value == b.value && a.interp != Interp::Bezier;
	let mut k = 1;
	while k + 1 < o.len() {
		if rests(&o[k - 1], &o[k]) && rests(&o[k], &o[k + 1]) { _ = o.remove(k) } else { k += 1 }
	}
	if o.len() > 2 && rests(&o[0], &o[1]) {
		o.remove(0);
	}
	if o.len() > 2 && rests(&o[o.len() - 2], &o[o.len() - 1]) {
		o.pop();
	}
	Some(o)
}
/// The numbers of a stroke that keys can change: path, value, how exact.
fn numbers(s: &Stroke, k: f32) -> Vec<(String, f64, f64)> {
	let mut o: Vec<(String, f64, f64)> = Vec::new();
	let len = 0.03 * k as f64;
	let mut put = |n: &str, v: &[f32], tol: f64| {
		if let [v] = v { o.push((n.into(), *v as f64, tol)) } else { v.iter().enumerate().for_each(|(i, v)| o.push((format!("{n}/{i}"), *v as f64, tol))) }
	};
	put("alpha", &[s.alpha], 0.002);
	put("location", &s.location.to_array()[..2], len);
	put("rotation", &[s.rotation], 0.0005);
	put("scale", &s.scale.to_array(), 0.0005);
	put("width", &[s.width], len);
	put("trim_start", &[s.trim_start], 0.0003);
	put("trim_end", &[s.trim_end], 0.0003);
	put("trim_offset", &[s.trim_offset], 0.0003);
	put("dash_offset", &[s.dash_offset], len);
	for (n, on, c, p) in [("stroke", s.stroke, s.stroke_color, &s.stroke_paint), ("fill", s.fill, s.fill_color, &s.fill_paint)] {
		if !on {
			continue;
		}
		put(&format!("{n}_color"), &c.to_array(), 0.002);
		if p.kind != PaintKind::Solid {
			put(&format!("{n}_paint/start"), &p.start.to_array(), len);
			put(&format!("{n}_paint/end"), &p.end.to_array(), len);
			for (i, x) in p.stops.iter().enumerate() {
				put(&format!("{n}_paint/stops/{i}/position"), &[x.position], 0.001);
				put(&format!("{n}_paint/stops/{i}/color"), &x.color.to_array(), 0.002);
			}
		}
	}
	let mut values = |pre: &str, p: &PropMap| {
		for (n, v) in p {
			let at = format!("{pre}/{}", reflect::seg(n));
			match v {
				Value::Float(f) => put(&at, &[*f as f32], if n.contains("rotation") || n == "angle" { 0.0005 } else { len.min(0.002) }),
				Value::Vec2(v) => put(&at, &v.to_array(), len.min(0.002)),
				Value::Vec3(v) => put(&at, &v.to_array(), len.min(0.002)),
				_ => {}
			}
		}
	};
	values("params", &s.params);
	for m in &s.modifiers {
		values(&format!("modifiers/{}/params", reflect::seg(&m.name)), &m.params);
	}
	o
}
/// The stroke without what `numbers` tells and without its points.
fn bare(s: &Stroke) -> Stroke {
	let still = |p: &PropMap| p.iter().map(|(k, v)| (k.clone(), if matches!(v, Value::Float(_) | Value::Vec2(_) | Value::Vec3(_)) { Value::None } else { v.clone() })).collect::<PropMap>();
	let paint = |p: &Paint| Paint { start: Vec2::ZERO, end: Vec2::X, stops: vec![GradientStop::default(); p.stops.len()], ..p.clone() };
	Stroke {
		alpha: 1.0,
		location: Vec3::ZERO,
		rotation: 0.0,
		scale: Vec2::ONE,
		width: 0.0,
		trim_start: 0.0,
		trim_end: 1.0,
		trim_offset: 0.0,
		dash_offset: 0.0,
		stroke_color: Vec4::ONE,
		fill_color: Vec4::ONE,
		stroke_paint: paint(&s.stroke_paint),
		fill_paint: paint(&s.fill_paint),
		params: still(&s.params),
		modifiers: s.modifiers.iter().map(|m| Modifier { params: still(&m.params), ..m.clone() }).collect(),
		points: Buf::default(),
		handles: Buf::default(),
		..s.clone()
	}
}
fn near(a: &Stroke, b: &Stroke, tol: f32) -> bool {
	a.points.len() == b.points.len() && a.handles.len() == b.handles.len() && a.points.iter().zip(b.points.iter()).all(|(a, b)| a.abs_diff_eq(*b, tol)) && a.handles.iter().flatten().zip(b.handles.iter().flatten()).all(|(a, b)| (a - b).abs() <= tol)
}
fn mode(j: &Json) -> Option<BlendMode> {
	use BlendMode::*;
	const M: [BlendMode; 17] = [Normal, Multiply, Screen, Overlay, Darken, Lighten, ColorDodge, ColorBurn, HardLight, SoftLight, Difference, Exclusion, Hue, Saturation, Color, Luminosity, Add];
	M.get(j.as_u64().unwrap_or(0) as usize).copied()
}
/// Keys of one number with the easing they have in the file.
fn keys(p: &Prop, c: usize, time: (f64, f64), f: &dyn Fn(f64) -> f64) -> Vec<Keyframe> {
	if !p.moves() {
		return Vec::new();
	}
	let v = |k: &Key| f(k.v.get(c).or(k.v.last()).copied().unwrap_or(0.0) as f64);
	let mut o: Vec<Keyframe> = p.keys.iter().map(|k| Keyframe { left_type: HandleType::Free, right_type: HandleType::Free, ..Keyframe::with((k.t - time.1) / time.0, v(k), if k.hold { Interp::Constant } else if k.out.is_empty() { Interp::Linear } else { Interp::Bezier }) }).collect();
	for i in 1..o.len() {
		let (q, r) = p.keys[i - 1].handles(c);
		let (dt, dv) = (o[i].frame - o[i - 1].frame, o[i].value - o[i - 1].value);
		(o[i - 1].right_x, o[i - 1].right_y) = (q[0] as f64 * dt, q[1] as f64 * dv);
		(o[i].left_x, o[i].left_y) = ((r[0] as f64 - 1.0) * dt, (r[1] as f64 - 1.0) * dv);
	}
	// two keys on one frame are a jump
	o.dedup_by(|b, a| { let same = (b.frame - a.frame).abs() < 1e-6; if same { *a = Keyframe { left_x: a.left_x, left_y: a.left_y, ..b.clone() } } same });
	if o.iter().all(|k| (k.value - o[0].value).abs() < 1e-9 && k.right_y == 0.0 && k.left_y == 0.0) { Vec::new() } else { o }
}

struct Load<'a> {
	doc: &'a mut Document,
	file: &'a Json,
	folder: Option<PathBuf>,
	k: f32,
	fps: f64,
	/// from the corner of the picture to its middle
	center: Vec2,
	end: i32,
	lost: parking_lot::Mutex<BTreeSet<String>>,
	out: Vec<DrawingLayer>,
	curves: Vec<(usize, String, Vec<Keyframe>)>,
	names: BTreeSet<String>,
	images: BTreeMap<String, Option<Id<Image>>>,
}
impl Load<'_> {
	fn lose(&self, s: &str) {
		self.lost.lock().insert(s.into());
	}
	fn name(&mut self, want: &str) -> String {
		let n = crate::commands::unique(if want.is_empty() { "Layer" } else { want }, self.names.iter().map(String::as_str));
		self.names.insert(n.clone());
		n
	}
	fn curve(&mut self, i: usize, path: &str, k: Vec<Keyframe>) {
		if !k.is_empty() {
			self.curves.push((i, path.into(), k));
		}
	}
	/// Where a layer is and how it moves. `root` = it lies in the picture, not in another layer.
	fn place(&mut self, i: usize, p: &Place, time: &Time, range: (i32, i32), root: bool, opacity: bool) {
		let k = self.k;
		let shift = if root { self.center } else { Vec2::ZERO };
		let t0 = time.at(range.0 as f64);
		let pivot = up(&p.a.at(t0), k);
		if p.sk.is_some() {
			self.lose("slanted layers");
		}
		let l = &mut self.out[i];
		l.pivot = pivot.extend(0.0);
		l.location = (p.position(t0, k) + shift - pivot).extend(0.0);
		l.rotation.z = p.turn(t0);
		l.scale = p.scale(t0).extend(1.0);
		if opacity {
			l.opacity = p.opacity(t0);
		}
		let first = range.0;
		match time.even().filter(|e| e.0 > 1e-9 && !p.a.moves() && !p.p.curved()) {
			Some(e) => {
				let (x, y) = match &p.split {
					Some((x, y)) => ((x, 0), (y, 0)),
					None => ((&p.p, 0), (&p.p, 1)),
				};
				let (at, k) = ((shift - pivot).as_dvec2(), k as f64);
				self.curve(i, "location/0", keys(x.0, x.1, e, &|v| v * k + at.x));
				self.curve(i, "location/1", keys(y.0, y.1, e, &|v| -v * k + at.y));
				self.curve(i, "rotation/2", keys(&p.r, 0, e, &|v| -v.to_radians()));
				self.curve(i, "scale/0", keys(&p.s, 0, e, &|v| v / 100.0));
				self.curve(i, "scale/1", keys(&p.s, 1, e, &|v| v / 100.0));
				if opacity {
					self.curve(i, "opacity", keys(&p.o, 0, e, &|v| v / 100.0));
				}
			}
			None => {
				let all: Vec<[f64; 6]> = (range.0..range.1)
					.into_par_iter()
					.map(|f| {
						let t = time.at(f as f64);
						let q = p.position(t, k) + (Mat4::from_rotation_z(p.turn(t)) * Mat4::from_scale(p.scale(t).extend(1.0))).transform_point3((pivot - up(&p.a.at(t), k)).extend(0.0)).truncate() + shift - pivot;
						let s = p.scale(t);
						[q.x, q.y, p.turn(t), s.x, s.y, p.opacity(t)].map(f64::from)
					})
					.collect();
				for (c, (path, tol)) in [("location/0", 0.05 * k as f64), ("location/1", 0.05 * k as f64), ("rotation/2", 0.001), ("scale/0", 0.001), ("scale/1", 0.001), ("opacity", 0.002)].into_iter().enumerate().take(if opacity { 6 } else { 5 }) {
					let v: Vec<f64> = all.iter().map(|a| a[c]).collect();
					self.curve(i, path, fit(&v, first, tol, &[]).unwrap_or_default());
				}
			}
		}
	}
	/// Strokes over the frames `a..b`: one drawing with keys, or one for each change.
	/// `list`: the shapes it is made of, for the easing of their movements.
	fn content(&mut self, i: usize, (a, b): (i32, i32), moves: bool, list: Option<(&[Item], &Time)>, make: &(dyn Fn(i32) -> Vec<Stroke> + Sync)) {
		// one more than is seen: movements often end where the layer does
		let mut all: Vec<Vec<Stroke>> = if moves { (a..=b).into_par_iter().map(make).collect() } else { vec![make(a)] };
		all.par_iter_mut().for_each(|l| {
			// curves find strokes by their names
			let mut used = BTreeSet::new();
			for s in l {
				s.name = crate::commands::unique(if s.name.is_empty() { "Shape" } else { &s.name }, used.iter().map(String::as_str));
				used.insert(s.name.clone());
			}
		});
		let k = self.k;
		let first: Vec<Stroke> = all[0].iter().map(bare).collect();
		let alike = |l: &Vec<Stroke>| l.len() == first.len() && l.iter().zip(&first).zip(&all[0]).all(|((s, b), f)| bare(s) == *b && near(s, f, 0.02 * k));
		let more = all.len() > (b - a).max(1) as usize && !alike(&all[all.len() - 1]);
		let same = all[..all.len() - more as usize].par_iter().all(alike);
		all.truncate(all.len() - more as usize);
		let ways = list.map_or(Vec::new(), |(l, t)| ways(l, t, a, all.len()));
		let mut frames: Vec<DrawingFrame> = Vec::new();
		if same {
			let layer = self.out[i].name.clone();
			let mut strokes = std::mem::take(&mut all[0]);
			let mut found = Vec::new();
			for (j, s) in strokes.iter_mut().enumerate() {
				let base = numbers(s, k);
				let rows: Vec<Vec<f64>> = std::iter::once(base.iter().map(|x| x.1).collect()).chain(all[1..].iter().map(|l| numbers(&l[j], k).into_iter().map(|x| x.1).collect())).collect();
				let mut mine = Vec::new();
				for (c, (path, _, tol)) in base.iter().enumerate() {
					let mut v: Vec<f64> = rows.iter().map(|r| r[c]).collect();
					if path == "rotation" {
						for n in 1..v.len() {
							v[n] -= ((v[n] - v[n - 1]) / std::f64::consts::TAU).round() * std::f64::consts::TAU;
						}
					}
					mine.extend(fit(&v, a, *tol, &ways).map(|k| (path.clone(), k)));
				}
				// what stays where it is needs no place of its own
				let free = |p: &str| !["location", "rotation", "scale", "width", "dash_offset", "stroke_paint", "fill_paint", "modifiers"].iter().any(|x| p.starts_with(x));
				if s.kind.is_empty() && s.modifiers.is_empty() && mine.iter().all(|m| free(&m.0)) {
					let m = eval::placement(s);
					eval::transform(s, &m);
					(s.location, s.rotation, s.scale, s.pivot) = (Vec3::ZERO, 0.0, Vec2::ONE, Vec3::ZERO);
				}
				let pre = crate::keys::stroke(&layer, 0, &s.name);
				let own = crate::keys::layer(&layer).len() + 1;
				found.extend(mine.into_iter().map(|(p, k)| (i, format!("{}/{p}", &pre[own..]), k)));
			}
			self.curves.extend(found);
			frames.push(DrawingFrame { frame: a, strokes: strokes.into(), ..Default::default() });
		} else {
			for (n, l) in all.into_iter().take((b - a).max(1) as usize).enumerate() {
				if frames.last().is_none_or(|f| *f.strokes != l) {
					frames.push(DrawingFrame { frame: a + n as i32, strokes: l.into(), ..Default::default() });
				}
			}
		}
		if b < self.end {
			frames.push(DrawingFrame { frame: b, ..Default::default() });
		}
		self.out[i].frames = frames;
	}
	fn image(&mut self, id: &str) -> Option<(Id<Image>, Vec2)> {
		let a = self.file["assets"].as_array()?.iter().find(|a| a["id"].as_str() == Some(id))?;
		let size = Vec2::new(a["w"].as_f64().unwrap_or(0.0) as f32, a["h"].as_f64().unwrap_or(0.0) as f32);
		if !self.images.contains_key(id) {
			let p = a["p"].as_str().unwrap_or("");
			let data = if let Some((_, d)) = p.strip_prefix("data:").and_then(|d| d.split_once("base64,")) {
				use base64::Engine;
				base64::engine::general_purpose::STANDARD.decode(d.trim()).ok()
			} else {
				// only files beside the animation
				let at = PathBuf::from(a["u"].as_str().unwrap_or("")).join(p);
				let inside = at.components().all(|c| matches!(c, std::path::Component::Normal(_) | std::path::Component::CurDir));
				self.folder.as_ref().filter(|_| inside).and_then(|f| std::fs::read(f.join(at)).ok())
			};
			let i = data.and_then(|d| decode(id, &d)).map(|i| self.doc.add(i));
			self.images.insert(id.into(), i);
		}
		let i = self.images[id]?;
		let x = self.doc.images.get(i)?;
		Some((i, if size.cmpgt(Vec2::ZERO).all() { size } else { Vec2::new(x.width as f32, x.height as f32) }))
	}
	fn text(&self, s: &Json) -> Option<Stroke> {
		let words = s["t"].as_str()?;
		let k = self.k;
		let f = |n: &str, d: f64| s[n].as_f64().unwrap_or(d);
		let name = s["f"].as_str().unwrap_or("");
		let font = self.file["fonts"]["list"].as_array().into_iter().flatten().find(|x| x["fName"].as_str() == Some(name));
		let (family, style) = font.map_or((name, ""), |x| (x["fFamily"].as_str().unwrap_or(name), x["fStyle"].as_str().unwrap_or("")));
		let low = style.to_lowercase();
		let weight = [("thin", 100), ("extralight", 200), ("ultralight", 200), ("light", 300), ("medium", 500), ("semibold", 600), ("demibold", 600), ("extrabold", 800), ("ultrabold", 800), ("bold", 700), ("black", 900), ("heavy", 900)].iter().find(|w| low.replace([' ', '-'], "").contains(w.0)).map_or(400i64, |w| w.1);
		let size = f("s", 16.0);
		let align = match s["j"].as_i64() { Some(1) => "right", Some(2) => "center", Some(3..) => "justify", _ => "left" };
		let color = |n: &str| { let v = floats(&s[n]); (v.len() >= 3).then(|| Vec4::new(linear(v[0].clamp(0.0, 1.0)), linear(v[1].clamp(0.0, 1.0)), linear(v[2].clamp(0.0, 1.0)), 1.0)) };
		let mut o = Stroke { name: words.split(['\r', '\n']).next().unwrap_or("").chars().take(24).collect(), kind: "text".into(), stroke: false, fill: true, fill_color: color("fc").unwrap_or(Vec4::ONE), ..Default::default() };
		if let Some(c) = color("sc").filter(|_| f("sw", 0.0) > 0.0) {
			(o.stroke, o.stroke_color, o.width) = (true, c, f("sw", 0.0) as f32 * k);
		}
		let mut set = |n: &str, v: Value| { o.params.insert(n.into(), v); };
		set("text", words.replace("\r\n", "\n").replace(['\r', '\u{3}'], "\n").replace('{', "{{").replace('}', "}}").into());
		set("font", family.into());
		set("size", (size * k as f64).into());
		set("weight", weight.into());
		set("italic", (low.contains("italic") || low.contains("oblique")).into());
		set("tracking", f("tr", 0.0).into());
		set("align", align.into());
		if f("lh", 0.0) > 0.0 && size > 0.0 {
			set("leading", (f("lh", 0.0) / size).into());
		}
		let (sz, ps) = (floats(&s["sz"]), floats(&s["ps"]));
		if let ([w, h, ..], [x, y, ..]) = (&sz[..], &ps[..]) {
			set("box", Vec2::new(*w * k, 0.0).into());
			let _ = h;
			// the first line stands below the upper edge
			let x = x + match align { "center" => w * 0.5, "right" => *w, _ => 0.0 };
			o.location = up(&[x, y + size as f32 * 0.8], k).extend(0.0);
		}
		if f("ls", 0.0) != 0.0 {
			o.location.y += f("ls", 0.0) as f32 * k;
		}
		Some(o)
	}

	fn comp(&mut self, layers: &[Json], time: &Time, range: (i32, i32), parent: &str, root: bool, depth: u32) {
		if depth > 24 || range.1 <= range.0 {
			return;
		}
		let names: Vec<String> = layers.iter().map(|l| if l["ty"] == 3 { String::new() } else { self.name(l["nm"].as_str().unwrap_or("")) }).collect();
		let find = |n: &Json| n.as_f64().and_then(|n| layers.iter().position(|l| l["ind"].as_f64() == Some(n)));
		// groups that carry the moves of parent layers, shared with the layer below where they are the same
		let mut open: Vec<(usize, String)> = Vec::new();
		for i in (0..layers.len()).rev() {
			let l = &layers[i];
			if l["ty"] == 3 {
				continue;
			}
			let mut chain: Vec<usize> = Vec::new();
			let mut at = find(&l["parent"]);
			while let Some(p) = at.filter(|p| *p != i && !chain.contains(p)) {
				chain.push(p);
				at = find(&layers[p]["parent"]);
			}
			chain.reverse();
			let same = open.iter().zip(&chain).take_while(|(a, b)| a.0 == **b).count();
			open.truncate(same);
			for p in &chain[same..] {
				let up = open.last().map_or(parent, |o| &o.1).to_string();
				let name = self.name(&format!("{} moves", layers[*p]["nm"].as_str().unwrap_or("Parent")));
				self.out.push(DrawingLayer { name: name.clone(), group: true, parent: up, ..Default::default() });
				self.place(self.out.len() - 1, &Place::new(&layers[*p]["ks"]), time, range, root && open.is_empty(), false);
				open.push((*p, name));
			}
			let up = open.last().map_or(parent, |o| &o.1).to_string();
			self.layer(layers, i, &names, time, range, &up, root && open.is_empty(), depth);
		}
	}
	#[allow(clippy::too_many_arguments)]
	fn layer(&mut self, layers: &[Json], i: usize, names: &[String], time: &Time, range: (i32, i32), parent: &str, root: bool, depth: u32) {
		let l = &layers[i];
		let (from, to) = (l["ip"].as_f64().unwrap_or(f64::MIN), l["op"].as_f64().unwrap_or(f64::MAX));
		let on: Vec<i32> = (range.0..range.1).filter(|f| { let t = time.at(*f as f64); t >= from - 1e-4 && t < to - 1e-4 }).collect();
		let (Some(a), Some(b)) = (on.first(), on.last()) else { return };
		let part = (*a, *b + 1);
		if l["ef"].as_array().is_some_and(|e| !e.is_empty()) || l["sy"].as_array().is_some_and(|e| !e.is_empty()) {
			self.lose("effects and layer styles");
		}
		if l["ddd"] == 1 {
			self.lose("3D layers");
		}
		if l["ao"] == 1 {
			self.lose("layers that turn along their way");
		}
		let place = Place::new(&l["ks"]);
		let mut new = DrawingLayer { name: names[i].clone(), parent: parent.into(), visible: l["hd"] != true, mask_only: l["td"].as_i64().is_some_and(|t| t > 0), ..Default::default() };
		match mode(&l["bm"]) {
			Some(m) => new.blend = m,
			None => self.lose("some blend modes"),
		}
		if let Some(how) = l["tt"].as_i64().filter(|t| *t > 0) {
			let of = layers.iter().position(|x| x["ind"].as_f64().is_some() && x["ind"].as_f64() == l["tp"].as_f64()).or(i.checked_sub(1));
			if let Some(m) = of {
				new.masks.push(names[m].clone());
				(new.invert_mask, new.mask_luma) = (how == 2 || how == 4, how >= 3);
			}
		}
		// ---- masks drawn on the layer
		let masks: Vec<(Prop, Prop)> = l["masksProperties"].as_array().into_iter().flatten().filter(|m| m["mode"] != "n").filter_map(|m| Some((Prop::new(&m["pt"])?, Prop::new(&m["o"]).unwrap_or(Prop::of(&[100.0]))))).collect();
		if !masks.is_empty() {
			let list = l["masksProperties"].as_array().unwrap();
			let out = |m: &Json| (m["mode"] == "s") != (m["inv"] == true);
			let inverted = list.iter().filter(|m| m["mode"] != "n").all(out);
			if list.iter().any(|m| !matches!(m["mode"].as_str(), Some("a" | "s" | "n")) || (m["mode"] != "n" && out(m) != inverted)) {
				self.lose("masks that mix in several ways");
			}
			if list.iter().any(|m| m["x"].get("k").is_some_and(|k| floats(k).iter().any(|v| *v != 0.0) && !k[0].is_object())) {
				self.lose("masks that are grown");
			}
			if new.masks.is_empty() {
				let name = self.name(&format!("{} mask", names[i]));
				self.out.push(DrawingLayer { name: name.clone(), parent: parent.into(), mask_only: true, ..Default::default() });
				let m = self.out.len() - 1;
				self.place(m, &place, time, part, root, false);
				let k = self.k;
				let moves = masks.iter().any(|m| m.0.moves() || m.1.moves());
				self.content(m, part, moves, None, &|f| {
					let t = time.at(f as f64);
					masks.iter().map(|(p, o)| { let mut s = Stroke { name: "Mask".into(), stroke: false, fill: true, fill_color: Vec4::ONE, alpha: o.one(t, 100.0) / 100.0, ..Default::default() }; geo::set_paths(&mut s, &[Path { closed: true, ..outline(&p.at(t), k) }]); s.cyclic = true; s }).collect()
				});
				new.masks.push(name);
				new.invert_mask = inverted;
			} else {
				self.lose("a mask on a layer that has a matte");
			}
		}
		let ty = l["ty"].as_i64().unwrap_or(-1);
		match ty {
			0 => {
				new.group = true;
				self.out.push(new);
				self.place(self.out.len() - 1, &place, time, part, root, true);
				let Some(inner) = self.file["assets"].as_array().and_then(|a| a.iter().find(|a| a["id"].is_string() && a["id"] == l["refId"])).and_then(|a| a["layers"].as_array()) else { return };
				let step = match Prop::new(&l["tm"]) {
					Some(p) => Step::Map(p, self.fps),
					None => {
						let k = l["sr"].as_f64().filter(|s| s.abs() > 1e-9).unwrap_or(1.0);
						Step::Even(1.0 / k, -l["st"].as_f64().unwrap_or(0.0) / k)
					}
				};
				let (w, h) = (l["w"].as_f64().unwrap_or(0.0), l["h"].as_f64().unwrap_or(0.0));
				if (w, h) != (self.file["w"].as_f64().unwrap_or(0.0), self.file["h"].as_f64().unwrap_or(0.0)) {
					self.lose("cutting off what reaches out of a composition");
				}
				self.comp(inner, &time.with(step), part, &names[i], false, depth + 1);
			}
			1 | 2 | 4 | 5 => {
				self.out.push(new);
				let n = self.out.len() - 1;
				self.place(n, &place, time, part, root, true);
				let k = self.k;
				match ty {
					4 => {
						let list = items(&l["shapes"], false);
						fn moves(l: &[Item]) -> bool {
							l.iter().any(|i| i.p.values().any(Prop::moves) || i.dash.iter().any(|d| d.1.moves()) || i.place.as_ref().is_some_and(|p| p.moves() || p.o.moves()) || moves(&i.items))
						}
						// what is lost is told once, whoever finds it
						let lost = parking_lot::Mutex::new(BTreeSet::new());
						let r = Read { k, lost: &lost };
						self.content(n, part, moves(&list), Some((&list, time)), &|f| r.strokes(&list, time.at(f as f64)));
						self.lost.lock().append(&mut lost.lock());
					}
					1 => {
						let size = Vec2::new(l["sw"].as_f64().unwrap_or(0.0) as f32, l["sh"].as_f64().unwrap_or(0.0) as f32) * k;
						let c = l["sc"].as_str().and_then(|c| <svgtypes::Color as std::str::FromStr>::from_str(c).ok()).map_or(Vec4::ONE, |c| Vec4::new(linear(c.red as f32 / 255.0), linear(c.green as f32 / 255.0), linear(c.blue as f32 / 255.0), 1.0));
						let params = [("width", size.x), ("height", size.y)].map(|(k, v)| (k.to_string(), Value::Float(v as f64))).into();
						let s = Stroke { name: names[i].clone(), kind: "rectangle".into(), params, location: Vec3::new(size.x, -size.y, 0.0) * 0.5, stroke: false, fill: true, fill_color: c, ..Default::default() };
						self.content(n, part, false, None, &|_| vec![s.clone()]);
					}
					2 => {
						let Some((image, size)) = self.image(l["refId"].as_str().unwrap_or("")) else {
							self.lose("pictures that cannot be read");
							return;
						};
						let (w, h) = (size.x * k, size.y * k);
						let mut s = Stroke { name: names[i].clone(), fill: true, stroke: false, fill_color: Vec4::ONE, ..Default::default() };
						geo::set_paths(&mut s, &[rectangle(Vec2::new(w, -h) * 0.5, Vec2::new(w, h), 0.0)]);
						s.cyclic = true;
						s.fill_paint = Paint { kind: PaintKind::Image, image, start: Vec2::new(0.0, -h), end: Vec2::new(w, -h), side: Vec2::new(0.0, h), relative: false, ..Default::default() };
						self.content(n, part, false, None, &|_| vec![s.clone()]);
					}
					_ => {
						if l["t"]["a"].as_array().is_some_and(|a| !a.is_empty()) {
							self.lose("letters that move one by one");
						}
						let k: Vec<(f64, Option<Stroke>)> = l["t"]["d"]["k"].as_array().into_iter().flatten().map(|k| (k["t"].as_f64().unwrap_or(0.0), self.text(&k["s"]))).collect();
						if k.is_empty() {
							return;
						}
						self.content(n, part, k.len() > 1, None, &|f| {
							let t = time.at(f as f64);
							k[k.partition_point(|k| k.0 <= t).max(1) - 1].1.clone().into_iter().collect()
						});
					}
				}
			}
			_ => self.lose("sounds, cameras and other layers without a picture"),
		}
	}
}

/// Read a Lottie file. Pictures are added to `doc`; the layers are for the caller to put into a drawing.
pub fn import(doc: &mut Document, data: &[u8], o: &Import) -> Result<Imported> {
	if data.starts_with(b"PK") {
		bail!("this is a packed .lottie file; unpack it and import the .json in its folder 'animations'");
	}
	let j: Json = serde_json::from_slice(data).map_err(|e| anyhow!("this is not a Lottie file: {e}"))?;
	let (Some(layers), Some(w), Some(h)) = (j["layers"].as_array(), j["w"].as_f64(), j["h"].as_f64()) else { bail!("this is not a Lottie file: it has no layers or no size") };
	if w <= 0.0 || h <= 0.0 {
		bail!("this is not a Lottie file: its size is {w} x {h}");
	}
	let k = o.scale.unwrap_or(o.height / h as f32).max(1e-9);
	let fps = j["fr"].as_f64().filter(|f| *f > 0.0).unwrap_or(30.0);
	let (from, to) = (j["ip"].as_f64().unwrap_or(0.0), j["op"].as_f64().unwrap_or(0.0));
	let slope = fps / o.fps.max(1e-6);
	let end = o.start + (to - from).max(1.0) / slope;
	if end - o.start > 100_000.0 {
		bail!("the animation has {:.0} frames, more than 100000", end - o.start);
	}
	let range = (o.start.round() as i32, end.ceil() as i32);
	let center = Vec2::new(-w as f32, h as f32) * 0.5 * k + o.at;
	let mut l = Load { doc, file: &j, folder: o.folder.clone(), k, fps, center, end: range.1, lost: Default::default(), out: Vec::new(), curves: Vec::new(), names: BTreeSet::new(), images: BTreeMap::new() };
	l.comp(layers, &Time { steps: vec![Step::Even(slope, from - o.start * slope)] }, range, "", true, 0);
	let Load { out, curves, lost, .. } = l;
	Ok(Imported { layers: out, curves, size: Vec2::new(w as f32, h as f32) * k, end, lost: lost.into_inner().into_iter().collect() })
}
