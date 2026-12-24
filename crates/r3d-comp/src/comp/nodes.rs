//! Nodes that go pixel by pixel.
use super::kinds::{Kind, pixel, pixel_with};
use super::run::far;
use anyhow::Result;
use r3d_core::defs::{Def, PropDef, SocketDef as S, SocketKind as K};
use r3d_core::{Document, Node, NodeTree, Value};
use r3d_nodes::graph::{self, Sockets};
use r3d_nodes::shader::{self, Ctx, Ty, float};
use r3d_nodes::tex::Curve;
use r3d_render::color::{self, Space};

pub const EDGES: [&str; 4] = ["transparent", "extend", "repeat", "mirror"];
pub const SAMPLING: [&str; 3] = ["bilinear", "nearest", "bicubic"];

pub(super) fn pick(l: &[&str], v: &str) -> u32 {
	l.iter().position(|x| *x == v).unwrap_or(0) as u32
}
/// How lengths of a node are written.
pub(super) fn relative() -> PropDef {
	PropDef::new("relative", true).label("Same look at every size").desc("Lengths count in pixels of a picture 1920 wide; off = pixels of the finished picture")
}
pub(super) fn image(n: &str) -> S {
	S::color(n, [0.8; 3])
}
/// A picture that is nothing when nothing is plugged in.
pub(super) fn input(n: &str) -> S {
	S::new(n, K::Color, [0.0f32, 0.0, 0.0, 0.0])
}
pub(super) fn fac() -> S {
	S::factor("Fac", 1.0)
}
pub(super) fn out(n: &str) -> S {
	S::plain(n, K::Color)
}
pub(super) fn num(n: &str) -> S {
	S::plain(n, K::Float)
}
fn unit(c: &Ctx, n: &Node) -> &'static str {
	if c.pb(n, "relative") { "mats[6]" } else { "mats[7]" }
}
fn rgba(c: &mut Ctx, n: &Node, s: &str) -> Result<String> {
	let e = c.input(n, s, Ty::Rgba)?;
	Ok(c.share(e))
}
/// A formula for the colour that leaves the cover alone and mixes with what came in by `Fac`.
fn colour(c: &mut Ctx, n: &Node, f: &dyn Fn(&str) -> String) -> Result<()> {
	let i = rgba(c, n, "Image")?;
	let f = f(&format!("{i}.rgb"));
	let e = if n.inputs.contains_key("Fac") || c.linked(n, "Fac") {
		let k = c.f(n, "Fac")?;
		format!("vec4f(mix({i}.rgb, {f}, {k}), {i}.a)")
	} else {
		format!("vec4f({f}, {i}.a)")
	};
	c.out(n, "Image", Ty::Rgba, &e);
	Ok(())
}
fn ycc(c: &Ctx, n: &Node) -> u32 {
	pick(&["601", "709", "jpeg"], &c.ps(n, "ycc"))
}
fn here(c: &Ctx) -> String {
	format!("(*{}).P.xy", c.sh)
}
/// The picture cut out by a matte.
fn keyed(c: &mut Ctx, n: &Node, i: &str, matte: &str) {
	let m = c.share(matte.to_string());
	c.out(n, "Image", Ty::Rgba, &format!("{i} * {m}"));
	c.out(n, "Matte", Ty::Float, &m);
}
fn matte_outs() -> [S; 2] {
	[out("Image"), num("Matte")]
}
pub(super) fn space_prop(name: &str, first: &str) -> PropDef {
	let mut l: Vec<(String, String)> = color::SPACES.iter().map(|s| (s.id.to_string(), s.label.to_string())).collect();
	l.sort_by_key(|x| x.0 != first);
	PropDef { options: l, ..PropDef::new(name, first) }
}
fn mat3(m: glam::DMat3) -> String {
	let c = m.to_cols_array();
	format!("mat3x3f({})", c.iter().map(|v| float(*v as f32)).collect::<Vec<_>>().join(", "))
}
/// Code that takes a colour from one space to another.
pub(super) fn convert(from: &Space, to: &Space, x: &str) -> String {
	let light = if from.curve == color::Curve::Linear { x.to_string() } else { format!("min(curve_in({}u, {x}), vec3f(6e4))", from.curve as u32) };
	let turned = if from.gamut == to.gamut { light } else { format!("{} * {light}", mat3(color::matrix(from.gamut, to.gamut))) };
	if to.curve == color::Curve::Linear { turned } else { format!("curve_out({}u, {turned})", to.curve as u32) }
}

pub(super) fn register_all() {
	shader::add_library(include_str!("pixel.wgsl"));
	shader::add_library(&format!("\n//@ c_space:\n{}\n", color::WGSL));
	put_together();
	colours();
	parts();
	filters();
	places();
	masks();
	keys();
}

fn put_together() {
	pixel(
		Def::new("alpha_over", "Alpha Over", "color").desc("One picture over the other")
			.props([PropDef::choice("type", &["over", "disjoint", "conjoint"]).desc("What the edges of the two have to do with each other: nothing, never the same place, always the same place"), PropDef::new("straight", false).label("Straight alpha").desc("The foreground is not multiplied by its cover yet")])
			.inputs([fac(), image("Background"), image("Foreground")])
			.outputs([out("Image")]),
		|c, n| {
			c.lib("c_over");
			let (f, b, a) = (c.f(n, "Fac")?, rgba(c, n, "Background")?, rgba(c, n, "Foreground")?);
			let how = pick(&["over", "disjoint", "conjoint"], &c.ps(n, "type"));
			c.out(n, "Image", Ty::Rgba, &format!("c_over({b}, {a}, {f}, {}, {how}u)", c.pb(n, "straight")));
			Ok(())
		},
	);
	pixel_with(
		Def::new("z_combine", "Depth Combine", "color").desc("What is nearer hides what is behind")
			.props([PropDef::new("use_alpha", false).desc("What lies behind shows through where the nearer one is not solid"), PropDef::new("anti_alias", true).label("Smooth edges")])
			.inputs([image("A"), S::float("Depth A", 1e10), image("B"), S::float("Depth B", 1e10)])
			.outputs([out("Image"), num("Depth")]),
		Kind { far: &["Depth A", "Depth B"], ..Default::default() },
		|c, n| {
			let (a, b, za, zb) = (rgba(c, n, "A")?, rgba(c, n, "B")?, far(c, n, "Depth A")?, far(c, n, "Depth B")?);
			let at = format!("vec2i((*{}).P.xy)", c.sh);
			let m = c.fresh("m");
			if c.pb(n, "anti_alias") {
				c.line(&format!("var {m} = 0.; for (var i = 0; i < 9; i++) {{ let o = {at} + vec2i(i % 3 - 1, i / 3 - 1); let w = f32((2 - abs(i % 3 - 1)) * (2 - abs(i / 3 - 1))); if (dot1({za}, o).x <= dot1({zb}, o).x) {{ {m} += w / 16.; }} }}"));
			} else {
				c.line(&format!("let {m} = select(0., 1., dot1({za}, {at}).x <= dot1({zb}, {at}).x);"));
			}
			let e = if c.pb(n, "use_alpha") { format!("mix({b} + {a} * (1. - {b}.a), {a} + {b} * (1. - {a}.a), {m})") } else { format!("mix({b}, {a}, {m})") };
			c.out(n, "Image", Ty::Rgba, &e);
			c.out(n, "Depth", Ty::Float, &format!("min(dot1({za}, {at}).x, dot1({zb}, {at}).x)"));
			Ok(())
		},
	);
	pixel(Def::new("set_alpha", "Set Alpha", "color").props([PropDef::choice("mode", &["apply", "replace"]).desc("Multiply the picture by the cover, or only write it down beside the colours")]).inputs([image("Image"), S::factor("Alpha", 1.0)]).outputs([out("Image")]), |c, n| {
		let (i, a) = (rgba(c, n, "Image")?, c.f(n, "Alpha")?);
		let e = if c.ps(n, "mode") == "replace" { format!("vec4f({i}.rgb, {a})") } else { format!("{i} * {a}") };
		c.out(n, "Image", Ty::Rgba, &e);
		Ok(())
	});
	pixel(Def::new("premul_key", "Alpha Convert", "color").props([PropDef::choice("type", &["straight_to_premul", "premul_to_straight"])]).inputs([image("Image")]).outputs([out("Image")]), |c, n| {
		let i = rgba(c, n, "Image")?;
		let e = if c.ps(n, "type") == "straight_to_premul" { format!("vec4f({i}.rgb * {i}.a, {i}.a)") } else { format!("select({i}, vec4f({i}.rgb / max({i}.a, 1e-6), {i}.a), {i}.a > 0.)") };
		c.out(n, "Image", Ty::Rgba, &e);
		Ok(())
	});
	pixel_with(
		Def::new("split", "Split", "output").desc("Two pictures side by side, to compare them").props([PropDef::choice("axis", &["x", "y", "turned"]), PropDef::new("line", true).desc("Draw a line between them")]).inputs([image("Image 1"), image("Image 2"), S::factor("Factor", 0.5).show_if("axis=x|y"), S::factor("X", 0.5).desc("A point the line goes through").show_if("axis=turned"), S::factor("Y", 0.5).show_if("axis=turned"), S::float("Angle", 0.0).show_if("axis=turned")]).outputs([out("Image")]),
		Kind { spatial: true, ..Default::default() },
		|c, n| {
			let (a, b, f) = (rgba(c, n, "Image 1")?, rgba(c, n, "Image 2")?, c.f(n, "Factor")?);
			let d = match c.ps(n, "axis").as_str() {
				"y" => format!("((*{}).uv.y - {f}) * mats[5]", c.sh),
				"turned" => {
					let (x, y, r) = (c.f(n, "X")?, c.f(n, "Y")?, c.f(n, "Angle")?);
					format!("dot(((*{}).uv - vec2f({x}, {y})) * vec2f(mats[4], mats[5]), vec2f(cos({r}), sin({r})))", c.sh)
				}
				_ => format!("((*{}).uv.x - {f}) * mats[4]", c.sh),
			};
			let d = c.share(d);
			let e = format!("select({b}, {a}, {d} < 0.)");
			c.out(n, "Image", Ty::Rgba, &if c.pb(n, "line") { format!("select({e}, vec4f(1.), abs({d}) < max(mats[6], 1.) * .75)") } else { e });
			Ok(())
		},
	);
	shader::give("switch", |c, n| {
		let ty = match c.ps(n, "data_type").as_str() {
			"color" => Ty::Rgba,
			"vector" | "vector2" | "rotation" => Ty::Vec,
			_ => Ty::Float,
		};
		let (s, a, b) = (c.input(n, "Switch", Ty::Bool)?, c.input(n, "False", ty)?, c.input(n, "True", ty)?);
		c.out(n, "Output", ty, &format!("select({a}, {b}, {s})"));
		Ok(())
	});
}

fn colours() {
	pixel(Def::new("exposure", "Exposure", "color").desc("Light by stops").inputs([image("Image"), S::float("Exposure", 0.0).range(-10.0, 10.0)]).outputs([out("Image")]), |c, n| {
		let e = c.f(n, "Exposure")?;
		colour(c, n, &|x| format!("{x} * exp2({e})"))
	});
	pixel(Def::new("posterize", "Posterize", "color").desc("Few steps instead of soft changes").inputs([image("Image"), S::float("Steps", 8.0).range(2.0, 1024.0)]).outputs([out("Image")]), |c, n| {
		let s = c.f(n, "Steps")?;
		let s = c.share(format!("clamp({s}, 2., 1024.)"));
		colour(c, n, &|x| format!("floor({x} * {s}) / {s}"))
	});
	let wheel = |n: &str, d: f32, m: &str| [S::float(n, 1.0).range(0.0, 2.0).show_if(m), S::color(&format!("{n} Color"), [d; 3]).show_if(m)];
	let (lgg, cdl, wp) = ("method=lift_gamma_gain|lift_gamma_gain_linear", "method=offset_power_slope", "method=white_point");
	pixel(
		Def::new("color_balance", "Color Balance", "color")
			.desc("Shadows, middle tones and lights apart; or a new white")
			.props([PropDef::choice("method", &["lift_gamma_gain", "offset_power_slope", "white_point", "lift_gamma_gain_linear"]).desc("Lift, gamma and gain on the picture as the eye sees it, or in light as it is; offset, power and slope are those of the ASC colour decision list")])
			.inputs([fac(), image("Image")])
			.inputs(wheel("Lift", 1.0, lgg))
			.inputs(wheel("Gamma", 1.0, lgg))
			.inputs(wheel("Gain", 1.0, lgg))
			.inputs([S::float("Offset", 0.0).range(-1.0, 1.0).show_if(cdl), S::color("Offset Color", [0.0; 3]).show_if(cdl)])
			.inputs(wheel("Power", 1.0, cdl))
			.inputs(wheel("Slope", 1.0, cdl))
			.inputs([S::float("Input Temperature", 6500.0).range(1800.0, 25000.0).show_if(wp), S::float("Input Tint", 10.0).range(-150.0, 150.0).show_if(wp), S::float("Output Temperature", 6500.0).range(1800.0, 25000.0).show_if(wp), S::float("Output Tint", 10.0).range(-150.0, 150.0).show_if(wp)])
			.outputs([out("Image")]),
		|c, n| match c.ps(n, "method").as_str() {
			"offset_power_slope" => {
				let (o, oc, p, pc, s, sc) = (c.f(n, "Offset")?, c.v(n, "Offset Color")?, c.f(n, "Power")?, c.v(n, "Power Color")?, c.f(n, "Slope")?, c.v(n, "Slope Color")?);
				colour(c, n, &|x| format!("pow(max({x} * ({s} * {sc}) + ({o} + {oc}), vec3f(0.)), max({p} * {pc}, vec3f(1e-4)))"))
			}
			"white_point" => {
				c.lib("c_white");
				let (a, b, d, e) = (c.f(n, "Input Temperature")?, c.f(n, "Input Tint")?, c.f(n, "Output Temperature")?, c.f(n, "Output Tint")?);
				colour(c, n, &|x| format!("c_adapt({x}, c_white({a}, {b}), c_white({d}, {e}))"))
			}
			m => {
				// lift moves black and leaves white, gain is the other way round
				let (l, lc, g, gc, k, kc) = (c.f(n, "Lift")?, c.v(n, "Lift Color")?, c.f(n, "Gamma")?, c.v(n, "Gamma Color")?, c.f(n, "Gain")?, c.v(n, "Gain Color")?);
				if m == "lift_gamma_gain_linear" {
					let up = c.share(format!("{l} - 1. + ({lc} - 1.)"));
					return colour(c, n, &|x| format!("pow(max(({x} + {up} * (1. - {x})) * ({k} * {kc}), vec3f(0.)), 1. / max({g} * {gc}, vec3f(1e-4)))"));
				}
				// in numbers as the eye sees them
				c.lib("c_curve3");
				colour(c, n, &|x| format!("c_linear(pow(max(((c_srgb({x}) - 1.) * (2. - {l} * {lc}) + 1.) * ({k} * {kc}), vec3f(0.)), 1. / max({g} * {gc}, vec3f(1e-4))))"))
			}
		},
	);
	let zones = ["Master", "Shadows", "Midtones", "Highlights"];
	pixel(
		Def::new("color_correction", "Color Correction", "color")
			.desc("Strength, contrast and brightness of the whole picture and of its dark, middle and light parts")
			.props(["red", "green", "blue"].map(|k| PropDef::new(k, true).desc("Change this channel")))
			.inputs([image("Image"), fac().desc("Where to correct")])
			.inputs(zones.iter().flat_map(|z| [("Saturation", 1.0, 0.0, 4.0), ("Contrast", 1.0, 0.0, 4.0), ("Gamma", 1.0, 0.0, 4.0), ("Gain", 1.0, 0.0, 4.0), ("Offset", 0.0, -1.0, 1.0)].map(|p| S::float(&format!("{z} {}", p.0), p.1).range(p.2, p.3))))
			.inputs([S::factor("Midtones Start", 0.2).desc("Brightness at which the dark parts end"), S::factor("Midtones End", 0.7)])
			.outputs([out("Image")]),
		move |c, n| {
			c.lib("c_zones");
			let i = rgba(c, n, "Image")?;
			let (a, b) = (c.f(n, "Midtones Start")?, c.f(n, "Midtones End")?);
			let w = c.share(format!("c_zones({i}.rgb, {a}, {b})"));
			let mut p = Vec::new();
			for k in ["Saturation", "Contrast", "Gamma", "Gain", "Offset"] {
				let [m, s, d, h] = [c.f(n, &format!("Master {k}"))?, c.f(n, &format!("Shadows {k}"))?, c.f(n, &format!("Midtones {k}"))?, c.f(n, &format!("Highlights {k}"))?];
				let e = format!("dot({w}, vec3f({s}, {d}, {h}))");
				p.push(c.share(if k == "Offset" { format!("{m} + {e}") } else { format!("{m} * {e}") }));
			}
			let on = ["red", "green", "blue"].map(|k| c.pb(n, k).to_string()).join(", ");
			let f = c.f(n, "Fac")?;
			c.out(n, "Image", Ty::Rgba, &format!("vec4f(mix({i}.rgb, select({i}.rgb, c_correct({i}.rgb, {}, {}, {}, {}, {}), vec3<bool>({on})), {f}), {i}.a)", p[0], p[1], p[2], p[3], p[4]));
			Ok(())
		},
	);
	let flat = |n: &str| PropDef::new(n, Value::List([[0.0, 0.5], [1.0, 0.5]].map(|p| Value::List(p.map(Value::Float).to_vec())).to_vec())).desc("Points over the hue, 0 to 1: [[hue, value], ...]; 0.5 changes nothing");
	pixel(Def::new("hue_correct", "Hue Correct", "color").desc("Hue, strength and brightness by the hue of the pixel").props([flat("hue"), flat("saturation"), flat("value")]).inputs([fac(), image("Image")]).outputs([out("Image")]), |c, n| {
		c.lib("curve");
		c.lib("hsv");
		let t: Vec<String> = ["hue", "saturation", "value"].iter().map(|k| c.param(n, k)).collect::<Vec<_>>().iter().map(|k| c.table(&Curve::new(&ring(k), 0.0, 1.0).table)).collect();
		let i = rgba(c, n, "Image")?;
		let q = c.share(format!("rgb_hsv({i}.rgb)"));
		colour(c, n, &|_| {
			let k = |t: &String| format!("curve_at({t}, {q}.x, 0., 1., false)");
			// grey has no hue
			format!("select({i}.rgb, hsv_rgb(vec3f(fract({q}.x + {} + .5), clamp({q}.y * {} * 2., 0., 1.), {q}.z * {} * 2.)), {q}.y > 0.)", k(&t[0]), k(&t[1]), k(&t[2]))
		})
	});
	pixel(Def::new("convert_color_space", "Convert Color Space", "color").desc("From one way of writing colours to another: camera logs, ACES, screens").props([space_prop("from", "linear"), space_prop("to", "srgb")]).inputs([image("Image")]).outputs([out("Image")]), |c, n| {
		c.lib("c_space");
		let (a, b) = (c.ps(n, "from"), c.ps(n, "to"));
		let (Some(a), Some(b)) = (color::space(&a), color::space(&b)) else { anyhow::bail!("unknown colour space '{a}' or '{b}'") };
		colour(c, n, &|x| if a.id == b.id { x.to_string() } else { convert(a, b, x) })
	});
	pixel_with(
		Def::new("vignette", "Vignette", "color").desc("Darker to the corners").inputs([image("Image"), S::factor("Amount", 0.4), S::float("Size", 0.75).range(0.0, 2.0), S::factor("Softness", 0.6), S::float("Roundness", 0.5).range(0.0, 1.0), S::color("Color", [0.0; 3])]).outputs([out("Image")]),
		Kind { spatial: true, ..Default::default() },
		|c, n| {
			let (a, s, k, r, x) = (c.f(n, "Amount")?, c.f(n, "Size")?, c.f(n, "Softness")?, c.f(n, "Roundness")?, c.v(n, "Color")?);
			let q = c.share(format!("(*{}).uv * 2. - 1.", c.sh));
			// between the shape of the picture and a circle, 1 at the corners
			let d = c.share(format!("length({q} * mix(vec2f(1.), vec2f(max(mats[10], 1.), max(1. / mats[10], 1.)), {r})) / length(mix(vec2f(1.), vec2f(max(mats[10], 1.), max(1. / mats[10], 1.)), {r}))"));
			let m = c.share(format!("{a} * smoothstep({s} * (1. - {k}), {s} * (1. - {k}) + max({k}, 1e-3) + .25 * {s}, {d})"));
			colour(c, n, &|i| format!("mix({i}, {i} * {x}, {m})"))
		},
	);
	pixel_with(
		Def::new("film_grain", "Film Grain", "color").desc("Grain that is new in every frame").props([PropDef::new("seed", 0i64), PropDef::new("animate", true), relative()]).inputs([image("Image"), S::float("Amount", 0.15).range(0.0, 2.0), S::float("Size", 1.6).range(0.5, 20.0), S::factor("Color", 0.3)]).outputs([out("Image")]),
		Kind { spatial: true, timed: true, ..Default::default() },
		|c, n| {
			c.lib("c_grain");
			let (a, s, k) = (c.f(n, "Amount")?, c.f(n, "Size")?, c.f(n, "Color")?);
			let u = unit(c, n);
			let seed = c.param(n, "seed").as_i64().unwrap_or(0);
			let seed = if c.pb(n, "animate") { format!("i32(mats[8]) * 131 + {seed}") } else { format!("{seed}") };
			let p = format!("(*{}).P.xy", c.sh);
			colour(c, n, &|x| format!("c_grain({x}, {p}, {s} * {u}, {a}, {k}, {seed})"))
		},
	);
}

fn parts() {
	let modes = || [PropDef { options: [("rgb", "RGB"), ("hsv", "HSV"), ("hsl", "HSL"), ("ycc", "YCbCr"), ("yuv", "YUV")].map(|o| (o.0.to_string(), o.1.to_string())).to_vec(), ..PropDef::new("mode", "rgb") }, PropDef { options: [("601", "ITU 601"), ("709", "ITU 709"), ("jpeg", "JPEG")].map(|o| (o.0.to_string(), o.1.to_string())).to_vec(), ..PropDef::new("ycc", "709") }.label("YCbCr").show_if("mode=ycc")];
	pixel(
		Def::new("separate_rgba", "Separate Color and Alpha", "converter").props(modes()).inputs([image("Image")]).outputs([num("Red").desc("Or hue, brightness"), num("Green").desc("Or saturation, blue difference"), num("Blue").desc("Or value, lightness, red difference"), num("Alpha")]),
		move |c, n| {
			let i = rgba(c, n, "Image")?;
			let e = match c.ps(n, "mode").as_str() {
				"hsv" => {
					c.lib("hsv");
					format!("rgb_hsv({i}.rgb)")
				}
				"hsl" => {
					c.lib("hsl");
					format!("rgb_hsl({i}.rgb)")
				}
				"ycc" => {
					c.lib("c_ycc");
					format!("c_ycc({i}.rgb, {}u)", ycc(c, n))
				}
				"yuv" => {
					c.lib("c_yuv");
					format!("c_yuv({i}.rgb)")
				}
				_ => format!("{i}.rgb"),
			};
			let x = c.share(e);
			for (o, k) in [("Red", "x"), ("Green", "y"), ("Blue", "z")] {
				c.out(n, o, Ty::Float, &format!("{x}.{k}"));
			}
			c.out(n, "Alpha", Ty::Float, &format!("{i}.a"));
			Ok(())
		},
	);
	pixel(Def::new("combine_rgba", "Combine Color and Alpha", "converter").props(modes()).inputs([S::factor("Red", 0.0), S::factor("Green", 0.0), S::factor("Blue", 0.0), S::factor("Alpha", 1.0)]).outputs([out("Image")]), move |c, n| {
		let (a, b, d, al) = (c.f(n, "Red")?, c.f(n, "Green")?, c.f(n, "Blue")?, c.f(n, "Alpha")?);
		let v = format!("vec3f({a}, {b}, {d})");
		let e = match c.ps(n, "mode").as_str() {
			"hsv" => {
				c.lib("hsv");
				format!("hsv_rgb({v})")
			}
			"hsl" => {
				c.lib("hsl");
				format!("hsl_rgb({v})")
			}
			"ycc" => {
				c.lib("c_ycc");
				format!("c_rgb({v}, {}u)", ycc(c, n))
			}
			"yuv" => {
				c.lib("c_yuv");
				format!("c_unyuv({v})")
			}
			_ => v,
		};
		c.out(n, "Image", Ty::Rgba, &format!("vec4f({e}, {al})"));
		Ok(())
	});
	pixel_with(
		Def::new("image_coordinates", "Image Coordinates", "input").desc("Where the pixel lies").outputs([S::plain("Uniform", K::Vector).desc("0 in the middle, 1 at the left and right edge"), S::plain("Normalized", K::Vector).desc("0 to 1 from the lower left corner"), S::plain("Pixel", K::Vector)]),
		Kind { spatial: true, ..Default::default() },
		|c, n| {
			let s = c.sh.clone();
			c.out(n, "Uniform", Ty::Vec, &format!("(*{s}).Po"));
			c.out(n, "Normalized", Ty::Vec, &format!("vec3f((*{s}).uv, 0.)"));
			c.out(n, "Pixel", Ty::Vec, &format!("vec3f(floor((*{s}).uv * vec2f(mats[4], mats[5]) / mats[7]), 0.)"));
			Ok(())
		},
	);
	pixel(Def::new("picture_info", "Image Info", "input").desc("Size of the pictures in the graph: all are as large as the frame").inputs([image("Image")]).outputs([S::plain("Dimensions", K::Vector), S::plain("Resolution", K::Vector), S::plain("Location", K::Vector), S::plain("Rotation", K::Float), S::plain("Scale", K::Vector)]), |c, n| {
		for o in ["Dimensions", "Resolution"] {
			c.out(n, o, Ty::Vec, "vec3f(mats[4] / mats[7], mats[5] / mats[7], 0.)");
		}
		c.out(n, "Location", Ty::Vec, "vec3f(0.)");
		c.out(n, "Rotation", Ty::Float, "0.");
		c.out(n, "Scale", Ty::Vec, "vec3f(1.)");
		Ok(())
	});
	pixel(Def::new("relative_to_pixel", "Relative to Pixel", "converter").desc("A share of the size of the picture as a length").props([PropDef::choice("reference", &["width", "height", "greater", "smaller", "diagonal"])]).inputs([S::float("Value", 0.1)]).outputs([num("Value")]), |c, n| {
		let v = c.f(n, "Value")?;
		let r = match c.ps(n, "reference").as_str() {
			"height" => "mats[5]",
			"greater" => "max(mats[4], mats[5])",
			"smaller" => "min(mats[4], mats[5])",
			"diagonal" => "length(vec2f(mats[4], mats[5]))",
			_ => "mats[4]",
		};
		c.out(n, "Value", Ty::Float, &format!("{v} * {r} / mats[7]"));
		Ok(())
	});
	pixel(Def::new("id_mask", "ID Mask", "matte").desc("1 where a number is the wanted one, for the index passes").props([PropDef::new("index", 0i64).min(0.0)]).inputs([S::float("ID value", 1.0)]).outputs([num("Alpha")]), |c, n| {
		let (v, i) = (c.f(n, "ID value")?, c.pn(n, "index"));
		c.out(n, "Alpha", Ty::Float, &format!("select(0., 1., abs({v} - {i}) < .5)"));
		Ok(())
	});
}

const FILTERS: [&str; 8] = ["soften", "box_sharpen", "diamond_sharpen", "laplace", "sobel", "prewitt", "kirsch", "shadow"];
fn filters() {
	pixel_with(Def::new("filter", "Filter", "filter").desc("Small filters of three by three pixels").props([PropDef::choice("type", &FILTERS)]).inputs([fac(), image("Image")]).outputs([out("Image")]), Kind { far: &["Image"], ..Default::default() }, move |c, n| {
		c.lib("c_filter");
		let (t, f, at) = (far(c, n, "Image")?, c.f(n, "Fac")?, here(c));
		let k = pick(&FILTERS, &c.ps(n, "type"));
		c.out(n, "Image", Ty::Rgba, &format!("max(mix(dot1({t}, vec2i({at})), c_filter({t}, {at}, {k}u), {f}), vec4f(0.))"));
		Ok(())
	});
	pixel_with(
		Def::new("anti_aliasing", "Anti-Aliasing", "filter").desc("Smooths stairs in pictures without samples, such as masks").inputs([image("Image"), S::factor("Threshold", 0.1).desc("How strong an edge must be"), S::factor("Contrast Limit", 0.125).desc("And how strong beside the light round it")]).outputs([out("Image")]),
		Kind { far: &["Image"], ..Default::default() },
		move |c, n| {
			c.lib("c_fxaa");
			let (t, a, b, at) = (far(c, n, "Image")?, c.f(n, "Threshold")?, c.f(n, "Contrast Limit")?, here(c));
			c.out(n, "Image", Ty::Rgba, &format!("c_fxaa({t}, {at}, {a} * .5, {b})"));
			Ok(())
		},
	);
	pixel_with(Def::new("pixelate", "Pixelate", "filter").desc("Blocks of one colour each").props([relative()]).inputs([image("Image"), S::float("Size", 16.0).range(1.0, 1024.0)]).outputs([out("Image")]), Kind { far: &["Image"], ..Default::default() }, move |c, n| {
		c.lib("c_blocks");
		let (t, s, at) = (far(c, n, "Image")?, c.f(n, "Size")?, here(c));
		let u = unit(c, n);
		c.out(n, "Image", Ty::Rgba, &format!("c_blocks({t}, {at}, {s} * {u}, vec2f(mats[2], mats[3] + mats[5]))"));
		Ok(())
	});
}

fn places() {
	let sampling = || PropDef::choice("interpolation", &SAMPLING);
	let edge = || PropDef::choice("edges", &EDGES).desc("What lies beyond the edge of the picture");
	pixel_with(
		Def::new("crop", "Crop", "transform").desc("Only a part of the picture").props([relative()]).inputs([image("Image"), S::float("X", 0.0).desc("Left edge"), S::float("Y", 0.0).desc("Lower edge"), S::float("Width", 1920.0).min(0.0), S::float("Height", 1080.0).min(0.0)]).outputs([out("Image")]),
		Kind { spatial: true, ..Default::default() },
		|c, n| {
			let (i, x, y, w, h) = (rgba(c, n, "Image")?, c.f(n, "X")?, c.f(n, "Y")?, c.f(n, "Width")?, c.f(n, "Height")?);
			let u = unit(c, n);
			let q = c.share(format!("(*{}).uv * vec2f(mats[4], mats[5])", c.sh));
			let (a, b) = (c.share(format!("vec2f({x}, {y}) * {u}")), c.share(format!("vec2f({x} + {w}, {y} + {h}) * {u}")));
			c.out(n, "Image", Ty::Rgba, &format!("select(vec4f(0.), {i}, all({q} >= {a}) && all({q} < {b}))"));
			Ok(())
		},
	);
	pixel_with(
		Def::new("displace", "Displace", "distort").desc("Every pixel comes from somewhere else").props([sampling(), edge(), relative()]).inputs([image("Image"), S::vector("Displacement", [0.0; 3]).desc("How far the picture moves, in pixels"), S::float("X Scale", 1.0), S::float("Y Scale", 1.0)]).outputs([out("Image")]),
		Kind { far: &["Image"], spatial: true, ..Default::default() },
		|c, n| {
			c.lib("c_tap");
			let (t, d, x, y) = (far(c, n, "Image")?, c.v(n, "Displacement")?, c.f(n, "X Scale")?, c.f(n, "Y Scale")?);
			let (e, s, u) = (pick(&EDGES, &c.ps(n, "edges")), how(c, n), unit(c, n));
			let d = c.share(d);
			c.out(n, "Image", Ty::Rgba, &format!("c_get({t}, (*{}).P.xy - vec2f({d}.x * {x}, -{d}.y * {y}) * {u}, {e}u, {s}u)", c.sh));
			Ok(())
		},
	);
	pixel_with(
		Def::new("map_uv", "Map UV", "distort").desc("Lays a picture on things after the render, by the UV pass").props([sampling(), edge()]).inputs([image("Image"), S::vector("UV", [0.0; 3])]).outputs([out("Image")]),
		Kind { far: &["Image", "UV"], spatial: true, ..Default::default() },
		// the third number of the pass says where there is anything
		|c, n| {
			c.lib("c_foot");
			let (t, u) = (far(c, n, "Image")?, far(c, n, "UV")?);
			let (e, s) = (pick(&EDGES, &c.ps(n, "edges")), how(c, n));
			let p = c.share(format!("vec2i((*{}).P.xy)", c.sh));
			let q = c.share(format!("dot1({u}, {p})"));
			// the smaller of the steps to both sides: the other one may lead to another thing
			let step = |a: &str| format!("dot1({u}, {p} + {a}).xy - {q}.xy");
			let small = c.fresh("d");
			c.line(&format!("var {small}: array<vec2f, 2>; {{ let a = {}; let b = {}; let c = {}; let d = {}; {small}[0] = select(b, a, dot(a, a) < dot(b, b)); {small}[1] = select(d, c, dot(c, c) < dot(d, d)); }}", step("vec2i(1, 0)"), step("vec2i(-1, 0)"), step("vec2i(0, 1)"), step("vec2i(0, -1)")));
			let z = c.share(format!("vec2f(textureDimensions({t}))"));
			c.out(n, "Image", Ty::Rgba, &format!("c_foot({t}, vec2f({q}.x, 1. - {q}.y) * {z}, {small}[0] * vec2f(1., -1.) * {z}, {small}[1] * vec2f(1., -1.) * {z}, {e}u, {s}u) * clamp({q}.z, 0., 1.)"));
			Ok(())
		},
	);
	pixel_with(
		Def::new("corner_pin", "Corner Pin", "distort").desc("The picture onto four corners, 0 to 1 over the frame").props([sampling()]).inputs([image("Image"), S::vector("Upper Left", [0.0, 1.0, 0.0]), S::vector("Upper Right", [1.0, 1.0, 0.0]), S::vector("Lower Left", [0.0; 3]), S::vector("Lower Right", [1.0, 0.0, 0.0])]).outputs([out("Image"), num("Plane")]),
		Kind { far: &["Image"], spatial: true, ..Default::default() },
		|c, n| {
			c.lib("c_pin");
			let (t, a, b, d, e, s) = (far(c, n, "Image")?, c.v(n, "Upper Left")?, c.v(n, "Upper Right")?, c.v(n, "Lower Left")?, c.v(n, "Lower Right")?, how(c, n));
			let m = c.share(format!("c_inverse(c_square(({d}).xy, ({e}).xy, ({b}).xy, ({a}).xy))"));
			let u = format!("(*{}).uv", c.sh);
			let q = c.share(format!("c_to({m}, {u})"));
			let (x, y) = (c.share(format!("c_to({m}, {u} + vec2f(1. / mats[4], 0.)) - {q}")), c.share(format!("c_to({m}, {u} - vec2f(0., 1. / mats[5])) - {q}")));
			let o = "vec2f(mats[2], mats[3])";
			let z = "vec2f(mats[4], mats[5])";
			let k = c.share(format!("c_inside({q}, {x}, {y}) * select(0., 1., ({m} * vec3f({u}, 1.)).z > 0.)"));
			c.out(n, "Image", Ty::Rgba, &format!("c_foot({t}, {o} + vec2f({q}.x, 1. - {q}.y) * {z}, {x} * vec2f(1., -1.) * {z}, {y} * vec2f(1., -1.) * {z}, 1u, {s}u) * {k}"));
			c.out(n, "Plane", Ty::Float, &k);
			Ok(())
		},
	);
	pixel_with(
		Def::new("lens_distortion", "Lens Distortion", "distort").desc("Bends the picture like a lens and lets its colours drift apart").props([PropDef::choice("type", &["radial", "horizontal"]), PropDef::new("fit", false).desc("Scale the picture so that no edge shows"), PropDef::new("jitter", false).desc("Noise instead of steps between the colours")]).inputs([image("Image"), S::float("Distortion", 0.0).range(-0.999, 1.0), S::float("Dispersion", 0.0).range(0.0, 1.0)]).outputs([out("Image")]),
		Kind { far: &["Image"], spatial: true, ..Default::default() },
		|c, n| {
			c.lib("c_lens");
			let (t, k, d) = (far(c, n, "Image")?, c.f(n, "Distortion")?, c.f(n, "Dispersion")?);
			let p = format!("(*{}).P.xy", c.sh);
			if c.ps(n, "type") == "horizontal" {
				c.out(n, "Image", Ty::Rgba, &format!("c_split({t}, {p}, {d} * -5. * mats[7])"));
				return Ok(());
			}
			let (steps, noise) = if c.pb(n, "jitter") { (6, format!("f32(mixh(u32({p}.x) + mixh(u32({p}.y))) >> 8u) / 16777216.")) } else { (18, ".5".to_string()) };
			c.out(n, "Image", Ty::Rgba, &format!("c_lens({t}, {p}, {k}, {d} * .5, {}, {steps}, {noise})", c.pb(n, "fit")));
			Ok(())
		},
	);
}
/// Points of a curve over all hues: red at 0 is the same as red at 1, so the curve goes on round there.
fn ring(v: &Value) -> Value {
	let Value::List(l) = v else { return v.clone() };
	let mut p: Vec<Vec<f64>> = l
		.iter()
		.map(|p| match p {
			Value::List(x) => x.iter().map(|v| v.as_f64().unwrap_or(0.0)).collect(),
			p => vec![p.vec2().x as f64, p.vec2().y as f64],
		})
		.filter(|p: &Vec<f64>| p.len() > 1)
		.collect();
	p.sort_by(|a, b| a[0].total_cmp(&b[0]));
	if p.len() > 1 && p[p.len() - 1][0] - p[0][0] > 1.0 - 1e-6 {
		p.pop();
	}
	let n = p.len();
	let all = [-1.0, 0.0, 1.0].iter().flat_map(|k| p.iter().map(move |p| [&[p[0] + k], &p[1..]].concat()));
	Value::List(all.skip(n.saturating_sub(2)).take(n + 2 * n.min(2)).map(|p| Value::List(p.into_iter().map(Value::Float).collect())).collect())
}
/// Way of looking between pixels as `c_get` counts it.
fn how(c: &Ctx, n: &Node) -> u32 {
	match c.ps(n, "interpolation").as_str() {
		"nearest" => 0,
		"bicubic" => 2,
		_ => 1,
	}
}

fn masks() {
	let join = || PropDef::choice("operation", &["add", "subtract", "multiply", "not"]).desc("What happens to the mask that comes in");
	let crisp = || PropDef::new("crisp", false).desc("Every pixel is wholly in or out, and 0 and 1 are the middles of the outermost pixels").detail();
	let ins = || [S::factor("Mask", 0.0), S::factor("Value", 1.0), S::float("X", 0.5).desc("0 to 1 over the frame"), S::float("Y", 0.5), S::float("Width", 0.3).min(0.0).desc("As a share of the width of the frame"), S::float("Height", 0.2).min(0.0), S::float("Rotation", 0.0), S::float("Softness", 0.0).min(0.0).desc("Width of the soft edge")];
	fn shape(c: &mut Ctx, n: &Node, f: &str, half: &str) -> Result<()> {
		c.lib("c_dist");
		let (m, v, x, y, w, h, r, s) = (c.f(n, "Mask")?, c.f(n, "Value")?, c.f(n, "X")?, c.f(n, "Y")?, c.f(n, "Width")?, c.f(n, "Height")?, c.f(n, "Rotation")?, c.f(n, "Softness")?);
		let (u, how) = (unit(c, n), pick(&["add", "subtract", "multiply", "not"], &c.ps(n, "operation")));
		let crisp = c.pb(n, "crisp");
		let q = if crisp { format!("((*{}).uv * vec2f(mats[4], mats[5]) - .5) / max(vec2f(mats[4], mats[5]) - 1., vec2f(1.)) * vec2f(mats[4], mats[5])", c.sh) } else { format!("(*{}).uv * vec2f(mats[4], mats[5])", c.sh) };
		let d = format!("{f}({q}, vec2f({x}, {y}) * vec2f(mats[4], mats[5]), vec2f({w}, {h}) * mats[4] * {half}, {r})");
		let k = if crisp { format!("select(0., 1., {d} < 0.)") } else { format!("c_cover({d}, {s} * {u})") };
		c.out(n, "Mask", Ty::Float, &format!("c_join({m}, {v} * {k}, {how}u)"));
		Ok(())
	}
	let sp = Kind { spatial: true, ..Default::default() };
	pixel_with(Def::new("box_mask", "Box Mask", "matte").props([join(), relative(), crisp()]).inputs(ins()).outputs([num("Mask")]), sp, |c, n| shape(c, n, "c_box", ".5"));
	pixel_with(Def::new("ellipse_mask", "Ellipse Mask", "matte").props([join(), relative(), crisp()]).inputs(ins()).outputs([num("Mask")]), sp, |c, n| shape(c, n, "c_ellipse", ".5"));
	pixel_with(
		Def::new("mask", "Mask", "matte").desc("Closed shapes drawn by points").props([PropDef::new("shapes", Value::List(Vec::new())).desc("[[[x, y], ...], ...]: points 0 to 1 over the frame, y up"), PropDef::new("smooth", false).desc("Round lines through the points"), join(), relative()]).inputs([S::factor("Mask", 0.0), S::factor("Value", 1.0), S::float("Feather", 0.0).min(0.0), S::float("Grow", 0.0).desc("Larger, or smaller below 0")]).outputs([num("Mask")]),
		sp,
		|c, n| {
			c.lib("c_shape");
			let (m, v, s, g) = (c.f(n, "Mask")?, c.f(n, "Value")?, c.f(n, "Feather")?, c.f(n, "Grow")?);
			let u = unit(c, n);
			let mut d = "1e10".to_string();
			for line in outlines(&c.param(n, "shapes"), c.pb(n, "smooth")) {
				let mut t = vec![line.len() as f32];
				t.extend(line.iter().flatten());
				let k = c.table(&t);
				d = format!("min({d}, c_shape((*{}).uv * vec2f(mats[4], mats[5]), {k}, vec2f(0.), vec2f(mats[4], mats[5])))", c.sh);
			}
			let how = pick(&["add", "subtract", "multiply", "not"], &c.ps(n, "operation"));
			c.out(n, "Mask", Ty::Float, &format!("c_join({m}, {v} * c_cover({d} - {g} * {u}, {s} * {u}), {how}u)"));
			Ok(())
		},
	);
}
/// Closed lines of a mask; round ones are cut into short pieces.
fn outlines(v: &Value, smooth: bool) -> Vec<Vec<[f32; 2]>> {
	let Value::List(l) = v else { return Vec::new() };
	// one shape alone may be written without the outer list
	let one = l.first().is_some_and(|p| matches!(p, Value::Vec2(_)) || matches!(p, Value::List(x) if x.first().is_some_and(|x| x.as_f64().is_some() && !matches!(x, Value::List(_) | Value::Vec2(_) | Value::Vec3(_)))));
	let shapes: Vec<&Value> = if one { vec![v] } else { l.iter().collect() };
	shapes
		.into_iter()
		.filter_map(|s| {
			let Value::List(p) = s else { return None };
			let p: Vec<[f32; 2]> = p.iter().map(|p| p.vec2().to_array()).collect();
			let n = p.len();
			if !smooth || n < 3 {
				return (n > 2).then_some(p);
			}
			let at = |i: usize, k: usize| p[i % n][k];
			Some((0..n * 12).map(|j| {
				let (i, t) = (j / 12 + n - 1, (j % 12) as f32 / 12.0);
				std::array::from_fn(|k| {
					let (a, b, c, d) = (at(i, k), at(i + 1, k), at(i + 2, k), at(i + 3, k));
					b + 0.5 * t * (c - a + t * (2.0 * a - 5.0 * b + 4.0 * c - d + t * (3.0 * (b - c) + d - a)))
				})
			}).collect())
		})
		.collect()
}

fn keys() {
	let key = || S::color("Key Color", [0.0, 0.7, 0.1]);
	pixel(
		Def::new("chroma_matte", "Chroma Key", "matte").desc("Cuts a colour out by its hue and strength, whatever its brightness").inputs([image("Image"), key(), S::float("Acceptance", 0.52).range(0.0, 3.1).desc("Opening of the wedge of colours that go"), S::float("Cutoff", 0.1745).range(0.0, 3.1).desc("Everything in this narrower wedge goes for good"), S::float("Falloff", 1.0).range(0.0, 10.0)]).outputs(matte_outs()),
		|c, n| {
			c.lib("c_key");
			let (i, k, a, b, g) = (rgba(c, n, "Image")?, c.v(n, "Key Color")?, c.f(n, "Acceptance")?, c.f(n, "Cutoff")?, c.f(n, "Falloff")?);
			keyed(c, n, &i, &format!("c_chroma({i}.rgb, {k}, {a}, {b}, {g})"));
			Ok(())
		},
	);
	pixel(Def::new("color_matte", "Color Key", "matte").desc("Cuts out what is close in hue, saturation and value").inputs([image("Image"), key(), S::factor("Hue", 0.05), S::factor("Saturation", 0.3), S::factor("Value", 0.5)]).outputs(matte_outs()), |c, n| {
		c.lib("c_key");
		let (i, k, a, b, g) = (rgba(c, n, "Image")?, c.v(n, "Key Color")?, c.f(n, "Hue")?, c.f(n, "Saturation")?, c.f(n, "Value")?);
		keyed(c, n, &i, &format!("c_in_color({i}.rgb, {k}, {a}, {b}, {g})"));
		Ok(())
	});
	let tol = || [S::factor("Tolerance", 0.1), S::factor("Falloff", 0.1)];
	pixel(Def::new("diff_matte", "Difference Key", "matte").desc("Keeps what differs from another picture").inputs([image("Image 1"), image("Image 2")]).inputs(tol()).outputs(matte_outs()), |c, n| {
		c.lib("c_key");
		let (a, b, t, f) = (rgba(c, n, "Image 1")?, rgba(c, n, "Image 2")?, c.f(n, "Tolerance")?, c.f(n, "Falloff")?);
		keyed(c, n, &a, &format!("c_soft(dot(abs({a}.rgb - {b}.rgb), vec3f(1. / 3.)), {t}, {f})"));
		Ok(())
	});
	pixel(
		Def::new("distance_matte", "Distance Key", "matte").desc("Cuts out what is close to a colour").props([PropDef { options: [("rgb", "RGB"), ("ycc", "YCbCr")].map(|o| (o.0.to_string(), o.1.to_string())).to_vec(), ..PropDef::new("space", "rgb") }]).inputs([image("Image"), key()]).inputs(tol()).outputs(matte_outs()),
		|c, n| {
			c.lib("c_key");
			let (i, k, t, f) = (rgba(c, n, "Image")?, c.v(n, "Key Color")?, c.f(n, "Tolerance")?, c.f(n, "Falloff")?);
			let d = if c.ps(n, "space") == "ycc" { format!("distance(c_ycc({i}.rgb, 2u).yz, c_ycc({k}, 2u).yz)") } else { format!("distance({i}.rgb, {k})") };
			keyed(c, n, &i, &format!("c_soft({d}, {t}, {f})"));
			Ok(())
		},
	);
	pixel(Def::new("luma_matte", "Luminance Key", "matte").desc("Keeps what is bright").inputs([image("Image"), S::float("Low", 0.0), S::float("High", 1.0)]).outputs(matte_outs()), |c, n| {
		let (i, a, b) = (rgba(c, n, "Image")?, c.f(n, "Low")?, c.f(n, "High")?);
		keyed(c, n, &i, &format!("clamp((lum({i}.rgb) - {a}) / max({b} - {a}, 1e-6), 0., 1.)"));
		Ok(())
	});
	let ch = |p: PropDef, l: [(&str, &str); 3]| PropDef { options: l.map(|o| (o.0.to_string(), o.1.to_string())).to_vec(), ..p };
	pixel(
		Def::new("channel_matte", "Channel Key", "matte")
			.desc("Cuts out where one channel is stronger than the others")
			.props([
				PropDef { options: [("rgb", "RGB"), ("hsv", "HSV"), ("yuv", "YUV"), ("ycc", "YCbCr")].map(|o| (o.0.to_string(), o.1.to_string())).to_vec(), ..PropDef::new("space", "rgb") },
				ch(PropDef::new("channel", "g"), [("r", "1 (red, hue)"), ("g", "2 (green)"), ("b", "3 (blue)")]),
				PropDef::choice("limit", &["max", "single"]).desc("Compare with the stronger of the others, or with one of them"),
				ch(PropDef::new("limit_channel", "r"), [("r", "1"), ("g", "2"), ("b", "3")]).show_if("limit=single"),
			])
			.inputs([image("Image"), S::factor("Low", 0.0), S::factor("High", 1.0)])
			.outputs(matte_outs()),
		|c, n| {
			c.lib("c_key");
			let (i, a, b) = (rgba(c, n, "Image")?, c.f(n, "Low")?, c.f(n, "High")?);
			let q = c.share(format!("c_channel({i}.rgb, {}u)", pick(&["rgb", "hsv", "yuv", "ycc"], &c.ps(n, "space"))));
			let k = c.ps(n, "channel");
			let o: Vec<&str> = ["r", "g", "b"].into_iter().filter(|x| *x != k).collect();
			let other = if c.ps(n, "limit") == "single" { format!("{q}.{}", c.ps(n, "limit_channel")) } else { format!("max({q}.{}, {q}.{})", o[0], o[1]) };
			keyed(c, n, &i, &format!("clamp((1. - max({q}.{k} - {other}, 0.) - {a}) / max({b} - {a}, 1e-6), 0., 1.)"));
			Ok(())
		},
	);
	pixel(
		Def::new("color_spill", "Color Spill", "matte")
			.desc("Takes back the light a screen throws on things")
			.props([ch(PropDef::new("channel", "g"), [("r", "Red"), ("g", "Green"), ("b", "Blue")]), PropDef::choice("limit", &["average", "max", "single"]), ch(PropDef::new("limit_channel", "r"), [("r", "Red"), ("g", "Green"), ("b", "Blue")]).show_if("limit=single")])
			.inputs([fac(), image("Image"), S::float("Ratio", 1.0).range(0.5, 1.5).desc("How much of the others the channel may have"), S::color("Give Back", [0.0; 3]).desc("Light put back where some was taken")])
			.outputs([out("Image")]),
		|c, n| {
			let (i, r, g) = (rgba(c, n, "Image")?, c.f(n, "Ratio")?, c.v(n, "Give Back")?);
			let k = c.ps(n, "channel");
			let o: Vec<&str> = ["r", "g", "b"].into_iter().filter(|x| *x != k).collect();
			let limit = match c.ps(n, "limit").as_str() {
				"max" => format!("max({i}.{}, {i}.{})", o[0], o[1]),
				"single" => format!("{i}.{}", c.ps(n, "limit_channel")),
				_ => format!("({i}.{} + {i}.{}) * .5", o[0], o[1]),
			};
			let d = c.share(format!("max({i}.{k} - {r} * ({limit}), 0.)"));
			let axis = match k.as_str() {
				"r" => "vec3f(1., 0., 0.)",
				"b" => "vec3f(0., 0., 1.)",
				_ => "vec3f(0., 1., 0.)",
			};
			colour(c, n, &|x| format!("{x} - {axis} * {d} + {g} * {d}"))
		},
	);
	pixel_with(
		Def::new("cryptomatte", "Cryptomatte", "matte")
			.desc("A mask of things by their names, with soft edges, blur and depth of field")
			.props([PropDef::choice("layer", &["object", "material", "asset"]), PropDef::new("names", "").desc("Names of the things, with commas between; * stands for anything"), PropDef::new("file", "").desc("An EXR with cryptomattes instead of the render")])
			.inputs([image("Image")])
			.outputs([out("Image"), num("Matte"), out("Pick").desc("Every thing in a colour of its own")]),
		Kind {
			spatial: true,
			hidden: Some(|n, i| {
				let l = layer_of(n);
				(0..6).map(|k| format!("{l}{k:02}")).filter(|p| i.plates.contains_key(p)).enumerate().map(|(k, p)| (format!("@{k}"), p)).collect()
			}),
			outside: Some(|n, i, h| super::flat::hash_of(&crypto_ids(n, i.doc), h)),
			..Default::default()
		},
		|c, n| {
			c.lib("c_crypto");
			let i = rgba(c, n, "Image")?;
			let ids = crypto_ids(n, c.doc);
			let mut t = vec![ids.len() as f32];
			t.extend(ids.iter().map(|i| f32::from_bits(*i)));
			let k = c.table(&t);
			let k = c.share(k);
			let mut sum = String::from("0.");
			let mut first = String::from("vec4f(0.)");
			for r in 0..6 {
				let s = format!("@{r}");
				if !c.linked(n, &s) {
					break;
				}
				let p = {
					let m = far(c, n, &s)?;
					c.share(format!("textureLoad({m}, vec2i((*{}).P.xy), 0)", c.sh))
				};
				sum = format!("{sum} + c_crypto({p}, {k})");
				if r == 0 {
					first = p;
				}
			}
			keyed(c, n, &i, &format!("clamp({sum}, 0., 1.)"));
			c.out(n, "Pick", Ty::Rgba, &format!("vec4f(c_crypto_color({first}), 1.)"));
			Ok(())
		},
	);
	graph::register_dynamic("cryptomatte", |_: &Document, _: &NodeTree, n: &Node| {
		let d = r3d_core::defs::def(r3d_core::defs::DefKind::Node, &n.kind).unwrap();
		Sockets { inputs: d.inputs.clone(), outputs: d.outputs.clone() }
	});
}
pub(super) fn layer_of(n: &Node) -> &'static str {
	match n.params.get("layer").and_then(Value::as_str) {
		Some("material") => "CryptoMaterial",
		Some("asset") => "CryptoAsset",
		_ => "CryptoObject",
	}
}
/// Numbers of the names a cryptomatte node asks for; `*` fits anything.
pub(super) fn crypto_ids(n: &Node, doc: &Document) -> Vec<u32> {
	let list = n.params.get("names").and_then(Value::as_str).unwrap_or_default().to_string();
	let mut ids = Vec::new();
	for w in list.split(',').map(str::trim).filter(|w| !w.is_empty()) {
		if w.contains('*') {
			let names: Vec<&str> = match layer_of(n) {
				"CryptoMaterial" => doc.materials.iter().map(|m| m.1.name.as_str()).collect(),
				_ => doc.objects.iter().map(|o| o.1.name.as_str()).collect(),
			};
			ids.extend(names.into_iter().filter(|x| fits(w, x)).map(r3d_render::passes::hash));
		} else if let Some(h) = w.strip_prefix('<').and_then(|w| w.strip_suffix('>')) {
			// a bare number, as pickers write it
			ids.extend(h.parse::<f32>().ok().map(f32::to_bits));
		} else {
			ids.push(r3d_render::passes::hash(w));
		}
	}
	ids.sort_unstable();
	ids.dedup();
	ids
}
fn fits(pattern: &str, name: &str) -> bool {
	let p: Vec<&str> = pattern.split('*').collect();
	let mut rest = name;
	for (i, w) in p.iter().enumerate() {
		if i == 0 {
			let Some(r) = rest.strip_prefix(w) else { return false };
			rest = r;
		} else if i == p.len() - 1 {
			return rest.ends_with(w);
		} else {
			let Some(k) = rest.find(w) else { return false };
			rest = &rest[k + w.len()..];
		}
	}
	rest.is_empty()
}
