//! Calm films in the video editor.
use super::*;
use crate::steady::{Calm, Lie, calm, path};
use glam::DVec2;
use r3d_comp::seq::{outline, picture_of};
use r3d_core::{Interp, Keyframe, reflect::seg};
use std::path::PathBuf;

#[derive(Deserialize, JsonSchema)]
#[serde(default)]
struct Stabilize {
	/// Names of strips with films or numbered pictures; empty = the selected ones
	strips: Vec<String>,
	/// Everything that shakes within this many seconds goes; slower movement of the camera stays
	smooth: f64,
	/// The camera stands still from beginning to end, as on a tripod
	still: bool,
	/// Take the turning of the picture out as well
	rotation: bool,
	/// and its growing and shrinking
	scale: bool,
	/// Enlarge the picture so far that its edges are never seen
	fill: bool,
	/// but not more than this; where it is not enough the picture stays less calm
	max_zoom: f64,
	/// Take the stabilising away again
	remove: bool,
}
impl Default for Stabilize {
	fn default() -> Self {
		Stabilize { strips: Vec::new(), smooth: 1.0, still: false, rotation: true, scale: false, fill: true, max_zoom: 1.25, remove: false }
	}
}
const PARTS: [&str; 5] = ["position/0", "position/1", "rotation", "scale/0", "scale/1"];
fn stabilize(s: &mut Session, a: Stabilize) -> Result<Json> {
	let base: Option<PathBuf> = s.doc.dir.as_ref().map(|d| d.to_path_buf()).or_else(|| s.path.as_ref().and_then(|p| p.parent()).map(Into::into));
	let sc = s.doc.active_scene();
	let l: Vec<r3d_core::Strip> = sc.strips.iter().filter(|x| if a.strips.is_empty() { x.selected } else { a.strips.iter().any(|n| wild(n, &x.name)) }).filter(|x| matches!(x.kind.as_str(), "movie" | "images")).cloned().collect();
	if l.is_empty() {
		bail!("no strip with a film; select one or give its name in `strips`");
	}
	let mut out = Vec::new();
	for x in l {
		let at = |p: &str| format!("strips/{}/{p}", seg(&x.name));
		let scene = s.doc.scene;
		if a.remove {
			let act = s.doc.active_scene().anim.action;
			let had = s.doc.actions.get(act).is_some_and(|c| c.curves.iter().any(|c| PARTS.iter().any(|p| c.path == at(p))));
			if let Some(c) = s.doc.actions.get_mut(act).filter(|_| had) {
				c.curves.retain(|c| !PARTS.iter().any(|p| c.path == at(p)));
			}
			if had && let Some(y) = s.doc.active_scene_mut().strips.iter_mut().find(|y| y.name == x.name) {
				(y.position, y.rotation, y.scale) = (Vec2::ZERO, 0.0, Vec2::ONE);
			}
			out.push(json!({ "strip": x.name, "removed": had }));
			continue;
		}
		// ---- which picture of the film every frame shows
		let frames: Vec<f64> = (0..x.length.ceil().max(1.0) as i64).map(|i| x.start.ceil() + i as f64).filter(|f| *f < x.start + x.length).collect();
		let shown: Vec<(PathBuf, i64)> = frames.iter().filter_map(|f| picture_of(&s.doc, &x.name, *f, base.as_deref())).collect();
		if shown.len() != frames.len() || shown.is_empty() {
			bail!("the file of '{}' cannot be read", x.name);
		}
		let clip = Clip::file(shown[0].0.clone())?;
		let mut need: Vec<i32> = shown.iter().map(|p| (p.1 as i32 + 1).clamp(1, clip.count)).collect();
		let each = need.clone();
		need.sort_unstable();
		need.dedup();
		let mut on = true;
		let way = path(&clip, &need, &mut |x| { on = progress::tell(x); on })?;
		if !on {
			bail!("stopped");
		}
		if way.len() < need.len() {
			bail!("'{}' ends after {} pictures", x.name, way.len());
		}
		// ---- smooth in time as it is shown: slow motion is smoothed longer
		let shown: Vec<Lie> = each.iter().map(|n| way[need.binary_search(n).unwrap()]).collect();
		let fps = s.doc.active_scene().fps;
		let size = DVec2::new(clip.w as f64, clip.h as f64);
		let still = a.still || a.smooth <= 0.0;
		let c = Calm { smooth: if still { 0.0 } else { (a.smooth * fps * 0.35).clamp(0.5, 10_000.0) }, turn: a.rotation, grow: a.scale, most: if a.fill { a.max_zoom.max(1.0) } else { 1.0 }, hold: 0 };
		let (fix, zoom) = calm(&shown, size, &c);
		// ---- from pixels of the film to those of the final picture. Its own place must be the one without animation
		if let Some(y) = s.doc.active_scene_mut().strips.iter_mut().find(|y| y.name == x.name) {
			(y.position, y.rotation, y.scale) = (Vec2::ZERO, 0.0, Vec2::ONE);
		}
		let act = s.doc.active_scene().anim.action;
		if let Some(c) = s.doc.actions.get_mut(act) {
			c.curves.retain(|c| !PARTS.iter().any(|p| c.path == at(p)));
		}
		let o = outline(&s.doc, &x.name, frames[0], base.as_deref()).ok_or_else(|| anyhow!("'{}' has no picture", x.name))?;
		let m = o.at;
		let mid = m.transform_point2(size * 0.5);
		// the pivot of the strip in the film, from its middle
		let pivot = m.inverse().transform_point2(o.pivot) - size * 0.5;
		let mirror = m.matrix2.determinant().signum();
		let mut rows: [Vec<Keyframe>; 5] = Default::default();
		for (f, l) in frames.iter().zip(&fix) {
			// where the pivot of the strip has to go
			let by = m.matrix2 * (l.on(pivot) * zoom) + mid - o.pivot;
			let z = l.grow.exp() * zoom;
			for (r, v) in rows.iter_mut().zip([by.x, -by.y, -l.angle * mirror, z, z]) {
				r.push(Keyframe::with(*f, v, Interp::Linear));
			}
		}
		for (p, r) in PARTS.iter().zip(rows) {
			r3d_2d::keys::put(&mut s.doc, scene, &at(p), r);
		}
		let shake = |l: &[Lie]| l.windows(3).map(|w| (w[0].by - w[1].by * 2.0 + w[2].by).length()).sum::<f64>() / l.len().max(3) as f64;
		let calmed: Vec<Lie> = shown.iter().zip(&fix).map(|(p, f)| f.after(p)).collect();
		out.push(json!({ "strip": x.name, "frames": frames.len(), "zoom": zoom, "shake_before": shake(&shown), "shake_after": shake(&calmed) }));
	}
	let f = s.doc.active_scene().frame;
	s.go_to_frame(f);
	Ok(json!({ "strips": out }))
}
pub fn register(r: &mut Registry) {
	r.add::<Stabilize, _, _>("strip.stabilize", "Stabilize", "Take the shaking out of a film in the video editor. The movement is worked out from the picture and becomes keys on place, rotation and scale of the strip.", stabilize)
		.menu("Strip")
		.slow()
		.poll(|s| if s.doc.active_scene().strips.iter().any(|x| matches!(x.kind.as_str(), "movie" | "images")) { Ok(()) } else { Err("the video sequencer has no film".into()) });
}
