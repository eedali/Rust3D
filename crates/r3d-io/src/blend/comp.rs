//! The compositor: what its nodes keep beside plain settings, and what takes two nodes here. Newer files have nearly
//! everything in sockets (data/nodes.txt says which is which), files before 5.0 in fields of the node.
use super::file::At;
use super::trees::Half;
use super::{Import, map, rna, v3};
use super::rna::Got;
use glam::{Vec2, Vec3};
use r3d_core::defs::{self, DefKind};
use r3d_core::{Id, Image, Node, NodeTree, TreeKind, Value};
use r3d_nodes::graph;
use rustc_hash::FxHashMap;

/// Where the sockets of the file ended up: node, name, whether many links may meet there.
pub type Sockets = FxHashMap<u64, (u32, String, bool)>;

fn list(l: impl IntoIterator<Item = f64>) -> Value {
	Value::List(l.into_iter().map(Value::Float).collect())
}
/// What the file calls a space, as one of ours.
fn space(s: &str) -> Option<&'static str> {
	Some(match s {
		"scene_linear" | "Linear Rec.709" | "Linear" | "Non-Color" | "Raw" | "" => "linear",
		"sRGB" => "srgb",
		"Rec.1886" => "rec1886",
		"Rec.2020" => "rec2020",
		"Display P3" => "display_p3",
		"Rec.2100-PQ" => "rec2100_pq",
		"Rec.2100-HLG" => "rec2100_hlg",
		"Linear DCI-P3 D65" => "linear_p3",
		"Linear Rec.2020" => "linear_rec2020",
		"Linear CIE-XYZ D65" => "xyz",
		"ACES2065-1" => "aces2065",
		"ACEScg" => "acescg",
		"ACEScc" => "acescc",
		"ACEScct" => "acescct",
		"ARRI LogC3 (EI800)" => "logc3",
		"ARRI LogC4" => "logc4",
		"S-Log3 S-Gamut3" => "slog3",
		"S-Log3 S-Gamut3.Cine" => "slog3_cine",
		"Log3G10 REDWideGamutRGB" => "log3g10",
		"V-Log V-Gamut" => "vlog",
		"DaVinci Intermediate WideGamut" => "davinci",
		"BMDFilm WideGamut Gen5" => "film5",
		"CanonLog2 CinemaGamut D55" => "clog2",
		"CanonLog3 CinemaGamut D55" => "clog3",
		"Apple Log" => "apple_log",
		_ => return None,
	})
}
/// Pictures of a view layer that have names of their own: the name, and the word that asks for it here.
fn own_passes(l: &At) -> Vec<(String, String)> {
	let aov = l.list("aovs").into_iter().map(|a| (a.str("name"), format!("aov:{}{}", a.str("name"), if a.i("type") == 0 { ":float" } else { "" })));
	aov.chain(l.list("lightgroups").into_iter().map(|g| (format!("Combined_{}", g.str("name")), format!("group:{}", g.str("name"))))).collect()
}
/// The mark of a track that holds the picture still.
const HOLDS: i64 = 1 << 8;
/// The points that were followed in a film for the camera, or for an object of that name.
fn tracks<'a>(c: &At<'a>, object: &str) -> Vec<At<'a>> {
	followed(c, object, "tracks")
}
fn planes<'a>(c: &At<'a>, object: &str) -> Vec<At<'a>> {
	followed(c, object, "plane_tracks")
}
fn followed<'a>(c: &At<'a>, object: &str, what: &str) -> Vec<At<'a>> {
	let all = c.list("tracking.objects");
	let o = all.iter().find(|o| if object.is_empty() { o.i("flag") & 1 != 0 } else { o.str("name") == object }).or(all.first());
	// (the camera's were beside the objects before 3.4)
	match o.map(|o| o.list(what)) { Some(l) if !l.is_empty() => l, _ => c.list(&format!("tracking.{what}")) }
}
/// The number in the name of a picture: name_0012.png
fn number(p: &str) -> Option<i64> {
	let name = p.rsplit(['/', '\\']).next()?;
	let stem = name.rsplit_once('.').map_or(name, |n| n.0);
	let from = stem.trim_end_matches(|c: char| c.is_ascii_digit()).len();
	stem[from..].parse().ok()
}

impl<'a> Import<'a> {
	/// The compositor of the scene: its own tree in old files, a node group in new ones.
	pub fn compositor(&mut self, a: &At<'a>) {
		let on = rna::yes(a, "RenderSettings", "use_compositing");
		let tree = if a.version() >= 500 { a.ptr("compositing_node_group") } else { a.ptr("nodetree").filter(|_| a.i("use_nodes") != 0) };
		let id = self.doc.scene;
		if let Some(t) = tree.filter(|t| !t.list("nodes").is_empty()) {
			let t = self.tree(&t, TreeKind::Compositor, id.into());
			self.doc.active_scene_mut().compositor = t;
		}
		self.doc.active_scene_mut().render.use_compositor = on;
		// what the view layer writes down beside the picture
		const WORDS: &[(&str, &str)] = &[("z", "depth"), ("mist", "mist"), ("position", "position"), ("normal", "normal"), ("vector", "motion"), ("uv", "uv"), ("object_index", "object_index"), ("material_index", "material_index"), ("ambient_occlusion", "ao"), ("emit", "emission"), ("environment", "environment"), ("cryptomatte_object", "cryptomatte"), ("cryptomatte_material", "cryptomatte"), ("cryptomatte_asset", "cryptomatte")];
		if let Some(l) = a.list("view_layers").first() {
			let yes = |p: &str| rna::yes(l, "ViewLayer", &format!("use_pass_{p}"));
			let mut w: Vec<String> = WORDS.iter().filter(|w| yes(w.0)).map(|w| w.1.to_string()).collect();
			w.extend(["diffuse", "glossy", "transmission"].iter().filter(|k| ["direct", "indirect", "color"].iter().any(|s| yes(&format!("{k}_{s}")))).map(|k| k.to_string()));
			w.dedup();
			let cycles = ["system_properties", "id_properties"].iter().filter_map(|f| l.ptr(f)).flat_map(|p| p.list("data.group")).find(|p| p.str("name") == "cycles");
			if cycles.is_some_and(|c| c.list("data.group").iter().any(|p| p.str("name") == "use_pass_shadow_catcher" && p.i("data.val") != 0)) {
				w.push("shadow_catcher".into());
			}
			w.extend(own_passes(l).into_iter().map(|p| p.1));
			self.doc.active_scene_mut().render.passes = w;
		}
	}

	/// Settings that decide which sockets a node has, and all that lies behind pointers.
	pub(super) fn comp_make(&mut self, h: &mut Half<'a>, node: &mut Node, place: &str, root: bool) {
		let n = h.n;
		let mut set = |k: &str, v: Value| {
			if defs::def(DefKind::Node, &node.kind).is_some_and(|d| d.prop(k).is_some()) {
				node.params.insert(k.into(), v);
			}
		};
		match h.id.as_str() {
			"NodeGroupOutput" if root => {
				set("active", Value::Bool(n.i("flag") & 64 != 0));
				if let Some(s) = h.inputs.iter().find(|s| s.str("idname") != "NodeSocketVirtual") {
					h.names.insert((false, s.str("identifier")), "Image".into());
				}
			}
			"CompositorNodeViewer" | "CompositorNodeComposite" => set("active", Value::Bool(n.i("flag") & 64 != 0)),
			"CompositorNodeImage" => {
				let Some(i) = n.ptr("id").filter(|i| i.name() == "Image") else { return };
				let kind = rna::word(&i, "Image", "source");
				if let Some(x) = self.image(&i) {
					set("image", Value::Ref(x.into()));
				}
				if kind == "sequence" || kind == "movie" {
					let p = i.file(&i.str("name")).display().to_string();
					let first = if kind == "sequence" { number(&p).unwrap_or(1) } else { 1 };
					set("sequence", Value::Bool(kind == "sequence"));
					set("file", Value::Str(p));
					set("start", Value::Int(n.i("storage>sfra")));
					set("frames", Value::Int(n.i("storage>frames")));
					// theirs counts from the first number there could be, ours from the file
					set("offset", Value::Int(n.i("storage>offset") + 1 - first));
					set("beyond", Value::Str(if n.i("storage>cycl") != 0 { "cycle" } else { "hold" }.into()));
				}
			}
			"CompositorNodeMovieClip" => {
				let Some(c) = n.ptr("id") else { return };
				set("file", Value::Str(c.file(&c.str("name")).display().to_string()));
				set("sequence", Value::Bool(c.i("source") == 1));
				set("start", Value::Int(c.i("start_frame")));
				set("offset", Value::Int(c.i("frame_offset")));
				set("frames", Value::Int(c.i("len")));
				if let Some(s) = space(&c.str("colorspace_settings.name")) {
					set("color_space", Value::Str(s.into()));
				}
			}
			"CompositorNodeStabilize" => {
				let Some(c) = n.ptr("id") else { return };
				let on = c.i("tracking.stabilization.flag");
				let ways: Vec<At> = tracks(&c, "").into_iter().filter(|t| t.i("flag") & HOLDS != 0).collect();
				set("marks", self.marks(&c, &ways, (0.0, 0.0)));
				set("start", Value::Int(c.i("tracking.stabilization.anchor_frame") + c.i("start_frame") - 1));
				set("fill", Value::Bool(on & 2 != 0));
				set("turn", Value::Bool(on & 4 != 0));
				set("grow", Value::Bool(on & 12 == 12));
				let k = ["locinf", "scaleinf", "rotinf"].map(|k| c.f(&format!("tracking.stabilization.{k}")));
				if k.iter().any(|v| (v - k[0]).abs() > 1e-3) {
					self.lost.add("Stabilize 2D: place, turn and scale are held as much as the place is".into(), place);
				}
				node.inputs.insert("Fac".into(), Value::Float(k[0] as f64));
				node.mute |= on & 1 == 0;
			}
			"CompositorNodeTrackPos" => {
				let Some(c) = n.ptr("id") else { return };
				let name = n.str("storage>track_name");
				let way: Vec<At> = tracks(&c, &n.str("storage>tracking_object")).into_iter().filter(|t| t.str("name") == name).take(1).collect();
				let mode = |me: &mut Self| match h.inputs.iter().find(|s| s.str("identifier") == "Mode").and_then(|s| me.held(s, Some((&h.n, &h.id)))) {
					Some(Value::Str(s)) => map::tidy(&s),
					_ => ["absolute", "relative_start", "relative_frame", "absolute_frame"][n.i("custom1").clamp(0, 3) as usize].into(),
				};
				let frame = |me: &mut Self| h.inputs.iter().find(|s| s.str("identifier") == "Frame").and_then(|s| me.held(s, None)).and_then(|v| v.as_f64()).map_or(n.i("custom2"), |v| v as i64);
				let mut l = self.marks(&c, &way, (0.5, 0.5));
				let Value::List(rows) = &mut l else { return };
				let number = |r: &Value| if let Value::List(r) = r { r[0].as_f64().unwrap_or(0.0) as i64 } else { 0 };
				let mode = mode(self);
				let frame = frame(self);
				match mode.as_str() {
					"relative_start" => set("start", Value::Int(rows.first().map_or(1, number))),
					"relative_frame" => set("start", Value::Int(frame)),
					_ => set("points", Value::List(vec![Value::Vec2(Vec2::ZERO)])),
				}
				if mode == "absolute_frame" {
					let k = rows.iter().rposition(|r| number(r) <= frame).unwrap_or(0);
					*rows = rows.get(k).cloned().into_iter().collect();
				}
				set("marks", l);
			}
			"CompositorNodeRLayers" => {
				// light groups and pictures of materials have names of their own
				let own: Vec<String> = n.ptr("id").and_then(|s| s.list("view_layers").into_iter().next()).map(|l| own_passes(&l).into_iter().map(|p| p.0).collect()).unwrap_or_default();
				for s in &h.outputs {
					let i = s.str("identifier");
					if own.contains(&i) {
						h.names.insert((true, i.clone()), i);
					}
				}
				if n.i("custom1") > 0 {
					self.lost.add("Render Layers of another view layer shows the one that is rendered".into(), place);
				}
			}
			"CompositorNodeConvertColorSpace" => {
				for (k, f) in [("from", "storage>from_color_space"), ("to", "storage>to_color_space")] {
					let w = n.str(f);
					match space(&w) {
						Some(s) => set(k, Value::Str(s.into())),
						None => self.lost.add(format!("the colour space \"{w}\" does not exist here"), place),
					}
				}
			}
			"CompositorNodeConvertToDisplay" => {
				let look = |s: &str| map::tidy(s.rsplit(" - ").next().unwrap_or_default());
				let v = |p: &str| n.str(&format!("storage>view_settings.{p}"));
				let mut word = |k: &str, w: String| {
					let d = defs::def(DefKind::Node, "view_transform").unwrap();
					match d.prop(k).and_then(|p| map::rules().word(None, p, &w)) {
						Some(w) => set(k, Value::Str(w)),
						None => self.lost.add(format!("{k} \"{w}\" of Convert to Display does not exist here"), place),
					}
				};
				word("view", match v("view_transform").as_str() { "ACES 1.3" => "aces13".into(), "ACES 2.0" => "aces2".into(), "Khronos PBR Neutral" => "neutral".into(), s => map::tidy(s) });
				word("look", match look(&v("look")).as_str() { "" | "medium_contrast" => "none".into(), s => s.into() });
				word("display", match n.str("storage>display_settings.display_device").as_str() { "Rec.2100-PQ" => "rec2100_pq".into(), "Rec.2100-HLG" => "rec2100_hlg".into(), s => map::tidy(s).replace('.', "") });
				let e = n.f("storage>view_settings.exposure");
				if e != 0.0 {
					node.inputs.insert("Exposure".into(), Value::Float(e as f64));
				}
			}
			"CompositorNodeHueCorrect" | "CompositorNodeTime" => {
				let hue = node.kind == "hue_correct";
				for (i, name) in (if hue { &["hue", "saturation", "value"][..] } else { &["curve"] }).iter().enumerate() {
					let Some(c) = n.ptr("storage").and_then(|s| s.part(&format!("cm[{i}]"))) else { continue };
					let mut l: Vec<(f64, f64, f64)> = c.array("curve").into_iter().take(c.i("totpoint").max(0) as usize).map(|q| (q.f("x") as f64, q.f("y") as f64, match q.i("flag") { f if f & 2 != 0 => 1.0, f if f & 4 != 0 => 3.0, _ => 2.0 })).collect();
					// the circle of hues closes
					if hue
						&& let (Some(a), Some(b)) = (l.first().copied(), l.last().copied())
						&& b.0 < 1.0 && a.0 <= 0.0
					{
						l.push((a.0 + 1.0, a.1, a.2));
					}
					set(name, Value::List(l.into_iter().map(|p| list([p.0, p.1, p.2])).collect()));
				}
			}
			"CompositorNodeOutputFile" => self.file_output(h, node, place),
			"CompositorNodeCryptomatteV2" | "CompositorNodeCryptomatte" => {
				let mut names: Vec<String> = n.list("storage>entries").iter().map(|e| match e.str("name") { s if s.is_empty() => format!("<{}>", e.f("encoded_hash")), s => s }).collect();
				if names.is_empty() {
					names = n.str("storage>matte_id").split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
				}
				set("names", Value::Str(names.join(", ")));
				let l = n.str("storage>layer_name").to_lowercase();
				set("layer", Value::Str(if l.contains("material") { "material" } else if l.contains("asset") { "asset" } else { "object" }.into()));
				if h.id.ends_with("V2") && n.i("custom1") == 1
					&& let Some(i) = n.ptr("id").filter(|i| i.name() == "Image")
				{
					set("file", Value::Str(i.file(&i.str("name")).display().to_string()));
				}
			}
			"CompositorNodeMask" => {
				if let Some(m) = n.ptr("id") {
					set("shapes", self.mask(&m, place));
				}
			}
			_ => {}
		}
	}
	/// Slots, format and place of a File Output.
	fn file_output(&mut self, h: &mut Half<'a>, node: &mut Node, place: &str) {
		let n = h.n;
		let items = n.array("storage>items");
		let mut used = rustc_hash::FxHashSet::default();
		let mut slots = Vec::new();
		let mut own = false;
		for s in h.inputs.iter().filter(|s| s.str("idname") != "NodeSocketVirtual") {
			// before 5.0 the socket knows its file, after that a list beside the node does
			let name = [s.str("storage>path"), s.str("name")].into_iter().find(|s| !s.is_empty()).unwrap_or_default();
			own |= s.ptr("storage").is_some_and(|x| x.has("use_node_format") && x.i("use_node_format") == 0);
			let name = super::trees::unique(name.trim_end_matches(['#', '_']).to_string(), &mut used);
			h.names.insert((false, s.str("identifier")), name.clone());
			let kind = match super::trees::kind_named(&s.str("idname")) { r3d_core::defs::SocketKind::Color => "color", r3d_core::defs::SocketKind::Vector => "vector", _ => "float" };
			slots.push(Value::List(vec![Value::Str(name), Value::Str(kind.into())]));
		}
		if own || items.iter().any(|i| i.i("override_node_format") != 0) {
			self.lost.add("a File Output whose pictures have formats of their own writes all in the first".into(), place);
		}
		let f = |p: &str| n.i(&format!("storage>format.{p}"));
		let deep = f("depth") >= 16;
		let many = f("imtype") == 28 || !n.str("storage>file_name").is_empty() && f("media_type") == 1;
		let format = match f("imtype") {
			_ if many => "exr_multilayer",
			23 => "exr",
			4 => "jpeg",
			35 => "webp",
			_ if deep => "png16",
			_ => "png",
		};
		if !many && ![4, 17, 23, 35].contains(&f("imtype")) {
			self.lost.add("a File Output writes a format that does not exist here; PNG is written".into(), place);
		}
		let dir = n.str("storage>base_path").replace('\\', "/");
		let name = n.str("storage>file_name").replace("{blend_name}", &self.f.stem);
		// (in old files the folder of a file with many layers is its whole name)
		let path = if n.has("storage>file_name") || !many { format!("{}/{name}", dir.trim_end_matches('/')) } else { dir };
		for (k, v) in [("slots", Value::List(slots)), ("format", Value::Str(format.into())), ("path", Value::Str(path)), ("as_shown", Value::Bool(n.i("storage>save_as_render") != 0 || !n.has("storage>save_as_render"))), ("full_float", Value::Bool(f("depth") == 32)), ("quality", Value::Int(f("quality").clamp(1, 100)))] {
			node.params.insert(k.into(), v);
		}
	}
	/// Splines of a mask as closed lines, in shares of the frame. There they lie in a square round the middle as wide as
	/// the longer side of the picture (seen by drawing them).
	fn mask(&mut self, m: &At<'a>, place: &str) -> Value {
		let mut shapes = Vec::new();
		let mut soft = false;
		let (w, h) = self.frame();
		let square = Vec2::new((w.max(h) / w) as f32, (w.max(h) / h) as f32);
		for l in m.list("masklayers") {
			for s in l.list("splines") {
				let p: Vec<At> = s.array("points").into_iter().take(s.i("tot_point").max(0) as usize).collect();
				if p.len() < 2 {
					continue;
				}
				soft |= p.iter().any(|p| p.f("bezt.weight") != 0.0);
				let at = |i: usize, k: usize| Vec2::new(p[i % p.len()].f(&format!("bezt.vec[{}]", k * 3)), p[i % p.len()].f(&format!("bezt.vec[{}]", k * 3 + 1)));
				let mut out = Vec::new();
				for i in 0..p.len() {
					let (a, b, c, d) = (at(i, 1), at(i, 2), at(i + 1, 0), at(i + 1, 1));
					for j in 0..16 {
						let t = j as f32 / 16.0;
						let u = 1.0 - t;
						let q = a * (u * u * u) + b * (3.0 * u * u * t) + c * (3.0 * u * t * t) + d * (t * t * t);
						let q = (q - 0.5) * square + 0.5;
						out.push(list([q.x as f64, q.y as f64]));
					}
				}
				shapes.push(Value::List(out));
			}
		}
		if soft {
			self.lost.add("the soft edges of a mask are left out; Feather softens all of it".into(), place);
		}
		if shapes.is_empty() {
			self.lost.add("the mask of a Mask node has no shape".into(), place);
		}
		Value::List(shapes)
	}

	/// What a socket of today was in a file from before 5.0. How the numbers belong together was seen by opening files of 4.2 in 5.2.
	pub(super) fn then(&mut self, h: &Half<'a>, ident: &str) -> Option<Value> {
		let n = h.n;
		let table = Some(n.version()).filter(|v| *v < 500).and_then(|_| map::old(&h.id))?;
		let read = |q: &str| rna::read(&n, &table.get(q)?[0]);
		let num = |q: &str| match read(q) { Some(Got::Num(v)) => v, Some(Got::Int(v)) => v as f64, Some(Got::Bool(b)) => b as i64 as f64, Some(Got::Nums(v)) => v.first().copied().unwrap_or(0.0), _ => 0.0 };
		let yes = |q: &str| num(q) != 0.0;
		let word = |q: &str| match read(q) { Some(Got::Word(w)) => w, _ => String::new() };
		let vec = |x: f64, y: f64| Some(Value::Vec3(Vec3::new(x as f32, y as f32, 0.0)));
		let size = |me: &mut Self| h.inputs.first().map_or((1.0, 1.0), |s| me.size_of(s));
		match (h.id.as_str(), ident) {
			("CompositorNodeBlur", "Size") if yes("use_relative") => {
				let (w, hh) = size(self);
				let (a, b) = match word("aspect_correction").as_str() { "y" => (hh, hh), "x" => (w, w), _ => (w, hh) };
				return vec(num("factor_x") * 0.01 * a, num("factor_y") * 0.01 * b);
			}
			("CompositorNodeBlur", "Size") => return vec(num("size_x"), num("size_y")),
			("CompositorNodeBlur", "Separable") => return Some(Value::Bool(!yes("use_bokeh"))),
			("CompositorNodeBilateralblur", "Size") => return Some(Value::Float(num("iterations") + num("sigma_space"))),
			("CompositorNodeCrop", "Alpha Crop") => return Some(Value::Bool(!yes("use_crop_size"))),
			("CompositorNodeCrop", _) => {
				let v = if yes("relative") {
					let (w, h) = size(self);
					[num("rel_min_x") * w, num("rel_max_x") * w, num("rel_min_y") * h, num("rel_max_y") * h]
				} else {
					["min_x", "max_x", "min_y", "max_y"].map(num)
				};
				let k = match ident { "X" => v[0].min(v[1]), "Y" => v[2].min(v[3]), "Width" => (v[0] - v[1]).abs(), "Height" => (v[2] - v[3]).abs(), _ => return None };
				return Some(Value::Float(k));
			}
			("CompositorNodeGlare", "Clamp Highlights") => return Some(Value::Bool(true)),
			("CompositorNodeGlare", "Maximum Highlights") => return Some(Value::Float(10.0)),
			("CompositorNodeGlare", "Highlights Smoothness") => return Some(Value::Float(0.1)),
			("CompositorNodeGlare", "Strength") => return Some(Value::Float((1.0 + num("mix").min(0.0)) * if word("glare_type") == "bloom" { num("size") - 3.0 } else { 1.0 })),
			("CompositorNodeGlare", "Size") => {
				let (w, h) = self.frame();
				return Some(Value::Float(if word("glare_type") == "bloom" { (num("size") - 9.0).exp2() } else { ((num("size").exp2() + 1.0) / w.max(h)).min(1.0) }));
			}
			("CompositorNodeLensdist", "Type") => return Some(Value::Str(if yes("use_projector") || n.i("storage>distortion_type") == 1 { "horizontal" } else { "radial" }.into())),
			("CompositorNodeColorBalance", "Type") if n.i("custom1") == 2 => return Some(Value::Str("white_point".into())),
			("CompositorNodeScale", "Interpolation") if n.has("storage>interpolation") => return Some(Value::Str(["nearest", "bilinear", "bicubic"][n.i("storage>interpolation").clamp(0, 2) as usize].into())),
			("CompositorNodeTranslate", "Extension X") => return Some(Value::Str(if matches!(word("wrap_axis").as_str(), "none" | "") { "clip" } else { "repeat" }.into())),
			("CompositorNodeFlip", "Flip X") => return Some(Value::Bool(word("axis").contains('x'))),
			("CompositorNodeFlip", "Flip Y") => return Some(Value::Bool(word("axis").contains('y'))),
			_ => {}
		}
		let p = map::rules().past(&h.id).iter().find(|p| p.socket == ident)?;
		Some(match (p.props.as_slice(), read(&p.props[0])?) {
			([_], Got::Word(w)) => Value::Str(w),
			([_], Got::Bool(b)) => Value::Bool(b),
			([_], Got::Nums(v)) if v.len() > 1 => {
				let v = |i: usize| v.get(i).copied().unwrap_or(0.0) as f32;
				if ident.contains("Color") { Value::Vec4(glam::Vec4::new(v(0), v(1), v(2), 1.0)) } else { Value::Vec3(Vec3::new(v(0), v(1), v(2))) }
			}
			([q], _) => Value::Float(num(q) * p.times + p.plus),
			(l, _) => Value::Vec3(Vec3::from_array(std::array::from_fn(|i| l.get(i).map_or(0.0, |q| num(q) as f32)))),
		})
	}
	/// Everything that needs the values of the sockets, and nodes of ours beside the one that was read.
	pub(super) fn comp_done(&mut self, h: &Half<'a>, node: &mut Node, t: &mut NodeTree, at: &mut Sockets, fed: &dyn Fn(&At) -> bool, place: &str) {
		let n = h.n;
		let sock = |i: &str| h.inputs.iter().find(|s| s.str("identifier") == i).copied();
		let linked = |i: &str| sock(i).is_some_and(|s| fed(&s));
		let frame = self.frame();
		let size = if h.id == "CompositorNodeScale" { self.size_of(&h.inputs[0]) } else { frame };
		let mut val = |i: &str| match sock(i) {
			Some(s) => self.held(&s, Some((&h.n, &h.id))),
			None => self.then(h, i),
		};
		let num = |v: Option<Value>| v.and_then(|v| v.as_f64());
		let yes = |v: Option<Value>| v.and_then(|v| v.as_f64()).is_some_and(|v| v != 0.0);
		let word = |v: Option<Value>| match v { Some(Value::Str(s)) => map::tidy(&s), _ => String::new() };
		let set = |node: &mut Node, k: &str, v: &str| { node.params.insert(k.into(), Value::Str(v.into())); };
		let mut told: Vec<String> = Vec::new();
		if let (Some(x), Some(y)) = (val("Extension X"), val("Extension Y"))
			&& x != y
		{
			told.push("both directions repeat as the first one does".into());
		}
		match h.id.as_str() {
			"CompositorNodeFlip" => {
				let (x, y) = (yes(val("Flip X")), yes(val("Flip Y")));
				set(node, "axis", if x && y { "xy" } else if y { "y" } else { "x" });
				node.mute |= !x && !y;
			}
			"CompositorNodeChannelMatte" => {
				let space = val("Color Space");
				let s = match space { Some(Value::Str(s)) => s, _ => "RGB".into() };
				for (k, i) in [("channel", "Key"), ("limit_channel", "Limit")] {
					let names: Vec<String> = map::fresh(&h.id).map(|f| f.menu(&format!("{s} {i} Channel")).map(|w| w.1).collect()).unwrap_or_default();
					if let Some(Value::Str(w)) = val(&format!("{s} {i} Channel"))
						&& let Some(i) = names.iter().position(|n| *n == w)
					{
						set(node, k, ["r", "g", "b"][i.min(2)]);
					} else if h.n.version() < 500
						&& let Some(Got::Word(w)) = map::old(&h.id).and_then(|o| rna::read(&h.n, &o.get(if k == "channel" { "matte_channel" } else { "limit_channel" })?[0]))
					{
						set(node, k, &w);
					}
				}
			}
			"CompositorNodeColorSpill" => {
				let mut give = glam::Vec4::new(0.0, 0.0, 0.0, 1.0);
				if yes(val("Use Spill Strength")) {
					// theirs is how much is taken from the channel of the screen and given to the others
					if let Some(Value::Vec4(v)) = val("Spill Strength") {
						give = v;
					}
					let k = match node.params.get("channel").and_then(Value::as_str) { Some("r") => 0, Some("b") => 2, _ => 1 };
					give[k] = 1.0 - give[k];
					if linked("Spill Strength") {
						told.push("a linked Spill Strength is given back to all channels alike".into());
					}
				}
				node.inputs.insert("Give Back".into(), Value::Vec4(give));
			}
			"CompositorNodeBrightContrast" => {
				// both go by hundreds, and contrast above 0 grows without end towards 100
				if linked("Contrast") {
					told.push("a contrast that follows a link is not spread as there".into());
				}
				let c = (num(val("Contrast")).unwrap_or(0.0) / 100.0).clamp(-1.0, 0.9999);
				let k = if c > 0.0 { 1.0 / (1.0 - c) } else { 1.0 + c };
				node.inputs.insert("Contrast".into(), Value::Float(k - 1.0));
				changed(h, node, t, at, fed, "Bright", k * 0.01, 0.0);
			}
			"CompositorNodeColorBalance" if n.version() >= 500 && node.params.get("method").and_then(Value::as_str).is_none_or(|m| m == "lift_gamma_gain") => {
				set(node, "method", "lift_gamma_gain_linear");
				changed(h, node, t, at, fed, "Lift", 1.0, 1.0);
			}
			"CompositorNodeBlur" => {
				if !yes(val("Separable")) {
					node.params.insert("round".into(), Value::Bool(true));
				}
			}
			"CompositorNodeBokehImage" => {
				// a kernel fills the frame here; seen as a picture it has a size of its own
				let s: Vec<u64> = h.outputs.iter().map(|s| s.address_of()).collect();
				let links = self.here.map(|t| t.list("links")).unwrap_or_default();
				if links.iter().filter(|l| s.contains(&l.key("fromsock"))).filter_map(|l| l.ptr("tonode")).any(|n| !matches!(n.str("idname").as_str(), "CompositorNodeBokehBlur" | "CompositorNodeGlare")) {
					node.params.insert("size".into(), Value::Float(512.0));
				}
			}
			"CompositorNodeGlare" => {
				if !yes(val("Clamp Highlights")) {
					node.inputs.insert("Maximum".into(), Value::Float(0.0));
				}
				if word(val("Type")) == "simple_star" {
					node.inputs.insert("Angle".into(), Value::Float(if yes(val("Diagonal Star")) { std::f64::consts::FRAC_PI_4 } else { std::f64::consts::FRAC_PI_2 }));
				}
			}
			// one colour judges all when no picture does
			"CompositorNodeBilateralblur" if !linked("Determinator") => {
				node.inputs.insert("Threshold".into(), Value::Float(1e9));
			}
			"CompositorNodeDefocus" => {
				let b = match rna::word(&n, &h.id, "bokeh").as_str() { "triangle" => 3, "square" => 4, "pentagon" => 5, "hexagon" => 6, "heptagon" => 7, "octagon" => 8, _ => 0 };
				node.params.insert("blades".into(), Value::Int(b));
				node.mute |= n.f("storage>maxblur") <= 0.0;
			}
			"CompositorNodeDBlur" => {
				if let Some(s) = num(val("Scale")) {
					node.inputs.insert("Zoom".into(), Value::Float(s.max(1e-3).ln()));
				}
				// the way counts in diagonals of the picture
				changed(h, node, t, at, fed, "Distance", frame.0.hypot(frame.1), 0.0);
			}
			"CompositorNodeTranslate" if n.version() < 500 => {
				if n.i("storage>relative") & 1 != 0 {
					set(node, "unit", "share");
				}
				if matches!(n.i("storage>wrap_axis"), 1 | 2) {
					told.push("both directions repeat, not only one".into());
				}
			}
			// the first picture lies above a line that is not turned; in old files right of it, or above it
			"CompositorNodeSplit" if n.version() >= 500 => changed(h, node, t, at, fed, "Angle", 1.0, -std::f64::consts::FRAC_PI_2),
			"CompositorNodeSplit" => {
				let y = n.i("custom2") == 1;
				let f = num(val("Factor")).unwrap_or(n.i("custom1") as f64 * 0.01);
				node.inputs.insert(if y { "Y" } else { "X" }.into(), Value::Float(f));
				node.inputs.insert("Angle".into(), Value::Float(if y { -std::f64::consts::FRAC_PI_2 } else { std::f64::consts::PI }));
			}
			"CompositorNodePlaneTrackDeform" => {
				if let (Some(c), Ok(mut m)) = (n.ptr("id"), graph::new_node("motion_track")) {
					let name = n.str("storage>plane_track_name");
					let way: Vec<At> = planes(&c, &n.str("storage>tracking_object")).into_iter().filter(|p| p.str("name") == name).take(1).collect();
					m.params.insert("marks".into(), self.marks(&c, &way, (0.0, 0.0)));
					m.location = node.location - Vec2::new(200.0, 60.0);
					m.frame = node.frame;
					let id = t.add(m);
					for (i, k) in ["Lower Left", "Lower Right", "Upper Right", "Upper Left"].iter().enumerate() {
						t.link(id, &format!("Point {}", i + 1), h.nid, k, false);
					}
				}
			}
			"CompositorNodeStabilize" if yes(val("Invert")) || n.version() < 500 && n.i("custom2") & 1 != 0 => {
				let k = node.inputs.get("Fac").and_then(Value::as_f64).unwrap_or(1.0);
				node.inputs.insert("Fac".into(), Value::Float(-k));
				told.push("Invert is exact for the place, and near for turn and scale".into());
			}
			"CompositorNodeSunBeams" => node.inputs.extend(["Threshold", "Smoothness"].map(|k| (k.into(), Value::Float(0.0)))),
			"CompositorNodeBokehBlur" if n.version() < 500 => {
				// hundredths of the longer side
				let w = self.size_of(&h.inputs[0]);
				let w = w.0.max(w.1);
				if let Some(Value::Float(v)) = node.inputs.get_mut("Radius") {
					*v *= w * 0.01;
				}
			}
			"CompositorNodeMapValue" => {
				let v = |p: &str| n.f(&format!("storage>{p}[0]")) as f64;
				let (off, k) = (v("loc"), v("size"));
				let k = if k.abs() < 1e-9 { 1e-9 } else { k };
				let on = n.i("storage>flag");
				let (a, b) = (if on & 1 != 0 { v("min") } else { 0.0 }, if on & 2 != 0 { v("max") } else { 1.0 });
				for (s, x) in [("From Min", a / k - off), ("From Max", b / k - off), ("To Min", a), ("To Max", b)] {
					node.inputs.insert(s.into(), Value::Float(x));
				}
				node.params.insert("clamp".into(), Value::Bool(on & 3 != 0));
				if on & 3 != 0 && on & 3 != 3 {
					told.push("a value held at one end is held at both".into());
				}
			}
			"CompositorNodeCrop" if !yes(val("Alpha Crop")) => {
				// the part comes to the middle of the frame
				let (w, hh) = frame;
				let v = |i: &str, val: &mut dyn FnMut(&str) -> Option<Value>| val(i).and_then(|v| v.as_f64()).unwrap_or(0.0);
				let (x, y, a, b) = (v("X", &mut val), v("Y", &mut val), v("Width", &mut val), v("Height", &mut val));
				let (x1, y1) = ((x + a).min(w), (y + b).min(hh));
				if let Some(m) = behind(h, node, t, at, "translate", "Image", "Image") {
					m.params.insert("relative".into(), Value::Bool(false));
					m.inputs.insert("X".into(), Value::Float(w * 0.5 - (x.max(0.0) + x1) * 0.5));
					m.inputs.insert("Y".into(), Value::Float(hh * 0.5 - (y.max(0.0) + y1) * 0.5));
				}
			}
			"CompositorNodeScale" => {
				let kind = word(val("Type"));
				if kind != "relative" && !kind.is_empty() {
					let (x, y) = if kind == "absolute" {
						(num(val("X")).unwrap_or(size.0) / size.0, num(val("Y")).unwrap_or(size.1) / size.1)
					} else {
						let (a, b) = (frame.0 / size.0, frame.1 / size.1);
						match word(val("Frame Type")).as_str() { "fit" => (a.min(b), a.min(b)), "crop" => (a.max(b), a.max(b)), _ => (a, b) }
					};
					if linked("X") || linked("Y") {
						told.push("a size in pixels that follows a link is read as a factor".into());
					}
					node.inputs.insert("X".into(), Value::Float(x));
					node.inputs.insert("Y".into(), Value::Float(y));
				}
			}
			"CompositorNodeCurveRGB" => {
				let (b, w) = (v3(&n, "storage>black"), v3(&n, "storage>white"));
				let (b, w) = match (val("Black Level"), val("White Level")) { (Some(Value::Vec4(b)), Some(Value::Vec4(w))) => (b.truncate(), w.truncate()), _ => (b, w) };
				if b != glam::Vec3::ZERO || w != glam::Vec3::ONE {
					let k = 1.0 / (w - b).max(glam::Vec3::splat(1e-5));
					if let Some(m) = before(h, node, t, at, "Image", "Color", "color_balance", "Image", "Image") {
						m.params.insert("method".into(), Value::Str("offset_power_slope".into()));
						m.inputs.insert("Slope Color".into(), Value::Vec4(k.extend(1.0)));
						m.inputs.insert("Offset Color".into(), Value::Vec4((-b * k).extend(1.0)));
					}
				}
			}
			_ => {}
		}
		let label = map::fresh(&h.id).map_or(h.id.clone(), |f| f.label.clone());
		for w in told {
			self.lost.add(format!("{label}: {w}"), place);
		}
	}
	/// Where the points of tracks, or the corners of planes, are in every frame: shares of our frame. `mid` 0: the film lies in
	/// the middle of it; 0.5: in its lower left corner.
	fn marks(&self, c: &At<'a>, ways: &[At<'a>], mid: (f64, f64)) -> Value {
		let (w, h) = self.frame();
		let (cw, ch) = match (c.i("lastsize[0]") as f64, c.i("lastsize[1]") as f64) { (a, b) if a > 0.0 && b > 0.0 => (a, b), _ => (w, h) };
		let at = |x: f32, y: f32| {
			let f = |v: f32, film: f64, all: f64, mid: f64| ((v as f64 - 0.5 + mid) * film / all + 0.5 - mid) as f32;
			Value::Vec2(Vec2::new(f(x, cw, w, mid.0), f(y, ch, h, mid.1)))
		};
		let mut rows: std::collections::BTreeMap<i64, Vec<Value>> = Default::default();
		let corners = ways.first().is_some_and(|t| t.array("markers").first().is_some_and(|m| m.has("corners")));
		let n = if corners { 4 } else { ways.len() };
		for (i, t) in ways.iter().enumerate() {
			let [ox, oy] = t.floats::<2>("offset").unwrap_or_default();
			for m in t.array("markers").into_iter().take(t.i("markersnr").max(0) as usize).filter(|m| m.i("flag") & 1 == 0) {
				let row = rows.entry(m.i("framenr") + c.i("start_frame") - 1).or_insert_with(|| vec![Value::None; n]);
				if corners {
					(0..4).for_each(|k| row[k] = at(m.f(&format!("corners[{}]", k * 2)), m.f(&format!("corners[{}]", k * 2 + 1))));
				} else {
					row[i] = at(m.f("pos[0]") + ox, m.f("pos[1]") + oy);
				}
			}
		}
		Value::List(rows.into_iter().map(|(f, r)| Value::List([Value::Int(f)].into_iter().chain(r).collect())).collect())
	}
	/// Width and height of the finished picture.
	fn frame(&self) -> (f64, f64) {
		let r = &self.doc.active_scene().render;
		let k = r.scale.max(1) as f64 / 100.0;
		((r.width as f64 * k).floor().max(1.0), (r.height as f64 * k).floor().max(1.0))
	}
	/// Size of the picture that arrives at a socket, as far as the graph says it.
	fn size_of(&mut self, s: &At<'a>) -> (f64, f64) {
		let mut key = s.address_of();
		let links = self.here.map(|t| t.list("links")).unwrap_or_default();
		for _ in 0..64 {
			let Some(n) = links.iter().find(|l| l.key("tosock") == key).and_then(|l| l.ptr("fromnode")) else { break };
			if n.str("idname") == "CompositorNodeMovieClip"
				&& let Some(c) = n.ptr("id")
				&& c.i("lastsize[0]") > 0
			{
				return (c.i("lastsize[0]") as f64, c.i("lastsize[1]") as f64);
			}
			if n.str("idname") == "CompositorNodeImage" {
				let size = n.ptr("id").and_then(|i| self.image(&i)).and_then(|i: Id<Image>| self.doc.images.get(i)).map(|i| (i.width as f64, i.height as f64));
				return size.filter(|s| s.0 > 0.0 && s.1 > 0.0).unwrap_or_else(|| self.frame());
			}
			// a node hands on the size of its first picture
			let Some(i) = n.list("inputs").into_iter().find(|s| s.str("idname") == "NodeSocketColor") else { break };
			key = i.address_of();
		}
		self.frame()
	}
	/// `split` and `by` of the table: numbers of a vector apart, values in other units.
	pub(super) fn comp_units(&mut self, h: &Half<'a>, node: &mut Node, t: &mut NodeTree, at: &mut Sockets, fed: &dyn Fn(&At) -> bool) {
		let Some(r) = h.rule else { return };
		// ---- what was a setting before it was a socket
		if h.n.version() < 500
			&& map::old(&h.id).is_some()
		{
			let def = defs::def(DefKind::Node, &node.kind);
			// (a node that is gone today has only what the table says)
			let all: Vec<&String> = map::fresh(&h.id).map_or_else(|| map::rules().past(&h.id).iter().map(|p| &p.socket).collect(), |f| f.inputs.keys().collect());
			for ident in all {
				let vector = r.split.get(ident);
				let there = h.inputs.iter().any(|s| s.str("identifier") == *ident && (vector.is_none() || s.str("idname").starts_with("NodeSocketVector")));
				if there || r.take.iter().any(|t| t.1 == *ident) || r.none.contains(ident) {
					continue;
				}
				let Some(v) = self.then(h, ident) else { continue };
				match (vector, v) {
					(Some(names), Value::Vec3(v)) => node.inputs.extend(names.iter().zip(v.to_array()).map(|(n, v)| (n.clone(), Value::Float(v as f64)))),
					(_, v) => {
						let name = r.inputs.get(ident).unwrap_or(ident);
						if let Some(s) = def.as_ref().and_then(|d| d.inputs.iter().find(|s| s.name == *name))
							&& let Some(v) = super::trees::fit(v, s)
						{
							node.inputs.insert(name.clone(), v);
						}
					}
				}
			}
		}
		for (ident, names) in &r.split {
			let Some(s) = h.inputs.iter().find(|s| s.str("identifier") == *ident) else { continue };
			if h.n.version() < 500 && !s.str("idname").starts_with("NodeSocketVector") {
				continue;
			}
			node.inputs.remove(ident);
			let v = match self.held(s, Some((&h.n, &h.id))) { Some(Value::Vec3(v)) => v.to_array(), Some(v) => [v.as_f64().unwrap_or(0.0) as f32; 3], None => continue };
			for (n, v) in names.iter().zip(v) {
				node.inputs.insert(n.clone(), Value::Float(v as f64));
			}
			if fed(s)
				&& let Ok(mut m) = graph::new_node("separate_xyz")
			{
				m.location = node.location - Vec2::new(170.0, 40.0);
				m.frame = node.frame;
				let id = t.add(m);
				for (n, k) in names.iter().zip(["X", "Y", "Z"]) {
					t.link(id, k, h.nid, n, false);
				}
				at.insert(s.address_of(), (id, "Vector".into(), false));
			}
		}
		for (name, k) in &r.by {
			changed(h, node, t, at, fed, name, *k, 0.0);
		}
	}
}
/// A number in other units, times `k` and plus `add`: worked out where it is written down, by a node where it comes from a link.
#[allow(clippy::too_many_arguments, reason = "the pieces of a graph that is being built")]
fn changed(h: &Half, node: &mut Node, t: &mut NodeTree, at: &mut Sockets, fed: &dyn Fn(&At) -> bool, name: &str, k: f64, add: f64) {
	if let Some(v) = node.inputs.get_mut(name)
		&& let Some(x) = v.as_f64()
	{
		*v = Value::Float(x * k + add);
	}
	let Some(s) = h.inputs.iter().find(|s| fed(s) && at.get(&s.address_of()).is_some_and(|a| a.0 == h.nid && a.1 == *name)) else { return };
	if let Ok(mut m) = graph::new_node("math") {
		m.location = node.location - Vec2::new(170.0, 80.0);
		m.frame = node.frame;
		m.params.insert("operation".into(), Value::Str("multiply_add".into()));
		m.inputs.insert("B".into(), Value::Float(k));
		m.inputs.insert("C".into(), Value::Float(add));
		let id = t.add(m);
		t.link(id, "Value", h.nid, name, false);
		at.insert(s.address_of(), (id, "A".into(), false));
	}
}
/// A node of ours in front of an input: what came to the socket goes through it.
#[allow(clippy::too_many_arguments, reason = "names of the sockets on both sides")]
fn before<'t>(h: &Half, node: &Node, t: &'t mut NodeTree, at: &mut Sockets, ident: &str, name: &str, kind: &str, i: &str, o: &str) -> Option<&'t mut Node> {
	let s = h.inputs.iter().find(|s| s.str("identifier") == ident)?;
	let mut m = graph::new_node(kind).ok()?;
	m.location = node.location - Vec2::new(180.0, 0.0);
	m.frame = node.frame;
	if let Some(v) = node.inputs.get(name) {
		m.inputs.insert(i.into(), v.clone());
	}
	let id = t.add(m);
	t.link(id, o, h.nid, name, false);
	at.insert(s.address_of(), (id, i.into(), false));
	t.node_mut(id)
}
/// A node of ours behind an output: whoever took it takes that of the new one.
fn behind<'t>(h: &Half, node: &Node, t: &'t mut NodeTree, at: &mut Sockets, kind: &str, i: &str, o: &str) -> Option<&'t mut Node> {
	let s = h.outputs.first()?;
	let mut m = graph::new_node(kind).ok()?;
	m.location = node.location + Vec2::new(180.0, -40.0);
	m.frame = node.frame;
	let id = t.add(m);
	let from = at.get(&s.address_of())?.1.clone();
	t.link(h.nid, &from, id, i, false);
	at.insert(s.address_of(), (id, o.into(), false));
	t.node_mut(id)
}
