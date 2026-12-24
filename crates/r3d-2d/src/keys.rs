//! Writing F-curves for things inside a drawing, and keeping them attached when layers and frames get new names.
use r3d_core::reflect::seg;
use r3d_core::{Action, DataRef, Document, Drawing, Easing, Id, Interp, Keyframe, Value};

/// Interpolation of the timeline for a named curve of `tween::CURVES`.
pub fn interp(name: &str) -> (Interp, Easing) {
	use {Easing::*, Interp::*};
	match name {
		"linear" => (Linear, Auto),
		"hold" => (Constant, Auto),
		"ease_in" => (Cubic, EaseIn),
		"ease_out" => (Cubic, EaseOut),
		"ease_in_out" => (Cubic, EaseInOut),
		"expo_in" => (Expo, EaseIn),
		"expo_out" => (Expo, EaseOut),
		"expo_in_out" => (Expo, EaseInOut),
		"back_in" => (Back, EaseIn),
		"back_out" => (Back, EaseOut),
		"bounce_out" => (Bounce, EaseOut),
		"elastic_out" => (Elastic, EaseOut),
		_ => (Sine, EaseInOut),
	}
}

fn action(doc: &mut Document, r: DataRef) -> Option<Id<Action>> {
	let a = doc.anim(r)?.action;
	if doc.actions.get(a).is_some() {
		return Some(a);
	}
	let name = doc.name_of(r).unwrap_or_default().to_string();
	let a = doc.actions.add(Action { name: format!("{name}Action"), ..Default::default() });
	doc.anim_mut(r)?.action = a;
	Some(a)
}
/// Keys on one number of a datablock: (frame, value, how it goes on from there). Keys already on these frames are replaced.
pub fn set(doc: &mut Document, d: impl Into<DataRef>, path: &str, keys: &[(f64, f64, &str)]) {
	let Some(a) = action(doc, d.into()) else { return };
	let c = doc.actions.get_mut(a).unwrap().curve_mut(path);
	if c.group.is_empty() {
		c.group = path.split('/').nth(1).unwrap_or_default().to_string();
	}
	for (f, v, how) in keys {
		let (interp, easing) = interp(how);
		let k = Keyframe { easing, ..Keyframe::with(*f, *v, interp) };
		match c.keys.binary_search_by(|x| x.frame.total_cmp(f)) {
			Ok(i) => c.keys[i] = k,
			Err(i) => c.keys.insert(i, k),
		}
	}
	r3d_anim::curve::update_handles(c);
}
/// A whole curve as it is, handles included.
pub fn put(doc: &mut Document, d: impl Into<DataRef>, path: &str, keys: Vec<Keyframe>) {
	let Some(a) = action(doc, d.into()) else { return };
	let c = doc.actions.get_mut(a).unwrap().curve_mut(path);
	c.group = r3d_core::reflect::split(path).get(1).cloned().unwrap_or_default();
	c.keys = keys.into();
}
/// The same for values of several components: `path/0`, `path/1`, ...
pub fn set_value(doc: &mut Document, d: impl Into<DataRef>, path: &str, keys: &[(f64, Value, &str)]) {
	let parts = |v: &Value| -> Vec<f64> {
		match v {
			Value::Vec2(v) => v.to_array().iter().map(|x| *x as f64).collect(),
			Value::Vec3(v) => v.to_array().iter().map(|x| *x as f64).collect(),
			Value::Vec4(v) => v.to_array().iter().map(|x| *x as f64).collect(),
			v => vec![v.as_f64().unwrap_or(0.0)],
		}
	};
	let (d, n) = (d.into(), keys.first().map_or(0, |k| parts(&k.1).len()));
	for i in 0..n {
		let p = if n == 1 { path.to_string() } else { format!("{path}/{i}") };
		let k: Vec<_> = keys.iter().map(|k| (k.0, parts(&k.1).get(i).copied().unwrap_or(0.0), k.2)).collect();
		set(doc, d, &p, &k);
	}
}

pub fn layer(name: &str) -> String {
	format!("layers/{}", seg(name))
}
/// A stroke with a name in the drawing `frame` (its place in the list) of a layer.
pub fn stroke(layer: &str, frame: usize, name: &str) -> String {
	format!("layers/{}/frames/{frame}/strokes/{}", seg(layer), seg(name))
}

/// Give curves and drivers of a drawing new paths; `f` returns None to leave one alone.
fn repath(doc: &mut Document, d: Id<Drawing>, f: impl Fn(&str) -> Option<String>) {
	let Some(x) = doc.drawings.get(d) else { return };
	let a = x.anim.action;
	if doc.actions.get(a).is_some_and(|a| a.curves.iter().any(|c| f(&c.path).is_some())) {
		for c in &mut doc.actions.get_mut(a).unwrap().curves {
			if let Some(p) = f(&c.path) {
				c.path = p;
			}
		}
	}
	if doc.drawings.get(d).unwrap().anim.drivers.iter().any(|r| f(&r.path).is_some()) {
		for r in &mut doc.drawings.get_mut(d).unwrap().anim.drivers {
			if let Some(p) = f(&r.path) {
				r.path = p;
			}
		}
	}
}
fn swap(path: &str, from: &str, to: &str) -> Option<String> {
	let r = path.strip_prefix(from)?;
	(r.is_empty() || r.starts_with('/')).then(|| format!("{to}{r}"))
}
/// Something was renamed: `layers/A` is now `layers/B`.
pub fn renamed(doc: &mut Document, d: Id<Drawing>, from: &str, to: &str) {
	repath(doc, d, |p| swap(p, from, to));
}
/// Curves of a copied part.
pub fn copied(doc: &mut Document, d: Id<Drawing>, from: &str, to: &str) {
	let Some(a) = doc.drawings.get(d).map(|x| x.anim.action) else { return };
	let Some(x) = doc.actions.get(a) else { return };
	let new: Vec<_> = x.curves.iter().filter_map(|c| swap(&c.path, from, to).map(|path| r3d_core::FCurve { path, ..c.clone() })).collect();
	if !new.is_empty() {
		doc.actions.get_mut(a).unwrap().curves.extend(new);
	}
}
/// The drawings of a layer have moved in the list: `to[i]` is the new place of drawing `i`, None when it is gone.
pub fn reordered(doc: &mut Document, d: Id<Drawing>, layer_name: &str, to: &[Option<usize>]) {
	if to.iter().enumerate().all(|(i, t)| *t == Some(i)) {
		return;
	}
	let pre = format!("{}/frames/", layer(layer_name));
	repath(doc, d, |p| {
		let r = p.strip_prefix(&pre)?;
		let (n, rest) = r.split_once('/')?;
		let t = (*to.get(n.parse::<usize>().ok()?)?)?;
		Some(format!("{pre}{t}/{rest}"))
	});
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn curves_follow_their_owners() {
		let mut doc = Document::new();
		let d = doc.drawings.add(Drawing::default());
		set(&mut doc, d, &format!("{}/opacity", layer("A/B")), &[(1.0, 0.0, "linear"), (11.0, 1.0, "linear")]);
		set_value(&mut doc, d, &format!("{}/location", stroke("A/B", 1, "x")), &[(1.0, Value::Vec3(Default::default()), "ease_out")]);
		renamed(&mut doc, d, &layer("A/B"), &layer("C"));
		reordered(&mut doc, d, "C", &[Some(0), Some(2)]);
		let a = doc.actions.get(doc.drawings.get(d).unwrap().anim.action).unwrap();
		assert_eq!(a.curves.iter().map(|c| c.path.as_str()).collect::<Vec<_>>(), ["layers/C/opacity", "layers/C/frames/2/strokes/x/location/0", "layers/C/frames/2/strokes/x/location/1", "layers/C/frames/2/strokes/x/location/2"]);
		assert!((r3d_anim::curve::eval(&a.curves[0], 6.0) - 0.5).abs() < 1e-9);
	}
}
