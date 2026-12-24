//! Areas: union, difference, intersection, exclusion of closed shapes, line to area, offset. Curves are flattened for the
//! computation (by i_overlay) and fitted again afterwards.
use crate::geo::{self, Knot, Path};
use crate::raster::outline::{Dot, Style, outline};
use i_overlay::core::fill_rule::FillRule as Rule;
use i_overlay::core::overlay_rule::OverlayRule;
use i_overlay::float::simplify::SimplifyShape;
use i_overlay::float::single::SingleFloatOverlay;
use r3d_core::glam::{Vec2, Vec3};
use r3d_core::{CapStyle, FillRule, JoinStyle, Stroke};

pub type Contours = Vec<Vec<Vec2>>;
type P = [f64; 2];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
	Union,
	Subtract,
	Intersect,
	Exclude,
}
impl Op {
	pub fn of(s: &str) -> Option<Op> {
		Some(match s {
			"union" | "" => Op::Union,
			"subtract" | "difference" => Op::Subtract,
			"intersect" => Op::Intersect,
			"exclude" | "xor" => Op::Exclude,
			_ => return None,
		})
	}
}
fn rule(r: FillRule) -> Rule {
	if r == FillRule::EvenOdd { Rule::EvenOdd } else { Rule::NonZero }
}
fn give(c: &[Vec<Vec2>]) -> Vec<Vec<P>> {
	c.iter().filter(|c| c.len() > 2 && c.iter().all(|p| p.is_finite())).map(|c| c.iter().map(|p| [p.x as f64, p.y as f64]).collect()).collect()
}
fn take(s: Vec<Vec<Vec<P>>>) -> Contours {
	s.into_iter().flatten().map(|c| c.into_iter().map(|p| Vec2::new(p[0] as f32, p[1] as f32)).collect()).filter(|c: &Vec<Vec2>| c.len() > 2).collect()
}
/// Contours without crossings: outsides counter-clockwise, holes clockwise.
pub fn clean(c: &[Vec<Vec2>], r: FillRule) -> Contours {
	let g = give(c);
	if g.is_empty() { Vec::new() } else { take(g.simplify_shape_as::<i64>(rule(r))) }
}
/// Both sides must be clean.
pub fn combine(a: &[Vec<Vec2>], b: &[Vec<Vec2>], op: Op) -> Contours {
	let (x, y) = (give(a), give(b));
	if x.is_empty() || y.is_empty() {
		return match op {
			Op::Union | Op::Exclude => a.iter().chain(b).cloned().collect(),
			Op::Subtract => a.to_vec(),
			Op::Intersect => Vec::new(),
		};
	}
	let o = match op {
		Op::Union => OverlayRule::Union,
		Op::Subtract => OverlayRule::Difference,
		Op::Intersect => OverlayRule::Intersect,
		Op::Exclude => OverlayRule::Xor,
	};
	take(x.overlay_as::<i64>(&y, o, Rule::NonZero))
}

/// Size of a shape, for choosing tolerances.
pub fn extent(s: &Stroke) -> f32 {
	geo::bounds(s).map_or(1.0, |b| (b.1 - b.0).length()).max(1e-6)
}
/// Outlines of the filled area.
pub fn area_of(s: &Stroke, tol: f32) -> Contours {
	let mut out = Vec::new();
	geo::each_line(s, tol, &mut |l| out.push(l.p.iter().map(|p| p.truncate()).collect()));
	clean(&out, s.fill_rule)
}
/// The area a line covers, dashes and trimming included.
pub fn line_area(s: &Stroke, tol: f32) -> Contours {
	let st = Style { start: s.cap, end: s.cap, join: s.join, miter: s.miter_limit.max(1.0), tol };
	let (mut pts, mut ends) = (Vec::new(), Vec::new());
	geo::each_line(s, tol, &mut |l| {
		crate::raster::encode::drawn(s, l, &mut |l, _| {
			let mut d: Vec<Dot> = Vec::new();
			for (i, p) in l.p.iter().enumerate() {
				let p = p.truncate();
				if d.last().is_none_or(|q| q.p.distance_squared(p) > tol * tol * 0.01) {
					d.push(Dot { p, r: s.width * 0.5 * l.width(i) });
				}
			}
			if l.closed && d.len() > 1 && d[0].p.distance_squared(d[d.len() - 1].p) <= tol * tol * 0.01 {
				d.pop();
			}
			outline(&d, l.closed, &st, &mut pts, &mut ends);
		})
	});
	let mut a = 0;
	let c: Contours = ends
		.into_iter()
		.map(|e| {
			let v = pts[a..e].to_vec();
			a = e;
			v
		})
		.collect();
	clean(&c, FillRule::NonZero)
}
/// Everything that is painted: fill and line.
pub fn covered(s: &Stroke, tol: f32) -> Contours {
	let a = if s.fill { area_of(s, tol) } else { Vec::new() };
	let b = if s.stroke { line_area(s, tol) } else { Vec::new() };
	if a.is_empty() { b } else if b.is_empty() { a } else { combine(&a, &b, Op::Union) }
}
/// Grow (positive) or shrink areas by a distance.
pub fn offset(c: &[Vec<Vec2>], d: f32, join: JoinStyle, miter: f32, tol: f32) -> Contours {
	if d == 0.0 {
		return c.to_vec();
	}
	let mut ring = Vec::new();
	let st = Style { start: CapStyle::Round, end: CapStyle::Round, join, miter, tol };
	for c in c {
		let (mut pts, mut ends) = (Vec::new(), Vec::new());
		let v: Vec<Dot> = c.iter().map(|p| Dot { p: *p, r: d.abs() }).collect();
		outline(&v, true, &st, &mut pts, &mut ends);
		let mut a = 0;
		for e in ends {
			ring.push(pts[a..e].to_vec());
			a = e;
		}
	}
	combine(c, &clean(&ring, FillRule::NonZero), if d > 0.0 { Op::Union } else { Op::Subtract })
}

/// Contours as paths of a drawing at height z. With `fit` curves are fitted to within that distance.
pub fn to_paths(c: &[Vec<Vec2>], z: f32, fit: f32) -> Vec<Path> {
	c.iter()
		.map(|c| {
			let p = Path::new(c.iter().map(|p| p.extend(z)), true);
			if fit > 0.0 { refit(&p, fit) } else { p }
		})
		.collect()
}
/// Curves through the points of a flattened outline. A run of short pieces that bend evenly was a curve; long straight
/// pieces stay straight.
fn refit(p: &Path, tol: f32) -> Path {
	let n = p.knots.len();
	if n < 6 {
		return p.clone();
	}
	let at = |i: usize| p.knots[i % n].p;
	let len = |i: usize| at(i).distance(at(i + 1));
	let turn = |i: usize| (at(i) - at(i + n - 1)).normalize_or_zero().dot((at(i + 1) - at(i)).normalize_or_zero()).clamp(-1.0, 1.0).acos();
	// a corner: a strong bend, or the end of a piece so long that a curve through it would have left it
	let corner: Vec<bool> = (0..n).map(|i| turn(i) > 0.5 || turn(i) * len(i + n - 1).max(len(i)) > tol * 32.0).collect();
	let Some(first) = (0..n).find(|i| corner[*i]) else {
		return geo::fit_path(p, tol, 3.2);
	};
	let mut out: Vec<Knot> = Vec::new();
	let mut a = first;
	loop {
		let mut b = a + 1;
		while !corner[b % n] {
			b += 1;
		}
		let part = Path { knots: (a..=b).map(|i| p.knots[i % n].clone()).collect(), closed: false };
		let f = if b - a > 2 { geo::fit_path(&part, tol, 3.2) } else { part };
		match out.last_mut() {
			Some(l) => {
				l.r = f.knots[0].r;
				out.extend_from_slice(&f.knots[1..]);
			}
			None => out.extend(f.knots),
		}
		a = b;
		if a % n == first {
			break;
		}
	}
	let last = out.pop().unwrap();
	out[0].l = last.l;
	Path { knots: out, closed: true }
}
/// A filled stroke made of these areas, with the look of `like`.
pub fn shape(c: &[Vec<Vec2>], like: &Stroke, z: f32, fit: f32) -> Stroke {
	let mut s = Stroke { fill_rule: FillRule::NonZero, trim_start: 0.0, trim_end: 1.0, trim_offset: 0.0, ..like.clone() };
	(s.pressure, s.opacity, s.colors) = Default::default();
	s.points = Vec::new().into();
	s.kind.clear();
	s.params.clear();
	s.groups.clear();
	geo::set_paths(&mut s, &to_paths(c, z, fit));
	s.cyclic = true;
	s
}
pub fn height(s: &Stroke) -> f32 {
	s.points.iter().map(|p: &Vec3| p.z).sum::<f32>() / s.points.len().max(1) as f32
}
pub fn total(c: &[Vec<Vec2>]) -> f32 {
	c.iter().map(|c| geo::area(c)).sum()
}

#[cfg(test)]
mod tests {
	use super::*;
	fn square(x: f32, y: f32, s: f32) -> Contours {
		vec![vec![Vec2::new(x, y), Vec2::new(x + s, y), Vec2::new(x + s, y + s), Vec2::new(x, y + s)]]
	}
	#[test]
	fn areas_add_up() {
		let (a, b) = (square(0.0, 0.0, 2.0), square(1.0, 1.0, 2.0));
		for (op, want) in [(Op::Union, 7.0), (Op::Subtract, 3.0), (Op::Intersect, 1.0), (Op::Exclude, 6.0)] {
			assert!((total(&combine(&a, &b, op)) - want).abs() < 1e-4, "{op:?}");
		}
		let hole = combine(&square(0.0, 0.0, 4.0), &square(1.0, 1.0, 1.0), Op::Subtract);
		assert_eq!(hole.len(), 2);
		assert!((total(&hole) - 15.0).abs() < 1e-4);
	}
	#[test]
	fn offsets() {
		let a = square(0.0, 0.0, 2.0);
		assert!((total(&offset(&a, 0.5, JoinStyle::Miter, 4.0, 1e-4)) - 9.0).abs() < 1e-3);
		assert!((total(&offset(&a, -0.5, JoinStyle::Miter, 4.0, 1e-4)) - 1.0).abs() < 1e-3);
		let round = 4.0 + 4.0 + std::f32::consts::PI * 0.25;
		assert!((total(&offset(&a, 0.5, JoinStyle::Round, 4.0, 1e-4)) - round).abs() < 1e-2);
	}
	#[test]
	fn lines_become_areas_and_circles_stay_round() {
		let ring = Stroke { points: (0..64).map(|i| Vec2::from_angle(i as f32 / 64.0 * std::f32::consts::TAU).extend(0.0)).collect(), cyclic: true, width: 0.2, ..Default::default() };
		let c = line_area(&ring, 1e-4);
		assert_eq!(c.len(), 2);
		let s = shape(&c, &ring, 0.0, 1e-3);
		assert!(!s.handles.is_empty() && s.points.len() < 40, "{} points", s.points.len());
		let back = area_of(&s, 1e-4);
		assert!((total(&back) - std::f32::consts::TAU * 0.2).abs() < 0.01, "{}", total(&back));
	}
}
