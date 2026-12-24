//! Curves as arrays: control points of all splines one after another, evaluated together.
use crate::cols::*;
use crate::same_col;
use glam::{Mat4, Quat, Vec3};
use r3d_core::{Buf, Curve, CurveHandle, CurvePoint, Id, Material, Spline, SplineKind};
use r3d_nodes::field::{Arr, Cell, Col, Kind, Vals};
use std::sync::Arc;

pub const POLY: i32 = 0;
pub const BEZIER: i32 = 1;
pub const NURBS: i32 = 2;
pub const CATMULL: i32 = 3;
pub const FREE: i32 = 0;
pub const ALIGNED: i32 = 1;
pub const VECTOR: i32 = 2;
pub const AUTO: i32 = 3;

/// Attributes with a meaning: `radius`, `tilt`, `handle_left`, `handle_right`, `handle_type_left`, `handle_type_right`,
/// `nurbs_weight` per point; `curve_type`, `cyclic`, `resolution`, `nurbs_order`, `nurbs_endpoint`, `normal_mode`,
/// `nurbs_bezier` (three points per knot, as a Bézier curve has them), `material_index` per curve.
#[derive(Clone, Default)]
pub struct Curves {
	pub positions: Buf<Vec3>,
	/// one more than there are curves
	pub offsets: Buf<u32>,
	pub point: Attrs,
	pub curve: Attrs,
	pub materials: Vec<Id<Material>>,
	/// bevel, extrusion and fill of the object the curves came from
	pub base: Option<Arc<Curve>>,
	pub(crate) eval: Lazy<Evaled>,
	pub(crate) ends: Lazy<(Buf<Vec3>, Buf<Vec3>)>,
}
/// What a missing attribute stands for.
pub fn preset(name: &str) -> Option<Cell> {
	Some(match name {
		"radius" | "nurbs_weight" => Cell::Float(1.0),
		"tilt" => Cell::Float(0.0),
		"curve_type" | "normal_mode" | "material_index" => Cell::Int(0),
		"resolution" => Cell::Int(12),
		"nurbs_order" => Cell::Int(4),
		"handle_type_left" | "handle_type_right" => Cell::Int(AUTO),
		"cyclic" => Cell::Bool(false),
		"nurbs_endpoint" => Cell::Bool(true),
		_ => return None,
	})
}
/// Curves as lines fine enough to look at.
#[derive(Default)]
pub struct Evaled {
	pub positions: Buf<Vec3>,
	pub offsets: Vec<u32>,
	/// how much each control point counts
	pub src: Mixer,
	/// evaluated point that sits on each control point
	pub knots: Vec<u32>,
	/// way from the start of the curve
	pub along: Vec<f32>,
	/// whole length per curve, closing piece included
	pub total: Vec<f32>,
	pub cyclic: Vec<bool>,
	pub tangents: Buf<Vec3>,
	pub normals: Buf<Vec3>,
}

impl Curves {
	pub fn new(positions: Vec<Vec3>, offsets: Vec<u32>) -> Curves {
		Curves { positions: positions.into(), offsets: offsets.into(), ..Default::default() }
	}
	/// One line through points.
	pub fn line(positions: Vec<Vec3>, cyclic: bool) -> Curves {
		let n = positions.len() as u32;
		let mut c = Curves::new(positions, vec![0, n]);
		if cyclic {
			c.curve.insert("cyclic".into(), Col::Bool(vec![true].into()));
		}
		c
	}
	pub fn curves(&self) -> usize {
		self.offsets.len().saturating_sub(1)
	}
	pub fn range(&self, i: usize) -> std::ops::Range<usize> {
		self.offsets[i] as usize..self.offsets[i + 1] as usize
	}
	pub fn sizes(&self) -> Vec<u32> {
		self.offsets.windows(2).map(|w| w[1] - w[0]).collect()
	}
	fn set<T: r3d_nodes::field::Elem>(&self, a: &Attrs, name: &str) -> Vals<T> {
		match a.get(name) {
			Some(c) => Arr::Many(c.clone()).typed(),
			None => Arr::One(preset(name).unwrap_or(Cell::zero(T::KIND))).typed(),
		}
	}
	pub fn of_point<T: r3d_nodes::field::Elem>(&self, name: &str) -> Vals<T> {
		if let Some(c) = self.curve.get(name).filter(|_| !self.point.contains_key(name)) {
			return Arr::Many(self.to_points(c)).typed();
		}
		self.set(&self.point, name)
	}
	pub fn of_curve<T: r3d_nodes::field::Elem>(&self, name: &str) -> Vals<T> {
		self.set(&self.curve, name)
	}
	pub fn to_points(&self, c: &Col) -> Col {
		same_col!(c, b => pieces(&self.sizes(), |i, o| o.fill(b[i])))
	}
	pub fn to_curves(&self, c: &Col) -> Col {
		same_col!(c, b => par(self.curves(), |i| Blend::blend(b[self.range(i)].iter().map(|v| (*v, 1.0)))))
	}
	/// Number of the curve of every point.
	pub fn owner(&self) -> Vec<u32> {
		pieces(&self.sizes(), |i, o| o.fill(i as u32))
	}
	/// Change something; what was computed is forgotten.
	pub fn edit(&self, f: impl FnOnce(&mut Curves)) -> Curves {
		let mut c = self.clone();
		f(&mut c);
		c
	}
	/// Points elsewhere; handles come along.
	pub fn moved(&self, p: Buf<Vec3>) -> Curves {
		let mut c = self.clone();
		for n in ["handle_left", "handle_right"] {
			if let Some(Col::Vec(b)) = self.point.get(n) {
				c.point.insert(n.into(), Col::Vec(par(b.len(), |i| b[i] + (p[i] - self.positions[i])).into()));
			}
		}
		c.positions = p;
		c.settle()
	}
	pub fn transform(&self, t: Mat4) -> Curves {
		let mut c = self.clone();
		let go = |b: &Buf<Vec3>| -> Buf<Vec3> { par(b.len(), |i| t.transform_point3(b[i])).into() };
		c.positions = go(&self.positions);
		for n in ["handle_left", "handle_right"] {
			if let Some(Col::Vec(b)) = self.point.get(n) {
				c.point.insert(n.into(), Col::Vec(go(b)));
			}
		}
		c
	}
	fn any_kind(&self, k: i32) -> bool {
		self.of_curve::<i32>("curve_type").buf(self.curves()).contains(&k)
	}
	/// Work out handles that follow from the points.
	pub fn settle(&self) -> Curves {
		if !self.any_kind(BEZIER) {
			return self.clone();
		}
		let n = self.positions.len();
		let (kl, kr) = (self.of_point::<i32>("handle_type_left"), self.of_point::<i32>("handle_type_right"));
		let mut l = self.point.get("handle_left").map(|c| Arr::Many(c.clone()).typed::<Vec3>().buf(n).to_vec()).unwrap_or_else(|| self.positions.to_vec());
		let mut r = self.point.get("handle_right").map(|c| Arr::Many(c.clone()).typed::<Vec3>().buf(n).to_vec()).unwrap_or_else(|| self.positions.to_vec());
		let missing = !self.point.contains_key("handle_left");
		let cyc = self.of_curve::<bool>("cyclic");
		for c in 0..self.curves() {
			let range = self.range(c);
			let k = range.len();
			for i in range.clone() {
				let at = |j: isize| -> Option<Vec3> {
					let j = i as isize - range.start as isize + j;
					if j >= 0 && j < k as isize {
						Some(self.positions[range.start + j as usize])
					} else if cyc.at(c) && k > 1 {
						Some(self.positions[range.start + j.rem_euclid(k as isize) as usize])
					} else {
						None
					}
				};
				let (tl, tr) = (if missing && kl.at(i) < VECTOR { AUTO } else { kl.at(i) }, if missing && kr.at(i) < VECTOR { AUTO } else { kr.at(i) });
				let (a, b) = auto_handles(at(-1), self.positions[i], at(1));
				let p = self.positions[i];
				// past the ends a straight handle goes on in the direction of the one piece there is
				if tl == AUTO {
					l[i] = a;
				} else if tl == VECTOR {
					l[i] = at(-1).map(|q| p + (q - p) / 3.0).or(at(1).map(|q| p + (p - q) / 3.0)).unwrap_or(p);
				}
				if tr == AUTO {
					r[i] = b;
				} else if tr == VECTOR {
					r[i] = at(1).map(|q| p + (q - p) / 3.0).or(at(-1).map(|q| p + (p - q) / 3.0)).unwrap_or(p);
				}
				// an aligned handle lies opposite one that was worked out
				if tl == ALIGNED && tr >= VECTOR && r[i] != p {
					l[i] = p - (r[i] - p).normalize_or_zero() * l[i].distance(p);
				} else if tr == ALIGNED && tl >= VECTOR && l[i] != p {
					r[i] = p - (l[i] - p).normalize_or_zero() * r[i].distance(p);
				}
			}
		}
		let mut c = self.clone();
		c.point.insert("handle_left".into(), Col::Vec(l.into()));
		c.point.insert("handle_right".into(), Col::Vec(r.into()));
		c
	}
	/// Some of the curves, in this order.
	pub fn gather(&self, list: &[u32]) -> Curves {
		let sizes: Vec<u32> = list.iter().map(|i| self.range(*i as usize).len() as u32).collect();
		let map = pieces(&sizes, |i, o: &mut [u32]| {
			let s = self.offsets[list[i] as usize];
			o.iter_mut().enumerate().for_each(|(k, o)| *o = s + k as u32);
		});
		let positions = r3d_nodes::field::gather(&self.positions, &map);
		Curves { positions: positions.into(), offsets: offsets(sizes).into(), point: gather_attrs(&self.point, &map), curve: gather_attrs(&self.curve, list), materials: self.materials.clone(), base: self.base.clone(), ..Default::default() }
	}
	/// Only the points for which this says yes; curves left without points are gone.
	pub fn keep_points(&self, keep: &[bool]) -> Curves {
		let map: Vec<u32> = (0..keep.len() as u32).filter(|i| keep[*i as usize]).collect();
		let (mut sizes, mut list) = (Vec::new(), Vec::new());
		for c in 0..self.curves() {
			let k = keep[self.range(c)].iter().filter(|x| **x).count() as u32;
			if k > 0 {
				sizes.push(k);
				list.push(c as u32);
			}
		}
		Curves {
			positions: r3d_nodes::field::gather(&self.positions, &map).into(),
			offsets: offsets(sizes).into(),
			point: gather_attrs(&self.point, &map),
			curve: gather_attrs(&self.curve, &list),
			materials: self.materials.clone(),
			base: self.base.clone(),
			..Default::default()
		}
	}
	/// New straight curves from blends of evaluated points; settings of the curves stay.
	pub fn from_rows(&self, sizes: Vec<u32>, rows: &[([u32; 2], [f32; 2])]) -> Curves {
		let e = self.evaluated();
		let mut c = Curves { positions: par(rows.len(), |i| e.positions[rows[i].0[0] as usize] * rows[i].1[0] + e.positions[rows[i].0[1] as usize] * rows[i].1[1]).into(), offsets: offsets(sizes).into(), materials: self.materials.clone(), base: self.base.clone(), ..Default::default() };
		c.point = self.point.iter().filter(|a| !a.0.starts_with("handle_") && *a.0 != "nurbs_weight").map(|(k, v)| (k.clone(), blend_rows(&e.src.col(v), rows))).collect();
		c.curve = self.curve.iter().filter(|a| !matches!(a.0.as_str(), "curve_type" | "resolution" | "nurbs_order" | "nurbs_endpoint" | "nurbs_bezier")).map(|(k, v)| (k.clone(), v.clone())).collect();
		c
	}
	/// Straight lines through the evaluated points.
	pub fn flattened(&self) -> Curves {
		if !self.curve.contains_key("curve_type") {
			return self.clone();
		}
		let e = self.evaluated();
		let mut c = Curves { positions: e.positions.clone(), offsets: e.offsets.clone().into(), materials: self.materials.clone(), base: self.base.clone(), ..Default::default() };
		c.point = self.point.iter().filter(|a| !a.0.starts_with("handle_") && *a.0 != "nurbs_weight").map(|(k, v)| (k.clone(), e.src.col(v))).collect();
		c.curve = self.curve.iter().filter(|a| !matches!(a.0.as_str(), "curve_type" | "resolution" | "nurbs_order" | "nurbs_endpoint" | "nurbs_bezier")).map(|(k, v)| (k.clone(), v.clone())).collect();
		c
	}

	pub fn evaluated(&self) -> &Evaled {
		self.eval.get(|| self.evaluate())
	}
	fn evaluate(&self) -> Evaled {
		let nc = self.curves();
		let kind = self.of_curve::<i32>("curve_type");
		let res = self.of_curve::<i32>("resolution");
		let cyc = self.of_curve::<bool>("cyclic");
		let (order, clamped, thirds) = (self.of_curve::<i32>("nurbs_order"), self.of_curve::<bool>("nurbs_endpoint"), self.of_curve::<bool>("nurbs_bezier"));
		let knots_of = |c: usize| Knots { order: order.at(c), cyclic: cyc.at(c), clamped: clamped.at(c), thirds: thirds.at(c), n: self.range(c).len() };
		let (tl, tr) = (self.of_point::<i32>("handle_type_left"), self.of_point::<i32>("handle_type_right"));
		let bez = if self.any_kind(BEZIER) && !self.point.contains_key("handle_left") { Some(self.settle()) } else { None };
		let me = bez.as_ref().unwrap_or(self);
		let vecs = |n: &str| me.point.get(n).map(|c| Arr::Many(c.clone()).typed::<Vec3>().buf(self.positions.len())).unwrap_or_default();
		let (hl, hr) = (vecs("handle_left"), vecs("handle_right"));
		let weight = self.of_point::<f32>("nurbs_weight");
		let p = &self.positions;
		let steps = |c: usize| res.at(c).clamp(1, 1024) as usize;
		let straight = |a: usize, b: usize| tr.at(a) == VECTOR && tl.at(b) == VECTOR;
		let segs = |c: usize| {
			let n = self.range(c).len();
			if n < 2 { 0 } else if cyc.at(c) { n } else { n - 1 }
		};
		let count = |c: usize| -> u32 {
			let r = self.range(c);
			let (n, s, open) = (r.len(), segs(c), !cyc.at(c) as usize);
			(match kind.at(c) {
				_ if n < 2 => n,
				BEZIER => (0..s).map(|i| if straight(r.start + i, r.start + (i + 1) % n) { 1 } else { steps(c) }).sum::<usize>() + open,
				NURBS => knots_of(c).spans() * steps(c) + open,
				CATMULL => s * steps(c) + open,
				_ => n,
			}) as u32
		};
		let sizes: Vec<u32> = if self.curve.contains_key("curve_type") { par(nc, count) } else { self.sizes() };
		let off = offsets(sizes.iter().copied());
		let made: Vec<(Vec3, u32, u32, f32)> = pieces(&sizes, |c, o| {
			let r = self.range(c);
			let (s, n) = (r.start, r.len());
			let k = if n < 2 { POLY } else { kind.at(c) };
			match k {
				BEZIER => {
					let mut w = 0;
					for i in 0..segs(c) {
						let (a, b) = (s + i, s + (i + 1) % n);
						let m = if straight(a, b) { 1 } else { steps(c) };
						for j in 0..m {
							let t = j as f32 / m as f32;
							o[w] = (cubic(p[a], hr[a], hl[b], p[b], t), a as u32, b as u32, t);
							w += 1;
						}
					}
					if !cyc.at(c) {
						o[w] = (p[r.end - 1], r.end as u32 - 1, r.end as u32 - 1, 0.0);
					}
				}
				CATMULL => {
					let m = steps(c);
					let at = |i: isize| if cyc.at(c) { p[s + i.rem_euclid(n as isize) as usize] } else { p[s + i.clamp(0, n as isize - 1) as usize] };
					for (w, o) in o.iter_mut().enumerate() {
						let (i, t) = ((w / m) as isize, (w % m) as f32 / m as f32);
						let (a, b, c, d) = (at(i - 1), at(i), at(i + 1), at(i + 2));
						*o = (catmull(a, b, c, d, t), (s + i as usize) as u32, (s + (i as usize + 1) % n) as u32, t);
					}
				}
				NURBS => {
					let k = knots_of(c);
					let (mut l, m) = (Vec::new(), o.len());
					for (i, o) in o.iter_mut().enumerate() {
						k.basis(i, m, &|i| weight.at(s + i), &mut l);
						let top = l.iter().fold((0, -1.0f32), |t, x| if x.1 > t.1 { *x } else { t }).0;
						*o = (l.iter().map(|(i, w)| p[s + i] * *w).sum(), (s + top) as u32, (s + top) as u32, 0.0);
					}
				}
				_ => o.iter_mut().enumerate().for_each(|(i, o)| *o = (p[s + i], (s + i) as u32, (s + i) as u32, 0.0)),
			}
		});
		// where the control points ended up
		let knots: Vec<u32> = pieces(&self.sizes(), |c, o: &mut [u32]| {
			let (a, b) = (off[c], off[c + 1]);
			let r = self.range(c);
			match kind.at(c) {
				_ if b - a == r.len() as u32 => o.iter_mut().enumerate().for_each(|(i, o)| *o = a + i as u32),
				_ => {
					o.fill(b.saturating_sub(1).max(a));
					for k in (a..b).rev() {
						let m = &made[k as usize];
						if m.3 == 0.0 {
							o[m.1 as usize - r.start] = k;
						}
					}
				}
			}
		});
		let positions: Buf<Vec3> = par(made.len(), |i| made[i].0).into();
		let mut src = Mixer::new();
		src.start.reserve(made.len());
		src.from.reserve(made.len());
		let mut l = Vec::new();
		for c in 0..nc {
			let (a, b) = (off[c] as usize, off[c + 1] as usize);
			let s = self.range(c).start;
			for (i, m) in made[a..b].iter().enumerate() {
				if kind.at(c) == NURBS && self.range(c).len() > 1 {
					knots_of(c).basis(i, b - a, &|i| weight.at(s + i), &mut l);
					src.push(&l.iter().map(|(i, w)| ((s + i) as u32, *w)).collect::<Vec<_>>());
				} else if m.3 == 0.0 {
					src.copy(m.1);
				} else {
					src.push(&[(m.1, 1.0 - m.3), (m.2, m.3)]);
				}
			}
		}
		let along = pieces(&sizes, |c, o: &mut [f32]| {
			let q = &positions[off[c] as usize..off[c + 1] as usize];
			let mut l = 0.0f64;
			for i in 0..q.len() {
				if i > 0 {
					l += q[i].distance(q[i - 1]) as f64;
				}
				o[i] = l as f32;
			}
		});
		let total = par(nc, |c| {
			let r = off[c] as usize..off[c + 1] as usize;
			if r.is_empty() {
				return 0.0;
			}
			along[r.end - 1] + if cyc.at(c) { positions[r.end - 1].distance(positions[r.start]) } else { 0.0 }
		});
		let tangents = pieces(&sizes, |c, o: &mut [Vec3]| {
			tangents(&positions[off[c] as usize..off[c + 1] as usize], cyc.at(c), o);
			let r = self.range(c);
			if kind.at(c) == BEZIER && !cyc.at(c) && r.len() > 1 {
				// a curve leaves its ends along the handles
				let n = o.len();
				o[0] = (hr[r.start] - p[r.start]).try_normalize().unwrap_or(o[0]);
				o[n - 1] = (p[r.end - 1] - hl[r.end - 1]).try_normalize().unwrap_or(o[n - 1]);
			}
		});
		let mode = self.of_curve::<i32>("normal_mode");
		let tilt = self.point.get("tilt").map(|c| Arr::Many(src.col(c)).typed::<f32>());
		let free = self.point.get("custom_normal").map(|c| Arr::Many(src.col(c)).typed::<Vec3>());
		let normals = pieces(&sizes, |c, o: &mut [Vec3]| {
			let r = off[c] as usize..off[c + 1] as usize;
			let t = &tangents[r.clone()];
			match (mode.at(c), &free) {
				(2, Some(f)) => o.iter_mut().enumerate().for_each(|(i, o)| *o = f.at(r.start + i).normalize_or(Vec3::Z)),
				(1, _) => o.iter_mut().zip(t).for_each(|(o, t)| *o = across(*t)),
				_ => frames(t, cyc.at(c), o),
			}
			if let Some(tilt) = &tilt {
				o.iter_mut().enumerate().for_each(|(i, o)| *o = Quat::from_axis_angle(t[i].normalize_or(Vec3::Z), tilt.at(r.start + i)) * *o);
			}
		});
		Evaled { positions, src, knots, along, total, cyclic: (0..nc).map(|c| cyc.at(c)).collect(), tangents: tangents.into(), normals: normals.into(), offsets: off }
	}
	/// The lines through the control points, where there are curves that do not run through them.
	fn outline(&self) -> Option<Curves> {
		if !self.any_kind(NURBS) {
			return None;
		}
		let k = self.of_curve::<i32>("curve_type");
		let mut c = self.settle();
		if let Some(Col::Float(t)) = c.point.get("tilt") {
			// the control points of these are not turned by the tilt
			let mut t = t.to_vec();
			(0..self.curves()).filter(|i| k.at(*i) == NURBS).for_each(|i| t[self.range(i)].fill(0.0));
			c.point.insert("tilt".into(), Col::Float(t.into()));
		}
		c.curve.insert("curve_type".into(), Col::Int(par(self.curves(), |i| if k.at(i) == NURBS { POLY } else { k.at(i) }).into()));
		Some(c.edit(|_| {}))
	}
	/// Direction and normal at the control points.
	pub fn point_normals(&self) -> &(Buf<Vec3>, Buf<Vec3>) {
		self.ends.get(|| {
			let o = self.outline();
			let e = o.as_ref().unwrap_or(self).evaluated();
			(r3d_nodes::field::gather(&e.tangents, &e.knots).into(), r3d_nodes::field::gather(&e.normals, &e.knots).into())
		})
	}
	/// Way along the curve up to every control point, and the length of each curve.
	pub fn point_lengths(&self) -> (Vec<f32>, Vec<f32>) {
		let o = self.outline();
		let e = o.as_ref().unwrap_or(self).evaluated();
		(r3d_nodes::field::gather(&e.along, &e.knots), e.total.clone())
	}
}
impl Evaled {
	pub fn range(&self, c: usize) -> std::ops::Range<usize> {
		self.offsets[c] as usize..self.offsets[c + 1] as usize
	}
	/// The place at a length along a curve, as a blend of two evaluated points.
	pub fn locate(&self, c: usize, length: f32) -> ([u32; 2], [f32; 2]) {
		let r = self.range(c);
		if r.is_empty() {
			return ([0, 0], [1.0, 0.0]);
		}
		let a = &self.along[r.clone()];
		let l = length.clamp(0.0, self.total[c]);
		let i = a.partition_point(|x| *x <= l).max(1) - 1;
		let (next, end) = if i + 1 < a.len() {
			(i + 1, a[i + 1])
		} else if self.cyclic[c] {
			(0, self.total[c])
		} else {
			(i, a[i])
		};
		let d = end - a[i];
		let t = if d > 0.0 { ((l - a[i]) / d).clamp(0.0, 1.0) } else { 0.0 };
		([(r.start + i) as u32, (r.start + next) as u32], [1.0 - t, t])
	}
}
fn cubic(a: Vec3, b: Vec3, c: Vec3, d: Vec3, t: f32) -> Vec3 {
	let s = 1.0 - t;
	a * (s * s * s) + b * (3.0 * s * s * t) + c * (3.0 * s * t * t) + d * (t * t * t)
}
/// Between the second and the third of four points (Catmull and Rom 1974).
fn catmull(a: Vec3, b: Vec3, c: Vec3, d: Vec3, t: f32) -> Vec3 {
	let (t2, t3) = (t * t, t * t * t);
	(b * 2.0 + (c - a) * t + (a * 2.0 - b * 5.0 + c * 4.0 - d) * t2 + (b * 3.0 - a - c * 3.0 + d) * t3) * 0.5
}
/// Handles that make a smooth line: along the bisector, as long as an arc through the points would need
/// (4/3 tan(a/4) for a quarter circle, over its chord).
fn auto_handles(a: Option<Vec3>, p: Vec3, b: Option<Vec3>) -> (Vec3, Vec3) {
	const K: f32 = 0.390_524;
	match (a, b) {
		(Some(a), Some(b)) => {
			let (da, db) = (p - a, b - p);
			let (la, lb) = (da.length(), db.length());
			let t = (da / la.max(1e-20) + db / lb.max(1e-20)).normalize_or_zero();
			(p - t * la * K, p + t * lb * K)
		}
		(Some(a), None) => (p + (a - p) * K, p + (p - a) * K),
		(None, Some(b)) => (p + (p - b) * K, p + (b - p) * K),
		_ => (p, p),
	}
}
/// Where the pieces of a NURBS curve meet.
struct Knots {
	n: usize,
	order: i32,
	cyclic: bool,
	/// held at its ends; a closed one begins and ends at the first point
	clamped: bool,
	/// every third point lies on the curve, the ones between are handles; the first point is a handle
	thirds: bool,
}
impl Knots {
	fn k(&self) -> usize {
		(self.order.max(2) as usize).min(self.n)
	}
	fn spans(&self) -> usize {
		let (n, k) = (self.n, self.k());
		match (self.thirds, self.cyclic) {
			(true, true) => n / 3,
			(true, false) => (n - 2) / 3,
			(_, false) => n - k + 1,
			_ if self.clamped => n - k + 2,
			_ => n,
		}
	}
	/// How much the points count at place `i` of `m` (Cox and de Boor).
	fn basis(&self, i: usize, m: usize, w: &dyn Fn(usize) -> f32, out: &mut Vec<(usize, f32)>) {
		let (n, k, clamped) = (self.n, self.k(), self.clamped);
		out.clear();
		let part = i as f32 / if self.cyclic { m } else { (m - 1).max(1) } as f32;
		if self.thirds {
			let u = part * self.spans() as f32;
			let s = (u as usize).min(self.spans().max(1) - 1);
			let (t, q) = (u - s as f32, 1.0 - (u - s as f32));
			out.extend([q * q * q, 3.0 * q * q * t, 3.0 * q * t * t, t * t * t].iter().enumerate().map(|(j, b)| ((1 + s * 3 + j) % n, *b)));
		} else {
			let total = self.spans() + k - 1;
			let knot = |i: usize| -> f32 { if clamped { (i as f32 - (k as f32 - 1.0)).clamp(0.0, (total - k + 1) as f32) } else { i as f32 } };
			let (a, b) = (knot(k - 1), knot(total));
			let u = a + (b - a) * part;
			let mut span = k - 1;
			while span + 1 < total && knot(span + 1) <= u {
				span += 1;
			}
			// triangular table of the basis functions that are not zero here
			out.resize(k, (0, 0.0));
			out[0].1 = 1.0;
			for d in 1..k {
				let mut saved = 0.0;
				for r in 0..d {
					let (lo, hi) = (knot(span + 1 + r - d), knot(span + 1 + r));
					let t = if hi > lo { out[r].1 / (hi - lo) } else { 0.0 };
					out[r].1 = saved + (hi - u) * t;
					saved = (u - lo) * t;
				}
				out[d].1 = saved;
			}
			out.iter_mut().enumerate().for_each(|(j, o)| o.0 = (span + 1 + j - k) % n);
		}
		out.iter_mut().for_each(|o| o.1 *= w(o.0));
		let sum: f32 = out.iter().map(|o| o.1).sum();
		if sum != 0.0 {
			out.iter_mut().for_each(|o| o.1 /= sum);
		}
	}
}
fn tangents(p: &[Vec3], cyclic: bool, o: &mut [Vec3]) {
	let n = p.len();
	if n < 2 {
		o.fill(Vec3::Z);
		return;
	}
	let dir = |i: usize, j: usize| (p[j] - p[i]).normalize_or_zero();
	for i in 0..n {
		let a = if i > 0 { dir(i - 1, i) } else if cyclic { dir(n - 1, 0) } else { Vec3::ZERO };
		let b = if i + 1 < n { dir(i, i + 1) } else if cyclic { dir(n - 1, 0) } else { Vec3::ZERO };
		let s = a + b;
		o[i] = s.try_normalize().or(b.try_normalize()).or(a.try_normalize()).unwrap_or(if i > 0 { o[i - 1] } else { Vec3::Z });
	}
}
/// A level normal, or X for a line straight up.
fn across(t: Vec3) -> Vec3 {
	t.cross(Vec3::Z).try_normalize().unwrap_or(Vec3::X)
}
/// Frames that turn no more than the direction itself does.
fn frames(t: &[Vec3], cyclic: bool, o: &mut [Vec3]) {
	let n = t.len();
	if n == 0 {
		return;
	}
	o[0] = if t[0].cross(Vec3::Z).length_squared() < 1e-8 { Vec3::X } else { across(t[0]) };
	let step = |i: usize, j: usize, r: Vec3| {
		let x = t[i].cross(t[j]);
		let s = x.length();
		let r = if s < 1e-6 { r } else { Quat::from_axis_angle(x / s, s.atan2(t[i].dot(t[j]))) * r };
		(r - t[j] * r.dot(t[j])).normalize_or(r)
	};
	for i in 1..n {
		o[i] = step(i - 1, i, o[i - 1]);
	}
	if cyclic && n > 2 {
		// spread what is missing at the end over the whole way round
		let e = step(n - 1, 0, o[n - 1]);
		let a = f32::atan2(e.cross(o[0]).dot(t[0]), e.dot(o[0]));
		for i in 0..n {
			o[i] = Quat::from_axis_angle(t[i].normalize_or(Vec3::Z), a * i as f32 / n as f32) * o[i];
		}
	}
}

// ---- to and from curve data
fn handle_code(h: CurveHandle) -> i32 {
	match h {
		CurveHandle::Free => FREE,
		CurveHandle::Aligned => ALIGNED,
		CurveHandle::Vector => VECTOR,
		CurveHandle::Auto => AUTO,
	}
}
impl From<&Curve> for Curves {
	fn from(c: &Curve) -> Curves {
		let pts: Vec<&CurvePoint> = c.splines.iter().flat_map(|s| &s.points).collect();
		let mut o = Curves { positions: pts.iter().map(|p| p.co).collect(), offsets: offsets(c.splines.iter().map(|s| s.points.len() as u32)).into(), materials: c.materials.clone(), ..Default::default() };
		let mut point = |n: &str, col: Col| {
			o.point.insert(n.into(), col);
		};
		if pts.iter().any(|p| p.radius != 1.0) {
			point("radius", Col::Float(pts.iter().map(|p| p.radius).collect()));
		}
		if pts.iter().any(|p| p.tilt != 0.0) {
			point("tilt", Col::Float(pts.iter().map(|p| p.tilt).collect()));
		}
		if pts.iter().any(|p| p.weight != 1.0) {
			point("nurbs_weight", Col::Float(pts.iter().map(|p| p.weight).collect()));
		}
		if c.splines.iter().any(|s| s.kind == SplineKind::Bezier) {
			point("handle_left", Col::Vec(pts.iter().map(|p| p.left).collect()));
			point("handle_right", Col::Vec(pts.iter().map(|p| p.right).collect()));
			point("handle_type_left", Col::Int(pts.iter().map(|p| handle_code(p.left_type)).collect()));
			point("handle_type_right", Col::Int(pts.iter().map(|p| handle_code(p.right_type)).collect()));
		}
		let mut curve = |n: &str, col: Col| {
			o.curve.insert(n.into(), col);
		};
		let s = &c.splines;
		let kind = |k: SplineKind| match k {
			SplineKind::Poly => POLY,
			SplineKind::Bezier => BEZIER,
			SplineKind::Nurbs => NURBS,
			SplineKind::CatmullRom => CATMULL,
		};
		if s.iter().any(|s| s.kind != SplineKind::Poly) {
			curve("curve_type", Col::Int(s.iter().map(|s| kind(s.kind)).collect()));
			curve("resolution", Col::Int(s.iter().map(|s| if s.kind == SplineKind::Poly { 12 } else { s.resolution }).collect()));
		}
		if s.iter().any(|s| s.kind == SplineKind::Nurbs) {
			curve("nurbs_order", Col::Int(s.iter().map(|s| s.order).collect()));
			curve("nurbs_endpoint", Col::Bool(s.iter().map(|s| s.endpoint).collect()));
			if s.iter().any(|s| s.bezier && s.kind == SplineKind::Nurbs) {
				curve("nurbs_bezier", Col::Bool(s.iter().map(|s| s.bezier && s.kind == SplineKind::Nurbs).collect()));
			}
		}
		if s.iter().any(|s| s.cyclic) {
			curve("cyclic", Col::Bool(s.iter().map(|s| s.cyclic).collect()));
		}
		if s.iter().any(|s| s.material != 0) {
			curve("material_index", Col::Int(s.iter().map(|s| s.material).collect()));
		}
		o.base = Some(Arc::new(Curve { splines: Vec::new(), ..c.clone() }));
		o
	}
}
impl Curves {
	pub fn to_data(&self) -> Curve {
		let mut c = self.base.as_ref().map(|b| (**b).clone()).unwrap_or_default();
		c.materials = self.materials.clone();
		// plain data has no points in threes: they become the handles they stand for
		let me = if self.curve.contains_key("nurbs_bezier") { crate::nodes::reshape::retype(self, &|i| self.of_curve::<bool>("nurbs_bezier").at(i), BEZIER) } else { self.settle() };
		let kind = me.of_curve::<i32>("curve_type");
		let (cyc, res, order, end, mat) = (me.of_curve::<bool>("cyclic"), me.of_curve::<i32>("resolution"), me.of_curve::<i32>("nurbs_order"), me.of_curve::<bool>("nurbs_endpoint"), me.of_curve::<i32>("material_index"));
		let (radius, tilt, weight, tl, tr) = (me.of_point::<f32>("radius"), me.of_point::<f32>("tilt"), me.of_point::<f32>("nurbs_weight"), me.of_point::<i32>("handle_type_left"), me.of_point::<i32>("handle_type_right"));
		let h = |n: &str| me.point.get(n).map(|c| Arr::Many(c.clone()).to(Kind::Vec).typed::<Vec3>().buf(me.positions.len()));
		let (hl, hr) = (h("handle_left"), h("handle_right"));
		let code = |k: i32| [CurveHandle::Free, CurveHandle::Aligned, CurveHandle::Vector, CurveHandle::Auto][k.clamp(0, 3) as usize];
		c.splines = par(me.curves(), |i| Spline {
			kind: [SplineKind::Poly, SplineKind::Bezier, SplineKind::Nurbs, SplineKind::CatmullRom][kind.at(i).clamp(0, 3) as usize],
			cyclic: cyc.at(i),
			resolution: res.at(i),
			order: order.at(i),
			endpoint: end.at(i) && !cyc.at(i),
			material: mat.at(i),
			points: me
				.range(i)
				.map(|p| CurvePoint {
					co: me.positions[p],
					left: hl.as_ref().map_or(me.positions[p], |h| h[p]),
					right: hr.as_ref().map_or(me.positions[p], |h| h[p]),
					left_type: code(tl.at(p)),
					right_type: code(tr.at(p)),
					tilt: tilt.at(p),
					radius: radius.at(p),
					weight: weight.at(p),
					..Default::default()
				})
				.collect(),
			..Default::default()
		});
		c
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn typed(kind: i32, p: Vec<Vec3>, cyclic: bool, res: i32) -> Curves {
		let mut c = Curves::line(p, cyclic);
		c.curve.insert("curve_type".into(), Col::Int(vec![kind].into()));
		c.curve.insert("resolution".into(), Col::Int(vec![res].into()));
		c
	}
	fn square() -> Vec<Vec3> {
		vec![Vec3::X, Vec3::Y, Vec3::NEG_X, Vec3::NEG_Y]
	}
	#[test]
	fn round_things() {
		// automatic handles on a square make a circle
		let c = typed(BEZIER, square(), true, 16);
		let e = c.evaluated();
		assert_eq!(e.positions.len(), 64);
		assert!(e.positions.iter().all(|p| (p.length() - 1.0).abs() < 1e-3));
		assert!((e.total[0] - std::f32::consts::TAU).abs() < 0.01);
		assert_eq!(e.knots, vec![0, 16, 32, 48]);
		// frames of a flat circle stay in the plane or upright all the way round
		assert!(e.normals.windows(2).all(|w| w[0].angle_between(w[1]) < 0.2), "no jump");
		assert!(e.normals[0].angle_between(e.normals[63]) < 0.2);
		assert!(e.normals.iter().zip(e.tangents.iter()).all(|(n, t)| n.dot(*t).abs() < 1e-3 && (n.length() - 1.0).abs() < 1e-3));
	}
	#[test]
	fn nurbs_reach_their_ends() {
		let p = vec![Vec3::ZERO, Vec3::Y, Vec3::ONE, Vec3::X * 2.0, Vec3::X * 3.0];
		let c = typed(NURBS, p.clone(), false, 8);
		let e = c.evaluated();
		// two pieces of 8 steps: 5 points of order 4
		assert_eq!(e.positions.len(), 17);
		assert!(e.positions[0].distance(p[0]) < 1e-5 && e.positions[16].distance(p[4]) < 1e-5);
		// a quadratic B-spline of three points is a parabola: its middle is known
		let mut c = typed(NURBS, vec![Vec3::ZERO, Vec3::new(1.0, 2.0, 0.0), Vec3::X * 2.0], false, 8);
		c.curve.insert("nurbs_order".into(), Col::Int(vec![3].into()));
		assert!(c.evaluated().positions[4].distance(Vec3::new(1.0, 1.0, 0.0)) < 1e-5);
		// a closed one goes round without a corner, unless it is held at the first point
		let mut e = typed(NURBS, square(), true, 8);
		assert_eq!((e.evaluated().positions.len(), e.evaluated().positions[0]), (16, square()[0]));
		e.curve.insert("nurbs_endpoint".into(), Col::Bool(vec![false].into()));
		e.eval = Default::default();
		let e = e.evaluated();
		assert_eq!(e.positions.len(), 32);
		assert!((e.positions[31].distance(e.positions[0]) - e.positions[0].distance(e.positions[1])).abs() < 0.02);
	}
	#[test]
	fn lengths() {
		let c = Curves::line(vec![Vec3::ZERO, Vec3::X, Vec3::X * 3.0], false);
		let e = c.evaluated();
		assert_eq!(e.total[0], 3.0);
		assert_eq!(e.locate(0, 2.0), ([1, 2], [0.5, 0.5]));
		assert_eq!(e.locate(0, 9.0).1[1], 0.0);
		let c = Curves::line(square(), true);
		let (i, w) = c.evaluated().locate(0, 3.5 * 2f32.sqrt());
		assert_eq!(i, [3, 0]);
		assert!((w[0] - 0.5).abs() < 1e-5);
	}
	#[test]
	fn there_and_back() {
		let c = typed(BEZIER, square(), true, 7);
		let d = c.to_data();
		assert_eq!((d.splines.len(), d.splines[0].points.len(), d.splines[0].cyclic, d.splines[0].resolution), (1, 4, true, 7));
		let b = Curves::from(&d);
		assert!(b.evaluated().positions.iter().zip(c.evaluated().positions.iter()).all(|(a, b)| a.distance(*b) < 1e-6));
	}
}
