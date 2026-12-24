//! Looking at an edit and getting it out: lists, pictures, sound files, films, small copies.
use super::*;
use crate::seq::{Ctx, film, scenes};

#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct List {
	/// Names, * and ? stand for anything; empty = all
	strips: Vec<String>,
	/// All settings of every strip too
	details: bool,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Shot {
	/// A .png file
	path: String,
	/// Default: the current frame
	frame: Option<f64>,
	/// Several frames beside each other in one picture
	frames: Vec<f64>,
	/// Pixels across; 0 = as in the render settings
	width: usize,
	/// Use the small copies of films
	draft: bool,
}
#[derive(Deserialize, JsonSchema)]
#[serde(default)]
struct Mixdown {
	/// A .wav file
	path: String,
	/// First and last frame; default: those of the scene
	from: Option<f64>,
	to: Option<f64>,
	/// Samples per second
	rate: u32,
	/// 16, 24 or 32
	bits: u32,
}
impl Default for Mixdown {
	fn default() -> Self {
		Mixdown { path: String::new(), from: None, to: None, rate: 48000, bits: 24 }
	}
}
#[derive(Deserialize, JsonSchema)]
#[serde(default)]
struct Export {
	/// A .mp4 file
	path: String,
	/// First and last frame; default: those of the scene
	from: Option<f64>,
	to: Option<f64>,
	/// Pixels across; 0 = as in the render settings
	width: usize,
	/// 1 to 100
	quality: u32,
	/// Smaller files at the same quality; not everything plays them
	hevc: bool,
	sound: bool,
	/// Come back when it is done; otherwise render.status and render.stop take the number of the job. Default: wait, but not in the window
	wait: Option<bool>,
}
impl Default for Export {
	fn default() -> Self {
		Export { path: String::new(), from: None, to: None, width: 0, quality: 80, hevc: false, sound: true, wait: None }
	}
}
#[derive(Deserialize, JsonSchema)]
#[serde(default)]
struct Proxies {
	/// Names, * and ? stand for anything; empty = the selected ones
	strips: Vec<String>,
	/// Rows of the small films
	height: usize,
	/// Come back when they are ready; otherwise they are made in the background
	wait: bool,
}
impl Default for Proxies {
	fn default() -> Self {
		Proxies { strips: Vec::new(), height: 360, wait: false }
	}
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Range {
	/// Only the selected strips
	selected: bool,
}
pub(super) fn folder(s: &Session) -> Option<PathBuf> {
	s.path.as_deref().and_then(|p| p.parent()).map(PathBuf::from)
}
fn output(s: &Session, p: &str, end: &str) -> Result<PathBuf> {
	if p.is_empty() {
		bail!("give the path of a .{end} file");
	}
	let mut p = s.abs_path(p);
	if p.extension().is_none() {
		p.set_extension(end);
	}
	if let Some(d) = p.parent().filter(|d| !d.as_os_str().is_empty()) {
		std::fs::create_dir_all(d).map_err(|e| anyhow!("{}: {e}", d.display()))?;
	}
	Ok(p)
}
fn sized(s: &Session, width: usize) -> (usize, usize) {
	let (w, h) = size_of(s.doc.active_scene());
	if width == 0 { (w, h) } else { (width, (width * h).div_ceil(w).max(1)) }
}

pub fn register(r: &mut Registry) {
	r.add::<List, _, _>("strip.list", "List Strips", "The edit as a list: what lies where, from which file, what is missing.", |s, a| {
		let sc = s.doc.active_scene();
		let base = folder(s);
		let mut l: Vec<&Strip> = if a.strips.is_empty() { sc.strips.iter().collect() } else { Which { strips: a.strips.clone() }.find(s)?.into_iter().map(|i| &sc.strips[i]).collect() };
		l.sort_by(|a, b| a.start.total_cmp(&b.start).then(a.channel.cmp(&b.channel)));
		let mut problems: Vec<String> = Vec::new();
		let list: Vec<Json> = l
			.iter()
			.map(|x| {
				let mut j = json!({ "name": x.name, "kind": x.kind, "channel": x.channel, "start": x.start, "end": x.end(), "length": x.length });
				let mut put = |k: &str, v: Json| j[k] = v;
				if !x.meta.is_empty() {
					put("meta", x.meta.clone().into());
				}
				if !x.path.is_empty() {
					put("path", x.path.clone().into());
					let p = place(base.as_deref(), &x.path);
					let there = if x.kind == "images" { true } else { media::file(&p).is_some() };
					if !there {
						problems.push(format!("{}: the file {} is missing", x.name, p.display()));
					}
				}
				if !x.sources.is_empty() {
					put("works_on", json!(x.sources));
				}
				if timed(&x.kind) {
					put("offset", x.offset.into());
					put("source_length", x.source_length.into());
					if x.speed != 1.0 || !x.retime.is_empty() {
						put("speed", if x.retime.is_empty() { x.speed.into() } else { "changing".into() });
					}
				}
				if x.kind == "text" {
					put("text", Set(x).s("text").into());
				}
				for (k, on) in [("mute", x.mute), ("locked", x.locked), ("selected", x.selected)] {
					if on {
						put(k, true.into());
					}
				}
				if !x.modifiers.is_empty() {
					put("modifiers", x.modifiers.iter().map(|m| m.name.as_str()).collect());
				}
				if a.details {
					put("settings", serde_json::to_value(x).unwrap_or_default());
				}
				j
			})
			.collect();
		let c = crate::seq::cut::cut(&s.doc, s.doc.scene);
		Ok(json!({ "strips": list, "active": sc.active_strip, "open_meta": sc.open_meta, "range": c.range(), "scene": [sc.frame_start, sc.frame_end], "fps": sc.fps, "size": size_of(sc), "problems": problems }))
	})
	.no_undo();
	r.add::<Shot, _, _>("strip.picture", "Picture of the Edit", "Save the picture of the edit at a frame, or several beside each other, as a .png file.", |s, a| {
		let p = output(s, &a.path, "png")?;
		let base = folder(s);
		let at = if a.frames.is_empty() { vec![a.frame.unwrap_or(now(s))] } else { a.frames.clone() };
		let (w, h) = sized(s, a.width);
		// in rows, about as wide as high
		let cols = (at.len() as f64).sqrt().ceil().max(1.0) as usize;
		let rows = at.len().div_ceil(cols);
		if w * cols * h * rows > 1 << 28 {
			bail!("that is too large a picture; make 'width' smaller");
		}
		let mut out = vec![0u8; w * cols * h * rows * 4];
		let f = scenes();
		let mut f = |x: &crate::seq::Shot| f(x);
		let mut c = Ctx { draft: a.draft, ..Ctx::new(base.as_deref(), &mut f) };
		for (i, t) in at.iter().enumerate() {
			let v = crate::seq::frame(&s.doc, *t, (w, h), &mut c).rgba8();
			let (x, y) = (i % cols * w, i / cols * h);
			for k in 0..h {
				let o = ((y + k) * w * cols + x) * 4;
				out[o..o + w * 4].copy_from_slice(&v[k * w * 4..][..w * 4]);
			}
		}
		image::save_buffer(&p, &out, (w * cols) as u32, (h * rows) as u32, image::ExtendedColorType::Rgba8).map_err(|e| anyhow!("{}: {e}", p.display()))?;
		Ok(json!({ "path": p, "width": w * cols, "height": h * rows, "problems": c.problems }))
	})
	.no_undo()
	.menu("Sequencer/View");
	r.add::<Mixdown, _, _>("strip.mixdown", "Save Sound", "Save everything that is heard as a .wav file.", |s, a| {
		let p = output(s, &a.path, "wav")?;
		let base = folder(s);
		let sc = s.doc.active_scene();
		let (from, to) = (a.from.unwrap_or(sc.frame_start as f64), a.to.unwrap_or(sc.frame_end as f64) + 1.0);
		if to <= from || !(8000..=192_000).contains(&a.rate) {
			bail!("give a range of frames and a rate from 8000 to 192000");
		}
		let (v, problems) = sound::sound(&s.doc, from..to, a.rate, base.as_deref());
		let peak = v.iter().fold(0.0f32, |m, x| m.max(x.abs()));
		r3d_video::write_wav(&p, a.rate, 2, &v, a.bits)?;
		Ok(json!({ "path": p, "seconds": v.len() as f64 / 2.0 / a.rate as f64, "peak": peak, "problems": problems }))
	})
	.no_undo()
	.menu("Render");
	r.add::<Export, _, _>("strip.export", "Save Film", "Write the edit with its sound to a .mp4 file; render.animation does the same when scene/render/use_sequencer is on.", |s, a| {
		let p = output(s, &a.path, "mp4")?;
		let base = folder(s);
		let sc = s.doc.active_scene();
		let (from, to) = (a.from.unwrap_or(sc.frame_start as f64), a.to.unwrap_or(sc.frame_end as f64));
		if to < from {
			bail!("the last frame lies before the first");
		}
		let (w, h) = sized(s, a.width);
		let o = film::Options { from, to, size: (w, h), quality: a.quality, hevc: a.hevc, sound: a.sound };
		let size = o.even();
		let st = s.ext::<r3d_render::Studio>();
		let wait = a.wait.unwrap_or(!st.window);
		let (doc, to_) = (s.doc.clone(), p.clone());
		let made = std::sync::Arc::new(parking_lot::Mutex::new((0, Vec::new())));
		let tell = made.clone();
		let work = move |on: &mut dyn FnMut(f64) -> bool| -> Result<()> {
			let f = scenes();
			let mut f = |x: &crate::seq::Shot| f(x);
			let mut c = Ctx::new(base.as_deref(), &mut f);
			let n = film::film(&doc, &to_, &o, &mut c, on)?;
			*tell.lock() = (n, c.problems);
			Ok(())
		};
		if !wait {
			let tell = made.clone();
			let j = s.ext::<r3d_render::Studio>().work("Film", move |me| {
				work(&mut |part| {
					me.tell(part as f32);
					!me.stopped()
				})?;
				r3d_render::studio::note(&mut me.progress.lock().problems, &tell.lock().1);
				Ok(())
			})?;
			return Ok(json!({ "job": j.id, "path": p, "width": size.0, "height": size.1 }));
		}
		work(&mut |_| true)?;
		let (n, problems) = std::mem::take(&mut *made.lock());
		Ok(json!({ "path": p, "frames": n, "width": size.0, "height": size.1, "problems": problems }))
	})
	.no_undo()
	.poll(has_strips);
	r.add::<Proxies, _, _>("strip.make_proxies", "Make Small Copies", "Small copies of large films, so that the preview runs smoothly. The finished film is always made from the originals.", |s, a| {
		let l = Which { strips: a.strips }.find(s)?;
		let base = folder(s);
		let sc = s.doc.active_scene();
		let mut p: Vec<PathBuf> = l.iter().map(|i| &sc.strips[*i]).filter(|x| x.kind == "movie").map(|x| place(base.as_deref(), &x.path)).filter(|p| media::proxy(p).is_none()).collect();
		p.sort();
		p.dedup();
		let h = a.height.clamp(90, 2160);
		if a.wait {
			for p in &p {
				media::make_proxy(p, h, &|_| true)?;
			}
		} else {
			media::make_later(p.clone(), h);
		}
		Ok(json!({ "films": p.len(), "folder": media::cache_folder() }))
	})
	.no_undo()
	.menu("Sequencer/Strip")
	.poll(has_strips);
	r.add::<Range, _, _>("strip.scene_range", "Scene Range from Strips", "Let the scene begin and end with the edit.", |s, a| {
		let sc = s.doc.active_scene_mut();
		let l: Vec<&Strip> = sc.strips.iter().filter(|x| if a.selected { x.selected } else { x.meta.is_empty() }).collect();
		if l.is_empty() {
			bail!("no strip is selected");
		}
		let from = l.iter().map(|x| x.start).fold(f64::INFINITY, f64::min).floor() as i32;
		let to = l.iter().map(|x| x.end()).fold(f64::NEG_INFINITY, f64::max).ceil() as i32 - 1;
		(sc.frame_start, sc.frame_end) = (from, to.max(from));
		Ok(json!({ "from": from, "to": sc.frame_end }))
	})
	.menu("Sequencer/View")
	.poll(has_strips);
}
