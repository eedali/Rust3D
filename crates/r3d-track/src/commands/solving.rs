//! From tracks to the camera, and the way it stands in space.
use super::*;
use crate::solve::{Ask, Free, Glass, Seen, camera};
use crate::space::{Known, guess, settle};
use glam::{DVec2, DVec3, Mat3, Mat4, Vec3};
use r3d_core::FilmCamera;

#[derive(Deserialize, JsonSchema)]
#[serde(default)]
pub struct Solve {
	/// Name of the film among the images; default: the one that is tracked, or the only one
	pub clip: String,
	/// Focal length in millimetres, when it is known; otherwise it is found
	pub lens: Option<f32>,
	/// Width of the sensor in millimetres; 36 is full frame
	pub sensor_width: Option<f32>,
	/// Find the focal length; default: only when `lens` is not given
	pub find_lens: Option<bool>,
	/// The lens bends straight lines: find out how much
	pub distortion: bool,
	/// The lens does not look at the middle of the picture (a cut-out film): find where it does
	pub find_center: bool,
	/// The camera only turns and does not move from its place
	pub tripod: bool,
	/// Two frames to begin with, taken from different places; default: they are chosen
	pub begin: Option<[f64; 2]>,
	/// Leave out tracks that do not fit
	pub drop: bool,
	/// Put the solution on its feet: up, floor and size by a good guess
	pub orient: bool,
}
impl Default for Solve {
	fn default() -> Self {
		Solve { clip: String::new(), lens: None, sensor_width: None, find_lens: None, distortion: false, find_center: false, tripod: false, begin: None, drop: true, orient: true }
	}
}
/// The lens of a film in its pixels, from the upper left corner.
pub fn glass(t: &Tracking, size: Vec2) -> Glass {
	let (w, h) = (size.x as f64, size.y as f64);
	let c = t.center.as_dvec2();
	Glass { f: t.lens as f64 / t.sensor_width.max(1e-3) as f64 * w, c: DVec2::new((0.5 + c.x) * w, h * 0.5 - c.y * w), k: t.distortion.as_dvec3() }
}
/// Where a point of the scene is seen in a picture of a solved film, as shares from the lower left corner.
pub fn seen(t: &Tracking, size: Vec2, frame: i32, p: Vec3) -> Option<Vec2> {
	let q = t.camera(frame)?.matrix.as_dmat4().inverse().transform_point3(p.as_dvec3());
	(q.z < -1e-9).then(|| {
		let p = glass(t, size).pixel(DVec2::new(q.x, -q.y) / -q.z).as_vec2() / size;
		Vec2::new(p.x, 1.0 - p.y)
	})
}
pub fn solve(s: &mut Session, a: Solve) -> Result<Json> {
	let id = film(&s.doc, &a.clip)?;
	change(s, id, |t, i| {
		let z = size(i);
		if let Some(w) = a.sensor_width {
			t.sensor_width = w.max(0.1);
		}
		if let Some(l) = a.lens {
			t.lens = l.max(0.1);
		}
		let first = t.tracks.iter().filter_map(|t| t.span()).map(|s| s.0).min().context("there are no tracks; track.auto finds some, or track.detect and track.follow")?;
		let last = t.tracks.iter().filter_map(|t| t.span()).map(|s| s.1).max().unwrap();
		let tracks: Vec<(Vec<Seen>, f64)> = t.tracks.iter().map(|t| {
			let v = t.markers.iter().filter(|m| !m.off).map(|m| ((m.frame - first) as usize, DVec2::new(m.at.x as f64 * z.x as f64, (1.0 - m.at.y as f64) * z.y as f64))).collect();
			(v, t.weight as f64)
		}).collect();
		let begin = match a.begin {
			Some([x, y]) => {
				let k = [x, y].map(|f| to_film(i, f) - first);
				if k.iter().any(|k| *k < 0 || *k > last - first) || k[0] == k[1] {
					bail!("the two frames to begin with must be different ones in which tracks are seen: {} to {}", to_scene(i, first), to_scene(i, last));
				}
				Some((k[0].min(k[1]) as usize, k[0].max(k[1]) as usize))
			}
			None => None,
		};
		if a.lens.is_none() {
			// what an earlier try found is as good a beginning as any
			t.center = if a.find_center { t.center } else { Vec2::ZERO };
			t.distortion = Vec3::ZERO;
		}
		let find = a.find_lens.unwrap_or(a.lens.is_none());
		let ask = Ask { tracks, frames: (last - first + 1) as usize, glass: glass(t, z), free: Free { focal: find, center: a.find_center, bend: if a.distortion { 2 } else { 0 } }, tripod: a.tripod, any_lens: find, begin, drop: a.drop };
		let r = camera(&ask, &|x| { progress::tell(0.7 + 0.3 * x); }).map_err(|e| anyhow!("{e}"))?;
		// ---- into the film
		t.lens = (r.glass.f / z.x as f64) as f32 * t.sensor_width;
		t.center = Vec2::new((r.glass.c.x / z.x as f64 - 0.5) as f32, ((z.y as f64 * 0.5 - r.glass.c.y) / z.x as f64) as f32);
		t.distortion = r.glass.k.as_vec3();
		t.cameras = r.eyes.iter().enumerate().filter_map(|(k, e)| {
			let e = e.as_ref()?;
			let m = e.r.transpose().as_mat3();
			let turn = Mat3::from_cols(m.x_axis, -m.y_axis, -m.z_axis);
			Some(FilmCamera { frame: first + k as i32, matrix: Mat4::from_translation(e.place().as_vec3()) * Mat4::from_mat3(turn), error: r.frame_error[k] as f32 })
		}).collect();
		let far = if a.tripod { 10.0 } else { 1.0 };
		for (k, t) in t.tracks.iter_mut().enumerate() {
			t.solved = r.points[k].is_some();
			t.place = r.points[k].map_or(Vec3::ZERO, |p| (p * far).as_vec3());
			t.error = r.track_error[k].min(999.0) as f32;
		}
		(t.error, t.solved) = (r.error as f32, true);
		let mut floor = false;
		if a.orient {
			let (m, f) = guess(t, a.tripod);
			m.apply(t);
			floor = f;
		}
		let n = t.tracks.iter().filter(|t| t.solved).count();
		let mut notes = Vec::new();
		if r.error > 1.0 {
			notes.push("an error above one pixel is a lot: look at the worst tracks (track.info with details), take them away (track.clean), and try again; `distortion` helps with wide lenses, `tripod` when the camera only turned");
		}
		if t.cameras.len() < ask.frames {
			notes.push("some frames have no camera: too few tracks are seen in them");
		}
		if !floor && !a.tripod && a.orient {
			notes.push("no floor was found; track.orient takes three tracks that lie on it");
		}
		let mut j = json!({ "error": t.error, "lens": t.lens, "sensor_width": t.sensor_width, "cameras": t.cameras.len(), "frames": ask.frames, "points": n, "left_out": t.tracks.iter().filter(|t| !t.solved).map(|t| t.name.clone()).collect::<Vec<_>>(), "floor": floor });
		if !a.tripod {
			j["begin"] = json!([to_scene(i, first + r.begin.0 as i32), to_scene(i, first + r.begin.1 as i32)]);
		}
		if a.distortion {
			j["distortion"] = json!(t.distortion.to_array());
		}
		if !notes.is_empty() {
			j["notes"] = json!(notes);
		}
		Ok(j)
	})
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Orient {
	/// Name of the film among the images; default: the one that is tracked, or the only one
	clip: String,
	/// Guess everything again: up, floor and size
	auto: bool,
	/// Three or more tracks that lie on the floor
	floor: Vec<String>,
	/// The track that is to be the middle of the scene
	origin: String,
	/// From the origin to this track is the X axis
	x_axis: String,
	/// or the Y axis
	y_axis: String,
	/// Two tracks whose distance is known
	between: Vec<String>,
	/// and that distance, in metres
	distance: f32,
}
fn orient(s: &mut Session, a: Orient) -> Result<Json> {
	let id = film(&s.doc, &a.clip)?;
	change(s, id, |t, _| {
		if !t.solved {
			bail!("the camera of this film is not known yet; track.solve finds it");
		}
		if a.auto {
			let tripod = t.cameras.iter().all(|c| c.matrix.w_axis.distance(t.cameras[0].matrix.w_axis) < 1e-6);
			let (m, floor) = guess(t, tripod);
			m.apply(t);
			return Ok(json!({ "floor": floor }));
		}
		let p = |n: &str| -> Result<DVec3> {
			let i = t.find(n).ok_or_else(|| anyhow!("no track '{n}'"))?;
			if t.tracks[i].solved { Ok(t.tracks[i].place.as_dvec3()) } else { Err(anyhow!("the place of '{n}' is not known; take another track")) }
		};
		let one = |n: &str| if n.is_empty() { Ok(None) } else { p(n).map(Some) };
		let axis = match (one(&a.x_axis)?, one(&a.y_axis)?) {
			(Some(x), _) => Some((x, 0)),
			(_, Some(y)) => Some((y, 1)),
			_ => None,
		};
		let length = match &a.between[..] {
			[] => None,
			[x, y] => Some((p(x)?, p(y)?, if a.distance > 0.0 { a.distance as f64 } else { bail!("`distance` is missing: how far '{x}' and '{y}' are from each other in metres") })),
			_ => bail!("`between` takes two tracks"),
		};
		let k = Known { floor: a.floor.iter().map(|n| p(n)).collect::<Result<_>>()?, origin: one(&a.origin)?, axis, length };
		if k.floor.is_empty() && k.origin.is_none() && k.axis.is_none() && k.length.is_none() {
			bail!("say something about the place: floor, origin, x_axis or y_axis, between and distance; or auto");
		}
		settle(t, &k).map_err(|e| anyhow!("{e}"))?.apply(t);
		Ok(json!({ "camera": t.cameras[0].matrix.w_axis.truncate().to_array() }))
	})
}
pub fn register(r: &mut Registry) {
	r.add::<Solve, _, _>("track.solve", "Solve Camera", "Work out where the camera was in every picture of a film, its lens, and where the tracked points lie in space.", solve).keys(&["clip:Shift+S"]).menu("Track").slow();
	r.add::<Orient, _, _>("track.orient", "Set Orientation", "Say what is floor, middle, direction and size in a solved film. A camera that is in the scene already moves along with track.to_scene.", orient).menu("Track");
}
