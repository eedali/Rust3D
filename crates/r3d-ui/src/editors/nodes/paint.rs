//! Colours and shapes of graphs: kinds of sockets, categories, links, zones.
use crate::props::blend;
use egui::epaint::{Mesh, Vertex, WHITE_UV};
use egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, Vec2};
use r3d_core::defs::SocketKind;

const fn c(r: u8, g: u8, b: u8) -> Color32 {
	Color32::from_rgb(r, g, b)
}
pub fn kind(k: SocketKind) -> Color32 {
	use SocketKind::*;
	match k {
		Float => c(161, 161, 161),
		Int => c(92, 146, 96),
		Bool => c(204, 166, 214),
		Vector => c(108, 108, 214),
		Color => c(212, 205, 62),
		Rotation => c(166, 106, 206),
		Matrix => c(190, 58, 138),
		String => c(112, 176, 250),
		Shader => c(99, 199, 99),
		Volume => c(226, 118, 74),
		Geometry => c(0, 214, 163),
		Image => c(122, 72, 122),
		Object => c(237, 158, 92),
		Collection => c(238, 238, 238),
		Material => c(235, 117, 130),
		Font => c(196, 196, 150),
		Sound => c(84, 160, 176),
		Menu => c(102, 102, 102),
		Bundle => c(48, 131, 148),
		Closure => c(132, 164, 74),
		Any => c(120, 120, 120),
	}
}
/// Colour of the header, by what the node is for.
pub fn category(s: &str) -> Color32 {
	match s.split(' ').next().unwrap_or("") {
		"input" | "scene" | "tool" => c(136, 48, 62),
		"output" => c(74, 34, 42),
		"shader" => c(44, 112, 62),
		"finish" => c(34, 104, 92),
		"texture" => c(146, 84, 38),
		"color" => c(130, 122, 36),
		"vector" | "rotation" | "matrix" => c(64, 64, 134),
		"converter" | "utility" | "text" => c(40, 88, 122),
		"attribute" => c(34, 84, 130),
		"group" => c(30, 92, 60),
		"zone" => c(110, 74, 30),
		"volume" => c(134, 74, 52),
		"geometry" | "mesh" | "curve" | "points" | "instances" | "material" | "sample" => c(24, 108, 90),
		"filter" => c(86, 58, 116),
		"matte" => c(132, 62, 76),
		_ => c(74, 74, 74),
	}
}
/// Zones by the kind of node at their end.
pub fn zone(kind: &str) -> Color32 {
	match kind {
		"repeat_output" => c(156, 108, 48),
		"simulation_output" => c(122, 74, 156),
		_ => c(66, 116, 158),
	}
}
pub fn fade(c: Color32, a: f32) -> Color32 {
	c.gamma_multiply(a)
}

/// Dots for values, diamonds for directions and turns, squares for things of the project, wide dots where many links go in.
pub fn socket(p: &Painter, at: Pos2, k: SocketKind, many: bool, size: f32, alpha: f32, hot: bool) {
	use SocketKind::*;
	let fill = fade(kind(k), alpha);
	let edge = Stroke::new((size * 0.22).max(0.5), if hot { Color32::WHITE } else { fade(crate::theme::BG, alpha) });
	let r = if hot { size * 1.25 } else { size };
	if many {
		let b = Rect::from_center_size(at, Vec2::new(r * 1.9, r * 3.4));
		p.rect(b, r, fill, edge, egui::StrokeKind::Middle);
		return;
	}
	match k {
		Vector | Rotation | Matrix => {
			let d = r * 1.3;
			p.add(Shape::convex_polygon(vec![at - Vec2::Y * d, at + Vec2::X * d, at + Vec2::Y * d, at - Vec2::X * d], fill, edge));
		}
		Object | Collection | Material | Image | Font | Sound | Bundle | Closure => {
			p.rect(Rect::from_center_size(at, Vec2::splat(r * 1.85)), r * 0.35, fill, edge, egui::StrokeKind::Middle);
		}
		_ => {
			p.circle(at, r, fill, edge);
		}
	}
}
/// Points of a link from an output to an input.
pub fn wire(a: Pos2, b: Pos2, z: f32, out: &mut Vec<Pos2>) {
	let d = b - a;
	let len = d.length();
	// links that run backwards leave with a wider bow
	let bow = (d.x.abs() * 0.5).max((len * 0.4).min(110.0 * z)).min(320.0 * z);
	let (p, q) = (a + Vec2::X * bow, b - Vec2::X * bow);
	let n = ((len / 14.0) as usize).clamp(4, 28);
	out.clear();
	for i in 0..=n {
		let t = i as f32 / n as f32;
		let u = 1.0 - t;
		let v = a.to_vec2() * (u * u * u) + p.to_vec2() * (3.0 * u * u * t) + q.to_vec2() * (3.0 * u * t * t) + b.to_vec2() * (t * t * t);
		out.push(v.to_pos2());
	}
}
/// A line that changes colour on its way, with soft edges; many of them share one mesh.
pub fn ribbon(m: &mut Mesh, pts: &[Pos2], w: f32, from: Color32, to: Color32) {
	if pts.len() < 2 {
		return;
	}
	let first = m.vertices.len() as u32;
	let (r, soft) = ((w * 0.5 - 0.25).max(0.1), 1.0);
	let last = (pts.len() - 1) as f32;
	for (i, p) in pts.iter().enumerate() {
		let (a, b) = (pts[i.saturating_sub(1)], pts[(i + 1).min(pts.len() - 1)]);
		let n = (b - a).normalized().rot90();
		let c = blend(from, to, i as f32 / last);
		let c = if from.a() < 255 { fade(c, from.a() as f32 / 255.0) } else { c };
		for (d, c) in [(-r - soft, Color32::TRANSPARENT), (-r, c), (r, c), (r + soft, Color32::TRANSPARENT)] {
			m.vertices.push(Vertex { pos: *p + n * d, uv: WHITE_UV, color: c });
		}
	}
	for i in 0..pts.len() as u32 - 1 {
		let k = first + i * 4;
		for s in 0..3 {
			m.indices.extend([k + s, k + s + 1, k + s + 4, k + s + 1, k + s + 5, k + s + 4]);
		}
	}
}
/// Distance of a point from a row of points.
pub fn near(p: Pos2, l: &[Pos2]) -> f32 {
	l.windows(2)
		.map(|w| {
			let d = w[1] - w[0];
			let t = ((p - w[0]).dot(d) / d.length_sq().max(1e-6)).clamp(0.0, 1.0);
			(p - (w[0] + d * t)).length()
		})
		.fold(f32::MAX, f32::min)
}
/// Where two rows of points cross first.
pub fn crossing(a: &[Pos2], b: &[Pos2]) -> Option<Pos2> {
	for p in a.windows(2) {
		for q in b.windows(2) {
			let (r, s) = (p[1] - p[0], q[1] - q[0]);
			let k = r.x * s.y - r.y * s.x;
			if k.abs() < 1e-6 {
				continue;
			}
			let d = q[0] - p[0];
			let (t, u) = ((d.x * s.y - d.y * s.x) / k, (d.x * r.y - d.y * r.x) / k);
			if (0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&u) {
				return Some(p[0] + r * t);
			}
		}
	}
	None
}
/// Is a point inside a closed line (even-odd)?
pub fn inside(p: Pos2, l: &[Pos2]) -> bool {
	let mut hit = false;
	let mut j = l.len().wrapping_sub(1);
	for i in 0..l.len() {
		let (a, b) = (l[i], l[j]);
		if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
			hit = !hit;
		}
		j = i;
	}
	hit
}
/// The rubber band round some boxes, with round corners.
pub fn hull(boxes: &[Rect], r: f32) -> Vec<Pos2> {
	let mut p: Vec<Pos2> = Vec::with_capacity(boxes.len() * 16);
	for b in boxes {
		for (i, k) in [b.right_bottom(), b.left_bottom(), b.left_top(), b.right_top()].into_iter().enumerate() {
			p.extend((0..5).map(|s| k + Vec2::angled((i as f32 + s as f32 / 4.0) * std::f32::consts::FRAC_PI_2) * r));
		}
	}
	p.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
	p.dedup_by(|a, b| (*a - *b).length_sq() < 1e-4);
	if p.len() < 3 {
		return p;
	}
	let mut h: Vec<Pos2> = Vec::new();
	let turn = |a: Pos2, b: Pos2, c: Pos2| (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
	for part in 0..2 {
		let low = h.len();
		let it: Box<dyn Iterator<Item = &Pos2>> = if part == 0 { Box::new(p.iter()) } else { Box::new(p.iter().rev()) };
		for q in it {
			while h.len() >= low + 2 && turn(h[h.len() - 2], h[h.len() - 1], *q) <= 0.0 {
				h.pop();
			}
			h.push(*q);
		}
		h.pop();
	}
	h
}
