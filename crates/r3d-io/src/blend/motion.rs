//! Actions, drivers and NLA tracks, and the way from the property paths of the file to ours.
use super::file::At;
use super::rna::{self, Got};
use super::{Import, join, pick, quoted};
use r3d_core::defs::{self, DefKind};
use r3d_core::reflect::{seg, walk};
use r3d_core::{Action, AnimData, DataKind, DataRef, Driver, DriverVar, FCurve, FModifier, Id, Keyframe, LightKind, Mesh, NlaExtend, NlaKind, NlaStrip, NlaTrack, Object, PropMap, Reflect, Samples, Value, World, WorldKind};

/// A piece of a path: name, ["name"], [3].
#[derive(Clone, Debug, PartialEq)]
enum Tok {
	N(String),
	S(String),
	I(usize),
}
use Tok::{I, N, S};
fn tokens(p: &str) -> Option<Vec<Tok>> {
	let mut out = Vec::new();
	let mut r = p;
	while !r.is_empty() {
		if let Some((s, rest)) = quoted(r) {
			out.push(S(s));
			r = rest;
		} else if let Some(x) = r.strip_prefix('[') {
			let (n, rest) = x.split_once(']')?;
			out.push(I(n.parse().ok()?));
			r = rest;
		} else {
			let x = r.trim_start_matches('.');
			let n = x.find(['.', '[']).unwrap_or(x.len());
			if n == 0 {
				return None;
			}
			out.push(N(x[..n].into()));
			r = &x[n..];
		}
	}
	Some(out)
}
/// Where a curve leads: block, path, factor of the values.
type Goal = (DataRef, Vec<String>, f64);

/// Names that are different here.
fn renamed(kind: DataKind, p: &str) -> &[&'static str] {
	match (kind, p) {
		(_, "delta_rotation_euler") => &["delta_rotation"],
		(DataKind::Object, "empty_display_size") => &["empty_size"],
		(DataKind::Light, "energy") => &["power"],
		(DataKind::Light, "shadow_soft_size") => &["radius"],
		(DataKind::Light, "size") => &["size_x"],
		(DataKind::Camera, "shift_x") => &["shift", "0"],
		(DataKind::Camera, "shift_y") => &["shift", "1"],
		(DataKind::Curve, "bevel_factor_start") => &["bevel_start"],
		(DataKind::Curve, "bevel_factor_end") => &["bevel_end"],
		(DataKind::Curve, "size") => &["text", "size"],
		(DataKind::Material, "diffuse_color") => &["viewport_color"],
		(DataKind::Material, "metallic") => &["viewport_metallic"],
		(DataKind::Material, "roughness") => &["viewport_roughness"],
		(DataKind::Mesh, "eval_time") => &["shape_time"],
		_ => &[],
	}
}
fn dof(p: &str) -> &str {
	match p {
		"use_dof" => "enabled",
		"focus_distance" => "distance",
		"aperture_fstop" => "fstop",
		"aperture_blades" => "blades",
		"aperture_rotation" => "rotation",
		"aperture_ratio" => "ratio",
		p => p,
	}
}
fn text(l: &[&str]) -> Vec<String> {
	l.iter().map(|s| s.to_string()).collect()
}

impl<'a> Import<'a> {
	/// Follows a path of the file. `index` is the place inside of a vector.
	fn goals(&mut self, mut of: DataRef, path: &str, mut index: usize) -> Vec<Goal> {
		let Some(mut t) = tokens(path) else { return vec![] };
		// ---- over to another block
		loop {
			match &t[..] {
				[N(d), _, ..] if d == "data" && of.kind == DataKind::Object => {
					let Some(d) = self.doc.objects.get(of.id().unwrap_or(Id::NONE)).and_then(|o| o.data) else { return vec![] };
					of = d;
					t.remove(0);
				}
				[N(d), _, ..] if d == "shape_keys" && of.kind == DataKind::Mesh => {
					t.remove(0);
				}
				[N(d), N(_), ..] if d == "node_tree" => {
					t.remove(0);
				}
				[N(d), I(n), N(m), _, ..] if d == "material_slots" && m == "material" => {
					let Some(m) = self.doc.objects.get(of.id().unwrap_or(Id::NONE)).and_then(|o| o.material_slots.get(*n).copied().filter(|m| *m != Id::NONE).or_else(|| o.data.and_then(|d| d.id::<Mesh>()).and_then(|d| self.doc.meshes.get(d)?.materials.get(*n).copied()))) else { return vec![] };
					of = m.into();
					t.drain(..3);
				}
				_ => break,
			}
		}
		// ---- the index may be written into the path
		if let [.., a, b] = &t[..] {
			let quat = matches!(a, N(a) if a == "rotation_quaternion");
			let i = match (a, b) {
				(N(a), I(i)) if !matches!(a.as_str(), "inputs" | "outputs" | "elements" | "key_blocks" | "splines" | "bones" | "nodes" | "constraints" | "modifiers") => Some(*i),
				(S(_), I(i)) => Some(*i),
				(N(_), N(c)) if c.len() == 1 => if quat { "wxyz" } else { "xyzw" }.find(c.as_str()).or_else(|| "rgba".find(c.as_str())),
				_ => None,
			};
			if let Some(i) = i {
				index = i;
				t.pop();
			}
		}
		let Some((segs, factor)) = self.place(of, &t, &mut index) else { return vec![] };
		let mut out = Vec::new();
		for mut p in segs {
			let mut f = factor.unwrap_or_else(|| self.unit(of, &p));
			let Some(v) = self.doc.block(of).and_then(|b| walk(b, &p).ok()).map(|x| x.value()) else { continue };
			match v {
				Value::Vec2(_) | Value::Vec3(_) | Value::Vec4(_) | Value::List(_) => {
					// theirs: w x y z and angle x y z, ours: x y z w and x y z angle
					let turned = matches!(p.last().map(String::as_str), Some("rotation_quaternion" | "rotation_axis_angle"));
					let i = if turned { (index + 3) % 4 } else { index };
					p.push(i.to_string());
					if self.doc.block(of).is_none_or(|b| walk(b, &p).is_err()) {
						continue;
					}
				}
				v if v.as_f64().is_some() => {}
				_ => continue,
			}
			if let (DataKind::Light, Some("power")) = (of.kind, p.first().map(String::as_str))
				&& self.doc.lights.get(of.id().unwrap_or(Id::NONE)).is_some_and(|l| l.kind != LightKind::Sun)
			{
				f = (self.scale * self.scale) as f64;
			}
			out.push((of, p, f));
		}
		out
	}
	/// Lengths follow the scale of the import.
	fn unit(&self, of: DataRef, p: &[String]) -> f64 {
		if self.scale == 1.0 {
			return 1.0;
		}
		let Some((name, head)) = p.split_last() else { return 1.0 };
		let length = self.doc.block(of).and_then(|b| if head.is_empty() { Some(b) } else { walk(b, head).ok() }).is_some_and(|b| b.fields().iter().any(|f| f.name == *name && f.unit == "length"));
		let by_def = |k: DefKind| {
			let kind = self.doc.block(of).and_then(|b| walk(b, &[p[0].clone(), p[1].clone(), "kind".into()]).ok()).map(|v| v.value());
			matches!(kind, Some(Value::Str(k2)) if defs::def(k, &k2).is_some_and(|d| d.prop(name).is_some_and(|p| p.unit == "length")))
		};
		let length = length || (p.len() == 4 && p[2] == "params" && ((p[0] == "modifiers" && by_def(DefKind::Modifier)) || (p[0] == "constraints" && by_def(DefKind::Constraint))));
		if length { self.scale as f64 } else { 1.0 }
	}
	/// Paths inside of the block, without the index of a vector. More than one if one of theirs sets several of ours.
	#[allow(clippy::type_complexity)]
	fn place(&mut self, of: DataRef, t: &[Tok], index: &mut usize) -> Option<(Vec<Vec<String>>, Option<f64>)> {
		let one = |p: Vec<String>| Some((vec![p], None));
		match t {
			[S(p)] => one(text(&["props", p])),
			[N(a), N(b), S(bone), rest @ ..] if a == "pose" && b == "bones" => {
				let mut p = text(&["pose", bone]);
				match rest {
					[S(x)] => p.extend(text(&["props", x])),
					[N(c), ..] if c == "constraints" => p.extend(self.of_constraint(of, &p, rest, index)?),
					[N(x)] => p.push(x.clone()),
					_ => return None,
				}
				one(p)
			}
			[N(c), ..] if c == "constraints" => one(self.of_constraint(of, &[], t, index)?),
			// inputs of a group a modifier runs, old way and new way
			[N(c), S(m), S(s)] if c == "modifiers" => one(self.of_group(of, m, s)?),
			[N(c), S(m), N(p), N(i), N(s), N(_)] if c == "modifiers" && p == "properties" && i == "inputs" => one(self.of_group(of, m, s)?),
			[N(c), S(m), N(p), rest @ ..] if c == "modifiers" => {
				let head = text(&["modifiers", m]);
				if matches!(p.as_str(), "show_viewport" | "show_render") {
					return one([head, vec![p.clone()]].concat());
				}
				let _ = rest;
				one([head, self.param(of, &["modifiers", m], p, index)?].concat())
			}
			[N(k), S(name), N(p)] if k == "key_blocks" => one(text(&["shape_keys", name, p])),
			[N(k), I(i), N(p)] if k == "key_blocks" => one(text(&["shape_keys", &i.to_string(), p])),
			[N(k), S(name), N(p)] if k == "bones" => one(text(&["bones", name, p])),
			[N(k), I(i), N(b), I(j), N(p)] if k == "splines" && matches!(b.as_str(), "bezier_points" | "points") => {
				let p = match p.as_str() { "handle_left" => "left", "handle_right" => "right", p => p };
				Some((vec![text(&["splines", &i.to_string(), "points", &j.to_string(), p])], matches!(p, "co" | "left" | "right").then_some(self.scale as f64)))
			}
			[N(k), N(p)] if k == "dof" => one(text(&["dof", dof(p)])),
			[N(k), N(p)] if k == "view_settings" => one(text(&["grade", p])),
			[N(k), N(p)] if k == "render" => {
				one(text(&["render", match p.as_str() { "resolution_x" => "width", "resolution_y" => "height", "resolution_percentage" => "scale", "motion_blur_shutter" => "shutter", p => p }]))
			}
			[N(k), N(p)] if k == "cycles" => one(text(&["render", p])),
			[N(k), S(name), rest @ ..] if k == "nodes" => self.of_node(of, name, rest, index),
			[N(p)] => {
				let alias = renamed(of.kind, p);
				let mut l = vec![if alias.is_empty() { vec![p.clone()] } else { text(alias) }];
				// one size for both sides of a square
				if p == "size" && self.doc.lights.get(of.id().unwrap_or(Id::NONE)).is_some_and(|l| l.size_x == l.size_y) {
					l.push(text(&["size_y"]));
				}
				Some((l, None))
			}
			_ => None,
		}
	}
	fn of_constraint(&mut self, of: DataRef, before: &[String], t: &[Tok], index: &mut usize) -> Option<Vec<String>> {
		let [_, S(name), N(p)] = t else { return None };
		let mut out = text(&["constraints", name]);
		if matches!(p.as_str(), "influence" | "mute") {
			out.push(p.clone());
			return Some(out);
		}
		let head: Vec<String> = [before, &out[..]].concat();
		let head: Vec<&str> = head.iter().map(String::as_str).collect();
		out.extend(self.param(of, &head, p, index)?);
		Some(out)
	}
	/// Parameter of a modifier or a constraint; one of three switches has a name of its own here.
	fn param(&self, of: DataRef, head: &[&str], p: &str, index: &mut usize) -> Option<Vec<String>> {
		let b = self.doc.block(of)?;
		let ends = [p.to_string(), format!("{p}_{}", ["x", "y", "z"].get(*index).unwrap_or(&"x"))];
		for (i, e) in ends.iter().enumerate() {
			let own = text(&["params", e]);
			if walk(b, &[text(head), own.clone()].concat()).is_ok() {
				if i == 1 {
					*index = 0;
				}
				return Some(own);
			}
		}
		None
	}
	fn of_group(&self, of: DataRef, m: &str, socket: &str) -> Option<Vec<String>> {
		let o = self.doc.objects.get(of.id()?)?;
		let g = o.modifiers.iter().find(|x| x.name == m)?.params.get("group")?.as_ref()?.id()?;
		let at = self.groups.iter().find(|x| *x.1 == g)?.0;
		Some(text(&["modifiers", m, "params", self.faces.get(&(*at, false))?.get(socket)?]))
	}
	#[allow(clippy::type_complexity)]
	fn of_node(&mut self, of: DataRef, name: &str, rest: &[Tok], index: &mut usize) -> Option<(Vec<Vec<String>>, Option<f64>)> {
		let head = text(&["nodes", name]);
		let there = |me: &Self, l: &[&str]| { let p = [head.clone(), text(l)].concat(); me.doc.block(of).is_some_and(|b| walk(b, &p).is_ok()).then_some(p) };
		let p = match rest {
			[N(i), I(n), N(v)] if i == "inputs" && v == "default_value" => {
				let s = self.inputs.get(&(of, name.to_string(), *n))?.clone();
				if let Some(w) = of.id::<World>().filter(|_| of.kind == DataKind::World)
					&& let Some(w) = self.doc.worlds.get_mut(w)
					&& w.kind != WorldKind::Nodes
				{
					let kind = w.nodes.find(name).map(|n| n.kind.as_str());
					match (kind, s.as_str(), w.kind) {
						(Some("background"), "Strength", _) => return Some((vec![text(&["strength"])], None)),
						(Some("background"), "Color", WorldKind::Color) => return Some((vec![text(&["color"])], None)),
						_ => w.kind = WorldKind::Nodes,
					}
				}
				there(self, &["inputs", &s]).or_else(|| there(self, &["params", &s]))?
			}
			[N(o), I(_), N(v)] if o == "outputs" && v == "default_value" => ["value", "color", "direction"].iter().find_map(|p| there(self, &["params", p]))?,
			[N(r), N(e), I(n), N(p)] if r == "color_ramp" && e == "elements" => match p.as_str() {
				"position" => there(self, &["params", "stops", &n.to_string(), "0"])?,
				// the colour is spread over the numbers after the position
				"color" => {
					*index += 1;
					there(self, &["params", "stops", &n.to_string()])?
				}
				_ => return None,
			},
			[N(p)] => {
				let own = self.settings.get(&(of, name.to_string(), p.clone())).cloned();
				own.and_then(|q| there(self, &["params", &q])).or_else(|| there(self, &["params", p])).or_else(|| there(self, &[p]))?
			}
			_ => return None,
		};
		Some((vec![p], None))
	}

	// ---- curves
	fn keys(c: &At<'a>) -> Vec<Keyframe> {
		let l = c.array("bezt");
		let Some(first) = l.first() else { return vec![] };
		let place = |p: &str| first.leaf(p).map(|l| (l.offset - first.o, l.size));
		let v = place("vec").map_or(0, |v| v.0);
		let [ipo, h1, h2, easing, kind, back, amp, per, f1, f2, f3] = ["ipo", "h1", "h2", "easing", "hide", "back", "amplitude", "period", "f1", "f2", "f3"].map(place);
		let data = c.data();
		let word = |prop: &str| -> Vec<(i64, String)> { rna::table().get("Keyframe").and_then(|t| t.props.get(prop)?[2].as_object()).map(|o| o.iter().filter_map(|(k, v)| Some((v.as_i64()?, k.clone()))).collect()).unwrap_or_default() };
		let (interps, eases, hands, kinds) = (word("interpolation"), word("easing"), word("handle_left_type"), word("type"));
		fn of<T: Reflect + Default + Copy>(l: &[(i64, String)]) -> Vec<(i64, T)> {
			l.iter().filter_map(|(i, w)| Some((*i, pick::<T>(w)?))).collect()
		}
		let (interps, eases, hands, kinds) = (of(&interps), of(&eases), of(&hands), of(&kinds));
		fn get<T: Default + Copy>(l: &[(i64, T)], v: i64) -> T {
			l.iter().find(|x| x.0 == v).map(|x| x.1).unwrap_or_default()
		}
		l.iter().map(|k| {
			let f = |o: usize| f32::from_le_bytes(data[k.o + o..k.o + o + 4].try_into().unwrap()) as f64;
			let b = |p: Option<(usize, usize)>| p.map_or(0, |(o, n)| if n == 2 { i16::from_le_bytes([data[k.o + o], data[k.o + o + 1]]) as i64 } else { data[k.o + o] as i64 });
			let g = |p: Option<(usize, usize)>| p.map_or(0.0, |p| f(p.0) as f32);
			let (x, y) = (f(v + 12), f(v + 16));
			Keyframe {
				frame: x,
				value: y,
				interp: get(&interps, b(ipo)),
				easing: get(&eases, b(easing)),
				left_type: get(&hands, b(h1)),
				right_type: get(&hands, b(h2)),
				left_x: f(v) - x,
				left_y: f(v + 4) - y,
				right_x: f(v + 24) - x,
				right_y: f(v + 28) - y,
				back: g(back),
				// zero is a swing of nothing there and of the full height here
				amplitude: g(amp).max(1e-6),
				period: g(per),
				kind: get(&kinds, b(kind)),
				selected: b(f2) & 1 != 0,
				selected_left: b(f1) & 1 != 0,
				selected_right: b(f3) & 1 != 0,
			}
		}).collect()
	}
	fn curve_of(&mut self, c: &At<'a>, factor: f64) -> FCurve {
		let y = |p: &str| rna::yes(c, "FCurve", p);
		let mut x = FCurve { mute: y("mute"), locked: y("lock"), hidden: y("hide"), group: c.str("grp>name"), extrapolation: pick(&rna::word(c, "FCurve", "extrapolation")).unwrap_or_default(), keys: Self::keys(c).into(), ..Default::default() };
		if x.keys.is_empty() {
			let l = c.array("fpt");
			if !l.is_empty() {
				x.samples = Some(Samples { grid: l.iter().map(|p| p.f("vec") as f64).collect::<Vec<_>>().into(), values: l.iter().map(|p| p.f("vec[1]") as f64 * factor).collect::<Vec<_>>().into() });
			}
		}
		if factor != 1.0 {
			for k in &mut x.keys {
				k.value *= factor;
				k.left_y *= factor;
				k.right_y *= factor;
			}
		}
		for m in c.list("modifiers") {
			x.modifiers.extend(self.curve_modifier(&m, factor));
		}
		x
	}
	fn curve_modifier(&mut self, m: &At<'a>, factor: f64) -> Option<FModifier> {
		let data = m.ptr("data")?;
		let (kind, ty) = match data.name() {
			"FMod_Cycles" => ("cycles", "FM_CYCLES"),
			"FMod_Noise" => ("noise", "FM_NOISE"),
			"FMod_Generator" => ("generator", "FM_GENERATOR"),
			"FMod_FunctionGenerator" => ("function", "FM_FNGENERATOR"),
			"FMod_Envelope" => ("envelope", "FM_ENVELOPE"),
			"FMod_Limits" => ("limits", "FM_LIMITS"),
			"FMod_Stepped" => ("stepped", "FM_STEPPED"),
			n => {
				self.note(format!("the curve modifier {} does not exist here", n.trim_start_matches("FMod_")));
				return None;
			}
		};
		let num = |p: &str| match rna::get(m, ty, p) {
			Some(Got::Num(v)) => v,
			Some(Got::Int(v)) => v as f64,
			_ => 0.0,
		};
		let yes = |p: &str| rna::yes(m, ty, p);
		let word = |p: &str| Value::Str(rna::word(m, ty, p));
		let val = |p: &str| Value::Float(num(p));
		let tall = |p: &str| Value::Float(num(p) * factor);
		let mut p = PropMap::new();
		let mut set = |k: &str, v: Value| p.insert(k.into(), v);
		if yes("use_restricted_range") {
			set("use_range", Value::Bool(true));
			for (a, b) in [("start", "frame_start"), ("end", "frame_end"), ("blend_in", "blend_in"), ("blend_out", "blend_out")] {
				set(a, val(b));
			}
		}
		match kind {
			"cycles" => {
				for (a, b) in [("before", "mode_before"), ("after", "mode_after")] {
					set(a, word(b));
				}
				for a in ["cycles_before", "cycles_after"] {
					set(a, val(a));
				}
			}
			"noise" => {
				set("blend", word("blend_type"));
				let grows = !matches!(rna::word(m, ty, "blend_type").as_str(), "multiply");
				set("strength", if grows { tall("strength") } else { val("strength") });
				for a in ["scale", "offset", "phase", "lacunarity", "roughness"] {
					set(a, val(a));
				}
				set("depth", Value::Int(num("depth") as i64));
				self.note("the noise of curves has other bumps here, with the same size and strength");
			}
			"generator" => {
				let raw: Vec<f64> = data.raw("coefficients").as_chunks().0.iter().take(data.i("arraysize").max(0) as usize).map(|b| f32::from_le_bytes(*b) as f64).collect();
				let mut l = raw.clone();
				if data.i("mode") == 1 {
					// (a x + b)(c x + d) ... multiplied out
					l = vec![1.0];
					for q in raw.as_chunks::<2>().0.iter().take(data.i("poly_order").max(0) as usize) {
						let mut n = vec![0.0; l.len() + 1];
						for (i, v) in l.iter().enumerate() {
							n[i] += v * q[1];
							n[i + 1] += v * q[0];
						}
						l = n;
					}
				}
				set("coefficients", Value::List(l.into_iter().map(|v| Value::Float(v * factor)).collect()));
				set("additive", Value::Bool(yes("use_additive")));
			}
			"function" => {
				set("function", word("function_type"));
				set("additive", Value::Bool(yes("use_additive")));
				for (a, v) in [("amplitude", tall("amplitude")), ("value_offset", tall("value_offset")), ("phase_multiplier", val("phase_multiplier")), ("phase_offset", val("phase_offset"))] {
					set(a, v);
				}
			}
			"envelope" => {
				for (a, b) in [("reference", "reference_value"), ("min", "default_min"), ("max", "default_max")] {
					set(a, tall(b));
				}
				set("points", Value::List(data.array("data").iter().map(|q| Value::List(vec![Value::Float(q.f("time") as f64), Value::Float(q.f("min") as f64 * factor), Value::Float(q.f("max") as f64 * factor)])).collect()));
			}
			"limits" => {
				for (a, b) in [("use_min", "use_min_y"), ("use_max", "use_max_y"), ("use_min_frame", "use_min_x"), ("use_max_frame", "use_max_x")] {
					set(a, Value::Bool(yes(b)));
				}
				for (a, v) in [("min", tall("min_y")), ("max", tall("max_y")), ("min_frame", val("min_x")), ("max_frame", val("max_x"))] {
					set(a, v);
				}
			}
			_ => {
				set("step", val("frame_step"));
				set("offset", val("frame_offset"));
				if yes("use_frame_start") || yes("use_frame_end") {
					set("use_range", Value::Bool(true));
					set("start", Value::Float(if yes("use_frame_start") { num("frame_start") } else { -1e6 }));
					set("end", Value::Float(if yes("use_frame_end") { num("frame_end") } else { 1e6 }));
				}
			}
		}
		Some(FModifier { name: Some(m.str("name")).filter(|n| !n.is_empty()).unwrap_or_else(|| kind.into()), kind: kind.into(), mute: yes("mute"), influence: if yes("use_influence") { m.f("influence") } else { 1.0 }, params: p })
	}

	// ---- actions
	/// The part of an action that belongs to `of`.
	fn action(&mut self, a: &At<'a>, slot: i64, of: DataRef) -> Option<Id<Action>> {
		let mut name = a.id();
		let sets = a.pointers("strip_keyframe_data_array", a.i("strip_keyframe_data_array_num").max(0) as usize);
		// files of newer versions repeat the curves in the old place for older programs
		let mut l = if sets.is_empty() { a.list("curves") } else { Vec::new() };
		let mut many = 0;
		for s in sets.into_iter().flatten() {
			for b in s.pointers("channelbag_array", s.i("channelbag_array_num").max(0) as usize).into_iter().flatten() {
				many += 1;
				if b.i("slot_handle") == slot {
					l.extend(b.pointers("fcurve_array", b.i("fcurve_array_num").max(0) as usize).into_iter().flatten());
				}
			}
		}
		if many > 1
			&& let Some(s) = a.pointers("slot_array", a.i("slot_array_num").max(0) as usize).into_iter().flatten().find(|s| s.i("handle") == slot)
		{
			name = format!("{name}.{}", s.str("name").get(2..).unwrap_or(""));
		}
		if l.is_empty() {
			return None;
		}
		let mut curves: Vec<FCurve> = Vec::with_capacity(l.len());
		let mut lost: Vec<String> = Vec::new();
		for c in &l {
			let path = c.str("rna_path");
			let goals = self.goals(of, &path, c.i("array_index").max(0) as usize);
			if goals.is_empty() {
				lost.push(path.clone());
			}
			for (at, p, f) in goals {
				let p = p.iter().map(|s| seg(s)).collect::<Vec<_>>().join("/");
				if at != of {
					lost.push(path.clone());
					continue;
				}
				let x = self.curve_of(c, f);
				curves.push(FCurve { path: p, ..x });
			}
		}
		if let Some(p) = lost.first() {
			let more = if lost.len() > 1 { format!(" and {} more", lost.len() - 1) } else { String::new() };
			self.note(format!("{}: the action {name} moves {p}{more}, which this block does not have here", self.doc.path_of(of)));
		}
		if curves.is_empty() {
			return None;
		}
		// the same action on several objects stays one, as long as it says the same
		let k = (a.address_of(), slot);
		for i in self.actions.get(&k).into_iter().flatten() {
			if self.doc.actions.get(*i).is_some_and(|x| x.curves == curves) {
				return Some(*i);
			}
		}
		let y = |p: &str| rna::yes(a, "Action", p);
		let x = Action { name, curves, cyclic: y("use_cyclic"), use_range: y("use_frame_range"), frame_start: a.f("frame_start") as f64, frame_end: a.f("frame_end") as f64, props: self.props(a) };
		let id = self.doc.actions.add(x);
		self.actions.entry(k).or_default().push(id);
		Some(id)
	}
	fn strips(&mut self, l: &[At<'a>], of: DataRef) -> Vec<NlaStrip> {
		let mut out = Vec::new();
		for s in l {
			let y = |p: &str| rna::yes(s, "NlaStrip", p);
			let kind = match s.i("type") {
				0 => NlaKind::Clip,
				1 => NlaKind::Transition,
				2 => NlaKind::Meta,
				// the times of a speaker, already read
				3 if of.id::<Object>().and_then(|o| self.doc.objects.get(o)).and_then(|o| o.data).is_none_or(|d| d.kind == DataKind::Sound) => continue,
				_ => {
					self.note(format!("the strip {} (sound) is left out", s.str("name")));
					continue;
				}
			};
			let action = match (kind, s.ptr("act")) {
				(NlaKind::Clip, Some(a)) => match self.action(&a, s.i("action_slot_handle"), of) {
					Some(a) => a,
					None => continue,
				},
				(NlaKind::Clip, None) => continue,
				_ => Id::NONE,
			};
			let mut curves = Vec::new();
			for c in s.list("fcurves") {
				let to = match c.str("rna_path").as_str() {
					"influence" if y("use_animated_influence") => "influence",
					"strip_time" if y("use_animated_time") => "time",
					_ => continue,
				};
				let x = self.curve_of(&c, 1.0);
				curves.push(FCurve { path: to.into(), ..x });
			}
			let kids = s.list("strips");
			let f = |p: &str| s.f(p) as f64;
			out.push(NlaStrip {
				name: s.str("name"),
				kind,
				strips: self.strips(&kids, of),
				curves,
				action,
				start: f("start"),
				end: f("end"),
				action_start: f("actstart"),
				action_end: f("actend"),
				scale: f("scale").max(1e-4),
				repeat: f("repeat").max(0.1),
				blend: pick(&rna::word(s, "NlaStrip", "blend_type")).unwrap_or_default(),
				extend: pick(&rna::word(s, "NlaStrip", "extrapolation")).unwrap_or_default(),
				influence: if y("use_animated_influence") { s.f("influence") } else { 1.0 },
				blend_in: f("blendin"),
				blend_out: f("blendout"),
				reversed: y("use_reverse"),
				mute: y("mute"),
				selected: false,
			});
		}
		out
	}
	/// Everything that moves the block of `a`, put on `of`.
	pub fn anim(&mut self, a: &At<'a>, of: DataRef) {
		if !self.moved.insert(a.order()) {
			return;
		}
		let Some(d) = a.ptr("adt") else { return };
		let y = |p: &str| rna::yes(&d, "AnimData", p);
		// while a strip is being edited its action takes the place of the real one
		let (act, slot) = if y("use_tweak_mode") { (d.ptr("tmpact"), d.i("tmp_slot_handle")) } else { (d.ptr("action"), d.i("slot_handle")) };
		let mut action = act.and_then(|x| self.action(&x, slot, of)).unwrap_or(Id::NONE);
		let mut nla = Vec::new();
		for t in d.list("nla_tracks") {
			let y = |p: &str| rna::yes(&t, "NlaTrack", p);
			let l = t.list("strips");
			nla.push(NlaTrack { name: t.str("name"), mute: y("mute"), solo: y("is_solo"), locked: y("lock"), strips: self.strips(&l, of) });
		}
		nla.retain(|t| !t.strips.is_empty());
		let blend = rna::word(&d, "AnimData", "action_blend_type");
		if action != Id::NONE && !nla.is_empty() && (blend != "replace" || d.f("act_influence") < 1.0) {
			// an action that is mixed in is a strip of its own here
			let (s, e) = self.doc.actions.get(action).and_then(Action::range).unwrap_or((1.0, 100.0));
			nla.push(NlaTrack { name: "Action".into(), strips: vec![NlaStrip { name: "Action".into(), action, start: s, end: e.max(s + 1.0), action_start: s, action_end: e.max(s + 1.0), blend: pick(&blend).unwrap_or_default(), extend: pick(&rna::word(&d, "AnimData", "action_extrapolation")).unwrap_or(NlaExtend::Hold), influence: d.f("act_influence"), ..Default::default() }], ..Default::default() });
			action = Id::NONE;
		}
		let mut drivers = Vec::new();
		for c in d.list("drivers") {
			drivers.extend(self.driver(&c, of));
		}
		// a material and its nodes are two blocks there and one here
		let old = self.doc.anim(of).cloned().unwrap_or_default();
		if old.action != Id::NONE && action != Id::NONE {
			let mut x = self.doc.actions.get(old.action).cloned().unwrap_or_default();
			let more = self.doc.actions.get(action).map(|x| x.curves.clone()).unwrap_or_default();
			x.curves.extend(more);
			action = self.doc.actions.add(x);
		} else if action == Id::NONE {
			action = old.action;
		}
		let x = AnimData { action, drivers: [old.drivers, drivers].concat(), nla: [old.nla, nla].concat(), tweak: None };
		if !x.is_empty()
			&& let Some(p) = self.doc.anim_mut(of)
		{
			*p = x;
		}
	}

	// ---- drivers
	/// Object, or bone of an object, that a variable looks at.
	fn target(&mut self, t: &At<'a>) -> Option<String> {
		let o = self.objects.get(&t.key("id"))?;
		let mut s = self.doc.path_of((*o).into());
		let bone = t.str("pchan_name");
		if !bone.is_empty() {
			s = format!("{s}/pose/{}", seg(&bone));
		}
		Some(s)
	}
	fn driver(&mut self, c: &At<'a>, of: DataRef) -> Vec<Driver> {
		let path = c.str("rna_path");
		let who = self.doc.path_of(of);
		let Some(d) = c.ptr("driver") else { return vec![] };
		let goals: Vec<Goal> = self.goals(of, &path, c.i("array_index").max(0) as usize).into_iter().filter(|g| g.0 == of).collect();
		if goals.is_empty() {
			self.note(format!("{who}: the driver of {path} is left out"));
			return vec![];
		}
		let mut vars = Vec::new();
		// lengths that a variable reads are bigger here
		let mut scaled = Vec::new();
		for v in d.list("variables") {
			let name = v.str("name");
			let kind = rna::word(&v, "DriverVariable", "type");
			let (Some(a), b) = (v.part("targets[0]"), v.part("targets[1]")) else { continue };
			let mut x = DriverVar { name: name.clone(), ..Default::default() };
			let found = match kind.as_str() {
				"single_prop" => {
					let p = a.str("rna_path");
					let k = a.key("id");
					let block = if a.key("id") == 0 { None } else { self.owners.get(&k).copied().or_else(|| self.datablock(k)) };
					match block.and_then(|r| self.goals(r, &p, 0).into_iter().next()) {
						Some((r, p, f)) => {
							let l: Vec<&str> = p.iter().map(String::as_str).collect();
							x.path = format!("{}/{}", self.doc.path_of(r), join(&l));
							if f != 1.0 {
								scaled.push((name.clone(), f));
							}
							true
						}
						None => false,
					}
				}
				"transforms" => {
					x.kind = "transform".into();
					x.channel = rna::word(&v, "DriverTarget", "transform_type");
					x.space = rna::word(&v, "DriverTarget", "transform_space").trim_end_matches("_space").into();
					if x.channel.starts_with("loc") && self.scale != 1.0 {
						scaled.push((name.clone(), self.scale as f64));
					}
					self.target(&a).map(|p| x.path = p).is_some()
				}
				"loc_diff" | "rotation_diff" => {
					x.kind = if kind == "loc_diff" { "distance" } else { "rotation_difference" }.into();
					if kind == "loc_diff" && self.scale != 1.0 {
						scaled.push((name.clone(), self.scale as f64));
					}
					let l = (self.target(&a), b.and_then(|b| self.target(&b)));
					match l {
						(Some(p), Some(o)) => {
							(x.path, x.other) = (p, o);
							true
						}
						_ => false,
					}
				}
				_ => false,
			};
			if !found {
				self.note(format!("{who}: the driver of {path} cannot see its variable {name}"));
			}
			vars.push(x);
		}
		let names: Vec<String> = vars.iter().map(|v| v.name.clone()).collect();
		let mut e = match rna::word(&d, "Driver", "type").as_str() {
			"average" => format!("({}) / {}", names.join(" + "), names.len().max(1)),
			"sum" => names.join(" + "),
			"min" | "max" if names.len() == 1 => names[0].clone(),
			w @ ("min" | "max") => format!("{w}({})", names.join(", ")),
			_ => d.str("expression"),
		};
		for (n, f) in &scaled {
			e = swap(&e, n, &format!("({n} / {f})"));
		}
		// ---- the curve of a driver maps its value: usually as it is
		let line = self.curve_of(c, 1.0);
		let same = |k: &[Keyframe]| k.iter().all(|k| (k.value - k.frame).abs() < 1e-6);
		let mut bent = !line.keys.is_empty() && !same(&line.keys);
		for m in line.modifiers.iter().filter(|m| !m.mute) {
			let co: Vec<f64> = match m.params.get("coefficients") { Some(Value::List(l)) => l.iter().filter_map(Value::as_f64).collect(), _ => vec![] };
			let add = matches!(m.params.get("additive"), Some(Value::Bool(true)));
			if m.kind == "generator" && !add && line.keys.is_empty() && !co.is_empty() {
				if co.len() != 2 || co[0].abs() > 1e-9 || (co[1] - 1.0).abs() > 1e-9 {
					let v = e.clone();
					e = co.iter().enumerate().map(|(i, c)| match i { 0 => format!("{c}"), 1 => format!("{c} * ({v})"), i => format!("{c} * pow({v}, {i})") }).collect::<Vec<_>>().join(" + ");
				}
			} else {
				bent = true;
			}
		}
		if bent {
			self.note(format!("{who}: the curve over the driver of {path} is left out, the driver works without it"));
		}
		let mute = line.mute;
		goals.into_iter().map(|(_, p, f)| {
			let l: Vec<&str> = p.iter().map(String::as_str).collect();
			let x = Driver { path: join(&l), expression: if f == 1.0 { e.clone() } else { format!("({e}) * {f}") }, vars: vars.clone(), mute };
			if let Err(m) = r3d_anim::plan::check_driver(self.doc, of, &x) {
				self.note(format!("{who}: the driver of {path} does not work: {m}"));
			}
			x
		}).collect()
	}
	/// Blocks that are part of another one here.
	pub fn owned(&mut self, a: Option<At<'a>>, of: DataRef) {
		if let Some(a) = a {
			self.owners.insert(a.address_of(), of);
		}
	}
	pub fn focus(&mut self, a: &At<'a>, id: Id<Object>) {
		let to = ["dof.focus_object", "dof_ob"].iter().find_map(|p| self.objects.get(&a.key(p)).copied());
		if let Some(to) = to
			&& let Some(c) = self.doc.objects.get(id).and_then(|o| o.data).and_then(|d| d.id::<r3d_core::Camera>())
			&& let Some(c) = self.doc.cameras.get_mut(c)
		{
			c.dof.object = to;
		}
	}
}
/// Another text for a name in an expression.
fn swap(e: &str, name: &str, by: &str) -> String {
	let mut out = String::new();
	let mut word = String::new();
	let flush = |w: &mut String, out: &mut String| {
		out.push_str(if w == name { by } else { w });
		w.clear();
	};
	for c in e.chars() {
		if c.is_alphanumeric() || c == '_' {
			word.push(c);
		} else {
			flush(&mut word, &mut out);
			out.push(c);
		}
	}
	flush(&mut word, &mut out);
	out
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn paths() {
		assert_eq!(tokens(r#"pose.bones["A.\"b\""].location"#).unwrap(), [N("pose".into()), N("bones".into()), S("A.\"b\"".into()), N("location".into())]);
		assert_eq!(tokens("nodes[\"X\"].inputs[4].default_value").unwrap()[2..], [N("inputs".into()), I(4), N("default_value".into())]);
		assert!(tokens("a[b]").is_none());
		assert_eq!(swap("var + variable*var", "var", "(var / 2)"), "(var / 2) + variable*(var / 2)");
	}
}
