//! track.*: points in films, the camera that took them, and what becomes of it in the scene. Frames are those of the
//! scene everywhere; places are shares of the picture from its lower left corner.
use crate::clip::Clip;
use crate::work::{Wish, auto, detect, follow, to_pixel, to_share};
use anyhow::{Context, Result, anyhow, bail};
use glam::Vec2;
use r3d_core::commands::wild;
use r3d_core::reflect::seg;
use r3d_core::{progress, Camera, Document, Id, Image, ImageSource, Registry, Session, Track, TrackMarker, TrackMatch, TrackModel, Tracking};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value as Json, json};
use std::collections::HashSet;

mod place;
mod solving;
mod steady;

pub use solving::{glass, seen};

#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Which {
	/// Name of the film among the images; default: the one that is tracked, or the only one
	clip: String,
	/// Names of tracks, * and ? stand for anything; empty = the selected ones, or all when none is selected
	tracks: Vec<String>,
}
/// Films and numbered pictures of the project.
fn is_film(i: &Image) -> bool {
	matches!(i.source, ImageSource::Movie | ImageSource::Sequence)
}
/// The film that is meant.
pub fn film(d: &Document, name: &str) -> Result<Id<Image>> {
	if !name.is_empty() {
		let id = d.find::<Image>(name).ok_or_else(|| anyhow!("no image '{name}'; open the film with image.open"))?;
		return if is_film(d.get(id).unwrap()) { Ok(id) } else { Err(anyhow!("'{name}' is a single picture and no film")) };
	}
	let l: Vec<Id<Image>> = d.images.iter().filter(|i| is_film(i.1)).map(|i| i.0).collect();
	let tracked: Vec<Id<Image>> = l.iter().copied().filter(|i| !d.get(*i).unwrap().tracking.is_empty()).collect();
	let behind = || d.get(d.active_scene().camera)?.data_id::<Camera>().and_then(|c| d.get(c)).map(|c| c.background_image).filter(|i| l.contains(i));
	match (&l[..], &tracked[..]) {
		([], _) => bail!("there is no film in the project; open one with image.open"),
		([one], _) | (_, [one]) => Ok(*one),
		_ => behind().with_context(|| format!("say which film with `clip`: {}", l.iter().map(|i| d.get(*i).unwrap().name.as_str()).collect::<Vec<_>>().join(", "))),
	}
}
/// Pictures of a film count from 1, whatever frame of the scene shows them.
fn to_film(i: &Image, frame: f64) -> i32 {
	(frame + 0.5).floor() as i32 - i.frame_start + 1
}
fn to_scene(i: &Image, n: i32) -> i32 {
	i.frame_start + n - 1
}
fn now(s: &Session, id: Id<Image>, frame: Option<f64>) -> i32 {
	to_film(s.doc.get(id).unwrap(), frame.unwrap_or(s.doc.active_scene().frame))
}
fn size(i: &Image) -> Vec2 {
	Vec2::new(i.width.max(1) as f32, i.height.max(1) as f32)
}
impl Which {
	fn film(&self, s: &Session) -> Result<Id<Image>> {
		film(&s.doc, &self.clip)
	}
	/// Places in the list.
	fn find(&self, t: &Tracking) -> Result<Vec<usize>> {
		let l = &t.tracks;
		if self.tracks.is_empty() {
			let v: Vec<usize> = (0..l.len()).filter(|i| l[*i].selected && !l[*i].hide).collect();
			return Ok(if v.is_empty() { (0..l.len()).collect() } else { v });
		}
		let mut v = Vec::new();
		for n in &self.tracks {
			let k = v.len();
			v.extend((0..l.len()).filter(|i| wild(n, &l[*i].name)));
			if v.len() == k {
				bail!("no track '{n}'");
			}
		}
		v.sort_unstable();
		v.dedup();
		Ok(v)
	}
}
/// Work on the tracks of a film; they are only written back when everything went well.
fn change<T>(s: &mut Session, id: Id<Image>, f: impl FnOnce(&mut Tracking, &Image) -> Result<T>) -> Result<T> {
	let i = s.doc.get(id).context("the film is gone")?;
	let mut t = i.tracking.clone();
	let r = f(&mut t, i)?;
	s.doc.get_mut(id).unwrap().tracking = t;
	Ok(r)
}
fn names(t: &Tracking, l: &[usize]) -> Vec<String> {
	l.iter().map(|i| t.tracks[*i].name.clone()).collect()
}
/// Put tracks into the list under names nobody has yet.
fn take_in(t: &mut Tracking, name: &str, l: Vec<Track>) -> Vec<String> {
	let mut taken: HashSet<String> = t.tracks.iter().map(|t| t.name.clone()).collect();
	let mut k = 0;
	let mut out = Vec::new();
	for mut n in l {
		n.name = loop {
			let c = if k == 0 { name.to_string() } else { format!("{name}.{k:03}") };
			k += 1;
			if taken.insert(c.clone()) {
				break c;
			}
		};
		out.push(n.name.clone());
		t.tracks.push(n);
	}
	out
}

/// How new tracks are set.
#[derive(Deserialize, JsonSchema)]
#[serde(default)]
struct Kind {
	/// Edge of the square round a point that is compared, in pixels
	pattern: f32,
	/// How far a point may move from one picture to the next, in pixels
	search: f32,
	/// What a point may do: location, location_rotation, location_scale, location_rotation_scale, affine
	model: String,
	/// What it is compared with: start = how it looked where it was set, so it cannot drift; previous = the picture before
	compare: String,
	/// It stops when it looks less alike than this, 0 to 1
	least: f32,
}
impl Default for Kind {
	fn default() -> Self {
		let t = Track::default();
		Kind { pattern: t.pattern, search: t.search, model: t.model.as_str().into(), compare: t.compare.as_str().into(), least: t.least }
	}
}
impl Kind {
	fn track(&self) -> Result<Track> {
		let model = TrackModel::from_name(&self.model).ok_or_else(|| anyhow!("'{}' is not one of location, location_rotation, location_scale, location_rotation_scale, affine", self.model))?;
		let compare = TrackMatch::from_name(&self.compare).ok_or_else(|| anyhow!("'{}' is not one of start, previous", self.compare))?;
		Ok(Track { pattern: self.pattern.clamp(5.0, 201.0), search: self.search.clamp(5.0, 1001.0), model, compare, least: self.least.clamp(0.0, 1.0), ..Default::default() })
	}
}
#[derive(Deserialize, JsonSchema)]
#[serde(default)]
struct Detect {
	/// Name of the film among the images; default: the one that is tracked, or the only one
	clip: String,
	/// Frame to look in; default: the present one
	frame: Option<f64>,
	/// How many points at most
	count: usize,
	/// Smallest distance between two points in pixels; 0 = so that they fill the picture
	apart: f32,
	/// How weak a point may be against the strongest one, 0 to 1; less finds more
	threshold: f32,
	/// Pixels at the edge that stay free
	margin: usize,
	/// Only in this part of the picture: left, bottom, right, top, as shares
	area: Option<[f32; 4]>,
	#[serde(flatten)]
	kind: Kind,
}
impl Default for Detect {
	fn default() -> Self {
		Detect { clip: String::new(), frame: None, count: 80, apart: 0.0, threshold: 0.005, margin: 16, area: None, kind: Kind::default() }
	}
}
#[derive(Deserialize, JsonSchema)]
#[serde(default)]
struct Add {
	/// Name of the film among the images; default: the one that is tracked, or the only one
	clip: String,
	/// Name of the track
	name: String,
	/// Place in the picture, as shares from its lower left corner
	at: [f32; 2],
	/// Frame the place is meant for; default: the present one
	frame: Option<f64>,
	/// Take the nearest corner within the pattern instead of the exact place
	snap: bool,
	#[serde(flatten)]
	kind: Kind,
}
impl Default for Add {
	fn default() -> Self {
		Add { clip: String::new(), name: "Track".into(), at: [0.5; 2], frame: None, snap: false, kind: Kind::default() }
	}
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Mark {
	#[serde(flatten)]
	which: Which,
	/// Frame; default: the present one
	frame: Option<f64>,
	/// Where the point of one track is, as shares from the lower left corner
	at: Option<[f32; 2]>,
	/// Move the markers by this much instead, as shares
	offset: Option<[f32; 2]>,
	/// The point cannot be seen in this frame
	off: bool,
	/// Take the marker of this frame away
	remove: bool,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Set {
	#[serde(flatten)]
	which: Which,
	/// Settings by name: pattern, search, model, compare, least, weight, color, locked, hide, name
	values: serde_json::Map<String, Json>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Follow {
	#[serde(flatten)]
	which: Which,
	/// Frame to begin at, where the points must be; default: the present one
	from: Option<f64>,
	/// Last frame; default: the end of the film, or its beginning when `backwards`
	to: Option<f64>,
	/// Towards the beginning of the film
	backwards: bool,
	/// Move the playhead to where it ended
	go: bool,
}
#[derive(Deserialize, JsonSchema)]
#[serde(default)]
struct Clean {
	/// Name of the film among the images; default: the one that is tracked, or the only one
	clip: String,
	/// Tracks whose mean error is larger than this, in pixels; 0 = does not matter
	error: f32,
	/// Tracks that are seen in fewer pictures than this
	shorter: usize,
	/// Only say which ones they are
	dry_run: bool,
}
impl Default for Clean {
	fn default() -> Self {
		Clean { clip: String::new(), error: 0.0, shorter: 5, dry_run: false }
	}
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Clear {
	#[serde(flatten)]
	which: Which,
	/// after | before | all: which markers go, seen from the frame. One marker always stays
	side: String,
	/// Default: the present one
	frame: Option<f64>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Select {
	#[serde(flatten)]
	which: Which,
	/// set | add | remove | none | all
	mode: String,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Info {
	/// Name of the film among the images; default: the one that is tracked, or the only one
	clip: String,
	/// Every track with its frames and its error
	details: bool,
}
#[derive(Deserialize, JsonSchema)]
#[serde(default)]
struct Auto {
	/// Name of the film among the images; default: the one that is tracked, or the only one
	clip: String,
	/// How many points are followed at a time
	count: usize,
	/// First and last frame; default: the whole film
	from: Option<f64>,
	to: Option<f64>,
	/// Keep the tracks that are there
	keep: bool,
	/// Work the camera out at once
	solve: bool,
	/// Focal length in millimetres, when it is known; otherwise it is found
	lens: Option<f32>,
	/// Width of the sensor in millimetres
	sensor_width: Option<f32>,
	/// The lens bends straight lines: find out how much
	distortion: bool,
	/// The camera only turns and does not move from its place
	tripod: bool,
	#[serde(flatten)]
	kind: Kind,
}
impl Default for Auto {
	fn default() -> Self {
		Auto { clip: String::new(), count: 120, from: None, to: None, keep: false, solve: true, lens: None, sensor_width: None, distortion: false, tripod: false, kind: Kind { least: 0.85, ..Default::default() } }
	}
}

fn detect_cmd(s: &mut Session, a: Detect) -> Result<Json> {
	let id = film(&s.doc, &a.clip)?;
	let frame = now(s, id, a.frame);
	let clip = Clip::of(&s.doc, s.doc.get(id).unwrap())?;
	if !(1..=clip.count).contains(&frame) {
		bail!("the film shows nothing at this frame; it lasts from {} to {}", to_scene(s.doc.get(id).unwrap(), 1), to_scene(s.doc.get(id).unwrap(), clip.count));
	}
	let like = a.kind.track()?;
	let wish = Wish { count: a.count.clamp(1, 5000), apart: a.apart, least: a.threshold.clamp(1e-5, 1.0), margin: a.margin, like: like.clone() };
	let new = change(s, id, |t, i| {
		let z = size(i);
		let taken: Vec<Vec2> = t.tracks.iter().filter_map(|t| Some(to_pixel(t.at(frame)?.at, z))).collect();
		let mut l = Vec::new();
		clip.each(&[frame], &mut |_, p| {
			let more = if a.area.is_some() { 5000 } else { wish.count };
			l = detect(&p, &wish, more, &taken);
			Ok(true)
		})?;
		if let Some([x0, y0, x1, y1]) = a.area {
			l.retain(|p| { let q = to_share(*p, z); q.x >= x0 && q.x <= x1 && q.y >= y0 && q.y <= y1 });
			l.truncate(wish.count);
		}
		t.tracks.iter_mut().for_each(|t| t.selected = false);
		let l = l.into_iter().map(|p| { let mut n = Track { selected: true, ..like.clone() }; n.set(TrackMarker::new(frame, to_share(p, z))); n }).collect();
		Ok(take_in(t, "Track", l))
	})?;
	Ok(json!({ "tracks": new.len(), "names": new }))
}
fn add_cmd(s: &mut Session, a: Add) -> Result<Json> {
	let id = film(&s.doc, &a.clip)?;
	let frame = now(s, id, a.frame);
	let mut like = a.kind.track()?;
	let mut at = Vec2::from(a.at);
	if at.min_element() < 0.0 || at.max_element() > 1.0 {
		bail!("[{}, {}] is outside the picture; places are shares from 0 to 1", at.x, at.y);
	}
	if a.snap {
		let i = s.doc.get(id).unwrap();
		let clip = Clip::of(&s.doc, i)?;
		let z = size(i);
		let p = to_pixel(at, z);
		clip.each(&[frame.clamp(1, clip.count)], &mut |_, l| {
			let near = crate::gray::corners(&l.0[0], 6, 3.0, 1e-5, 20_000, &[]).into_iter().filter(|c| c.0.distance(p) < like.pattern).max_by(|a, b| a.1.total_cmp(&b.1));
			if let Some(c) = near {
				at = to_share(c.0, z);
			}
			Ok(true)
		})?;
	}
	like.selected = true;
	like.set(TrackMarker::new(frame, at));
	change(s, id, |t, _| {
		t.tracks.iter_mut().for_each(|t| t.selected = false);
		let n = take_in(t, if a.name.is_empty() { "Track" } else { &a.name }, vec![like]).remove(0);
		t.active = n.clone();
		Ok(json!({ "track": n, "at": at.to_array() }))
	})
}
fn mark_cmd(s: &mut Session, a: Mark) -> Result<Json> {
	let id = a.which.film(s)?;
	let frame = now(s, id, a.frame);
	change(s, id, |t, _| {
		let l = a.which.find(t)?;
		if a.which.tracks.is_empty() && !t.tracks.iter().any(|t| t.selected) {
			bail!("no track is selected; give names in `tracks`");
		}
		if a.at.is_some() && l.len() != 1 {
			bail!("`at` is the place of one point and {} tracks are meant; `offset` moves several", l.len());
		}
		let by = a.offset.map_or(Vec2::ZERO, Vec2::from);
		let mut out = Vec::new();
		for i in &l {
			let t = &mut t.tracks[*i];
			if a.remove {
				if t.markers.iter().all(|m| m.frame == frame) {
					bail!("it is the only marker of '{}'; take the track away with track.delete", t.name);
				}
				t.markers.retain(|m| m.frame != frame);
				continue;
			}
			// what is there, or what is nearest in time
			let near = t.markers.iter().min_by_key(|m| (m.frame - frame).abs()).copied().unwrap_or_else(|| TrackMarker::new(frame, Vec2::splat(0.5)));
			let at = a.at.map_or(near.at, Vec2::from) + by;
			t.set(TrackMarker { frame, at, off: a.off, key: !a.off, ..near });
			out.push(json!({ "track": t.name, "at": at.to_array(), "off": a.off }));
		}
		Ok(json!({ "tracks": names(t, &l), "markers": out }))
	})
}
fn set_cmd(s: &mut Session, a: Set) -> Result<Json> {
	let id = a.which.film(s)?;
	let i = s.doc.get(id).unwrap();
	let (film, l) = (i.name.clone(), names(&i.tracking, &a.which.find(&i.tracking)?));
	if a.values.is_empty() {
		bail!("`values` is empty; {{\"pattern\": 31}} for example");
	}
	if a.values.contains_key("name") && l.len() != 1 {
		bail!("a name is for one track and {} are meant", l.len());
	}
	for n in &l {
		// the name last: it is part of the path
		for (k, v) in a.values.iter().filter(|x| x.0 != "name").chain(a.values.iter().filter(|x| x.0 == "name")) {
			s.doc.set_json(&format!("images/{}/tracking/tracks/{}/{k}", seg(&film), seg(n)), v)?;
		}
	}
	Ok(json!({ "tracks": l }))
}
fn follow_cmd(s: &mut Session, a: Follow) -> Result<Json> {
	let id = a.which.film(s)?;
	let clip = Clip::of(&s.doc, s.doc.get(id).unwrap())?;
	let from = now(s, id, a.from);
	let to = a.to.map_or(if a.backwards { 1 } else { clip.count }, |t| now(s, id, Some(t)));
	let way = if to >= from { 1 } else { -1 };
	let r = change(s, id, |t, film| {
		let l: Vec<usize> = a.which.find(t)?.into_iter().filter(|i| !t.tracks[*i].locked && t.tracks[*i].at(from).is_some()).collect();
		let n = follow(&clip, &mut t.tracks, &l, from, to, &mut progress::tell)?;
		let last = |n: i32| from + n * way;
		let lost: Vec<Json> = l.iter().zip(&n).filter(|x| last(*x.1) != to.clamp(1, clip.count)).map(|(i, n)| json!({ "track": t.tracks[*i].name, "last": to_scene(film, last(*n)) })).collect();
		Ok((l.len(), last(n.iter().copied().max().unwrap_or(0)), lost))
	})?;
	let end = to_scene(s.doc.get(id).unwrap(), r.1);
	if a.go {
		s.go_to_frame(end as f64);
	}
	Ok(json!({ "tracks": r.0, "to": end, "ended_early": r.2 }))
}
fn clean_cmd(s: &mut Session, a: Clean) -> Result<Json> {
	let id = film(&s.doc, &a.clip)?;
	let bad = |t: &Track| (a.error > 0.0 && t.solved && t.error > a.error) || t.span().is_none_or(|s| s.2 < a.shorter);
	let l: Vec<String> = s.doc.get(id).unwrap().tracking.tracks.iter().filter(|t| !t.locked && bad(t)).map(|t| t.name.clone()).collect();
	if !a.dry_run && !l.is_empty() {
		s.doc.get_mut(id).unwrap().tracking.tracks.retain(|t| t.locked || !bad(t));
	}
	Ok(json!({ "tracks": l, "left": s.doc.get(id).unwrap().tracking.tracks.len() }))
}
fn info(d: &Document, id: Id<Image>, details: bool) -> Json {
	let i = d.get(id).unwrap();
	let t = &i.tracking;
	let mut j = json!({
		"clip": i.name, "width": i.width, "height": i.height, "from": to_scene(i, 1), "to": to_scene(i, i.frame_count), "tracks": t.tracks.len(), "selected": t.tracks.iter().filter(|t| t.selected).count(),
		"solved": t.solved, "lens": t.lens, "sensor_width": t.sensor_width,
	});
	if t.solved {
		j["error"] = json!(t.error);
		j["cameras"] = json!(t.cameras.len());
		j["points"] = json!(t.tracks.iter().filter(|t| t.solved).count());
		if let Some(w) = t.cameras.iter().max_by(|a, b| a.error.total_cmp(&b.error)) {
			j["worst_frame"] = json!({ "frame": to_scene(i, w.frame), "error": w.error });
		}
	}
	if details {
		j["list"] = t.tracks.iter().map(|t| {
			let (a, b, n) = t.span().unwrap_or_default();
			let mut j = json!({ "name": t.name, "from": to_scene(i, a), "to": to_scene(i, b), "pictures": n, "selected": t.selected });
			if t.solved {
				j["error"] = json!(t.error);
				j["place"] = json!(t.place.to_array());
			}
			j
		}).collect();
	}
	j
}
fn auto_cmd(s: &mut Session, a: Auto) -> Result<Json> {
	let id = film(&s.doc, &a.clip)?;
	let clip = Clip::of(&s.doc, s.doc.get(id).unwrap())?;
	let (from, to) = (a.from.map_or(1, |f| now(s, id, Some(f))).max(1), a.to.map_or(clip.count, |f| now(s, id, Some(f))).min(clip.count));
	if to - from < 2 {
		bail!("the film has {} pictures; there must be at least three between `from` and `to`", clip.count);
	}
	let wish = Wish { count: a.count.clamp(8, 5000), apart: 0.0, least: 0.002, margin: 12, like: a.kind.track()? };
	let mut on = true;
	let mut l = auto(&clip, from, to, &wish, &mut |x| { on = progress::tell(x * if a.solve { 0.7 } else { 1.0 }); on })?;
	if !on {
		bail!("stopped");
	}
	// what was seen only for a moment tells nothing
	let short = ((to - from) / 4).clamp(3, 8) as usize;
	l.retain(|t| t.markers.len() >= short);
	let n = change(s, id, |t, _| {
		if !a.keep {
			t.tracks = Default::default();
		}
		t.tracks.iter_mut().for_each(|t| t.selected = false);
		Ok(take_in(t, "Auto", l).len())
	})?;
	let mut out = json!({ "tracks": n });
	if a.solve {
		let r = solving::solve(s, solving::Solve { clip: a.clip, lens: a.lens, sensor_width: a.sensor_width, distortion: a.distortion, tripod: a.tripod, ..Default::default() })?;
		out["solution"] = r;
	}
	Ok(out)
}

pub fn register(r: &mut Registry) {
	let any = |s: &Session| if s.doc.images.iter().any(|i| is_film(i.1)) { Ok(()) } else { Err("there is no film in the project; open one with image.open".to_string()) };
	r.add::<Auto, _, _>("track.auto", "Track Everything", "Find points in a film, follow them from beginning to end, and work out the camera that took it. track.to_scene then brings the camera into the scene.", auto_cmd).menu("Track").poll(any).slow();
	r.add::<Detect, _, _>("track.detect", "Detect Features", "Find points in one picture of a film that are easy to follow.", detect_cmd).menu("Track").poll(any);
	r.add::<Add, _, _>("track.add", "Add Track", "Put a point on something in a film, to follow it.", add_cmd).menu("Track").poll(any);
	r.add::<Mark, _, _>("track.marker", "Set Marker", "Say where a tracked point is in one frame, or that it cannot be seen there. What is followed after it is compared with this place.", mark_cmd).menu("Track").poll(any);
	r.add::<Set, _, _>("track.set", "Set Up Tracks", "Change settings of several tracks at once: the size of their squares, what they may do, lock or hide them.", set_cmd).poll(any);
	r.add::<Follow, _, _>("track.follow", "Follow", "Follow points through the pictures of a film from the present frame on.", follow_cmd).keys(&["clip:Ctrl+T"]).menu("Track").poll(any).slow();
	r.add::<Clean, _, _>("track.clean", "Clean Tracks", "Take away tracks that are too short or that do not fit the camera.", clean_cmd).menu("Track").poll(any);
	r.add::<Clear, _, _>("track.clear", "Clear Path", "Take away the markers of tracks before or after a frame.", |s, a| {
		let id = a.which.film(s)?;
		let f = now(s, id, a.frame);
		if !["after", "before", "all", ""].contains(&a.side.as_str()) {
			bail!("'{}' is not one of after, before, all", a.side);
		}
		change(s, id, |t, _| {
			let l = a.which.find(t)?;
			let mut n = 0;
			for i in &l {
				let t = &mut t.tracks[*i];
				let stay = t.markers.iter().min_by_key(|m| ((m.frame - f).abs(), !m.key)).map(|m| m.frame);
				let k = t.markers.len();
				t.markers.retain(|m| Some(m.frame) == stay || match a.side.as_str() { "before" => m.frame >= f, "all" => false, _ => m.frame <= f });
				n += k - t.markers.len();
			}
			Ok(json!({ "tracks": names(t, &l), "markers": n }))
		})
	})
	.menu("Track")
	.poll(any);
	r.add::<Which, _, _>("track.delete", "Delete Tracks", "Take tracks out of a film.", |s, a| {
		let id = a.film(s)?;
		change(s, id, |t, _| {
			if a.tracks.is_empty() && !t.tracks.iter().any(|t| t.selected) {
				bail!("no track is selected; give names in `tracks`, [\"*\"] for all");
			}
			let l = a.find(t)?;
			let n = names(t, &l);
			let mut k = 0;
			t.tracks.retain(|_| { k += 1; !l.contains(&(k - 1)) });
			Ok(json!({ "deleted": n }))
		})
	})
	.keys(&["clip:X", "clip:Del"])
	.menu("Track")
	.poll(any);
	r.add::<Which, _, _>("track.join", "Join Tracks", "Make one track of several that show the same point at different times.", |s, a| {
		let id = a.film(s)?;
		change(s, id, |t, _| {
			let l = a.find(t)?;
			if l.len() < 2 {
				bail!("two tracks or more are needed");
			}
			let mut one = t.tracks[l[0]].clone();
			for i in &l[1..] {
				for m in t.tracks[*i].markers.iter() {
					let m = match one.at(m.frame) {
						// both know something: the mean
						Some(o) if !m.off => TrackMarker { at: (o.at + m.at) * 0.5, ..*o },
						Some(o) => *o,
						None => *m,
					};
					one.set(m);
				}
			}
			let n = one.name.clone();
			t.tracks[l[0]] = one;
			let mut k = 0;
			t.tracks.retain(|_| { k += 1; !l[1..].contains(&(k - 1)) });
			Ok(json!({ "track": n }))
		})
	})
	.keys(&["clip:Ctrl+J"])
	.menu("Track")
	.poll(any);
	r.add::<Select, _, _>("track.select", "Select Tracks", "Choose tracks of a film.", |s, a| {
		let id = a.which.film(s)?;
		change(s, id, |t, _| {
			let l = if a.which.tracks.is_empty() { if a.mode == "all" { (0..t.tracks.len()).collect() } else { Vec::new() } } else { a.which.find(t)? };
			for (i, t) in t.tracks.iter_mut().enumerate() {
				let on = l.binary_search(&i).is_ok();
				t.selected = match a.mode.as_str() {
					"" | "set" | "all" => on,
					"add" => t.selected || on,
					"remove" => t.selected && !on,
					"none" => false,
					m => bail!("'{m}' is not one of set, add, remove, none, all"),
				};
			}
			if let [one] = l[..] {
				t.active = t.tracks[one].name.clone();
			}
			Ok(json!({ "selected": t.tracks.iter().filter(|t| t.selected).map(|t| t.name.clone()).collect::<Vec<_>>() }))
		})
	})
	.poll(any);
	r.add::<Info, _, _>("track.info", "Tracking Info", "What is known about a film: tracks, camera, errors.", |s, a| {
		let id = film(&s.doc, &a.clip)?;
		Ok(info(&s.doc, id, a.details))
	})
	.no_undo()
	.poll(any);
	solving::register(r);
	place::register(r);
	steady::register(r);
}
