//! Putting films, pictures, sounds, titles, scenes and effects into the edit.
use super::*;
use r3d_core::StripFit;

/// Where new strips go.
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Spot {
	/// First frame; default: the current frame
	frame: Option<f64>,
	/// Channel, counted from 1 at the bottom; default: the lowest free one
	channel: Option<i32>,
	/// What happens when something is there already
	overlap: Option<Overlap>,
	/// Keep the selection instead of selecting only what is new
	keep_selection: bool,
}
impl Spot {
	fn row(&self) -> Option<i32> {
		self.channel.map(|c| c.max(1))
	}
}
#[derive(Deserialize, JsonSchema)]
#[serde(default)]
struct Files {
	/// Films, pictures and sounds, in this order. Numbered pictures: name_####.png
	paths: Vec<String>,
	#[serde(flatten)]
	spot: Spot,
	/// One after the other; otherwise all begin at the same frame on channels of their own
	in_a_row: bool,
	/// Frames a still picture lasts
	length: f64,
	/// Bring the sound of films along
	sound: bool,
	/// How pictures of another size are put into the frame: fit, fill, stretch, original
	fit: String,
	/// When these are the first strips: give the scene the size and the pictures per second of the first film
	match_scene: bool,
}
impl Default for Files {
	fn default() -> Self {
		Files { paths: Vec::new(), spot: Spot::default(), in_a_row: true, length: 100.0, sound: true, fit: "fit".into(), match_scene: false }
	}
}
#[derive(Deserialize, JsonSchema)]
#[serde(default)]
struct File {
	/// The file; //name is next to the project
	path: String,
	/// Name of the strip; default: that of the file
	name: String,
	#[serde(flatten)]
	spot: Spot,
	/// Frames it lasts; 0 = all of it, or 100 for a still picture
	length: f64,
	/// Frames of the file to leave out at its beginning
	skip: f64,
	/// Bring the sound of a film along
	sound: bool,
	/// How a picture of another size is put into the frame: fit, fill, stretch, original
	fit: String,
	/// When this is the first strip: give the scene the size and the pictures per second of the film, or the size of the picture
	match_scene: bool,
}
impl Default for File {
	fn default() -> Self {
		File { path: String::new(), name: String::new(), spot: Spot::default(), length: 0.0, skip: 0.0, sound: true, fit: "fit".into(), match_scene: false }
	}
}
#[derive(Deserialize, JsonSchema)]
#[serde(default)]
struct Made {
	/// text, color, adjustment, scene, drawing, multicam, or an effect: cross, gamma_cross, wipe, dip, push, zoom, alpha_over, alpha_under, add, subtract, multiply, blend, glow, blur, transform, speed
	kind: String,
	/// Name of the strip; default: that of its kind
	name: String,
	#[serde(flatten)]
	spot: Spot,
	/// Frames it lasts; 0 = 100, all of a scene, or what the strips of an effect have in common
	length: f64,
	/// For titles: what is written
	text: String,
	/// For scene strips: name of the scene. For drawing strips: name of the drawing
	source: String,
	/// For scene strips: another camera than that of the scene
	camera: String,
	/// For effects: the strips it works on, first to second; default: the selected ones
	strips: Vec<String>,
	/// Settings of the kind, see defs.list {kind: strip}
	params: Settings,
}
impl Default for Made {
	fn default() -> Self {
		Made { kind: "text".into(), name: String::new(), spot: Spot::default(), length: 0.0, text: String::new(), source: String::new(), camera: String::new(), strips: Vec::new(), params: Settings::new() }
	}
}
#[derive(Deserialize, JsonSchema)]
#[serde(default)]
struct Join {
	#[serde(flatten)]
	which: Which,
	/// cross, gamma_cross, wipe, dip, push, zoom
	kind: String,
	/// Frames it lasts
	length: f64,
	/// Fade the sounds into each other as well
	sound: bool,
	/// Settings of the transition, see defs.list {kind: strip}
	params: Settings,
}
impl Default for Join {
	fn default() -> Self {
		Join { which: Which::default(), kind: "cross".into(), length: 12.0, sound: true, params: Settings::new() }
	}
}
fn fit(n: &str) -> Result<StripFit> {
	StripFit::from_name(n).ok_or_else(|| anyhow!("'{n}' is not one of fit, fill, stretch, original"))
}
/// The first picture of name_####.png, and how many there are.
fn numbered(p: &std::path::Path) -> Result<(i64, i64)> {
	let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
	let (a, b) = (name.find('#').unwrap_or(0), name.rfind('#').unwrap_or(0) + 1);
	let (pre, post) = (&name[..a], &name[b..]);
	let dir = p.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(std::path::Path::new("."));
	let mut l: Vec<i64> = std::fs::read_dir(dir)
		.map_err(|e| anyhow!("{}: {e}", dir.display()))?
		.flatten()
		.filter_map(|e| e.file_name().to_str()?.strip_prefix(pre)?.strip_suffix(post)?.parse().ok())
		.collect();
	l.sort_unstable();
	match (l.first(), l.last()) {
		(Some(a), Some(b)) => Ok((*a, b - a + 1)),
		_ => bail!("there is no picture {}", p.display()),
	}
}
struct Bring {
	at: f64,
	channel: i32,
	length: f64,
	skip: f64,
	sound: bool,
	fit: StripFit,
	matching: bool,
	/// pictures without sound lie one channel higher, beside films that have some
	up: bool,
}
/// Strips for a file, linked when it has pictures and sound.
fn bring(s: &mut Session, b: &mut Board, path: &str, name: &str, o: &Bring) -> Result<Vec<usize>> {
	if path.is_empty() {
		bail!("give the path of a film, a picture or a sound");
	}
	let p = place(s.path.as_deref().and_then(|p| p.parent()), path);
	let first = b.list.is_empty();
	let row = path.contains('#');
	let info = if row { media::Info::default() } else { media::info(&p)? };
	let size = if row && o.matching { media::info(&crate::seq::numbered(&p, numbered(&p)?.0))? } else { info.clone() };
	if o.matching && first && size.width > 0 {
		let sc = s.doc.active_scene_mut();
		if info.fps > 0.0 {
			sc.fps = info.fps;
		}
		let info = size;
		(sc.render.width, sc.render.height, sc.render.scale) = (info.width as i32, info.height as i32, 100);
	}
	let sc = s.doc.active_scene();
	let fps = sc.fps;
	let stem = p.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
	let name = if name.is_empty() { stem.trim_end_matches(['#', '_', '.', '-', ' ']) } else { name };
	let high = o.channel + o.up as i32;
	let base = Strip { name: name.into(), path: path.into(), meta: sc.open_meta.clone(), start: o.at, channel: o.channel, offset: o.skip, fit: o.fit, ..Default::default() };
	let all = |n: f64| -> Result<f64> {
		let rest = (n - o.skip + 1e-3).floor();
		if rest < 1.0 {
			bail!("{} has only {n:.0} frames", p.display());
		}
		Ok(if o.length > 0.0 { o.length.min(rest) } else { rest })
	};
	let mut out = Vec::new();
	if row {
		let (a, n) = numbered(&p)?;
		let mut q = Strip { kind: "images".into(), source_length: n as f64, length: all(n as f64)?, channel: high, ..base };
		q.params.insert("first".into(), a.into());
		out.push(b.add(q));
		return Ok(out);
	}
	// times in files are rounded; frames of the timeline are not
	let exact = |f: f64| (f * 1000.0).round() / 1000.0;
	let long = exact(info.duration * fps);
	if media::is_still(&p) {
		out.push(b.add(Strip { kind: "image".into(), length: if o.length > 0.0 { o.length } else { 100.0 }, offset: 0.0, channel: high, ..base }));
		return Ok(out);
	}
	// both on one row of channels that is free for both
	let length = all(long)?;
	let film = info.fps > 0.0;
	let heard = info.sound.is_some() && (o.sound || !film);
	let link = if film && heard { b.list.iter().map(|s| s.link).max().unwrap_or(0) + 1 } else { 0 };
	if heard {
		let name = if film { format!("{name} Sound") } else { name.to_string() };
		out.push(b.add(Strip { kind: "sound".into(), name, source_length: exact(info.heard * fps), length, link, ..base.clone() }));
	}
	if film {
		let above = out.first().map_or(high, |i| b.list[*i].channel + 1);
		out.insert(0, b.add(Strip { kind: "movie".into(), source_length: long, length, link, channel: above, ..base }));
	}
	Ok(out)
}
/// Finish adding: free places, selection, the active strip.
fn put(s: &mut Session, mut b: Board, l: Vec<usize>, spot: &Spot) -> Done {
	if let Some(how) = spot.overlap.filter(|o| *o != Overlap::Channel) {
		if let Some(c) = spot.row() {
			// on the channel that was asked for, others give way
			let low = l.iter().map(|i| b.list[*i].channel).min().unwrap_or(c);
			l.iter().for_each(|i| b.list[*i].channel += c - low);
		}
		let names: Vec<String> = l.iter().map(|i| b.list[*i].name.clone()).collect();
		b.room(&l, how);
		let l: Vec<usize> = names.iter().filter_map(|n| b.find(n)).collect();
		return close(s, b, l, spot);
	}
	close(s, b, l, spot)
}
fn close(s: &mut Session, mut b: Board, l: Vec<usize>, spot: &Spot) -> Done {
	if !spot.keep_selection {
		b.select(&[]);
	}
	l.iter().for_each(|i| b.list[*i].selected = true);
	let d = done(&b, &l);
	b.finish(&mut s.doc);
	if let Some(n) = d.strips.first() {
		s.doc.active_scene_mut().active_strip.clone_from(n);
	}
	d
}
fn made(s: &mut Session, a: Made) -> Result<Done> {
	let kind = a.kind.as_str();
	let d = known(DefKind::Strip, kind)?;
	let mut p = given(&s.doc, DefKind::Strip, kind, &a.params)?;
	if let Some(n) = inputs(kind) {
		let which = Which { strips: a.strips.clone() };
		let (mut b, mut l) = which.open(s)?;
		l.retain(|i| b.list[*i].kind != "sound" && b.list[*i].kind != "adjustment");
		// in the order they were named
		if !a.strips.is_empty() {
			l.sort_by_key(|i| a.strips.iter().position(|n| wild(n, &b.list[*i].name)));
		}
		check(kind, l.len())?;
		let (from, to) = l.iter().map(|i| &b.list[*i]).fold((f64::NEG_INFINITY, f64::INFINITY), |r, s| (r.0.max(s.start), r.1.min(s.end())));
		let i = if n == 2 && to - from < 1.0 {
			if !transition(kind) {
				bail!("{} and {} have no frame in common, so {kind} has nothing to work on", b.list[l[0]].name, b.list[l[1]].name);
			}
			over_cut(&mut b, l[0], l[1], kind, if a.length > 0.0 { a.length } else { 12.0 }, p)?
		} else {
			let top = l.iter().map(|i| b.list[*i].channel).max().unwrap_or(1) + 1;
			let start = a.spot.frame.unwrap_or(from).max(from);
			let length = if a.length > 0.0 { a.length.min(to - start) } else { to - start };
			if length < 1.0 {
				bail!("the effect would have no frame; its strips have frames {from} to {to} in common");
			}
			let names = l.iter().map(|i| b.list[*i].name.clone()).collect();
			let meta = b.list[l[0]].meta.clone();
			b.add(Strip { name: d.label.clone(), kind: kind.into(), sources: names, meta, start, length, channel: a.spot.row().unwrap_or(top).max(top), params: p, ..Default::default() })
		};
		if !a.name.is_empty() {
			let n = b.name(&a.name);
			b.list[i].name = n;
		}
		return Ok(close(s, b, vec![i], &a.spot));
	}
	if matches!(kind, "movie" | "image" | "images" | "sound") {
		bail!("{kind} strips come from files: strip.add_files {{paths}}");
	}
	if kind == "meta" {
		bail!("select strips and use strip.meta_make");
	}
	let mut b = Board::new(&s.doc);
	let sc = s.doc.active_scene();
	let start = whole(a.spot.frame.unwrap_or(sc.frame));
	let mut q = Strip { name: d.label.clone(), kind: kind.into(), meta: sc.open_meta.clone(), start, length: if a.length > 0.0 { a.length } else { 100.0 }, channel: a.spot.row().unwrap_or(1), ..Default::default() };
	match kind {
		"scene" => {
			let id = match a.source.as_str() {
				"" => s.doc.scenes.iter().map(|x| x.0).find(|i| *i != s.doc.scene).ok_or_else(|| anyhow!("there is no other scene; make one with scene.add, or name one in 'source'"))?,
				n => s.doc.scenes.find(n).ok_or_else(|| anyhow!("there is no scene '{n}'"))?,
			};
			let x = s.doc.get(id).unwrap();
			let all = ((x.frame_end - x.frame_start + 1) as f64 / x.fps * sc.fps).round().max(1.0);
			(q.name, q.scene, q.source_length) = (x.name.clone(), id, all);
			q.length = if a.length > 0.0 { a.length.min(all) } else { all };
			if !a.camera.is_empty() {
				q.camera = s.object(&a.camera)?;
			}
			if id == s.doc.scene && p.get("input").and_then(Value::as_str) == Some("sequencer") {
				bail!("a scene cannot show its own edit");
			}
		}
		"drawing" => {
			let id = match a.source.as_str() {
				"" => s.doc.drawings.iter().map(|x| x.0).next(),
				n => s.doc.drawings.find(n).or_else(|| s.doc.objects.find(n).and_then(|o| s.doc.get(o)).and_then(|o| o.data_id::<r3d_core::Drawing>())),
			};
			q.drawing = id.ok_or_else(|| anyhow!("there is no drawing{}", if a.source.is_empty() { "".into() } else { format!(" '{}'", a.source) }))?;
			q.name.clone_from(&s.doc.get(q.drawing).unwrap().name);
		}
		"text" => {
			if !a.text.is_empty() {
				p.insert("text".into(), a.text.replace("\\n", "\n").into());
			}
			let t = p.get("text").and_then(Value::as_str).unwrap_or("Text").lines().next().unwrap_or("").chars().take(24).collect::<String>();
			q.name = if t.trim().is_empty() { "Text".into() } else { t.trim().into() };
			q.channel = a.spot.row().unwrap_or_else(|| above(&b, &q));
		}
		"adjustment" | "multicam" => q.channel = a.spot.row().unwrap_or_else(|| above(&b, &q)),
		_ => {}
	}
	if !a.name.is_empty() {
		q.name.clone_from(&a.name);
	}
	q.params = p;
	let i = b.add(q);
	Ok(put(s, b, vec![i], &a.spot))
}
/// The channel over everything that shows meanwhile.
fn above(b: &Board, q: &Strip) -> i32 {
	b.list.iter().filter(|s| s.meta == q.meta && s.start < q.end() && q.start < s.end()).map(|s| s.channel).max().unwrap_or(0) + 1
}
/// A transition in the middle of the place where one strip follows the other.
fn over_cut(b: &mut Board, i: usize, j: usize, kind: &str, length: f64, params: PropMap) -> Result<usize> {
	let (i, j) = if b.list[i].start <= b.list[j].start { (i, j) } else { (j, i) };
	let (x, y) = (&b.list[i], &b.list[j]);
	let label = known(DefKind::Strip, kind)?.label.clone();
	let base = Strip { name: label, kind: kind.into(), sources: vec![x.name.clone(), y.name.clone()], meta: x.meta.clone(), channel: x.channel.max(y.channel) + 1, params, ..Default::default() };
	if y.start < x.end() - SAME {
		let q = Strip { start: y.start, length: x.end().min(y.end()) - y.start, ..base };
		return Ok(b.add(q));
	}
	if y.start - x.end() > 0.5 {
		bail!("there is a gap between {} and {}; close it with strip.close_gaps", x.name, y.name);
	}
	let n = length.min(2.0 * x.length).min(2.0 * y.length).max(1.0).round();
	let q = Strip { start: y.start - (n * 0.5).floor(), length: n, ..base };
	Ok(b.add(q))
}
/// Strips that follow each other on one channel, or overlap in time.
fn pairs(b: &Board, l: &[usize], ok: impl Fn(&Strip) -> bool) -> Vec<(usize, usize)> {
	let mut l: Vec<usize> = l.iter().copied().filter(|i| ok(&b.list[*i])).collect();
	l.sort_by(|i, j| b.list[*i].start.total_cmp(&b.list[*j].start));
	let mut out = Vec::new();
	for (k, i) in l.iter().enumerate() {
		let x = &b.list[*i];
		// the next one that begins where this one ends, or before
		if let Some(j) = l[k + 1..].iter().find(|j| { let y = &b.list[**j]; y.start <= x.end() + 0.5 && y.end() > x.end() && y.start > x.start }) {
			out.push((*i, *j));
		}
	}
	out
}
/// Two sounds run into each other over some frames, equally loud all the way.
pub fn blend_sounds(b: &mut Board, i: usize, j: usize, length: f64) -> bool {
	let (x, y) = (&b.list[i], &b.list[j]);
	let mut over = x.end() - y.start;
	if over < 1.0 {
		let half = (length * 0.5).floor();
		let cut = y.start;
		b.trim(i, false, cut + length - half, false);
		b.trim(j, true, cut - half, false);
		over = b.list[i].end() - b.list[j].start;
	}
	if over < 1.0 {
		return false;
	}
	b.list[i].fade_out = over;
	b.list[j].fade_in = over;
	for k in [i, j] {
		b.list[k].fade_curve = r3d_core::FadeCurve::ConstantPower;
	}
	if b.list[i].channel == b.list[j].channel {
		let y = &b.list[j];
		let c = b.free(&y.meta, y.start, y.end(), y.channel, &[j]);
		b.list[j].channel = c;
	}
	true
}

pub fn register(r: &mut Registry) {
	r.add::<Files, _, _>("strip.add_files", "Add Files", "Put films, pictures, numbered pictures and sounds into the edit, one after the other. Films bring their sound along, linked to them.", |s, a| {
		if a.paths.is_empty() {
			bail!("give files in 'paths'");
		}
		let mut b = Board::new(&s.doc);
		let mut at = whole(a.spot.frame.unwrap_or(now(s)));
		let mut l = Vec::new();
		let folder = s.path.as_deref().and_then(|p| p.parent()).map(std::path::Path::to_path_buf);
		let up = a.in_a_row && a.sound && a.paths.iter().any(|p| media::info(&place(folder.as_deref(), p)).is_ok_and(|i| i.fps > 0.0 && i.sound.is_some()));
		for p in &a.paths {
			let still = media::is_still(std::path::Path::new(p)) && !p.contains('#');
			let o = Bring { at, channel: a.spot.row().unwrap_or(1), length: if still { a.length } else { 0.0 }, skip: 0.0, sound: a.sound, fit: fit(&a.fit)?, matching: a.match_scene, up };
			let n = bring(s, &mut b, p, "", &o)?;
			if a.in_a_row {
				at = b.list[n[0]].end();
			}
			l.extend(n);
		}
		Ok(put(s, b, l, &a.spot))
	})
	.menu("Sequencer/Add");
	let one = |s: &mut Session, a: File, ok: fn(&str) -> bool, what: &str| -> Result<Done> {
		let mut b = Board::new(&s.doc);
		let o = Bring { at: whole(a.spot.frame.unwrap_or(now(s))), channel: a.spot.row().unwrap_or(1), length: a.length, skip: a.skip, sound: a.sound, fit: fit(&a.fit)?, matching: a.match_scene, up: false };
		let l = bring(s, &mut b, &a.path, &a.name, &o)?;
		if !ok(&b.list[l[0]].kind) {
			bail!("{} is not {what}", a.path);
		}
		Ok(put(s, b, l, &a.spot))
	};
	r.add::<File, _, _>("strip.add_movie", "Movie", "Put a film into the edit, with its sound on the channel below.", move |s, a| one(s, a, |k| k == "movie", "a film")).menu("Sequencer/Add");
	r.add::<File, _, _>("strip.add_sound", "Sound", "Put music or another sound into the edit: wav, mp3, ogg, flac, m4a, or the sound of a film with strip.add_movie.", move |s, a| one(s, a, |k| k == "sound", "a sound")).menu("Sequencer/Add");
	r.add::<File, _, _>("strip.add_image", "Picture", "Put a still picture or numbered pictures (name_####.png) into the edit.", move |s, a| one(s, a, |k| k == "image" || k == "images", "a picture")).menu("Sequencer/Add");
	r.add::<Made, _, _>("strip.add", "Add Strip", "Put a title, a colour, an adjustment, a scene, a drawing or an effect into the edit.", made).menu("Sequencer/Add");
	r.add::<Join, _, _>("strip.transition", "Transitions Between Strips", "A cross fade, wipe or another transition wherever one selected strip follows the other. Pictures beyond the cut are used, so the length of the edit stays.", |s, a| {
		let (mut b, l) = a.which.open(s)?;
		if !transition(&a.kind) {
			bail!("'{}' is not one of cross, gamma_cross, wipe, dip, push, zoom", a.kind);
		}
		let p = given(&s.doc, DefKind::Strip, &a.kind, &a.params)?;
		let shown = |s: &Strip| s.kind != "sound" && s.kind != "adjustment" && inputs(&s.kind) != Some(2);
		let two = pairs(&b, &l, shown);
		if two.is_empty() {
			bail!("select strips that follow each other");
		}
		let mut out = Vec::new();
		for (i, j) in two {
			out.push(over_cut(&mut b, i, j, &a.kind, a.length, p.clone())?);
		}
		if a.sound {
			// the sounds that were selected, or belong to the pictures
			let links: Vec<i32> = l.iter().map(|i| b.list[*i].link).filter(|n| *n != 0).collect();
			let heard: Vec<usize> = (0..b.list.len()).filter(|i| b.list[*i].kind == "sound" && (l.contains(i) || links.contains(&b.list[*i].link))).collect();
			for (i, j) in pairs(&b, &heard, |_| true) {
				blend_sounds(&mut b, i, j, a.length);
			}
		}
		b.select(&out);
		let d = done(&b, &out);
		b.finish(&mut s.doc);
		Ok(d)
	})
	.menu("Sequencer/Add")
	.poll(has_strips);
	#[derive(Deserialize, JsonSchema)]
	#[serde(default)]
	struct Blend {
		#[serde(flatten)]
		which: Which,
		/// Frames over which one goes into the other, when they do not overlap yet
		length: f64,
	}
	impl Default for Blend {
		fn default() -> Self {
			Blend { which: Which::default(), length: 12.0 }
		}
	}
	r.add::<Blend, _, _>("strip.sound_crossfade", "Crossfade Sounds", "Sounds that follow each other or overlap run into each other, equally loud all the way.", |s, a| {
		let (mut b, l) = a.which.open(s)?;
		let mut n = Vec::new();
		for (i, j) in pairs(&b, &l, |s| s.kind == "sound") {
			if blend_sounds(&mut b, i, j, a.length) {
				n.extend([i, j]);
			}
		}
		n.dedup();
		if n.is_empty() {
			bail!("select sounds that follow each other and have something left beyond the cut, or overlap");
		}
		let d = done(&b, &n);
		b.finish(&mut s.doc);
		Ok(d)
	})
	.menu("Sequencer/Strip")
	.poll(has_strips);
	#[derive(Deserialize, JsonSchema, Default)]
	#[serde(default)]
	struct Swap {
		#[serde(flatten)]
		which: Which,
		/// The other file
		path: String,
	}
	r.add::<Swap, _, _>("strip.replace", "Replace File", "Show another file in the same place, with the same length, effects and keys.", |s, a| {
		let (mut b, l) = a.which.open(s)?;
		let base = s.path.as_deref().and_then(|p| p.parent()).map(PathBuf::from);
		let row = a.path.contains('#');
		let info = if row { media::Info::default() } else { media::info(&place(base.as_deref(), &a.path))? };
		let fps = s.doc.active_scene().fps;
		let mut n = Vec::new();
		for i in l {
			let q = &mut b.list[i];
			let (kind, long, first) = match q.kind.as_str() {
				"sound" if info.sound.is_some() => ("sound", info.heard * fps, None),
				"movie" | "image" | "images" if row => {
					let (a, n) = numbered(&place(base.as_deref(), &a.path))?;
					("images", n as f64, Some(a))
				}
				"movie" | "image" | "images" if info.fps > 0.0 => ("movie", info.duration * fps, None),
				"movie" | "image" | "images" if info.width > 0 => ("image", 0.0, None),
				_ => continue,
			};
			(q.path, q.kind, q.source_length, q.source_first) = (a.path.clone(), kind.into(), long, 0.0);
			if let Some(f) = first {
				q.params.insert("first".into(), f.into());
			}
			if long > 0.0 && q.offset >= long {
				q.offset = 0.0;
			}
			n.push(i);
		}
		if n.is_empty() {
			bail!("{} does not fit the selected strips", a.path);
		}
		let d = done(&b, &n);
		b.finish(&mut s.doc);
		Ok(d)
	})
	.menu("Sequencer/Strip")
	.poll(has_strips);
}
