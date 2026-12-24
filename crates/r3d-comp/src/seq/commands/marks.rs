//! Edits that follow something: markers, beats, speech, subtitles.
use super::*;
use crate::seq::time::Timing;
use crate::seq::{listen, sound_path};
use r3d_core::{Interp, Keyframe, Marker};

#[derive(Deserialize, JsonSchema)]
#[serde(default)]
struct Beats {
	/// The music; default: the active strip
	strip: String,
	/// A marker on every so manyth beat
	every: usize,
	/// Leave out so many beats at the beginning
	skip: usize,
	/// Beginning of the names of the markers
	name: String,
	/// Remove markers with such names first
	replace: bool,
}
impl Default for Beats {
	fn default() -> Self {
		Beats { strip: String::new(), every: 1, skip: 0, name: "beat".into(), replace: true }
	}
}
#[derive(Deserialize, JsonSchema)]
#[serde(default)]
struct ToMarkers {
	#[serde(flatten)]
	which: Which,
	/// Markers to use, * and ? stand for anything
	markers: String,
	/// Frame of the first cut; default: the first marker
	from: Option<f64>,
	/// Nothing is put after this frame
	to: Option<f64>,
	/// Begin again with the first strip when markers are left, with the next part of its film
	again: bool,
	/// Strips that are too short: slow lets them play slower, hold lets their last picture stay, gap leaves a hole
	short: Short,
}
#[derive(Clone, Copy, Deserialize, JsonSchema, Default, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Short {
	#[default]
	Slow,
	Hold,
	Gap,
}
impl Default for ToMarkers {
	fn default() -> Self {
		ToMarkers { which: Which::default(), markers: "*".into(), from: None, to: None, again: false, short: Short::Slow }
	}
}
#[derive(Deserialize, JsonSchema)]
#[serde(default)]
struct Duck {
	#[serde(flatten)]
	which: Which,
	/// Strips it makes room for: speech
	under: Vec<String>,
	/// How much quieter, in decibels
	by: f64,
	/// Frames in which it gets quieter and louder again
	fade: f64,
}
impl Default for Duck {
	fn default() -> Self {
		Duck { which: Which::default(), under: Vec::new(), by: 12.0, fade: 12.0 }
	}
}
#[derive(Deserialize, JsonSchema)]
#[serde(default)]
struct Loud {
	#[serde(flatten)]
	which: Which,
	/// Loudness they get, in LUFS: -14 is usual on the web, -23 on television, -30 for music under speech
	target: f64,
	/// Only measure
	measure: bool,
}
impl Default for Loud {
	fn default() -> Self {
		Loud { which: Which::default(), target: -14.0, measure: false }
	}
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Subtitles {
	/// A .srt file
	path: String,
	/// Frame its time 0 lies at; default: the first frame of the scene
	frame: Option<f64>,
	/// Channel; default: above everything
	channel: Option<i32>,
	/// Settings of the text, see defs.list {kind: strip}
	params: Settings,
}
/// Number, times and text of every subtitle.
fn read_srt(t: &str) -> Vec<(f64, f64, String)> {
	let time = |s: &str| -> Option<f64> { s.trim().replace(',', ".").split(':').try_fold(0.0, |a, p| Some(a * 60.0 + p.trim().parse::<f64>().ok()?)) };
	let t = t.trim_start_matches('\u{feff}').replace("\r\n", "\n");
	let mut out = Vec::new();
	for part in t.split("\n\n") {
		let mut l = part.trim().lines();
		let Some((a, b)) = l.by_ref().find_map(|x| x.split_once("-->")) else { continue };
		let (Some(a), Some(b)) = (time(a), time(b.split_whitespace().next().unwrap_or(""))) else { continue };
		// marks such as <i> are left out
		let mut inside = false;
		let text: String = l.collect::<Vec<_>>().join("\n").chars().filter(|c| { let keep = !inside && *c != '<'; inside = (inside || *c == '<') && *c != '>'; keep && *c != '>' }).collect();
		if b > a && !text.trim().is_empty() {
			out.push((a, b, text.trim().to_string()));
		}
	}
	out
}

pub fn register(r: &mut Registry) {
	r.add::<Beats, _, _>("strip.mark_beats", "Markers on Beats", "Find the beats of music and put markers there, to cut on them with strip.to_markers.", |s, a| {
		let sc = s.doc.active_scene();
		let name = if a.strip.is_empty() { &sc.active_strip } else { &a.strip };
		let q = sc.strips.iter().find(|x| x.name == *name).ok_or_else(|| anyhow!("there is no strip '{name}'"))?;
		if q.kind != "sound" {
			bail!("{name} is not a sound");
		}
		let t = Timing::new(q);
		let v = t.even().filter(|v| *v > 0.0).ok_or_else(|| anyhow!("{name} changes its speed; beats are found in sounds that run evenly"))?;
		let track = sound::track(&sound_path(&s.doc, q, s.path.as_deref().and_then(|p| p.parent()))?)?;
		let (l, bpm) = listen::beats(&track, q.offset / sc.fps..(q.offset + q.length * v) / sc.fps);
		if l.is_empty() {
			bail!("there are no beats in {name}");
		}
		let frames: Vec<f64> = l.iter().skip(a.skip).step_by(a.every.max(1)).map(|b| (q.start + (b * sc.fps - q.offset) / v).round()).filter(|f| *f >= q.start && *f < q.end()).collect();
		let sc = s.doc.active_scene_mut();
		if a.replace {
			sc.markers.retain(|m| m.name.strip_prefix(&a.name).is_none_or(|r| !r.chars().all(|c| c.is_ascii_digit() || c == ' ')));
		}
		for (i, f) in frames.iter().enumerate() {
			sc.markers.push(Marker { name: format!("{} {}", a.name, i + 1), frame: *f, ..Default::default() });
		}
		sc.markers.sort_by(|a, b| a.frame.total_cmp(&b.frame));
		Ok(json!({ "beats_per_minute": (bpm * v * 10.0).round() / 10.0, "markers": frames.len(), "frames": frames }))
	})
	.menu("Marker")
	.poll(has_strips);
	r.add::<ToMarkers, _, _>("strip.to_markers", "Cut to Markers", "Put strips one after the other, each from one marker to the next. Their sounds come along.", |s, a| {
		let sc = s.doc.active_scene();
		let mut at: Vec<f64> = sc.markers.iter().filter(|m| wild(&a.markers, &m.name)).map(|m| m.frame).collect();
		at.extend(a.from);
		at.sort_by(f64::total_cmp);
		at.dedup_by(|x, y| (*x - *y).abs() < 1.0);
		at.retain(|f| a.from.is_none_or(|g| *f >= g) && a.to.is_none_or(|g| *f <= g));
		if at.len() < 2 {
			bail!("there are fewer than two markers{}; set some with marker.add or strip.mark_beats", if a.markers == "*" { String::new() } else { format!(" called '{}'", a.markers) });
		}
		let (mut b, l) = a.which.open(s)?;
		let mut l: Vec<usize> = l.into_iter().filter(|i| seen(&b.list[*i])).collect();
		if l.is_empty() {
			bail!("select the films and pictures that are to be cut");
		}
		if a.which.strips.len() == l.len() {
			// in the order they were named
			l.sort_by_key(|i| a.which.strips.iter().position(|n| *n == b.list[*i].name));
		}
		let own = l.len();
		let free = at.len() - 1;
		while a.again && l.len() < free {
			let i = l[l.len() - own];
			let q = &b.list[i];
			let group: Vec<usize> = (0..b.list.len()).filter(|j| *j == i || q.link != 0 && b.list[*j].link == q.link).collect();
			let n = b.copy(&group, 0.0);
			let Some(j) = group.iter().position(|j| *j == i).and_then(|k| n[k]) else { break };
			l.push(j);
		}
		let left = l.len().saturating_sub(free);
		l.truncate(free);
		let channel = b.list[l[0]].channel;
		let mut used: std::collections::HashMap<String, f64> = Default::default();
		let mut names = Vec::new();
		for (k, i) in l.iter().enumerate() {
			let (from, to) = (at[k], at[k + 1]);
			let want = to - from;
			let link = b.list[*i].link;
			let group: Vec<usize> = (0..b.list.len()).filter(|j| j == i || link != 0 && b.list[*j].link == link).collect();
			let key = b.list[*i].path.clone();
			for j in group {
				let q = &mut b.list[j];
				if k >= own && q.source_length > 0.0 && q.retime.is_empty() && q.speed > 0.0 {
					// go on where the film was left
					let o = used.get(&key).copied().unwrap_or(q.offset);
					q.offset = if o + want * q.speed <= q.source_length { o } else { q.source_first };
				}
				let have = if q.source_length > 0.0 { (crate::seq::edit::reach(q).1 + 1e-6).floor().max(1.0) } else { f64::INFINITY };
				let mut n = want;
				if have < want {
					match a.short {
						Short::Slow if q.retime.is_empty() => q.speed *= have / want,
						Short::Gap => n = have,
						_ => {}
					}
				}
				q.length = n;
				(q.fade_in, q.fade_out) = (q.fade_in.min(n), q.fade_out.min(n));
				let start = q.start;
				if j == *i {
					used.insert(key.clone(), q.offset + n * q.speed);
				}
				b.shift(j, from - start);
			}
			b.list[*i].channel = channel;
			names.push(b.list[*i].name.clone());
		}
		// sounds under their pictures, wherever there is room
		for i in 0..b.list.len() {
			let q = &b.list[i];
			if q.kind == "sound" && q.link != 0 && l.iter().any(|j| b.list[*j].link == q.link) {
				let c = b.free(&q.meta, q.start, q.end(), q.channel, &[i]);
				b.list[i].channel = c;
			}
		}
		b.room(&l, Overlap::Channel);
		b.select(&l);
		b.finish(&mut s.doc);
		Ok(json!({ "strips": names, "left_over": left, "from": at[0], "to": at[l.len()] }))
	})
	.menu("Sequencer/Strip")
	.poll(has_strips);
	r.add::<Duck, _, _>("strip.duck", "Lower Music Under Speech", "Make sounds quieter with keys on their volume while other strips play.", |s, a| {
		let l = a.which.find(s)?;
		let u = Which { strips: a.under.clone() };
		if a.under.is_empty() {
			bail!("name the strips the music makes room for in 'under'");
		}
		let u = u.find(s)?;
		let sc = s.doc.active_scene();
		let mut spans: Vec<(f64, f64)> = u.iter().map(|i| (sc.strips[*i].start, sc.strips[*i].end())).collect();
		spans.sort_by(|x, y| x.0.total_cmp(&y.0));
		let fade = a.fade.max(1.0);
		let mut one: Vec<(f64, f64)> = Vec::new();
		for (p, q) in spans {
			match one.last_mut() {
				// no rising and falling in short pauses
				Some(o) if p - o.1 < fade * 2.0 + 1.0 => o.1 = o.1.max(q),
				_ => one.push((p, q)),
			}
		}
		let list: Vec<(String, f64, f64, f64)> = l.iter().map(|i| &sc.strips[*i]).filter(|x| x.kind == "sound" && !u.iter().any(|j| sc.strips[*j].name == x.name)).map(|x| (x.name.clone(), x.volume as f64, x.start, x.end())).collect();
		if list.is_empty() {
			bail!("select the music; it must not be among 'under'");
		}
		let id = s.doc.scene;
		let mut names = Vec::new();
		for (n, v, from, to) in list {
			let low = v * 10f64.powf(-a.by / 20.0);
			let mut k: Vec<Keyframe> = vec![Keyframe::with(from, if one.iter().any(|o| o.0 <= from && o.1 > from) { low } else { v }, Interp::Linear)];
			for (p, q) in one.iter().filter(|o| o.1 > from && o.0 < to) {
				k.extend([(p - fade, v), (*p, low), (*q, low), (q + fade, v)].iter().filter(|x| x.0 > from && x.0 < to).map(|x| Keyframe::with(x.0, x.1, Interp::Linear)));
			}
			r3d_2d::keys::put(&mut s.doc, id, &format!("strips/{}/volume", r3d_core::reflect::seg(&n)), k);
			names.push(n);
		}
		Ok(Done { strips: names })
	})
	.menu("Sequencer/Strip")
	.poll(has_strips);
	r.add::<Loud, _, _>("strip.normalize", "Normalize Loudness", "Measure how loud sounds are to the ear (ITU-R BS.1770) and set their volume.", |s, a| {
		let l = a.which.find(s)?;
		let mut out = Vec::new();
		for i in l {
			let q = s.doc.active_scene().strips[i].clone();
			if q.kind != "sound" {
				continue;
			}
			let fps = s.doc.active_scene().fps;
			let t = sound::track(&sound_path(&s.doc, &q, s.path.as_deref().and_then(|p| p.parent()))?)?;
			let (x, y) = (Timing::new(&q).at(0.0) / fps, Timing::new(&q).at(q.length) / fps);
			let (mut at, end) = ((x.min(y) * t.rate as f64) as i64, (x.max(y) * t.rate as f64) as i64);
			let was = listen::loudness(t.rate, &mut |v| { t.read(at, v, true); at += v.len() as i64; at <= end });
			let Some(was) = was else { continue };
			let volume = if a.measure { q.volume } else { 10f64.powf((a.target - was) / 20.0) as f32 };
			if !a.measure {
				s.doc.active_scene_mut().strips[i].volume = volume;
			}
			out.push(json!({ "strip": q.name, "loudness": (was * 10.0).round() / 10.0, "volume": volume }));
		}
		if out.is_empty() {
			bail!("select sounds that are not silent and last at least half a second");
		}
		Ok(json!({ "sounds": out }))
	})
	.menu("Sequencer/Strip")
	.poll(has_strips);
	r.add::<Subtitles, _, _>("strip.add_subtitles", "Subtitles", "A text strip for every line of a .srt file.", |s, a| {
		let p = place(s.path.as_deref().and_then(|p| p.parent()), &a.path);
		let raw = std::fs::read(&p).map_err(|e| anyhow!("{}: {e}", p.display()))?;
		let l = read_srt(&String::from_utf8_lossy(&raw));
		if l.is_empty() {
			bail!("there are no subtitles in {}", p.display());
		}
		let mut set = given(&s.doc, DefKind::Strip, "text", &a.params)?;
		let sc = s.doc.active_scene();
		let (from, fps, meta) = (a.frame.unwrap_or(sc.frame_start as f64), sc.fps, sc.open_meta.clone());
		let high = sc.render.height as f64 * sc.render.scale as f64 / 100.0;
		for (k, v) in [("size", Value::Float((high * 0.045).round())), ("location", r3d_core::glam::Vec2::new(0.5, 0.06).into()), ("anchor", "bottom".into()), ("outline", Value::Float((high * 0.003).max(1.0).round())), ("wrap", 0.8.into())] {
			set.entry(k.into()).or_insert(v);
		}
		let mut b = Board::new(&s.doc);
		let end = l.iter().map(|x| x.1).fold(0.0, f64::max) * fps + from;
		let channel = a.channel.map(|c| c.max(1)).unwrap_or_else(|| b.list.iter().filter(|x| x.meta == meta && x.start < end && x.end() > from).map(|x| x.channel).max().unwrap_or(0) + 1);
		let mut n = Vec::new();
		for (x, y, t) in l {
			let mut q = set.clone();
			q.insert("text".into(), t.as_str().into());
			let start = (from + x * fps).round();
			let name = t.lines().next().unwrap_or("").chars().take(24).collect::<String>();
			n.push(b.add(Strip { name, kind: "text".into(), meta: meta.clone(), channel, start, length: ((from + y * fps).round() - start).max(1.0), params: q, ..Default::default() }));
		}
		b.select(&n);
		let d = done(&b, &n);
		b.finish(&mut s.doc);
		Ok(json!({ "strips": d.strips.len(), "channel": channel }))
	})
	.menu("Sequencer/Add");
}
fn seen(q: &Strip) -> bool {
	q.kind != "sound" && q.sources.is_empty() && q.kind != "adjustment"
}
#[cfg(test)]
mod tests {
	#[test]
	fn reads_subtitles() {
		let l = super::read_srt("\u{feff}1\r\n00:00:01,500 --> 00:00:03,000 X1:40\r\nHello <i>there</i>\r\nyou\r\n\r\n2\r\n01:00:00,000 --> 01:00:01,000\r\nBye\r\n");
		assert_eq!(l, vec![(1.5, 3.0, "Hello there\nyou".to_string()), (3600.0, 3601.0, "Bye".to_string())]);
	}
}
