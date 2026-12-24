//! Materials, worlds, pictures and node groups.
use super::file::At;
use super::{Import, map, rna, trees, v3, v4};
use crate::common::{self, Look};
use r3d_core::{AlphaMode, ColorSpace, DisplacementMode, Id, IfaceSocket, Image, ImageSource, Material, NodeGroup, Pixels, TreeKind, Value, World, WorldKind};
use r3d_nodes::graph;
use glam::Vec3;
use rustc_hash::FxHashMap;

impl<'a> Import<'a> {
	// ---- pictures
	pub fn image(&mut self, a: &At<'a>) -> Option<Id<Image>> {
		let k = a.address_of();
		if let Some(i) = self.images.get(&k) {
			return Some(*i);
		}
		let name = a.id();
		let called = a.str("colorspace_settings.name");
		let space = match called.as_str() { "sRGB" | "" => ColorSpace::Srgb, "Non-Color" | "Raw" => ColorSpace::Data, "ACEScg" => ColorSpace::Acescg, "Linear Rec.709" | "scene_linear" | "Linear" => ColorSpace::Linear, _ => ColorSpace::Srgb };
		let packed = a.list("packedfiles").first().and_then(|p| p.ptr("packedfile")).or_else(|| a.ptr("packedfile"));
		let source = rna::word(a, "Image", "source");
		let path = a.file(&a.str("name"));
		let shown = path.display().to_string();
		let id = if source == "generated" {
			let (w, h) = (a.i("gen_x").clamp(1, 16384) as i32, a.i("gen_y").clamp(1, 16384) as i32);
			self.doc.images.add(Image { name: name.clone(), source: ImageSource::Generated, color_space: space, width: w, height: h, generated_color: v4(a, "gen_color"), ..Default::default() })
		} else {
			let bytes = packed.map(|p| p.raw("data").to_vec()).filter(|b| !b.is_empty()).or_else(|| {
				// tiles: the first one stands for all
				let p = shown.replace("<UDIM>", "1001");
				std::fs::read(p).ok()
			});
			let made = bytes.map(|b| common::image(self.doc, &name, &b, &shown, space));
			match made {
				Some(Ok(i)) => {
					if let Some(x) = self.doc.images.get_mut(i) {
						if let (ColorSpace::Srgb, Pixels::F32(b)) = (space, &x.pixels) {
							// floats that say they are written like a screen: light from here on
							let light = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
							x.pixels = Pixels::F32(b.iter().enumerate().map(|(k, v)| if k % 4 == 3 { *v } else { light(*v) }).collect::<Vec<f32>>().into());
						} else if space != ColorSpace::Srgb {
							x.color_space = space;
						}
					}
					if !matches!(called.as_str(), "" | "sRGB" | "Non-Color" | "Raw" | "ACEScg" | "Linear Rec.709" | "scene_linear" | "Linear") {
						self.note(format!("the picture {name} is read as sRGB, its colour space {called} is not known"));
					}
					i
				}
				lost => {
					self.note(match lost { Some(Err(e)) => format!("the picture {name} cannot be read ({shown}): {}", e.root_cause()), _ => format!("the picture {name} was not found at {shown}") });
					self.doc.images.add(Image { name: name.clone(), path: shown, source: ImageSource::File, color_space: space, ..Default::default() })
				}
			}
		};
		if let Some(x) = self.doc.images.get_mut(id) {
			x.premultiplied = rna::word(a, "Image", "alpha_mode") == "premul";
		}
		self.images.insert(k, id);
		Some(id)
	}

	// ---- materials
	pub fn material(&mut self, a: &At<'a>) -> Id<Material> {
		let k = a.address_of();
		if let Some(m) = self.materials.get(&k) {
			return *m;
		}
		// the place first: nodes may lead back here
		let id = self.doc.materials.add(Material { name: a.id(), ..Default::default() });
		self.materials.insert(k, id);
		let color = v4(a, "r");
		let tree = a.ptr("nodetree").filter(|t| (a.i("use_nodes") != 0 || a.version() >= 500) && !t.list("nodes").is_empty());
		let mut m = match tree {
			Some(t) => Material { nodes: self.tree(&t, TreeKind::Shader, id.into()), ..Default::default() },
			None => common::material(&Look { base: color.truncate().extend(1.0), metallic: a.f("metallic"), roughness: if a.has("roughness") { a.f("roughness") } else { 0.5 }, double_sided: true, ..Default::default() }),
		};
		m.name = self.doc.materials.get(id).map(|m| m.name.clone()).unwrap_or_default();
		(m.viewport_color, m.viewport_metallic, m.viewport_roughness) = (color, a.f("metallic"), a.f("roughness"));
		m.backface_culling = rna::yes(a, "Material", "use_backface_culling");
		m.pass_index = a.i("index") as i32;
		m.displacement = match rna::word(a, "Material", "displacement_method").as_str() { "displacement" => DisplacementMode::Displacement, "both" => DisplacementMode::Both, _ => DisplacementMode::Bump };
		if a.version() < 402 {
			// opaque 0, clip 3, hashed 4, blend 5
			m.alpha_mode = match a.i("blend_method") { 3 => AlphaMode::Clip, 5 => AlphaMode::Blend, _ => m.alpha_mode };
			m.alpha_clip = a.f("alpha_threshold");
		} else if a.i("surface_render_method") == 1 {
			m.alpha_mode = AlphaMode::Blend;
		}
		m.props = self.props(a);
		*self.doc.materials.get_mut(id).unwrap() = m;
		id
	}
	pub fn world(&mut self, a: &At<'a>) -> Id<World> {
		let k = a.address_of();
		if let Some(w) = self.worlds.get(&k) {
			return *w;
		}
		let id = self.doc.worlds.add(World { name: a.id(), ..Default::default() });
		self.worlds.insert(k, id);
		let mut w = World { name: self.doc.worlds.get(id).map(|w| w.name.clone()).unwrap_or_default(), kind: WorldKind::Color, color: v3(a, "horr"), strength: 1.0, light_group: a.ptr("lightgroup").map(|g| g.str("name")).unwrap_or_default(), ..Default::default() };
		if let Some(t) = a.ptr("nodetree").filter(|t| (a.i("use_nodes") != 0 || a.version() >= 500) && !t.list("nodes").is_empty()) {
			w.nodes = self.tree(&t, TreeKind::Shader, id.into());
			// one background, plain or with a picture round it, needs no shader of its own
			let one = |k: &str| { let mut l = w.nodes.nodes.iter().filter(|n| n.kind == k); l.next().filter(|_| l.next().is_none()) };
			let turned = one("mapping").is_none_or(|m| {
				let three = |k: &str, or: Vec3| if let Some(Value::Vec3(v)) = m.inputs.get(k) { *v } else { or };
				let (l, r) = (three("Location", Vec3::ZERO), three("Rotation", Vec3::ZERO));
				l == Vec3::ZERO && r.truncate() == glam::Vec2::ZERO && three("Scale", Vec3::ONE) == Vec3::ONE && w.nodes.nodes.iter().all(|n| n.kind != "tex_coord" || w.nodes.links.iter().all(|l| l.from != n.id || l.from_socket == "Generated"))
			});
			let plain = |n: &r3d_core::Node| n.params.get("projection").is_none_or(|p| p == &Value::Str("equirectangular".into())) && n.params.get("interpolation").is_none_or(|p| p == &Value::Str("linear".into()));
			let simple = turned && w.nodes.nodes.iter().all(|n| matches!(n.kind.as_str(), "background" | "output_world" | "mapping" | "tex_coord" | "frame" | "reroute") || n.kind == "tex_environment" && plain(n));
			let mut kind = WorldKind::Nodes;
			if let (true, Some(b)) = (simple, one("background")) {
				let strength = b.inputs.get("Strength").and_then(Value::as_f64).unwrap_or(1.0) as f32;
				if let Some(e) = one("tex_environment") {
					if let Some(Value::Ref(i)) = e.params.get("image")
						&& let Some(i) = i.id::<Image>()
					{
						kind = WorldKind::Hdri;
						(w.image, w.strength) = (i, strength);
						// the other way round when directions are turned instead of the picture
						if let Some(m) = one("mapping")
							&& let Some(Value::Vec3(r)) = m.inputs.get("Rotation")
						{
							w.rotation = if m.params.get("type") == Some(&Value::Str("texture".into())) { r.z } else { -r.z };
						}
					}
				} else if w.nodes.input_link(b.id, "Color").is_none() {
					kind = WorldKind::Color;
					w.color = match b.inputs.get("Color") { Some(Value::Vec3(c)) => *c, Some(Value::Vec4(c)) => c.truncate(), _ => w.color };
					w.strength = strength;
				}
			}
			w.kind = kind;
		}
		*self.doc.worlds.get_mut(id).unwrap() = w;
		id
	}
	pub fn group(&mut self, a: &At<'a>, kind: TreeKind) -> Id<NodeGroup> {
		let k = a.address_of();
		if let Some(g) = self.groups.get(&k) {
			return *g;
		}
		let id = self.doc.node_groups.add(NodeGroup { name: a.id(), ..Default::default() });
		self.groups.insert(k, id);
		// who calls it wants its sockets, even from inside of it
		let kind = match a.str("idname").as_str() { "GeometryNodeTree" => TreeKind::Geometry, "ShaderNodeTree" => TreeKind::Shader, "CompositorNodeTree" => TreeKind::Compositor, _ => kind };
		let interface = self.interface(a);
		if let Some(g) = self.doc.node_groups.get_mut(id) {
			(g.nodes.kind, g.nodes.interface) = (kind, interface);
		}
		let t = self.tree(a, kind, id.into());
		let props = self.props(a);
		let g = self.doc.node_groups.get_mut(id).unwrap();
		(g.nodes, g.description, g.props) = (t, a.str("description"), props);
		id
	}
	/// Sockets of a group. How the file calls them is kept for nodes and modifiers.
	pub fn interface(&mut self, a: &At<'a>) -> Vec<IfaceSocket> {
		let mut out: Vec<IfaceSocket> = Vec::new();
		let mut faces: [FxHashMap<String, String>; 2] = Default::default();
		let key = a.address_of();
		let mut add = |ident: String, mut s: IfaceSocket, output: bool| {
			s.output = output;
			let same = |out: &[IfaceSocket], n: &str| out.iter().any(|x| x.output == output && x.name == n);
			if same(&out, &s.name) || s.name.is_empty() {
				let panel = s.panel.rsplit('/').next().unwrap_or("").to_string();
				let name = if s.name.is_empty() { "Socket".to_string() } else if panel.is_empty() { s.name.clone() } else { format!("{panel} {}", s.name) };
				s.name = if same(&out, &name) { (1..).map(|i| format!("{name}.{i:03}")).find(|n| !same(&out, n)).unwrap() } else { name };
			}
			faces[output as usize].insert(ident, s.name.clone());
			out.push(s);
		};
		if a.has("tree_interface") {
			let word = |p: &At, what: &str| match map::place("@NodeTreeInterfaceSocket", what).and_then(|w| rna::read(p, w)) {
				Some(rna::Got::Word(w)) => w,
				_ => String::new(),
			};
			let mut todo: Vec<(At<'a>, String)> = a.part("tree_interface.root_panel").into_iter().map(|p| (p, String::new())).collect();
			while let Some((p, up)) = todo.pop() {
				if p.name() == "bNodeTreeInterfacePanel" {
					let here = match (up.as_str(), p.str("name")) { (_, n) if n.is_empty() => up, ("", n) => n, (u, n) => format!("{u}/{n}") };
					let l = p.pointers("items_array", p.i("items_num").max(0) as usize);
					todo.extend(l.into_iter().rev().flatten().map(|x| (x, here.clone())));
				} else if p.name() == "bNodeTreeInterfaceSocket" {
					let kind = trees::kind_named(&p.str("socket_type"));
					let d = p.ptr("socket_data");
					let v = d.and_then(|d| match d.name() {
						"bNodeSocketValueMenu" => {
							let k = d.i("value");
							self.menu_of(a, &p.str("identifier"), 0).into_iter().find(|w| w.0 == k).map(|w| Value::Str(w.1))
						}
						_ => self.value_of(&d),
					});
					let range = d.filter(|d| d.has("min") && d.has("max")).map(|d| (d.num("min").unwrap_or(0.0), d.num("max").unwrap_or(1.0)));
					// without limits the file has the largest numbers there are
					let real = |v: f64| (v.abs() < 1e9).then_some(v);
					let s = IfaceSocket {
						name: p.str("name"),
						kind: kind.name().into(),
						default: v.unwrap_or_else(|| graph::start_value(kind)),
						min: range.and_then(|r| real(r.0)),
						max: range.and_then(|r| real(r.1)),
						desc: p.str("description"),
						implicit: Some(word(&p, "default_input")).filter(|w| w != "value").unwrap_or_default(),
						panel: up,
						attribute: p.str("default_attribute_name"),
						domain: if p.i("flag") & 2 != 0 { word(&p, "attribute_domain") } else { Default::default() },
						unit: match word(&p, "subtype").as_str() { "angle" | "euler" => "angle", "distance" | "translation" => "length", "factor" | "percentage" => "factor", "time" | "time_absolute" => "time", _ => "" }.into(),
						output: false,
					};
					for (bit, output) in [(1, false), (2, true)] {
						if p.i("flag") & bit != 0 {
							add(p.str("identifier"), s.clone(), output);
						}
					}
				}
			}
		} else {
			for (l, output) in [("inputs", false), ("outputs", true)] {
				for s in a.list(l) {
					let kind = trees::kind_named(&s.str("idname"));
					let v = self.held(&s, None);
					add(s.str("identifier"), IfaceSocket { name: s.str("name"), kind: kind.name().into(), default: v.unwrap_or_else(|| graph::start_value(kind)), attribute: s.str("default_attribute_name"), ..Default::default() }, output);
				}
			}
		}
		let [i, o] = faces;
		self.faces.insert((key, false), i);
		self.faces.insert((key, true), o);
		out
	}
}
