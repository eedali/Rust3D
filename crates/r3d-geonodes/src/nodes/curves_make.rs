//! Curve primitives.
use super::*;
use crate::spline::{BEZIER, Curves, FREE};
use glam::{Vec2, Vec3};
use r3d_nodes::field::Col;
use std::f32::consts::{PI, TAU};

fn res(r: &mut Run, n: &Node, s: &str, min: i32) -> Result<usize> {
	limit(r.one::<i32>(n, s)?.max(min) as f64, 1e7, "points")
}
/// One Bézier piece with its handles.
fn bezier(p: [Vec3; 4], steps: usize) -> Curves {
	Curves::line(vec![p[0], p[3]], false).edit(|c| {
		c.curve.insert("curve_type".into(), Col::Int(vec![BEZIER].into()));
		c.curve.insert("resolution".into(), Col::Int(vec![steps as i32].into()));
		c.point.insert("handle_left".into(), Col::Vec(vec![p[0] * 2.0 - p[1], p[2]].into()));
		c.point.insert("handle_right".into(), Col::Vec(vec![p[1], p[3] * 2.0 - p[2]].into()));
		for k in ["handle_type_left", "handle_type_right"] {
			c.point.insert(k.into(), Col::Int(vec![FREE; 2].into()));
		}
	})
}
/// Centre, radius and frame (towards a, across) of the circle through three points.
/// Middle, radius, direction to the first point and axis.
fn circle3(a: Vec3, b: Vec3, c: Vec3) -> Option<(Vec3, f32, Vec3, Vec3)> {
	let (u, v) = (b - a, c - a);
	let w = u.cross(v);
	let d = 2.0 * w.length_squared();
	if d < 1e-20 {
		return None;
	}
	let o = (w.cross(u) * v.length_squared() + v.cross(w) * u.length_squared()) / d;
	Some((a + o, o.length(), (-o).normalize(), w.normalize()))
}

pub(super) fn init() {
	reg(
		node("curve_line", "Curve Line", "curve primitive").props([PropDef::choice("mode", &["points", "direction"])]).inputs([vector("Start"), S::vector("End", [0.0, 0.0, 1.0]).show_if("mode=points"), S::vector("Direction", [0.0, 0.0, 1.0]).show_if("mode=direction"), S::float("Length", 1.0).show_if("mode=direction")]).outputs([geo_in("Curve")]),
		|r, n| {
			let a = r.one::<Vec3>(n, "Start")?;
			let b = if r.ps(n, "mode") == "direction" { a + r.one::<Vec3>(n, "Direction")?.normalize_or_zero() * r.one::<f32>(n, "Length")? } else { r.one::<Vec3>(n, "End")? };
			put(r, n, "Curve", Curves::line(vec![a, b], false));
			Ok(())
		},
	);
	reg(
		node("curve_circle", "Curve Circle", "curve primitive")
			.props([PropDef::choice("mode", &["radius", "points"])])
			.inputs([S::int("Resolution", 32).min(3.0), S::float("Radius", 1.0).min(0.0).show_if("mode=radius"), S::vector("Point 1", [-1.0, 0.0, 0.0]).show_if("mode=points"), S::vector("Point 2", [0.0, 1.0, 0.0]).show_if("mode=points"), S::vector("Point 3", [1.0, 0.0, 0.0]).show_if("mode=points")])
			.outputs([geo_in("Curve"), S::plain("Center", K::Vector)]),
		|r, n| {
			let k = res(r, n, "Resolution", 3)?;
			let (o, rad, x, y) = if r.ps(n, "mode") == "points" {
				let (a, b) = (r.one::<Vec3>(n, "Point 1")?, r.one::<Vec3>(n, "Point 2")?);
				let (o, rad, _, w) = circle3(a, b, r.one(n, "Point 3")?).ok_or_else(|| anyhow!("the three points lie on a line"))?;
				let y = (b - a).normalize();
				(o, rad, w.cross(y), y)
			} else {
				(Vec3::ZERO, r.one::<f32>(n, "Radius")?, Vec3::X, Vec3::Y)
			};
			let p = par(k, |i| {
				let a = Vec2::from_angle(TAU * i as f32 / k as f32) * rad;
				o + x * a.x + y * a.y
			});
			put(r, n, "Curve", Curves::line(p, true));
			r.out(n, "Center", o);
			Ok(())
		},
	);
	reg(
		node("curve_arc", "Arc", "curve primitive")
			.props([PropDef::choice("mode", &["radius", "points"])])
			.inputs([
				S::int("Resolution", 16).min(2.0),
				S::vector("Start", [-1.0, 0.0, 0.0]).show_if("mode=points"),
				S::vector("Middle", [0.0, 1.0, 0.0]).show_if("mode=points"),
				S::vector("End", [1.0, 0.0, 0.0]).show_if("mode=points"),
				S::float("Radius", 1.0).min(0.0).show_if("mode=radius"),
				S::float("Start Angle", 0.0).show_if("mode=radius"),
				S::float("Sweep Angle", 1.75 * std::f64::consts::PI).show_if("mode=radius"),
				S::float("Offset Angle", 0.0).show_if("mode=points").desc("Turns the arc about its centre"),
				S::bool("Connect Center", false),
				S::bool("Invert Arc", false),
			])
			.outputs([geo_in("Curve"), S::plain("Center", K::Vector), S::plain("Normal", K::Vector), S::float("Radius", 0.0)]),
		|r, n| {
			let k = res(r, n, "Resolution", 2)?;
			let invert = r.one::<bool>(n, "Invert Arc")?;
			let (o, rad, x, y, a, mut sweep) = if r.ps(n, "mode") == "points" {
				let (a, b, c) = (r.one::<Vec3>(n, "Start")?, r.one::<Vec3>(n, "Middle")?, r.one::<Vec3>(n, "End")?);
				let (o, rad, x, w) = circle3(a, b, c).ok_or_else(|| anyhow!("the three points lie on a line"))?;
				let y = w.cross(x);
				(o, rad, x, y, r.one::<f32>(n, "Offset Angle")?, f32::atan2((c - o).dot(y), (c - o).dot(x)).rem_euclid(TAU))
			} else {
				(Vec3::ZERO, r.one::<f32>(n, "Radius")?, Vec3::X, Vec3::Y, r.one::<f32>(n, "Start Angle")?, r.one::<f32>(n, "Sweep Angle")?)
			};
			if invert {
				sweep -= TAU.copysign(sweep);
			}
			let centre = r.one::<bool>(n, "Connect Center")?;
			let mut p = par(k, |i| {
				let q = Vec2::from_angle(a + sweep * i as f32 / (k - 1) as f32) * rad;
				o + x * q.x + y * q.y
			});
			if centre {
				p.push(o);
			}
			put(r, n, "Curve", Curves::line(p, centre));
			r.out(n, "Center", o);
			r.out(n, "Normal", x.cross(y) * if invert { -1.0 } else { 1.0 });
			r.out(n, "Radius", rad);
			Ok(())
		},
	);
	reg(
		node("bezier_segment", "Bézier Segment", "curve primitive")
			.props([PropDef::choice("mode", &["position", "offset"]).desc("How the handles are given")])
			.inputs([S::int("Resolution", 16).min(1.0), S::vector("Start", [-1.0, 0.0, 0.0]), S::vector("Start Handle", [-0.5, 0.5, 0.0]), vector("End Handle"), S::vector("End", [1.0, 0.0, 0.0])])
			.outputs([geo_in("Curve")]),
		|r, n| {
			let k = res(r, n, "Resolution", 1)?;
			let (a, mut b, mut c, d) = (r.one::<Vec3>(n, "Start")?, r.one::<Vec3>(n, "Start Handle")?, r.one::<Vec3>(n, "End Handle")?, r.one::<Vec3>(n, "End")?);
			if r.ps(n, "mode") == "offset" {
				(b, c) = (a + b, d + c);
			}
			put(r, n, "Curve", bezier([a, b, c, d], k));
			Ok(())
		},
	);
	reg(
		node("quadratic_bezier", "Quadratic Bézier", "curve primitive").inputs([S::int("Resolution", 16).min(1.0), S::vector("Start", [-1.0, 0.0, 0.0]), S::vector("Middle", [0.0, 2.0, 0.0]), S::vector("End", [1.0, 0.0, 0.0])]).outputs([geo_in("Curve")]),
		|r, n| {
			let k = res(r, n, "Resolution", 1)?;
			let (a, b, c) = (r.one::<Vec3>(n, "Start")?, r.one::<Vec3>(n, "Middle")?, r.one::<Vec3>(n, "End")?);
			let p = par(k + 1, |i| {
				let t = i as f32 / k as f32;
				a * (1.0 - t) * (1.0 - t) + b * 2.0 * t * (1.0 - t) + c * t * t
			});
			put(r, n, "Curve", Curves::line(p, false));
			Ok(())
		},
	);
	reg(
		node("curve_spiral", "Spiral", "curve primitive")
			.inputs([S::int("Resolution", 32).min(1.0).desc("Points per turn"), S::float("Rotations", 2.0), S::float("Start Radius", 1.0), S::float("End Radius", 2.0), S::float("Height", 2.0), S::bool("Reverse", false)])
			.outputs([geo_in("Curve")]),
		|r, n| {
			let (k, t) = (res(r, n, "Resolution", 1)?, r.one::<f32>(n, "Rotations")?);
			let (a, b, h) = (r.one::<f32>(n, "Start Radius")?, r.one::<f32>(n, "End Radius")?, r.one::<f32>(n, "Height")?);
			let s = if r.one::<bool>(n, "Reverse")? { -1.0 } else { 1.0 };
			let m = limit((k as f64 * t.abs() as f64).floor().max(1.0), 1e7, "points")?;
			let p = par(m + 1, |i| {
				let f = i as f32 / m as f32;
				(Vec2::from_angle(f * t * TAU * s) * Vec2::new(1.0, -1.0) * (a + (b - a) * f)).extend(h * f)
			});
			put(r, n, "Curve", Curves::line(p, false));
			Ok(())
		},
	);
	reg(
		node("curve_star", "Star", "curve primitive").inputs([S::int("Points", 8).min(3.0), S::float("Inner Radius", 1.0).min(0.0), S::float("Outer Radius", 2.0).min(0.0), S::float("Twist", 0.0)]).outputs([geo_in("Curve"), S::bool("Outer Points", false)]),
		|r, n| {
			let k = res(r, n, "Points", 3)?;
			let (a, b, t) = (r.one::<f32>(n, "Inner Radius")?, r.one::<f32>(n, "Outer Radius")?, r.one::<f32>(n, "Twist")?);
			let p = par(k * 2, |i| {
				let f = PI * i as f32 / k as f32;
				(if i % 2 == 0 { Vec2::from_angle(f) * b } else { Vec2::from_angle(f + t) * a }).extend(0.0)
			});
			let name = secret(r, n, "outer");
			let c = Curves::line(p, true).edit(|c| {
				c.point.insert(name.clone(), Col::Bool((0..k * 2).map(|i| i % 2 == 0).collect()));
			});
			put(r, n, "Curve", c);
			r.out(n, "Outer Points", attribute(Kind::Bool, &name));
			Ok(())
		},
	);
	reg(
		node("quadrilateral", "Quadrilateral", "curve primitive")
			.props([PropDef::choice("mode", &["rectangle", "parallelogram", "trapezoid", "kite", "points"])])
			.inputs([
				S::float("Width", 2.0).min(0.0).show_if("mode=rectangle|parallelogram|kite"),
				S::float("Height", 2.0).min(0.0).show_if("mode=rectangle|parallelogram|trapezoid"),
				S::float("Bottom Width", 4.0).min(0.0).show_if("mode=trapezoid"),
				S::float("Top Width", 2.0).min(0.0).show_if("mode=trapezoid"),
				S::float("Offset", 1.0).show_if("mode=parallelogram|trapezoid"),
				S::float("Bottom Height", 3.0).min(0.0).show_if("mode=kite"),
				S::float("Top Height", 1.0).show_if("mode=kite"),
				S::vector("Point 1", [-1.0, -1.0, 0.0]).show_if("mode=points"),
				S::vector("Point 2", [1.0, -1.0, 0.0]).show_if("mode=points"),
				S::vector("Point 3", [1.0, 1.0, 0.0]).show_if("mode=points"),
				S::vector("Point 4", [-1.0, 1.0, 0.0]).show_if("mode=points"),
			])
			.outputs([geo_in("Curve")]),
		|r, n| {
			let f = |r: &mut Run, s: &str| r.one::<f32>(n, s).map(|v| v * 0.5);
			let v = |x: f32, y: f32| Vec3::new(x, y, 0.0);
			let p = match r.ps(n, "mode").as_str() {
				"parallelogram" => {
					let (w, h, o) = (f(r, "Width")?, f(r, "Height")?, f(r, "Offset")?);
					vec![v(w + o, h), v(-w + o, h), v(-w - o, -h), v(w - o, -h)]
				}
				"trapezoid" => {
					let (b, t, h, o) = (f(r, "Bottom Width")?, f(r, "Top Width")?, f(r, "Height")?, f(r, "Offset")? * 2.0);
					vec![v(t + o, h), v(-t + o, h), v(-b, -h), v(b, -h)]
				}
				"kite" => {
					let (w, b, t) = (f(r, "Width")?, f(r, "Bottom Height")? * 2.0, f(r, "Top Height")? * 2.0);
					vec![v(0.0, -b), v(w, 0.0), v(0.0, t), v(-w, 0.0)]
				}
				"points" => vec![r.one(n, "Point 1")?, r.one(n, "Point 2")?, r.one(n, "Point 3")?, r.one(n, "Point 4")?],
				_ => {
					let (w, h) = (f(r, "Width")?, f(r, "Height")?);
					vec![v(w, h), v(-w, h), v(-w, -h), v(w, -h)]
				}
			};
			put(r, n, "Curve", Curves::line(p, true));
			Ok(())
		},
	);
}
