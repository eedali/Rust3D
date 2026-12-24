//! Colour, conversion and vector nodes.
use super::textures::VALUE_TREES;
use super::{Ctx, Ty, register};
use crate::tex;
use anyhow::Result;
use r3d_core::defs::{Def, PropDef, SocketDef as S, SocketKind as K};
use r3d_core::{Node, Value};

pub(crate) const VECTOR_OPS: &[&str] = &[
	"add", "subtract", "multiply", "divide", "multiply_add", "cross", "project", "reflect", "refract", "faceforward", "dot", "distance", "length", "scale", "normalize", "absolute", "power", "sign", "minimum", "maximum", "floor", "ceil", "fraction",
	"modulo", "wrap", "snap", "sine", "cosine", "tangent", "round",
];

/// Operations with a second vector.
const TWO: &str = "operation=add|subtract|multiply|divide|multiply_add|cross|project|reflect|refract|faceforward|dot|distance|power|minimum|maximum|modulo|wrap|snap";

/// Points as a value: `[[x, y], ...]`.
pub(crate) fn points(p: &[[f64; 2]]) -> Value {
	Value::List(p.iter().map(|p| Value::List(vec![p[0].into(), p[1].into()])).collect())
}
fn curve_prop(name: &str, lo: f64) -> PropDef {
	PropDef::new(name, points(&[[lo, lo], [1.0, 1.0]])).desc("Points of the curve: [[x, y], ...]; a third number of 1 makes a corner, 2 a point with automatic handles, 3 one that stays between its neighbours in height")
}
fn vec_in(n: &str) -> S {
	S::vector(n, [0.0; 3])
}

pub(super) fn register_all() {
	register(
		Def::new("mix_vector", "Mix Vector", "vector")
			.props([PropDef::choice("factor_mode", &["uniform", "non_uniform"]), PropDef::new("clamp_factor", true)])
			.inputs([S::factor("Fac", 0.5).show_if("factor_mode=uniform"), S::vector("Factor", [0.5; 3]).show_if("factor_mode=non_uniform"), vec_in("A"), vec_in("B")])
			.outputs([S::plain("Result", K::Vector)])
			.trees(VALUE_TREES),
		|c, n| {
			let f = if c.ps(n, "factor_mode") == "uniform" { format!("vec3f({})", c.f(n, "Fac")?) } else { c.v(n, "Factor")? };
			let f = if c.pb(n, "clamp_factor") { format!("clamp({f}, vec3f(0.), vec3f(1.))") } else { f };
			let (a, b) = (c.v(n, "A")?, c.v(n, "B")?);
			c.out(n, "Result", Ty::Vec, &format!("mix({a}, {b}, {f})"));
			Ok(())
		},
	);
	register(
		Def::new("rgb_curves", "RGB Curves", "color").props([curve_prop("combined", 0.0), curve_prop("red", 0.0), curve_prop("green", 0.0), curve_prop("blue", 0.0), PropDef::new("extend", true).desc("Go straight on past the ends")]).inputs([S::factor("Fac", 1.0), S::color("Color", [1.0; 3])]).outputs([S::color("Color", [0.0; 3])]).trees(VALUE_TREES),
		|c, n| {
			let (f, x) = (c.f(n, "Fac")?, c.v(n, "Color")?);
			let (f, x) = (c.share(f), c.share(x));
			let ext = c.pb(n, "extend");
			c.lib("curve");
			let all = tex::Curve::new(&c.param(n, "combined"), 0.0, 1.0);
			let mut parts = Vec::new();
			for (k, ch) in [("red", "x"), ("green", "y"), ("blue", "z")] {
				let own = tex::Curve::new(&c.param(n, k), 0.0, 1.0);
				let a = c.table(&all.table);
				let b = c.table(&own.table);
				parts.push(format!("curve_at({b}, curve_at({a}, {x}.{ch}, 0., 1., {ext}), 0., 1., {ext})"));
			}
			c.out(n, "Color", Ty::Vec, &format!("mix({x}, vec3f({}), {f})", parts.join(", ")));
			Ok(())
		},
	);
	register(
		Def::new("float_curve", "Float Curve", "converter").props([curve_prop("curve", 0.0), PropDef::new("extend", true)]).inputs([S::factor("Fac", 1.0), S::float("Value", 1.0)]).outputs([S::float("Value", 0.0)]).trees(VALUE_TREES),
		|c, n| {
			c.lib("curve");
			let t = c.table(&tex::Curve::new(&c.param(n, "curve"), 0.0, 1.0).table);
			let (f, x) = (c.f(n, "Fac")?, c.f(n, "Value")?);
			c.out(n, "Value", Ty::Float, &format!("mix({x}, curve_at({t}, {x}, 0., 1., {}), {f})", c.pb(n, "extend")));
			Ok(())
		},
	);
	register(
		Def::new("vector_curves", "Vector Curves", "vector").props([curve_prop("x", -1.0), curve_prop("y", -1.0), curve_prop("z", -1.0), PropDef::new("extend", true)]).inputs([S::factor("Fac", 1.0), vec_in("Vector")]).outputs([S::plain("Vector", K::Vector)]).trees(VALUE_TREES),
		|c, n| {
			c.lib("curve");
			let (f, v) = (c.f(n, "Fac")?, c.v(n, "Vector")?);
			let v = c.share(v);
			let ext = c.pb(n, "extend");
			let p: Vec<String> = ["x", "y", "z"]
				.iter()
				.map(|k| {
					let t = c.table(&tex::Curve::new(&c.param(n, k), -1.0, 1.0).table);
					format!("curve_at({t}, {v}.{k}, -1., 1., {ext})")
				})
				.collect();
			c.out(n, "Vector", Ty::Vec, &format!("mix({v}, vec3f({}), {f})", p.join(", ")));
			Ok(())
		},
	);
	register(
		Def::new("color_ramp", "Color Ramp", "converter")
			.desc("Turns a number into a colour")
			.props([
				PropDef::new("stops", Value::List(vec![tex::stop(0.0, [0.0, 0.0, 0.0, 1.0]), tex::stop(1.0, [1.0; 4])])).desc("[[position, red, green, blue, alpha], ...]"),
				PropDef::choice("interpolation", &["linear", "ease", "constant", "cardinal", "b_spline"]),
				PropDef::choice("mode", &["rgb", "hsv", "hsl"]),
				PropDef::choice("hue", &["near", "far", "cw", "ccw"]).show_if("mode=hsv|hsl"),
			])
			.inputs([S::factor("Fac", 0.5)])
			.outputs([S::color("Color", [0.0; 3]), S::float("Alpha", 1.0)])
			.trees(VALUE_TREES),
		|c, n| {
			let r = tex::Ramp::new(&c.param(n, "stops"), &c.ps(n, "interpolation"), &c.ps(n, "mode"), &c.ps(n, "hue"));
			let x = c.f(n, "Fac")?;
			let x = c.share(x);
			ramp(c, n, &r, &x);
			Ok(())
		},
	);
	register(
		Def::new("hue_saturation", "Hue/Saturation/Value", "color").inputs([S::factor("Hue", 0.5), S::float("Saturation", 1.0).range(0.0, 2.0), S::float("Value", 1.0).range(0.0, 2.0), S::factor("Fac", 1.0), S::color("Color", [0.8; 3])]).outputs([S::color("Color", [0.0; 3])]).trees(VALUE_TREES),
		|c, n| {
			c.lib("hue_sat");
			let (h, s, v, f, x) = (c.f(n, "Hue")?, c.f(n, "Saturation")?, c.f(n, "Value")?, c.f(n, "Fac")?, c.v(n, "Color")?);
			c.out(n, "Color", Ty::Vec, &format!("hue_sat({x}, {h}, {s}, {v}, {f}, {})", if c.picture() { "1e9" } else { "1." }));
			Ok(())
		},
	);
	register(
		Def::new("bright_contrast", "Brightness/Contrast", "color").inputs([S::color("Color", [1.0; 3]), S::float("Bright", 0.0).range(-100.0, 100.0), S::float("Contrast", 0.0).range(-100.0, 100.0)]).outputs([S::color("Color", [0.0; 3])]).trees(VALUE_TREES),
		|c, n| {
			let (x, b, k) = (c.v(n, "Color")?, c.f(n, "Bright")?, c.f(n, "Contrast")?);
			let e = format!("{x} * (1. + {k}) + ({b} - {k} * .5)");
			// a material has no light below nothing, a picture may
			c.out(n, "Color", Ty::Vec, &if c.picture() { e } else { format!("max({e}, vec3f(0.))") });
			Ok(())
		},
	);
	register(Def::new("gamma", "Gamma", "color").inputs([S::color("Color", [1.0; 3]), S::float("Gamma", 1.0).range(0.001, 10.0)]).outputs([S::color("Color", [0.0; 3])]).trees(VALUE_TREES), |c, n| {
		let (x, g) = (c.v(n, "Color")?, c.f(n, "Gamma")?);
		c.out(n, "Color", Ty::Vec, &format!("pow(max({x}, vec3f(0.)), vec3f({g}))"));
		Ok(())
	});
	register(Def::new("invert", "Invert Color", "color").inputs([S::factor("Fac", 1.0), S::color("Color", [0.0; 3])]).outputs([S::color("Color", [0.0; 3])]).trees(VALUE_TREES), |c, n| {
		let (f, x) = (c.f(n, "Fac")?, c.v(n, "Color")?);
		let x = c.share(x);
		c.out(n, "Color", Ty::Vec, &format!("mix({x}, 1. - {x}, {f})"));
		Ok(())
	});
	register(
		Def::new("separate_color", "Separate Color", "converter").props([PropDef::choice("mode", &["rgb", "hsv", "hsl"])]).inputs([S::color("Color", [0.8; 3])]).outputs([S::float("Red", 0.0).desc("Or hue"), S::float("Green", 0.0).desc("Or saturation"), S::float("Blue", 0.0).desc("Or value, lightness"), S::float("Alpha", 1.0)]).trees(VALUE_TREES),
		|c, n| {
			let mut x = c.v(n, "Color")?;
			match c.ps(n, "mode").as_str() {
				"hsv" => {
					c.lib("hsv");
					x = format!("rgb_hsv({x})");
				}
				"hsl" => {
					c.lib("hsl");
					x = format!("rgb_hsl({x})");
				}
				_ => {}
			}
			let x = c.share(x);
			for (o, k) in [("Red", "x"), ("Green", "y"), ("Blue", "z")] {
				c.out(n, o, Ty::Float, &format!("{x}.{k}"));
			}
			if c.used(n, "Alpha") {
				c.out(n, "Alpha", Ty::Float, "1.");
			}
			Ok(())
		},
	);
	register(
		Def::new("combine_color", "Combine Color", "converter").props([PropDef::choice("mode", &["rgb", "hsv", "hsl"])]).inputs([S::factor("Red", 0.0), S::factor("Green", 0.0), S::factor("Blue", 0.0), S::factor("Alpha", 1.0).desc("Only in geometry nodes")]).outputs([S::color("Color", [0.0; 3])]).trees(VALUE_TREES),
		|c, n| {
			let (a, b, d) = (c.f(n, "Red")?, c.f(n, "Green")?, c.f(n, "Blue")?);
			let mut e = format!("vec3f({a}, {b}, {d})");
			match c.ps(n, "mode").as_str() {
				"hsv" => {
					c.lib("hsv");
					e = format!("hsv_rgb({e})");
				}
				"hsl" => {
					c.lib("hsl");
					e = format!("hsl_rgb({e})");
				}
				_ => {}
			}
			c.out(n, "Color", Ty::Vec, &e);
			Ok(())
		},
	);
	register(Def::new("separate_xyz", "Separate XYZ", "converter").inputs([vec_in("Vector")]).outputs([S::float("X", 0.0), S::float("Y", 0.0), S::float("Z", 0.0)]).trees(VALUE_TREES), |c, n| {
		let x = c.v(n, "Vector")?;
		let x = c.share(x);
		for (o, k) in [("X", "x"), ("Y", "y"), ("Z", "z")] {
			c.out(n, o, Ty::Float, &format!("{x}.{k}"));
		}
		Ok(())
	});
	register(Def::new("combine_xyz", "Combine XYZ", "converter").inputs([S::float("X", 0.0), S::float("Y", 0.0), S::float("Z", 0.0)]).outputs([S::plain("Vector", K::Vector)]).trees(VALUE_TREES), |c, n| {
		let (a, b, d) = (c.f(n, "X")?, c.f(n, "Y")?, c.f(n, "Z")?);
		c.out(n, "Vector", Ty::Vec, &format!("vec3f({a}, {b}, {d})"));
		Ok(())
	});
	fn map(c: &mut Ctx, n: &Node, vec: bool) -> Result<()> {
		let get = |c: &mut Ctx, s: &str| if vec { c.v(n, s) } else { c.f(n, s) };
		let x = if vec { c.v(n, "Vector")? } else { c.f(n, "Value")? };
		let (a, b, d, e) = (get(c, "From Min")?, get(c, "From Max")?, get(c, "To Min")?, get(c, "To Max")?);
		let ty = if vec { "vec3f" } else { "f32" };
		let div = if vec {
			c.lib("vmath");
			"safe_div3"
		} else {
			"safe_div"
		};
		let t = c.share(format!("{div}({x} - {a}, {b} - {a})"));
		let sat = |t: &str| format!("clamp({t}, {ty}(0.), {ty}(1.))");
		let mode = c.ps(n, "interpolation");
		let e2 = match mode.as_str() {
			"stepped" => {
				let s = get(c, "Steps")?;
				format!("{div}(floor({t} * ({s} + 1.)), {s})")
			}
			"smoothstep" => {
				let t = c.share(sat(&t));
				format!("{t} * {t} * (3. - 2. * {t})")
			}
			"smootherstep" => {
				let t = c.share(sat(&t));
				format!("{t} * {t} * {t} * ({t} * ({t} * 6. - 15.) + 10.)")
			}
			_ => t,
		};
		let (d, e) = (c.share(d), c.share(e));
		let mut r = format!("{d} + ({e2}) * ({e} - {d})");
		if c.pb(n, "clamp") && !mode.starts_with("smooth") {
			r = format!("clamp({r}, min({d}, {e}), max({d}, {e}))");
		}
		c.out(n, if vec { "Vector" } else { "Result" }, if vec { Ty::Vec } else { Ty::Float }, &r);
		Ok(())
	}
	let modes = || [PropDef::choice("interpolation", &["linear", "stepped", "smoothstep", "smootherstep"]), PropDef::new("clamp", true)];
	register(
		Def::new("map_range", "Map Range", "converter").desc("From one range of numbers to another").props(modes()).inputs([S::float("Value", 1.0), S::float("From Min", 0.0), S::float("From Max", 1.0), S::float("To Min", 0.0), S::float("To Max", 1.0), S::float("Steps", 4.0).show_if("interpolation=stepped")]).outputs([S::float("Result", 0.0)]).trees(VALUE_TREES),
		|c, n| map(c, n, false),
	);
	register(
		Def::new("map_range_vector", "Map Range Vector", "vector").props(modes()).inputs([vec_in("Vector"), vec_in("From Min"), S::vector("From Max", [1.0; 3]), vec_in("To Min"), S::vector("To Max", [1.0; 3]), S::vector("Steps", [4.0; 3]).show_if("interpolation=stepped")]).outputs([S::plain("Vector", K::Vector)]).trees(VALUE_TREES),
		|c, n| map(c, n, true),
	);
	register(Def::new("clamp", "Clamp", "converter").props([PropDef::choice("type", &["minmax", "range"]).desc("range = the limits may be the wrong way round")]).inputs([S::float("Value", 1.0), S::float("Min", 0.0), S::float("Max", 1.0)]).outputs([S::float("Result", 0.0)]).trees(VALUE_TREES), |c, n| {
		let (x, a, b) = (c.f(n, "Value")?, c.f(n, "Min")?, c.f(n, "Max")?);
		c.out(n, "Result", Ty::Float, &if c.ps(n, "type") == "range" { format!("clamp({x}, min({a}, {b}), max({a}, {b}))") } else { format!("min(max({x}, {a}), {b})") });
		Ok(())
	});
	register(Def::new("blackbody", "Blackbody", "converter").inputs([S::float("Temperature", 6500.0).range(800.0, 20000.0)]).outputs([S::color("Color", [0.0; 3])]).trees(VALUE_TREES), |c, n| {
		c.lib("blackbody");
		let t = c.f(n, "Temperature")?;
		c.out(n, "Color", Ty::Vec, &format!("blackbody({t})"));
		Ok(())
	});
	register(Def::new("wavelength", "Wavelength", "converter").inputs([S::float("Wavelength", 500.0).range(380.0, 780.0).desc("Nanometres")]).outputs([S::color("Color", [0.0; 3])]).trees(VALUE_TREES), |c, n| {
		c.lib("wavelength");
		let t = c.f(n, "Wavelength")?;
		c.out(n, "Color", Ty::Vec, &format!("wavelength({t})"));
		Ok(())
	});
	register(Def::new("rgb_to_bw", "RGB to BW", "converter").inputs([S::color("Color", [0.5; 3])]).outputs([S::float("Val", 0.0)]).trees(VALUE_TREES), |c, n| {
		let x = c.v(n, "Color")?;
		c.out(n, "Val", Ty::Float, &format!("lum({x})"));
		Ok(())
	});
	register(
		Def::new("vector_math", "Vector Math", "vector").props([PropDef::choice("operation", VECTOR_OPS)]).inputs([vec_in("A"), vec_in("B").show_if(TWO), vec_in("C").show_if("operation=multiply_add|faceforward|wrap"), S::float("Scale", 1.0).desc("Scale, or the index of refraction").show_if("operation=scale|refract")]).outputs([S::plain("Vector", K::Vector), S::float("Value", 0.0).show_if("operation=dot|distance|length")]).trees(VALUE_TREES),
		|c, n| {
			c.lib("vmath");
			let op = c.ps(n, "operation");
			let a = c.v(n, "A")?;
			let a = c.share(a);
			let second = !matches!(op.as_str(), "length" | "scale" | "normalize" | "absolute" | "sign" | "floor" | "ceil" | "fraction" | "sine" | "cosine" | "tangent" | "round");
			let b = if second { c.v(n, "B")? } else { String::new() };
			let b = if second { c.share(b) } else { b };
			let mut val = None;
			let e = match op.as_str() {
				"subtract" => format!("{a} - {b}"),
				"multiply" => format!("{a} * {b}"),
				"divide" => format!("safe_div3({a}, {b})"),
				"multiply_add" => format!("{a} * {b} + {}", c.v(n, "C")?),
				"cross" => format!("cross({a}, {b})"),
				"project" => format!("project3({a}, {b})"),
				"reflect" => format!("reflect({a}, safe_norm({b}))"),
				"refract" => format!("refract({a}, safe_norm({b}), {})", c.f(n, "Scale")?),
				"faceforward" => format!("select(-{a}, {a}, dot({}, {b}) < 0.)", c.v(n, "C")?),
				"dot" => {
					val = Some(format!("dot({a}, {b})"));
					"vec3f(0.)".into()
				}
				"distance" => {
					val = Some(format!("distance({a}, {b})"));
					"vec3f(0.)".into()
				}
				"length" => {
					val = Some(format!("length({a})"));
					"vec3f(0.)".into()
				}
				"scale" => format!("{a} * {}", c.f(n, "Scale")?),
				"normalize" => format!("safe_norm({a})"),
				"absolute" => format!("abs({a})"),
				"power" => format!("vec3f(safe_pow({a}.x, {b}.x), safe_pow({a}.y, {b}.y), safe_pow({a}.z, {b}.z))"),
				"sign" => format!("sign({a})"),
				"minimum" => format!("min({a}, {b})"),
				"maximum" => format!("max({a}, {b})"),
				"floor" => format!("floor({a})"),
				"ceil" => format!("ceil({a})"),
				"fraction" => format!("fract({a})"),
				"modulo" => format!("{a} - {b} * trunc(safe_div3({a}, {b}))"),
				"wrap" => format!("wrap3({a}, {b}, {})", c.v(n, "C")?),
				"snap" => format!("floor(safe_div3({a}, {b})) * {b}"),
				"sine" => format!("sin({a})"),
				"cosine" => format!("cos({a})"),
				"tangent" => format!("tan({a})"),
				"round" => format!("sign({a}) * floor(abs({a}) + .5)"),
				_ => format!("{a} + {b}"),
			};
			c.out(n, "Vector", Ty::Vec, &e);
			c.out(n, "Value", Ty::Float, &val.unwrap_or("0.".into()));
			Ok(())
		},
	);
	register(
		Def::new("radial_tiling", "Radial Tiling", "vector")
			.desc("Sectors round the origin, as of a polygon with that many sides: each with coordinates of its own")
			.props([PropDef::new("normalize", false).desc("Coordinates from 0 to 1 across a sector")])
			.inputs([vec_in("Vector"), S::float("Sides", 5.0).range(2.0, 1000.0), S::factor("Roundness", 0.0)])
			.outputs([S::plain("Segment Coordinates", K::Vector), S::float("Segment ID", 0.0), S::float("Segment Width", 0.0), S::float("Segment Rotation", 0.0)])
			.trees(VALUE_TREES),
		|c, n| {
			c.lib("radial_tile");
			let (v, s, r) = (c.v(n, "Vector")?, c.f(n, "Sides")?, c.f(n, "Roundness")?);
			let t = c.share(format!("radial_tile(({v}).xy, {s}, {r}, {})", c.pb(n, "normalize")));
			c.out(n, "Segment Coordinates", Ty::Vec, &format!("vec3f({t}.p, 0.)"));
			c.out(n, "Segment ID", Ty::Float, &format!("{t}.id"));
			c.out(n, "Segment Width", Ty::Float, &format!("{t}.wide"));
			c.out(n, "Segment Rotation", Ty::Float, &format!("{t}.turn"));
			Ok(())
		},
	);
	register(
		Def::new("vector_rotate", "Vector Rotate", "vector")
			.props([PropDef::choice("type", &["axis_angle", "x", "y", "z", "euler"]), PropDef::new("invert", false)])
			.inputs([vec_in("Vector"), vec_in("Center"), S::vector("Axis", [0.0, 0.0, 1.0]).show_if("type=axis_angle"), S::float("Angle", 0.0).show_if("type=axis_angle|x|y|z"), vec_in("Rotation").show_if("type=euler")])
			.outputs([S::plain("Vector", K::Vector)])
			.trees(VALUE_TREES),
		|c, n| {
			let (v, o) = (c.v(n, "Vector")?, c.v(n, "Center")?);
			let o = c.share(o);
			let inv = c.pb(n, "invert");
			let kind = c.ps(n, "type");
			let e = if kind == "euler" {
				let r = c.v(n, "Rotation")?;
				if inv { format!("(({v}) - {o}) * euler3({r}) + {o}") } else { format!("euler3({r}) * (({v}) - {o}) + {o}") }
			} else {
				c.lib("turn");
				let axis = match kind.as_str() {
					"x" => "vec3f(1., 0., 0.)".into(),
					"y" => "vec3f(0., 1., 0.)".into(),
					"z" => "vec3f(0., 0., 1.)".into(),
					_ => c.v(n, "Axis")?,
				};
				let a = c.f(n, "Angle")?;
				format!("turn(({v}) - {o}, {axis}, {}{a}) + {o}", if inv { "-" } else { "" })
			};
			c.out(n, "Vector", Ty::Vec, &e);
			Ok(())
		},
	);
	register(
		Def::new("normal", "Normal", "vector").desc("A fixed direction, and how much another one agrees with it").props([PropDef::new("direction", [0.0f32, 0.0, 1.0])]).inputs([S::plain("Normal", K::Vector)]).outputs([S::plain("Normal", K::Vector), S::float("Dot", 0.0)]).trees(VALUE_TREES),
		|c, n| {
			let d = c.param(n, "direction").vec3().normalize_or(glam::Vec3::Z).to_array();
			let d = c.vec(d);
			let v = c.v(n, "Normal")?;
			c.out(n, "Normal", Ty::Vec, &d);
			c.out(n, "Dot", Ty::Float, &format!("dot({d}, normalize({v}))"));
			Ok(())
		},
	);
}

fn ramp(c: &mut Ctx, n: &Node, r: &tex::Ramp, x: &str) {
	let alpha = c.used(n, "Alpha") || r.stops.iter().any(|s| s.1.w != 1.0);
	let four = |c: &mut Ctx, v: glam::Vec4| {
		let rgb = c.vec([v.x, v.y, v.z]);
		if alpha { format!("vec4f({rgb}, {})", c.num(v.w)) } else { format!("vec4f({rgb}, 1.)") }
	};
	let Some(first) = r.stops.first() else {
		c.out(n, "Color", Ty::Vec, "vec3f(0.)");
		c.out(n, "Alpha", Ty::Float, "1.");
		return;
	};
	let v = c.fresh("r");
	let e = four(c, first.1);
	c.line(&format!("var {v} = {e};"));
	let simple = r.mode == 0 && r.interpolation < 3;
	let cols: Vec<String> = r.stops.iter().map(|s| four(c, s.1)).collect();
	let pos: Vec<String> = r.stops.iter().map(|s| c.num(s.0)).collect();
	for i in 1..r.stops.len() {
		let (a, b) = (&pos[i - 1], &pos[i]);
		if r.interpolation == 2 {
			c.line(&format!("if ({x} >= {b}) {{ {v} = {}; }}", cols[i]));
			continue;
		}
		let t = format!("clamp(({x} - {a}) / max({b} - {a}, 1e-7), 0., 1.)");
		if simple {
			let t = if r.interpolation == 1 { format!("smoothstep(0., 1., {t})") } else { t };
			c.line(&format!("{v} = mix({v}, {}, {t});", cols[i]));
			continue;
		}
		let e = if r.interpolation >= 3 {
			c.lib("ramp");
			let at = |k: i64| &cols[k.clamp(0, cols.len() as i64 - 1) as usize];
			let i = i as i64;
			format!("ramp_cubic({}, {}, {}, {}, {t}, {})", at(i - 2), at(i - 1), at(i), at(i + 1), r.interpolation == 4)
		} else {
			let k = if r.mode == 1 { "hsv" } else { "hsl" };
			c.lib(k);
			c.lib("hue_mix");
			let (p, q, w) = (c.fresh("p"), c.fresh("q"), c.fresh("t"));
			c.line(&format!("let {p} = vec4f(rgb_{k}({}.rgb), {}.a); let {q} = vec4f(rgb_{k}({}.rgb), {}.a); let {w} = {t};", cols[i - 1], cols[i - 1], cols[i], cols[i]));
			format!("vec4f({k}_rgb(vec3f(hue_mix({p}.x, {q}.x, {w}, {}u), mix({p}.yz, {q}.yz, {w}))), mix({p}.w, {q}.w, {w}))", r.hue)
		};
		c.line(&format!("if ({x} > {a}) {{ {v} = {e}; }}"));
	}
	c.out(n, "Color", Ty::Vec, &format!("{v}.rgb"));
	c.out(n, "Alpha", Ty::Float, &format!("{v}.a"));
}
