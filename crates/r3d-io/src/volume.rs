//! Volume objects from VDB files and back: single files go into the document, sequences are read frame by frame.
use crate::{common, vdb};
use anyhow::{Context, Result, bail, ensure};
use glam::Mat4;
use parking_lot::Mutex;
use r3d_core::{DataRef, Document, Grid, Id, Object, SequenceMode, Volume};
use r3d_eval::{Evaluator, Options};
use r3d_geom::Geometry;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

struct Kept {
	path: PathBuf,
	when: Option<SystemTime>,
	made: (Volume, Arc<Vec<String>>),
}
/// The grids of a file as a volume, and what is to be said about them.
pub fn made(b: &[u8]) -> Result<(Volume, Arc<Vec<String>>)> {
	let (layers, mut notes) = vdb::read(b, vdb::MOST)?;
	let grids = layers.into_iter().map(|l| {
		notes.push(format!("grid '{}': {} x {} x {} cells of {}, {}", l.name, l.grid.dims.x, l.grid.dims.y, l.grid.dims.z, if l.grid.channels == 3 { "vectors" } else { "numbers" }, l.class));
		(l.name, l.grid)
	});
	Ok((Volume { grids: grids.collect(), ..Default::default() }, Arc::new(notes)))
}
/// The same from a file on disk. The files read last are remembered.
pub fn load(p: &Path) -> Result<(Volume, Arc<Vec<String>>)> {
	static LAST: Mutex<Vec<Kept>> = Mutex::new(Vec::new());
	const MOST: usize = 1 << 30;
	let when = std::fs::metadata(p).with_context(|| format!("cannot read {}", p.display()))?.modified().ok();
	{
		let mut l = LAST.lock();
		if let Some(i) = l.iter().position(|k| k.path == p && k.when == when) {
			let k = l.remove(i);
			let made = k.made.clone();
			l.push(k);
			return Ok(made);
		}
	}
	let made = made(&std::fs::read(p)?).with_context(|| p.display().to_string())?;
	let mut l = LAST.lock();
	l.push(Kept { path: p.into(), when, made: made.clone() });
	let size = |l: &[Kept]| l.iter().flat_map(|k| k.made.0.grids.values()).map(|g| g.data.len() * 4).sum::<usize>();
	while l.len() > 1 && size(&l) > MOST {
		l.remove(0);
	}
	Ok(made)
}

/// The number of the file a frame of the scene shows.
fn number(v: &Volume, frame: f64) -> Option<i64> {
	let (i, n) = (frame.floor() as i64 - v.frame_start as i64, v.frame_duration as i64);
	let i = match v.sequence_mode {
		_ if n <= 0 || (0..n).contains(&i) => i,
		SequenceMode::Clip => return None,
		SequenceMode::Extend => i.clamp(0, n - 1),
		SequenceMode::Repeat => i.rem_euclid(n),
		SequenceMode::PingPong => {
			let k = i.rem_euclid((2 * n - 2).max(1));
			k.min(2 * n - 2 - k)
		}
	};
	Some(i + 1 + v.frame_offset as i64)
}
/// The name with the number in place of its last run of #.
fn numbered(path: &str, n: i64) -> String {
	let Some(e) = path.rfind('#') else { return path.into() };
	let a = path[..e].rfind(|c| c != '#').map_or(0, |i| i + path[i..].chars().next().map_or(1, char::len_utf8));
	format!("{}{n:0w$}{}", &path[..a], &path[e + 1..], w = e + 1 - a + (n < 0) as usize)
}
/// The name of one file of a sequence with # in place of its number.
pub fn hashed(p: &Path) -> String {
	let s = p.display().to_string();
	let e = s.rfind('.').unwrap_or(s.len());
	let a = s[..e].trim_end_matches(|c: char| c.is_ascii_digit()).len();
	format!("{}{}{}", &s[..a], "#".repeat(e - a), &s[e..])
}
/// For `r3d_eval::register_converter_at`: volumes that only name a file.
pub fn convert(doc: &Document, r: DataRef, o: &Options) -> Option<Geometry> {
	let v = doc.volumes.get(r.id()?)?;
	if !v.grids.is_empty() || v.path.is_empty() {
		return None;
	}
	let file = if v.path.contains('#') { number(v, o.time).map(|n| numbered(&v.path, n)) } else { Some(v.path.clone()) };
	let grids = file.map(|f| match load(Path::new(&f)) {
		Ok(l) => l.0.grids,
		Err(e) => {
			// told once, not for every frame that is drawn
			static TOLD: Mutex<Vec<String>> = Mutex::new(Vec::new());
			let (t, mut l) = (format!("volume '{}': {e:#}", v.name), TOLD.lock());
			if !l.contains(&t) {
				log::warn!("{t}");
				l.push(t);
			}
			Default::default()
		}
	});
	Some(Geometry { volume: Some(Volume { grids: grids.unwrap_or_default(), ..v.clone() }), ..Default::default() })
}

/// Files with the same name but another number: name with #, first and last number of the row that `p` is in.
fn row(p: &Path) -> Option<(String, i64, i64)> {
	let name = p.file_name()?.to_string_lossy().into_owned();
	let (a, b) = match name.rfind('#') {
		Some(e) => (name[..e].trim_end_matches('#').len(), e + 1),
		None => {
			let e = name.rfind('.').unwrap_or(name.len());
			(name[..e].trim_end_matches(|c: char| c.is_ascii_digit()).len(), e)
		}
	};
	if a == b {
		return None;
	}
	let mut l: Vec<i64> = std::fs::read_dir(p.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."))).ok()?.flatten().filter_map(|f| {
		let f = f.file_name().to_string_lossy().into_owned();
		let n = f.strip_prefix(&name[..a])?.strip_suffix(&name[b..])?;
		// numbers have the same width, or are longer than that because they are large
		(n.bytes().all(|c| c.is_ascii_digit()) && (n.len() == b - a || n.len() > b - a && !n.starts_with('0'))).then(|| n.parse().ok()).flatten()
	}).collect();
	l.sort_unstable();
	let (mut lo, mut hi) = (*l.first()?, *l.last()?);
	if let Ok(n) = name[a..b].parse::<i64>() {
		let i = l.iter().position(|k| *k == n)?;
		lo = n - (0..=i).rev().zip(0..).take_while(|(j, k)| l[*j] == n - k).count() as i64 + 1;
		hi = n + l[i..].iter().zip(0..).take_while(|(m, k)| **m == n + k).count() as i64 - 1;
	}
	let whole = p.with_file_name(format!("{}{}{}", &name[..a], "#".repeat(b - a), &name[b..]));
	Some((whole.to_string_lossy().into_owned(), lo, hi))
}
pub fn import(doc: &mut Document, p: &Path, sequence: &str, basis: Mat4) -> Result<(Id<Object>, Vec<String>)> {
	let hash = p.to_string_lossy().contains('#');
	let many = match sequence {
		"" | "yes" => row(p).filter(|r| hash || sequence == "yes" || r.2 > r.1),
		"no" if !hash => None,
		"no" => bail!("a name with # is a sequence"),
		o => bail!("sequence: yes, no or empty, not {o}"),
	};
	ensure!(many.is_some() || !hash, "there is no file like {}", p.display());
	let (mut v, notes) = match &many {
		Some((path, a, b)) => {
			let (_, notes) = load(Path::new(&numbered(path, *a)))?;
			let n = (b - a + 1) as i32;
			let v = Volume { name: common::stem(p).trim_end_matches(|c: char| c == '#' || c.is_ascii_digit()).trim_end_matches(['_', '.', '-', ' ']).into(), path: path.clone(), frame_duration: n, frame_offset: *a as i32 - 1, ..Default::default() };
			let mut l = vec![format!("sequence of {n} files, {} to {}, shown from frame 1; it is read from {path} while it plays", numbered("#", *a), numbered("#", *b))];
			l.extend(notes.iter().cloned());
			(v, l)
		}
		None => {
			let (v, n) = load(p)?;
			(Volume { name: common::stem(p), ..v }, n.to_vec())
		}
	};
	if v.name.is_empty() {
		v.name = "Volume".into();
	}
	let name = v.name.clone();
	let id = doc.add(v);
	let mut o = Object::new(&name, Some(id.into()));
	let (s, q, t) = basis.to_scale_rotation_translation();
	(o.scale, o.location) = (s, t);
	o.rotation_euler = crate::blend::euler(q);
	Ok((doc.spawn(o, None), notes))
}

/// Volumes that are seen, as one file or as one file per frame.
pub fn export(doc: &Document, p: &Path, selected: bool, back: Mat4, set: &vdb::Settings) -> Result<serde_json::Value> {
	let sc = doc.active_scene();
	let name = p.to_string_lossy().into_owned();
	let frames: Vec<f64> = if name.contains('#') { (sc.frame_start..=sc.frame_end).step_by(sc.frame_step.max(1) as usize).map(|f| f as f64).collect() } else { vec![sc.frame] };
	let e = Evaluator::new();
	let (mut bytes, mut names) = (0, Vec::new());
	for f in &frames {
		let s = e.scene(doc, &Options { time: *f, render: true, aspect: 1.0, camera: Id::NONE });
		let mut l: Vec<(String, Grid)> = Vec::new();
		for i in &s.instances {
			let Some(v) = &i.volume else { continue };
			if selected && !doc.objects.get(i.root).is_some_and(|o| o.selected) {
				continue;
			}
			let own = doc.objects.get(i.object).map(|o| o.name.clone()).unwrap_or_default();
			for (n, g) in v.grids.iter().filter(|g| g.1.dims.min_element() > 0) {
				let n = std::iter::once(n.clone()).chain((1..).map(|k| if k == 1 { format!("{own}_{n}") } else { format!("{own}_{n}_{k}") })).find(|n| l.iter().all(|x| x.0 != *n)).unwrap();
				l.push((n, Grid { transform: back * i.matrix * g.transform, ..g.clone() }));
			}
		}
		ensure!(!l.is_empty() || frames.len() > 1, "{}", if selected { "no volume is selected" } else { "there is no volume in the scene" });
		if l.is_empty() {
			continue;
		}
		let b = vdb::write(&l.iter().map(|(n, g)| (n.as_str(), g)).collect::<Vec<_>>(), set)?;
		bytes += b.len();
		common::write(Path::new(&numbered(&name, *f as i64)), &b)?;
		l.into_iter().for_each(|(n, _)| if !names.contains(&n) { names.push(n) });
	}
	Ok(json!({ "path": p, "files": frames.len(), "bytes": bytes, "grids": names }))
}
