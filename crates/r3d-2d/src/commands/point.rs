//! Single points of a line: what the point tool does with the mouse.
use super::*;
use crate::cuts::Flat;
use crate::geo;
use serde_json::json;

#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Move {
	#[serde(flatten)]
	pick: Pick,
	/// Number of the point, from 0
	point: usize,
	/// New place
	to: [f32; 2],
	/// left or right: move this handle instead of the point
	handle: String,
	/// What the other handle does: aligned (stays in line), mirrored (gets the same length too), free; default: aligned if it was in line
	other: String,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Insert {
	#[serde(flatten)]
	pick: Pick,
	/// Place on or near the line
	at: [f32; 2],
	/// How far the line may be from it; default: any distance
	radius: Option<f32>,
}

pub fn register(r: &mut Registry) {
	r.add::<Move, _, _>("stroke.move_point", "Move Point", "Move one point of a stroke, or one of its Bezier handles.", |s, a| {
		if !matches!(a.handle.as_str(), "" | "left" | "right") {
			bail!("handle: '{}' is neither left nor right", a.handle);
		}
		if !matches!(a.other.as_str(), "" | "aligned" | "mirrored" | "free") {
			bail!("other: '{}' is not one of aligned, mirrored, free", a.other);
		}
		let to = Vec2::from(a.to);
		let n = edit(s, &a.pick, |t| {
			settle(t);
			let mut v = geo::paths(t);
			let count: usize = v.iter().map(|q| q.knots.len()).sum();
			let k = v.iter_mut().flat_map(|q| &mut q.knots).nth(a.point).ok_or_else(|| anyhow!("there is no point {}; the stroke has {count}", a.point))?;
			let to = to.extend(k.p.z);
			if a.handle.is_empty() {
				k.shift(to - k.p);
			} else {
				let left = a.handle == "left";
				let (l, r) = (k.l - k.p, k.r - k.p);
				let own = if left { l } else { r };
				let rest = if left { r } else { l };
				let inline = own.length() > 1e-9 && rest.length() > 1e-9 && own.normalize().dot(rest.normalize()) < -0.9999;
				let new = to - k.p;
				let rest = match a.other.as_str() {
					"free" => rest,
					"mirrored" => -new,
					"" if !inline => rest,
					_ => -new.normalize_or_zero() * rest.length(),
				};
				(k.l, k.r) = if left { (to, k.p + rest) } else { (k.p + rest, to) };
			}
			geo::set_paths(t, &v);
			Ok(true)
		})?;
		Ok(json!({ "strokes": n }))
	})
	.menu("Stroke/Path")
	.poll(has_drawing);

	r.add::<Insert, _, _>("stroke.add_point", "Add Point", "Put a point on a line without changing its form, and select it.", |s, a| {
		let at = Vec2::from(a.at);
		let (id, list) = sites(s, &a.pick)?;
		let d = s.doc.drawings.get_mut(id).unwrap();
		// the nearest line of all
		let mut best = None;
		for (n, x) in list.iter().enumerate() {
			for i in &x.strokes {
				let t = settled(&d.layers[x.layer].frames[x.frame].strokes[*i]);
				for (k, q) in geo::paths(&t).iter().enumerate() {
					if let Some((far, spot)) = Flat::new(q, crate::boolean::extent(&t) * 2e-4).nearest(at)
						&& a.radius.is_none_or(|r| far <= r + t.width * 0.5)
						&& best.is_none_or(|b: (f32, usize, usize, usize, (usize, f32))| far < b.0)
					{
						best = Some((far, n, *i, k, spot));
					}
				}
			}
		}
		let Some((_, n, i, k, spot)) = best else { bail!("no line within {} of this point", a.radius.unwrap_or(0.0)) };
		let x = &list[n];
		for y in &list {
			let v = &mut d.layers[y.layer].frames[y.frame].strokes;
			y.strokes.iter().for_each(|j| if !v[*j].point_selected.is_empty() { v[*j].point_selected = vec![0; v[*j].points.len()].into() });
		}
		let t = &mut d.layers[x.layer].frames[x.frame].strokes[i];
		settle(t);
		let mut v = geo::paths(t);
		v.iter_mut().flat_map(|q| &mut q.knots).for_each(|k| k.sel = false);
		let at = v[k].insert(spot.0, spot.1);
		v[k].knots[at].sel = true;
		let number = v[..k].iter().map(|q| q.knots.len()).sum::<usize>() + at;
		geo::set_paths(t, &v);
		t.selected = true;
		let total = t.points.len();
		t.point_selected = (0..total).map(|i| (i == number) as u8).collect();
		Ok(json!({ "layer": d.layers[x.layer].name, "stroke": i, "point": number }))
	})
	.menu("Stroke/Path")
	.poll(has_drawing);
}
