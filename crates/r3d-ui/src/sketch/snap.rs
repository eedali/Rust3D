//! What strokes, points and frames snap to: guides, the canvas, other strokes, the grid.
use super::{Page, Settings};
use crate::cx::Cx;
use glam::{Mat4, Vec2};
use r3d_2d::eval::{self, Ctx};
use r3d_2d::{commands as c2, geo};

/// Lines and points of the drawing, collected when a tool starts.
#[derive(Default)]
pub struct Snaps {
	x: Vec<f32>,
	y: Vec<f32>,
	points: Vec<Vec2>,
	grid: Option<f32>,
}
/// A line something has snapped to: 0 = upright, 1 = level.
pub type Mark = (usize, f32);

impl Snaps {
	/// `moving`: the selected strokes move, they do not snap to themselves.
	pub fn new(cx: &mut Cx, st: &Settings, pg: &Page, moving: bool) -> Snaps {
		let mut o = Snaps { grid: st.snap_grid.then_some((st.grid_step * pg.unit).max(1e-6)), ..Default::default() };
		let s = cx.placed();
		let Some(d) = s.doc.drawings.get(pg.drawing) else { return o };
		if st.snap_guides {
			(o.x, o.y) = c2::palette::guides(d);
			let h = if d.screen_space { d.canvas * 0.5 } else { Vec2::ZERO };
			for k in [-1.0, 0.0, 1.0] {
				o.x.push(h.x * k);
				o.y.push(h.y * k);
			}
		}
		if st.snap_shapes {
			let c = Ctx { object: pg.object, world: Some(&s.world), ..Ctx::new(&s.doc, d, s.time) };
			for l in d.layers.iter().filter(|l| !l.group && eval::shows(d, l)) {
				let Some((f, _)) = eval::drawing_at(l, s.time) else { continue };
				let m = eval::layer_matrix(&c, l);
				for x in l.frames[f].strokes.iter().filter(|x| x.visible && !(moving && x.selected)).take(2000) {
					let t = c2::settled(x);
					let f = |p: glam::Vec3| m.transform_point3(p).truncate();
					if let Some((a, b)) = geo::tight(&t) {
						let (a, b) = (f(a), f(b));
						let (a, b) = (a.min(b), a.max(b));
						o.x.extend([a.x, (a.x + b.x) * 0.5, b.x]);
						o.y.extend([a.y, (a.y + b.y) * 0.5, b.y]);
						o.points.push((a + b) * 0.5);
					}
					// a drawn line has hundreds of points nobody aims at
					if t.points.len() <= 64 || !t.handles.is_empty() {
						o.points.extend(t.points.iter().map(|p| f(*p)));
					} else {
						o.points.extend(t.points.first().into_iter().chain(t.points.last()).map(|p| f(*p)));
					}
				}
			}
			if moving {
				o.points.extend(super::with(&s, pg, |c| still(c, &m_of(c))).unwrap_or_default());
			}
		}
		for l in [&mut o.x, &mut o.y] {
			l.sort_by(f32::total_cmp);
			l.dedup();
		}
		o
	}
	fn line(l: &[f32], v: f32, tol: f32) -> Option<f32> {
		let i = l.partition_point(|x| *x < v);
		[i.checked_sub(1), Some(i)].into_iter().flatten().filter_map(|i| l.get(i).copied()).filter(|x| (x - v).abs() <= tol).min_by(|a, b| (a - v).abs().total_cmp(&(b - v).abs()))
	}
	/// A single point. `tol`: how far things attract, in units of the drawing.
	pub fn point(&self, p: Vec2, tol: f32, marks: &mut Vec<Mark>) -> Vec2 {
		if let Some(q) = self.points.iter().filter(|q| q.distance_squared(p) <= tol * tol).min_by(|a, b| a.distance_squared(p).total_cmp(&b.distance_squared(p))) {
			marks.extend([(0, q.x), (1, q.y)]);
			return *q;
		}
		p + self.shift(&[p], tol, marks)
	}
	/// How far a set of points has to move to lie on something: for each direction, the nearest line of all.
	pub fn shift(&self, l: &[Vec2], tol: f32, marks: &mut Vec<Mark>) -> Vec2 {
		let mut out = Vec2::ZERO;
		for (k, lines) in [(0, &self.x), (1, &self.y)] {
			let best = l.iter().filter_map(|p| Snaps::line(lines, p[k], tol).map(|x| x - p[k])).min_by(|a, b| a.abs().total_cmp(&b.abs()));
			if let Some(d) = best {
				out[k] = d;
				marks.extend(l.iter().map(|p| p[k] + d).filter(|v| Snaps::line(lines, *v, tol * 1e-3 + v.abs() * 1e-6).is_some()).map(|v| (k, v)));
			} else if let (Some(g), Some(p)) = (self.grid, l.first()) {
				out[k] = (p[k] / g).round() * g - p[k];
			}
		}
		marks.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
		marks.dedup();
		out
	}
}
fn m_of(c: &Ctx) -> Vec<Mat4> {
	c.drawing.layers.iter().map(|l| eval::layer_matrix(c, l)).collect()
}
/// Points of half-selected strokes that stay where they are.
fn still(c: &Ctx, m: &[Mat4]) -> Vec<Vec2> {
	let d = c.drawing;
	let mut out = Vec::new();
	for (l, m) in d.layers.iter().zip(m).filter(|x| !x.0.group && eval::shows(d, x.0)) {
		let Some((f, _)) = eval::drawing_at(l, c.time) else { continue };
		for s in l.frames[f].strokes.iter().filter(|s| s.selected && s.point_selected.len() == s.points.len() && s.points.len() <= 256) {
			out.extend(s.points.iter().zip(s.point_selected.iter()).filter(|p| *p.1 == 0).map(|p| m.transform_point3(*p.0).truncate()));
		}
	}
	out
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn nearest_line_wins_and_the_grid_fills_the_gaps() {
		let s = Snaps { x: vec![0.0, 1.0, 5.0], y: vec![2.0], points: vec![Vec2::new(3.0, 3.0)], grid: None };
		let mut m = Vec::new();
		assert_eq!(s.point(Vec2::new(0.95, 2.5), 0.1, &mut m), Vec2::new(1.0, 2.5));
		assert_eq!(m, vec![(0, 1.0)]);
		m.clear();
		assert_eq!(s.point(Vec2::new(3.05, 2.96), 0.1, &mut m), Vec2::new(3.0, 3.0));
		// left, middle and right of a box: the right side is nearest to a line
		m.clear();
		let d = s.shift(&[Vec2::new(3.2, 0.0), Vec2::new(4.09, 0.0), Vec2::new(4.98, 0.0)], 0.1, &mut m);
		assert!((d - Vec2::new(0.02, 0.0)).length() < 1e-5 && m.len() == 1);
		let s = Snaps { grid: Some(0.25), ..Default::default() };
		assert_eq!(s.point(Vec2::new(0.3, -0.4), 0.01, &mut m), Vec2::new(0.25, -0.5));
	}
}
