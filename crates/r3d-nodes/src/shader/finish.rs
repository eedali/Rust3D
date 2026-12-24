//! Watchmaking finishes as nodes: circular and straight graining, perlage, Geneva stripes, sunray, polished edges,
//! and a set of ready materials built from them.
use super::{Ctx, Ty, register, uses};
use anyhow::Result;
use r3d_core::defs::{self, Def, DefKind, PropDef, SocketDef as S, SocketKind as K};
use r3d_core::glam::Vec2;
use r3d_core::{Material, Node, NodeTree, TreeKind, Value};

fn normal() -> S {
	S::plain("Normal", K::Vector)
}
fn finish_outputs(c: &mut Ctx, n: &Node, call: String) -> Result<()> {
	let v = c.share(call);
	c.out(n, "Normal", Ty::Vec, &format!("{v}.N"));
	c.out(n, "Tangent", Ty::Vec, &format!("{v}.T"));
	Ok(())
}
fn nums(c: &mut Ctx, n: &Node, names: &[&str]) -> String {
	names.iter().map(|p| c.pn(n, p)).collect::<Vec<_>>().join(", ")
}

pub(super) fn register_all() {
	let outs = || [normal(), S::plain("Tangent", K::Vector)];
	let p = |n: &str, v: f64, d: &str| PropDef::new(n, v).desc(d);
	register(
		Def::new("finish_circular", "Circular Grain", "finish")
			.desc("Scratches of a lathe or a lap around the axis of the part")
			.props([
				p("frequency", 150.0, "Scratches per unit"),
				p("fine", 61.0, "Second, coarser set"),
				p("weight", 0.6, "Share of the first set"),
				p("wobble", 0.0, "How far the scratches wander"),
				p("wobble_frequency", 7.0, "Around the circle"),
				p("strength", 0.08, "Tilt of the normal"),
				PropDef::new("flanks", false).desc("Grain the sides along the axis"),
				p("flank_frequency", 190.0, "").show_if("flanks=true"),
				p("flank_fine", 83.0, "").show_if("flanks=true"),
			])
			.inputs([normal()])
			.outputs(outs()),
		|c, n| {
			c.lib("grain_circular");
			let nn = c.v(n, "Normal")?;
			let a = nums(c, n, &["frequency", "fine", "weight", "wobble", "wobble_frequency", "strength"]);
			let b = nums(c, n, &["flank_frequency", "flank_fine"]);
			let k = format!("grain_circular({}, {nn}, {a}, {}, {b})", c.sh, c.pb(n, "flanks"));
			finish_outputs(c, n, k)
		},
	);
	register(
		Def::new("finish_straight", "Straight Grain", "finish")
			.desc("Parallel brushing")
			.props([
				p("angle", 0.0, "Direction of the scratches").unit("degree"),
				p("frequency", 230.0, "Scratches per unit"),
				p("length", 5.0, "Changes per unit along the scratches"),
				p("fine", 90.0, ""),
				p("fine_length", 2.0, ""),
				p("weight", 0.6, ""),
				p("strength", 0.075, ""),
			])
			.inputs([normal()])
			.outputs(outs()),
		|c, n| {
			c.lib("grain_straight");
			let nn = c.v(n, "Normal")?;
			let a = c.pf(n, "angle").to_radians();
			let a = c.num(a);
			let b = nums(c, n, &["frequency", "length", "fine", "fine_length", "weight", "strength"]);
			let k = format!("grain_straight({}, {nn}, {a}, {b})", c.sh);
			finish_outputs(c, n, k)
		},
	);
	register(
		Def::new("finish_sunray", "Sunray", "finish")
			.desc("Fine scratches from the centre outwards")
			.props([p("frequency", 520.0, "Around the circle"), p("fine", 210.0, ""), p("weight", 0.6, ""), p("strength", 0.05, "")])
			.inputs([normal()])
			.outputs(outs()),
		|c, n| {
			c.lib("sunray");
			let nn = c.v(n, "Normal")?;
			let a = nums(c, n, &["frequency", "fine", "weight", "strength"]);
			let k = format!("sunray({}, {nn}, {a})", c.sh);
			finish_outputs(c, n, k)
		},
	);
	register(
		Def::new("finish_perlage", "Perlage", "finish")
			.desc("Overlapping rows of spun spots")
			.props([
				p("spacing", 0.36, "Between spots").unit("length"),
				p("row", 0.31, "Between rows").unit("length"),
				p("radius", 0.235, "").unit("length"),
				p("jitter", 0.035, "").unit("length"),
				p("frequency", 190.0, ""),
				p("fine", 80.0, ""),
				p("weight", 0.6, ""),
				p("strength", 0.12, ""),
				p("dish", 0.03, "Rim of each spot"),
				p("tilt", 0.03, "Uneven pressure"),
			])
			.inputs([normal()])
			.outputs(outs()),
		|c, n| {
			c.lib("perlage");
			let nn = c.v(n, "Normal")?;
			let a = nums(c, n, &["spacing", "row", "radius", "jitter", "frequency", "fine", "weight", "strength", "dish", "tilt"]);
			let k = format!("perlage({}, {nn}, {a})", c.sh);
			finish_outputs(c, n, k)
		},
	);
	register(
		Def::new("finish_geneva", "Geneva Stripes", "finish")
			.desc("C\u{f4}tes de Gen\u{e8}ve: shallow dished bands of arched scratches")
			.props([
				p("angle", 32.0, "Direction of the stripes").unit("degree"),
				p("width", 0.62, "").unit("length"),
				p("arc", 1.3, "Radius of the scratches").unit("length"),
				p("frequency", 165.0, ""),
				p("fine", 70.0, ""),
				p("weight", 0.6, ""),
				p("strength", 0.075, ""),
				p("dish", 0.12, "Depth of the bands"),
			])
			.inputs([normal()])
			.outputs(outs()),
		|c, n| {
			c.lib("geneva");
			let nn = c.v(n, "Normal")?;
			let a = c.pf(n, "angle").to_radians();
			let a = c.num(a);
			let b = nums(c, n, &["width", "arc", "frequency", "fine", "weight", "strength", "dish"]);
			let k = format!("geneva({}, {nn}, {a}, {b})", c.sh);
			finish_outputs(c, n, k)
		},
	);
	register(
		Def::new("finish_axis", "Axis Tangent", "finish")
			.desc("Grain along an axis, and which faces look along it")
			.props([PropDef::choice("axis", &["z", "x", "y"]), p("threshold", 0.7, "Faces that count as looking along Z")])
			.outputs([S::plain("Tangent", K::Vector), S::float("Top", 0.0)]),
		|c, n| {
			c.lib("pattern");
			let a = match c.ps(n, "axis").as_str() {
				"x" => "vec3f(1., 0., 0.)",
				"y" => "vec3f(0., 1., 0.)",
				_ => "vec3f(0., 0., 1.)",
			};
			let (s, t) = (c.sh.clone(), c.pn(n, "threshold"));
			c.out(n, "Tangent", Ty::Vec, &format!("pat_dir({s}, {a})"));
			c.out(n, "Top", Ty::Float, &format!("select(0., 1., abs(pat_inv({s}, (*{s}).Ng).z) > {t})"));
			Ok(())
		},
	);
	register(
		Def::new("finish_drift", "Gloss Drift", "finish")
			.desc("Nothing in a workshop is perfectly even: slow change of the gloss")
			.props([p("amount", 0.35, ""), p("scale", 1.7, "Changes per unit")])
			.inputs([S::factor("Along", 0.1), S::factor("Across", 0.1)])
			.outputs([S::float("Along", 0.0), S::float("Across", 0.0)]),
		|c, n| {
			c.lib("gloss_drift");
			let a = nums(c, n, &["amount", "scale"]);
			let k = format!("gloss_drift({}, {a})", c.sh);
			let k = c.share(k);
			let (a, b) = (c.f(n, "Along")?, c.f(n, "Across")?);
			c.out(n, "Along", Ty::Float, &format!("{a} * {k}"));
			c.out(n, "Across", Ty::Float, &format!("{b} * {k}"));
			Ok(())
		},
	);
	register(
		Def::new("edge", "Edges", "finish")
			.desc("Sharp edges of the mesh nearby: a tiny break on machined corners, or a flat polished chamfer. No extra geometry")
			.props([PropDef::choice("shape", &["round", "chamfer"]), p("width", 0.011, "").unit("length").min(0.0)])
			.outputs([normal(), S::float("Edge", 0.0)]),
		|c, n| {
			c.lib("edges");
			let w = c.pf(n, "width");
			c.need_edges(w);
			let w = c.pn(n, "width");
			let f = if c.ps(n, "shape") == "chamfer" { "edge_chamfer" } else { "edge_round" };
			let k = format!("{f}({}, {w})", c.sh);
			let v = c.share(k);
			c.out(n, "Normal", Ty::Vec, &format!("{v}.N"));
			c.out(n, "Edge", Ty::Float, &format!("{v}.w"));
			Ok(())
		},
	);
	register(
		Def::new("edge_finish", "Edge Finish", "finish")
			.desc("Lays the finish of the edge over the finish of the face")
			.props([p("roughness", 0.07, "Of the polished edge").range(0.0, 1.0), p("ramp", 0.4, "Where the grain is gone; 0 = hard line").range(0.0, 1.0)])
			.inputs([normal(), S::plain("Tangent", K::Vector), S::factor("Along", 0.1), S::factor("Across", 0.1), S::plain("Edge Normal", K::Vector), S::factor("Edge", 0.0)])
			.outputs([normal(), S::plain("Tangent", K::Vector), S::float("Along", 0.0), S::float("Across", 0.0)]),
		|c, n| {
			c.lib("edge_finish");
			c.lib("pattern");
			let (nn, t, en) = (c.v(n, "Normal")?, c.v(n, "Tangent")?, c.v(n, "Edge Normal")?);
			let (a, b, e) = (c.f(n, "Along")?, c.f(n, "Across")?, c.f(n, "Edge")?);
			let k = nums(c, n, &["roughness", "ramp"]);
			let v = c.share(format!("edge_finish({nn}, {t}, vec2f({a}, {b}), {en}, {e}, {k}, pat_dir({}, vec3f(0., 0., 1.)))", c.sh));
			c.out(n, "Normal", Ty::Vec, &format!("{v}.N"));
			c.out(n, "Tangent", Ty::Vec, &format!("{v}.T"));
			c.out(n, "Along", Ty::Float, &format!("{v}.r.x"));
			c.out(n, "Across", Ty::Float, &format!("{v}.r.y"));
			Ok(())
		},
	);
	register(
		Def::new("thin_guide", "Thin Guide", "finish")
			.desc("See-through part: almost nothing face on, a pale rim where the surface turns away")
			.inputs([S::color("Color", [0.80, 0.90, 1.05]), S::factor("Face", 0.03), S::factor("Rim", 0.30), S::float("Sharpness", 3.0), S::factor("Opacity", 1.0)])
			.outputs([S::plain("BSDF", K::Shader)]),
		|c, n| {
			c.uses(uses::EMIT | uses::ALPHA);
			let (col, f, r, k, o) = (c.v(n, "Color")?, c.f(n, "Face")?, c.f(n, "Rim")?, c.f(n, "Sharpness")?, c.f(n, "Opacity")?);
			let s = c.sh.clone();
			let a = c.share(format!("select(({f} + {r} * pow(1. - min(abs(dot((*{s}).N, (*{s}).I)), 1.), {k})) * {o}, 0., (*{s}).back)"));
			let v = c.fresh("s");
			c.line(&format!("var {v} = surf_new((*{s}).N); {v}.alpha = 0.; {v}.emit = {a} * {col}; {v}.thru = vec3f(1. - {a});"));
			c.out(n, "BSDF", Ty::Shader, &v);
			Ok(())
		},
	);
}

/// Names of the ready finishes.
pub fn watch_finishes() -> &'static [&'static str] {
	&[
		"black_polish", "escape_wheel", "pallet_fork", "steel_flank", "gilt_wheel", "gilt_flank", "glucydur", "perlage", "plate_flank", "geneva_stripes", "bridge_flank", "anglage", "blued_steel", "ruby", "hairspring", "gold", "steel_wheel", "glucydur_bevel", "sunray_dial",
	]
}

enum Grain {
	None,
	/// frequency, fine, weight, wobble, wobble frequency, strength, flanks
	Circular([f64; 6], bool),
	Straight,
	Sunray,
	Perlage,
	Geneva,
	Axis,
}

struct Build {
	t: NodeTree,
}
impl Build {
	fn add(&mut self, kind: &str, x: f32, y: f32, params: &[(&str, Value)], inputs: &[(&str, Value)]) -> u32 {
		let d = defs::def(DefKind::Node, kind).unwrap_or_else(|| panic!("node {kind}"));
		let mut n = Node { kind: kind.into(), name: d.label.clone(), location: Vec2::new(x, y), params: d.defaults(), inputs: d.default_inputs(), ..Default::default() };
		n.params.extend(params.iter().map(|p| (p.0.to_string(), p.1.clone())));
		n.inputs.extend(inputs.iter().map(|p| (p.0.to_string(), p.1.clone())));
		self.t.add(n)
	}
	fn link(&mut self, a: u32, o: &str, b: u32, i: &str) {
		self.t.link(a, o, b, i, false);
	}
}
fn rgb(c: [f32; 3]) -> Value {
	Value::from([c[0], c[1], c[2], 1.0])
}

/// One of the ready finishes as an editable material. `mm` = scene units per millimetre.
pub fn finish_material(name: &str, mm: f32) -> Option<Material> {
	crate::init();
	const STEEL: [f32; 3] = [0.66, 0.655, 0.645];
	const RHODIUM: [f32; 3] = [0.79, 0.775, 0.75];
	const GILT: [f32; 3] = [0.965, 0.715, 0.36];
	const GLUCYDUR: [f32; 3] = [0.945, 0.665, 0.445];
	let circ = |f, g, w, wob, wf, k| Grain::Circular([f, g, w, wob, wf, k], false);
	let (color, r, grain): ([f32; 3], [f32; 2], Grain) = match name {
		"black_polish" => ([0.71, 0.70, 0.69], [0.055; 2], Grain::None),
		"anglage" => (RHODIUM, [0.05; 2], Grain::None),
		"escape_wheel" | "steel_wheel" => ([0.69, 0.685, 0.675], [0.085, 0.34], circ(210.0, 95.0, 0.55, 3.0, 9.0, 0.075)),
		"pallet_fork" => ([0.70, 0.695, 0.685], [0.09, 0.25], Grain::Straight),
		"steel_flank" => (STEEL, [0.16, 0.10], Grain::Axis),
		"gilt_wheel" => (GILT, [0.095, 0.34], circ(150.0, 61.0, 0.6, 2.0, 7.0, 0.085)),
		"gilt_flank" => (GILT, [0.17, 0.12], Grain::Axis),
		"glucydur" => (GLUCYDUR, [0.075, 0.17], Grain::Circular([170.0, 70.0, 0.6, 0.0, 7.0, 0.05], true)),
		"glucydur_bevel" => (GLUCYDUR, [0.05; 2], Grain::None),
		"perlage" => ([0.52, 0.525, 0.535], [0.13, 0.40], Grain::Perlage),
		"plate_flank" | "bridge_flank" => (RHODIUM, [0.20, 0.14], Grain::Axis),
		"geneva_stripes" => (RHODIUM, [0.11, 0.28], Grain::Geneva),
		"blued_steel" => ([0.030, 0.078, 0.31], [0.075; 2], circ(150.0, 61.0, 0.6, 0.0, 7.0, 0.0)),
		"hairspring" => ([0.7, 0.69, 0.67], [0.12; 2], Grain::Axis),
		"gold" => ([1.0, 0.74, 0.36], [0.06; 2], Grain::None),
		"sunray_dial" => ([0.30, 0.31, 0.335], [0.16, 0.42], Grain::Sunray),
		"ruby" => ([1.0; 3], [0.0; 2], Grain::None),
		_ => return None,
	};
	let mut b = Build { t: NodeTree::new(TreeKind::Shader) };
	let out = b.add("output_material", 900.0, 0.0, &[], &[]);
	let label = {
		let mut s = name.replace('_', " ");
		s[..1].make_ascii_uppercase();
		s
	};
	let mut m = Material { name: label, viewport_metallic: 1.0, viewport_roughness: r[0].max(r[1]).max(0.05), ..Default::default() };
	m.viewport_color = glam::Vec4::new(color[0], color[1], color[2], 1.0);
	if name == "ruby" {
		let k = 1.0 / mm;
		let g = b.add("bsdf_glass", 640.0, 0.0, &[("coating", 0.5.into())], &[("IOR", 1.768.into()), ("Absorption", Value::from([0.18 * k, 7.4 * k, 5.4 * k]))]);
		b.link(g, "BSDF", out, "Surface");
		m.viewport_color = glam::Vec4::new(0.6, 0.03, 0.08, 1.0);
		m.viewport_metallic = 0.0;
		m.nodes = b.t;
		return Some(m);
	}
	let metal = b.add("bsdf_metal", 640.0, 0.0, &[], &[("Color", rgb(color))]);
	b.link(metal, "BSDF", out, "Surface");
	let drift = b.add("finish_drift", 160.0, -180.0, &[("amount", if name == "sunray_dial" { 0.0 } else { 0.35 }.into()), ("scale", (1.7 / mm as f64).into())], &[("Along", (r[0] as f64).into()), ("Across", (r[1] as f64).into())]);
	let f = |v: f64| Value::from(v / mm as f64);
	let l = |v: f64| Value::from(v * mm as f64);
	let chamfer = name == "geneva_stripes";
	let edges = name != "hairspring";
	let edge = edges.then(|| b.add("edge", -360.0, 120.0, &[("shape", if chamfer { "chamfer" } else { "round" }.into()), ("width", l(if chamfer { 0.085 } else { 0.011 }))], &[]));
	let g = match grain {
		Grain::None => None,
		Grain::Circular(v, flanks) => {
			// scratches are counted per unit of length, their wandering is not
			Some(b.add(
				"finish_circular",
				-120.0,
				80.0,
				&[("frequency", f(v[0])), ("fine", f(v[1])), ("weight", v[2].into()), ("wobble", v[3].into()), ("wobble_frequency", v[4].into()), ("strength", v[5].into()), ("flanks", flanks.into()), ("flank_frequency", f(190.0)), ("flank_fine", f(83.0))],
				&[],
			))
		}
		Grain::Straight => Some(b.add("finish_straight", -120.0, 80.0, &[("angle", 90.0.into()), ("frequency", f(230.0)), ("length", f(5.0)), ("fine", f(90.0)), ("fine_length", f(2.0))], &[])),
		Grain::Sunray => Some(b.add("finish_sunray", -120.0, 80.0, &[], &[])),
		Grain::Perlage => Some(b.add("finish_perlage", -120.0, 80.0, &[("spacing", l(0.36)), ("row", l(0.31)), ("radius", l(0.235)), ("jitter", l(0.035)), ("frequency", f(190.0)), ("fine", f(80.0))], &[])),
		Grain::Geneva => Some(b.add("finish_geneva", -120.0, 80.0, &[("angle", 0.530f64.atan2(0.848).to_degrees().into()), ("width", l(0.62)), ("arc", l(1.3)), ("frequency", f(165.0)), ("fine", f(70.0))], &[])),
		Grain::Axis => Some(b.add("finish_axis", -120.0, 80.0, &[], &[])),
	};
	let round = edge.filter(|_| !chamfer);
	if let (Some(e), Some(g)) = (round, g)
		&& b.t.node(g).unwrap().kind != "finish_axis"
	{
		b.link(e, "Normal", g, "Normal");
	}
	if name == "blued_steel" {
		// the flat top is lapped in circles, the sides are only polished
		let a = b.add("finish_axis", -360.0, -120.0, &[], &[]);
		let x = b.add("mix_float", -120.0, -240.0, &[], &[("A", 0.075.into()), ("B", 0.11.into())]);
		b.link(a, "Top", x, "Fac");
		b.link(x, "Result", drift, "Across");
	}
	let (mut n_from, mut t_from) = (None, None);
	if let Some(g) = g {
		if b.t.node(g).unwrap().kind != "finish_axis" {
			n_from = Some((g, "Normal"));
		} else if let Some(e) = round {
			n_from = Some((e, "Normal"));
		}
		t_from = Some((g, "Tangent"));
	} else if let Some(e) = round {
		n_from = Some((e, "Normal"));
	}
	let last = match edge {
		Some(e) => {
			let p: &[(&str, Value)] = if chamfer { &[("roughness", Value::Float(0.06)), ("ramp", Value::Float(0.0))] } else { &[] };
			let x = b.add("edge_finish", 400.0, 0.0, p, &[]);
			b.link(e, "Normal", x, "Edge Normal");
			b.link(e, "Edge", x, "Edge");
			x
		}
		None => metal,
	};
	if let Some((g, s)) = n_from {
		b.link(g, s, last, "Normal");
	}
	if let Some((g, s)) = t_from {
		b.link(g, s, last, "Tangent");
	}
	let (al, ac) = if last == metal { ("Roughness Along", "Roughness Across") } else { ("Along", "Across") };
	b.link(drift, "Along", last, al);
	b.link(drift, "Across", last, ac);
	if last != metal {
		for (a, z) in [("Normal", "Normal"), ("Tangent", "Tangent"), ("Along", "Roughness Along"), ("Across", "Roughness Across")] {
			b.link(last, a, metal, z);
		}
	}
	m.nodes = b.t;
	Some(m)
}
