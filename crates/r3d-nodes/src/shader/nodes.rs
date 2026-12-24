//! Basic shader nodes: surfaces, inputs, colour and vector maths, everyday textures.
use super::textures::{TEXTURE_TREES, VALUE_TREES};
use super::{Ctx, Ty, input, register, surface, textures, uses};
use anyhow::Result;
use r3d_core::defs::{Def, PropDef, SocketDef as S, SocketKind as K};
use r3d_core::{DataKind, Node, TreeKind, Value};

const EPS: &str = "1e-6";
pub(crate) const OPS: &[&str] = &[
	"add", "subtract", "multiply", "divide", "multiply_add", "power", "logarithm", "sqrt", "inverse_sqrt", "absolute", "exponent", "minimum", "maximum", "less_than", "greater_than", "sign", "compare", "smooth_min", "smooth_max", "round",
	"floor", "ceil", "truncate", "fraction", "modulo", "floored_modulo", "wrap", "snap", "pingpong", "sine", "cosine", "tangent", "arcsine", "arccosine", "arctangent", "arctan2", "sinh", "cosh", "tanh", "radians", "degrees",
];

/// Operations with a second number.
const TWO: &str = "operation=add|subtract|multiply|divide|multiply_add|power|logarithm|minimum|maximum|less_than|greater_than|compare|smooth_min|smooth_max|modulo|floored_modulo|wrap|snap|pingpong|arctan2";

fn normal() -> S {
	S::plain("Normal", K::Vector)
}
fn vector() -> S {
	S::plain("Vector", K::Vector)
}
fn bsdf() -> S {
	S::plain("BSDF", K::Shader)
}
/// Start a surface variable with the node's normal.
fn surf(c: &mut Ctx, n: &Node) -> Result<String> {
	let nn = c.v(n, "Normal")?;
	let v = c.fresh("s");
	c.line(&format!("var {v} = surf_new({nn});"));
	Ok(v)
}
fn set(c: &mut Ctx, v: &str, field: &str, e: String) {
	c.line(&format!("{v}.{field} = {e};"));
}
/// Direction in which U of a named UV map grows, from three places next to each other, and -1 where the map is mirrored.
fn map_tangent(c: &mut Ctx, map: &str) -> (String, String) {
	let (s, v) = (c.sh.clone(), c.fresh("t"));
	let at = |c: &mut Ctx, p: &str| {
		let old = std::mem::replace(&mut c.sh, p.into());
		let e = c.attribute(map);
		c.sh = old;
		e
	};
	let (a, b, d) = (at(c, &s), at(c, &format!("&{v}a")), at(c, &format!("&{v}b")));
	c.line(&format!("let {v}x = any_tangent((*{s}).N); let {v}y = cross((*{s}).N, {v}x); let {v}e = bump_step({s}); var {v}a = sh_move({s}, {v}x * {v}e); var {v}b = sh_move({s}, {v}y * {v}e);"));
	c.line(&format!("let {v}0 = {a}.xy; let {v}1 = {b}.xy - {v}0; let {v}2 = {d}.xy - {v}0; let {v}d = {v}1.x * {v}2.y - {v}1.y * {v}2.x;"));
	(format!("select({v}x, normalize(({v}x * {v}2.y - {v}y * {v}1.y) * sign({v}d) + (*{s}).N * 1e-9), abs({v}d) > 1e-20)"), format!("select(1., -1., {v}d < 0.)"))
}
/// Is the socket plugged in or above zero? Only what can be there is compiled in.
fn on(c: &Ctx, n: &Node, s: &str) -> bool {
	c.linked(n, s) || c.constant(n, s).f32() > 0.0
}
fn sheen_model() -> PropDef {
	PropDef::choice("sheen_model", &["charlie", "microfiber", "ashikhmin"]).desc("charlie = wide shimmer of the sheen distribution, microfiber = a layer of upright fibres (Zeltner et al. 2022): narrower and brighter at the rim, ashikhmin = velvet, dark but for the rim").detail()
}
fn cloth(c: &mut Ctx, n: &Node, v: &str) {
	let k = match c.ps(n, "sheen_model").as_str() {
		"microfiber" => 1,
		"ashikhmin" => 2,
		_ => return,
	};
	c.uses(uses::CLOTH);
	set(c, v, "cloth", format!("{k}u"));
}
/// What the kernel's plain glass does not do: `facets` = bits of `Surf.facets`, and a thin film.
fn glass_plus(c: &mut Ctx, n: &Node, v: &str, facets: u32) -> Result<()> {
	let film = on(c, n, "Thin Film Thickness");
	if !film && facets == 0 {
		return Ok(());
	}
	c.uses(uses::GLASS_PLUS);
	c.lib("film_glass");
	if film {
		let (nm, i) = (c.f(n, "Thin Film Thickness")?, c.f(n, "Thin Film IOR")?);
		set(c, v, "film", format!("vec2f({nm}, {i})"));
	}
	if facets != 0 {
		set(c, v, "facets", format!("{facets}u"));
	}
	Ok(())
}
fn film_inputs() -> [S; 2] {
	[
		S::float("Thin Film Thickness", 0.0).range(0.0, 100000.0).desc("Nanometres: soap, oil, tempered steel, coated glass"),
		S::float("Thin Film IOR", 1.33).range(1.0, 1000.0),
	]
}
fn rough_diffuse(c: &mut Ctx, n: &Node, v: &str, socket: &str) -> Result<()> {
	if on(c, n, socket) {
		c.uses(uses::ROUGH);
		let e = c.f(n, socket)?;
		set(c, v, "diff_r", format!("clamp({e}, 0., 1.)"));
	}
	Ok(())
}
fn skin_direction(c: &mut Ctx, n: &Node, v: &str, socket: &str) -> Result<()> {
	if on(c, n, socket) {
		c.uses(uses::SSS_G);
		let e = c.f(n, socket)?;
		set(c, v, "sss_g", format!("clamp({e}, 0., .9)"));
	}
	Ok(())
}
fn done(c: &mut Ctx, n: &Node, v: &str) -> Result<()> {
	c.out(n, "BSDF", Ty::Shader, v);
	Ok(())
}

pub(super) fn register_all() {
	let shader = &[TreeKind::Shader];
	register(
		Def::new("preview", "Preview", "output").desc("Shows one value glowing in place of the surface. Mute it to see the surface again").props([PropDef::new("inside", "").desc("Looks into a group instead: names on the way and the output, like `Rust/Noise.Fac`")]).inputs([S::plain("View", K::Any), S::plain("Surface", K::Shader)]).outputs([S::plain("Surface", K::Shader)]).trees(shader),
		|c, n| {
			let inside = c.ps(n, "inside");
			let v = if inside.is_empty() {
				c.s(n, if c.linked(n, "View") { "View" } else { "Surface" })?
			} else {
				let (e, ty) = c.far(&inside)?;
				c.coerce(e, ty, Ty::Shader)
			};
			c.out(n, "Surface", Ty::Shader, &v);
			Ok(())
		},
	);
	register(
		Def::new("output_material", "Material Output", "output").props([PropDef::new("active", true).desc("Of several outputs the first active one counts")]).inputs([S::plain("Surface", K::Shader), S::plain("Volume", K::Volume), S::plain("Displacement", K::Vector)]).trees(shader),
		|_, _| Ok(()),
	);
	register(
		Def::new("output_aov", "AOV Output", "output").desc("Hands a colour or a number of the material on as a picture beside the render. The scene makes it when scene/render/passes has `aov:Name` or `aov:Name:float`").props([PropDef::new("name", "")]).inputs([S::color("Color", [0.0; 3]), S::float("Value", 0.0)]).trees(shader),
		|_, _| Ok(()),
	);
	register(Def::new("output_world", "World Output", "output").props([PropDef::new("active", true).desc("Of several outputs the first active one counts")]).inputs([S::plain("Surface", K::Shader), S::plain("Volume", K::Volume)]).trees(shader), |_, _| Ok(()));

	// ---- surfaces
	register(
		Def::new("bsdf_principled", "Principled BSDF", "shader")
			.desc("One surface for nearly everything: plastic, metal, glass, skin, cloth, car paint")
			.props([PropDef::choice("distribution", &["multi_ggx", "ggx"]).desc("multi_ggx gives back the light lost between the facets"), surface::film_base(), surface::fresnel(), sheen_model(), PropDef::choice("glass_color", &["each_side", "in_and_out"]).desc("Where the base colour is taken from light that goes through: each_side = at every surface, in_and_out = once for the way in and out together").detail()])
			.inputs([
				S::color("Base Color", [0.8, 0.8, 0.8]),
				S::factor("Metallic", 0.0),
				S::factor("Roughness", 0.5),
				S::float("IOR", 1.45).range(1.0, 1000.0),
				S::factor("Alpha", 1.0),
				normal(),
				S::factor("Subsurface Weight", 0.0),
				S::vector("Subsurface Radius", [1.0, 0.2, 0.1]),
				S::float("Subsurface Scale", 0.05).min(0.0),
				S::factor("Specular IOR Level", 0.5),
				S::color("Specular Tint", [1.0, 1.0, 1.0]),
				S::factor("Anisotropic", 0.0),
				S::factor("Anisotropic Rotation", 0.0),
				S::plain("Tangent", K::Vector),
				S::factor("Transmission Weight", 0.0),
				S::factor("Coat Weight", 0.0),
				S::factor("Coat Roughness", 0.03),
				S::float("Coat IOR", 1.5).range(1.0, 4.0),
				S::color("Coat Tint", [1.0, 1.0, 1.0]),
				S::plain("Coat Normal", K::Vector),
				S::factor("Sheen Weight", 0.0),
				S::factor("Sheen Roughness", 0.5),
				S::color("Sheen Tint", [1.0, 1.0, 1.0]),
				S::color("Emission Color", [1.0, 1.0, 1.0]),
				S::float("Emission Strength", 0.0).min(0.0),
				S::factor("Diffuse Roughness", 0.0).desc("Dust, clay, moon: flat towards the light"),
				S::factor("Subsurface Anisotropy", 0.0).range(0.0, 0.9).desc("Light goes on forwards under the skin: about 0.8 in skin"),
			])
			.inputs(film_inputs())
			.outputs([bsdf()]),
		|c, n| {
			let on = |c: &Ctx, s: &str| on(c, n, s);
			let v = surf(c, n)?;
			let e = c.v(n, "Base Color")?;
			set(c, &v, "base", format!("max({e}, vec3f(0.))"));
			if c.ps(n, "distribution") != "ggx" {
				set(c, &v, "fill", "1.".into());
			}
			let ior = c.f(n, "IOR")?;
			set(c, &v, "ior", format!("max({ior}, 1.0001)"));
			let lvl = c.f(n, "Specular IOR Level")?;
			set(c, &v, "spec", format!("clamp(pow(({v}.ior - 1.) / ({v}.ior + 1.), 2.) * 2. * {lvl}, 0., 1.)"));
			let r = c.f(n, "Roughness")?;
			set(c, &v, "r", format!("vec2f(clamp({r}, 0., 1.))"));
			let e = c.v(n, "Specular Tint")?;
			set(c, &v, "tint", e);
			let full_metal = !c.linked(n, "Metallic") && c.constant(n, "Metallic").f32() >= 1.0;
			if !full_metal {
				c.uses(uses::DIFFUSE | uses::DIELECTRIC);
			}
			if on(c, "Metallic") {
				c.uses(uses::METAL);
				let e = c.f(n, "Metallic")?;
				set(c, &v, "metallic", format!("clamp({e}, 0., 1.)"));
			}
			if on(c, "Anisotropic") {
				let a = c.f(n, "Anisotropic")?;
				let k = c.share(format!("sqrt(sqrt(1. - .9 * clamp({a}, 0., 1.)))"));
				set(c, &v, "r", format!("{v}.r * vec2f(1. / {k}, {k})"));
				let t = if c.linked(n, "Tangent") || n.inputs.contains_key("Tangent") {
					c.v(n, "Tangent")?
				} else {
					c.lib("tangent");
					format!("uv_tangent({})", c.sh)
				};
				let rot = c.f(n, "Anisotropic Rotation")?;
				let (t, rot) = (c.share(t), c.share(format!("6.2831853 * {rot}")));
				set(c, &v, "T", format!("{t} * cos({rot}) + cross({v}.N, {t}) * sin({rot})"));
			}
			if on(c, "Transmission Weight") {
				c.uses(uses::GLASS);
				let e = c.f(n, "Transmission Weight")?;
				set(c, &v, "trans", format!("clamp({e}, 0., 1.)"));
				if c.ps(n, "glass_color") == "in_and_out" {
					set(c, &v, "base", format!("mix({v}.base, sqrt({v}.base), {v}.trans * (1. - {v}.metallic))"));
				}
				let many = c.ps(n, "glass_color") == "in_and_out" && c.ps(n, "distribution") != "ggx" && on(c, "Roughness");
				glass_plus(c, n, &v, if many { 2 } else { 0 })?;
			}
			if on(c, "Subsurface Weight") {
				c.uses(uses::SSS);
				let e = c.f(n, "Subsurface Weight")?;
				set(c, &v, "sss", format!("clamp({e}, 0., 1.)"));
				let (r, k) = (c.v(n, "Subsurface Radius")?, c.f(n, "Subsurface Scale")?);
				set(c, &v, "sss_r", format!("max({r} * {k}, vec3f({EPS}))"));
				skin_direction(c, n, &v, "Subsurface Anisotropy")?;
			}
			rough_diffuse(c, n, &v, "Diffuse Roughness")?;
			if on(c, "Thin Film Thickness") {
				surface::film(c, n, &v, None)?;
			}
			if c.ps(n, "fresnel") == "exact" {
				c.uses(uses::FRESNEL);
				// a film has put its own colours in, made for the quick rule
				let film = if on(c, "Thin Film Thickness") { c.f(n, "Thin Film Thickness")? } else { "0.".into() };
				set(c, &v, "exact", format!("select(0u, 2u, {film} <= 0.)"));
			}
			if on(c, "Coat Weight") {
				c.uses(uses::COAT);
				let e = c.f(n, "Coat Weight")?;
				set(c, &v, "coat", format!("clamp({e}, 0., 1.)"));
				let e = c.f(n, "Coat Roughness")?;
				set(c, &v, "coat_r", e);
				let e = c.f(n, "Coat IOR")?;
				set(c, &v, "coat_spec", format!("pow(({e} - 1.) / ({e} + 1.), 2.)"));
				let e = c.v(n, "Coat Tint")?;
				set(c, &v, "coat_tint", e);
				let e = c.v(n, "Coat Normal")?;
				set(c, &v, "coat_N", e);
			}
			if on(c, "Sheen Weight") {
				c.uses(uses::SHEEN);
				let e = c.f(n, "Sheen Weight")?;
				set(c, &v, "sheen", e);
				let e = c.f(n, "Sheen Roughness")?;
				set(c, &v, "sheen_r", e);
				let e = c.v(n, "Sheen Tint")?;
				set(c, &v, "sheen_tint", e);
				cloth(c, n, &v);
			}
			if c.linked(n, "Alpha") || c.constant(n, "Alpha").f32() < 1.0 {
				c.uses(uses::ALPHA);
				let e = c.f(n, "Alpha")?;
				set(c, &v, "alpha", format!("clamp({e}, 0., 1.)"));
			}
			if on(c, "Emission Strength") {
				c.uses(uses::EMIT);
				let (e, k) = (c.v(n, "Emission Color")?, c.f(n, "Emission Strength")?);
				set(c, &v, "emit", format!("{e} * {k} * {v}.alpha"));
			}
			done(c, n, &v)
		},
	);
	register(
		Def::new("bsdf_diffuse", "Diffuse BSDF", "shader").inputs([S::color("Color", [0.8, 0.8, 0.8]), normal(), S::factor("Roughness", 0.0)]).outputs([bsdf()]),
		|c, n| {
			c.uses(uses::DIFFUSE);
			let v = surf(c, n)?;
			let e = c.v(n, "Color")?;
			set(c, &v, "base", e);
			rough_diffuse(c, n, &v, "Roughness")?;
			done(c, n, &v)
		},
	);
	register(
		Def::new("bsdf_metal", "Metal BSDF", "shader")
			.desc("A conductor with a grain: separate roughness along and across the tangent")
			.inputs([
				S::color("Color", [0.8, 0.8, 0.8]),
				S::color("Edge Tint", [1.0, 1.0, 1.0]),
				S::factor("Roughness Along", 0.2),
				S::factor("Roughness Across", 0.2),
				normal(),
				S::plain("Tangent", K::Vector),
			])
			.inputs(film_inputs())
			.props([surface::film_base()])
			.outputs([bsdf()]),
		|c, n| {
			c.uses(uses::METAL);
			let v = surf(c, n)?;
			for (s, f) in [("Color", "base"), ("Edge Tint", "tint"), ("Tangent", "T")] {
				let e = c.v(n, s)?;
				set(c, &v, f, e);
			}
			set(c, &v, "metallic", "1.".into());
			let (a, b) = (c.f(n, "Roughness Along")?, c.f(n, "Roughness Across")?);
			set(c, &v, "r", format!("vec2f({a}, {b})"));
			if on(c, n, "Thin Film Thickness") {
				surface::film(c, n, &v, None)?;
			}
			done(c, n, &v)
		},
	);
	register(
		Def::new("bsdf_glossy", "Glossy BSDF", "shader").props([PropDef::choice("distribution", &["ggx", "multi_ggx", "beckmann", "ashikhmin_shirley"]).desc("multi_ggx gives back the light lost between the facets; beckmann has no long tail; ashikhmin_shirley is brighter along the surface"), surface::fresnel(), PropDef::choice("stretch", &["along", "across"]).desc("Which way anisotropy draws out the highlight: along the tangent, or across it and more strongly").detail()]).inputs([S::color("Color", [0.8, 0.8, 0.8]), S::factor("Roughness", 0.5), normal(), S::float("Anisotropy", 0.0).range(-1.0, 1.0), S::factor("Rotation", 0.0), S::plain("Tangent", K::Vector)]).outputs([bsdf()]),
		|c, n| {
			c.uses(uses::METAL);
			let v = surf(c, n)?;
			let e = c.v(n, "Color")?;
			set(c, &v, "base", e);
			set(c, &v, "tint", format!("{v}.base"));
			set(c, &v, "metallic", "1.".into());
			let r = c.f(n, "Roughness")?;
			set(c, &v, "r", format!("vec2f({r})"));
			if c.ps(n, "distribution") == "multi_ggx" {
				set(c, &v, "fill", "1.".into());
				if c.ps(n, "fresnel") == "exact" {
					c.uses(uses::FRESNEL);
					set(c, &v, "exact", "1u".into());
				}
			}
			if c.linked(n, "Anisotropy") || c.constant(n, "Anisotropy").f32() != 0.0 {
				surface::anisotropy(c, n, &v, "Anisotropy", "Rotation")?;
			}
			surface::facets(c, n, &v);
			done(c, n, &v)
		},
	);
	register(
		Def::new("bsdf_glass", "Glass BSDF", "shader")
			.desc("Clear solid: refraction, reflection and colour by absorption along the way")
			.props([
				PropDef::new("coating", 1.0).range(0.0, 1.0).desc("Strength of the reflection on the way in: 0.5 = half of it taken away by a coating"),
				PropDef::choice("distribution", &["ggx", "multi_ggx", "beckmann"]).desc("multi_ggx lets light go on between the facets, so that rough glass is not darker; beckmann has no long tail"),
				PropDef::choice("reflection_color", &["white", "color"]).desc("color = the reflection is tinted as well").detail(),
			])
			.inputs([
				S::color("Color", [1.0, 1.0, 1.0]),
				S::factor("Roughness", 0.0),
				S::float("IOR", 1.45).range(1.0, 1000.0),
				S::vector("Absorption", [0.0, 0.0, 0.0]).min(0.0).desc("Per unit of length and channel"),
				normal(),
			])
			.inputs(film_inputs())
			.outputs([bsdf()]),
		|c, n| {
			c.uses(uses::GLASS);
			let v = surf(c, n)?;
			for (s, f) in [("Color", "base"), ("Absorption", "absorb")] {
				let e = c.v(n, s)?;
				set(c, &v, f, e);
			}
			let e = c.f(n, "IOR")?;
			set(c, &v, "ior", e);
			set(c, &v, "trans", "1.".into());
			let r = c.f(n, "Roughness")?;
			set(c, &v, "r", format!("vec2f({r})"));
			let e = c.pn(n, "coating");
			set(c, &v, "entry", e);
			// a mirror has no facets, and white is no colour
			let mut facets = if on(c, n, "Roughness") { match c.ps(n, "distribution").as_str() { "beckmann" => 1, "multi_ggx" => 2, _ => 0 } } else { 0 };
			if c.ps(n, "reflection_color") == "color" && (c.linked(n, "Color") || c.constant(n, "Color").vec3() != r3d_core::glam::Vec3::ONE) {
				facets |= 4;
			}
			glass_plus(c, n, &v, facets)?;
			done(c, n, &v)
		},
	);
	register(
		Def::new("bsdf_transparent", "Transparent BSDF", "shader").inputs([S::color("Color", [1.0, 1.0, 1.0])]).outputs([bsdf()]),
		|c, n| {
			c.uses(uses::ALPHA);
			let v = c.fresh("s");
			let l = format!("var {v} = surf_new((*{}).N); {v}.alpha = 0.;", c.sh);
			c.line(&l);
			let e = c.v(n, "Color")?;
			set(c, &v, "thru", e);
			done(c, n, &v)
		},
	);
	register(
		Def::new("bsdf_sheen", "Sheen BSDF", "shader").props([sheen_model()]).inputs([S::color("Color", [0.8, 0.8, 0.8]), S::factor("Roughness", 0.5), normal()]).outputs([bsdf()]),
		|c, n| {
			c.uses(uses::SHEEN | uses::DIFFUSE);
			let v = surf(c, n)?;
			let e = c.v(n, "Color")?;
			set(c, &v, "sheen_tint", e);
			let e = c.f(n, "Roughness")?;
			set(c, &v, "sheen_r", e);
			set(c, &v, "sheen", "1.".into());
			cloth(c, n, &v);
			done(c, n, &v)
		},
	);
	register(
		Def::new("bsdf_subsurface", "Subsurface Scattering", "shader")
			.inputs([S::color("Color", [0.8, 0.8, 0.8]), S::float("Scale", 0.05).min(0.0), S::vector("Radius", [1.0, 0.2, 0.1]), normal(), S::factor("Anisotropy", 0.0).range(0.0, 0.9), S::float("IOR", 1.4).range(1.0, 1000.0).desc("Bends the light on its way in"), S::factor("Roughness", 1.0).desc("Of the surface it goes in through: a smooth one leads it straight on")])
			.outputs([bsdf()]),
		|c, n| {
			c.uses(uses::SSS | uses::DIFFUSE);
			let v = surf(c, n)?;
			let e = c.v(n, "Color")?;
			set(c, &v, "base", e);
			let (r, k) = (c.v(n, "Radius")?, c.f(n, "Scale")?);
			set(c, &v, "sss_r", format!("max({r} * {k}, vec3f({EPS}))"));
			set(c, &v, "sss", "1.".into());
			let (i, r) = (c.f(n, "IOR")?, c.f(n, "Roughness")?);
			set(c, &v, "sss_ior", format!("max({i}, 1.)"));
			set(c, &v, "r", format!("vec2f(clamp({r}, 0., 1.))"));
			skin_direction(c, n, &v, "Anisotropy")?;
			done(c, n, &v)
		},
	);
	register(
		Def::new("emission", "Emission", "shader").inputs([S::color("Color", [1.0, 1.0, 1.0]), S::float("Strength", 1.0)]).outputs([S::plain("Emission", K::Shader)]),
		|c, n| {
			c.uses(uses::EMIT);
			let v = c.empty();
			let (e, k) = (c.v(n, "Color")?, c.f(n, "Strength")?);
			set(c, &v, "emit", format!("{e} * {k}"));
			c.out(n, "Emission", Ty::Shader, &v);
			Ok(())
		},
	);
	register(
		Def::new("mix_shader", "Mix Shader", "shader").inputs([S::factor("Fac", 0.5), S::plain("Shader 1", K::Shader), S::plain("Shader 2", K::Shader)]).outputs([S::plain("Shader", K::Shader)]),
		|c, n| {
			let f = c.f(n, "Fac")?;
			let f = c.share(f);
			let v = c.fresh("s");
			if c.volume() {
				let (a, b) = (c.s(n, "Shader 1")?, c.s(n, "Shader 2")?);
				c.line(&format!("var {v} = vol_mix({a}, {b}, {f});"));
			} else if c.opt.blend {
				let (a, b) = (c.s(n, "Shader 1")?, c.s(n, "Shader 2")?);
				c.line(&format!("var {v} = surf_mix({a}, {b}, {f});"));
			} else {
				// pick one: right on average, and each path only pays for one surface
				c.line(&format!("var {v}: Surf;"));
				let pick = format!("if ({f} < 1. && ({f} <= 0. || rnd1() >= {f}))");
				c.block(&pick, |c| {
					let e = c.s(n, "Shader 1")?;
					c.line(&format!("{v} = {e};"));
					Ok(())
				})?;
				c.block("else", |c| {
					let e = c.s(n, "Shader 2")?;
					c.line(&format!("{v} = {e};"));
					Ok(())
				})?;
			}
			c.out(n, "Shader", Ty::Shader, &v);
			Ok(())
		},
	);
	register(
		Def::new("add_shader", "Add Shader", "shader").props([PropDef::new("both", true).desc("Two scattering surfaces both count; off = only the first one does")]).inputs([S::plain("Shader 1", K::Shader), S::plain("Shader 2", K::Shader)]).outputs([S::plain("Shader", K::Shader)]),
		|c, n| {
			let (a, b) = (c.s(n, "Shader 1")?, c.s(n, "Shader 2")?);
			let v = c.fresh("s");
			if c.volume() {
				c.line(&format!("var {v} = vol_add({a}, {b});"));
				c.out(n, "Shader", Ty::Shader, &v);
				return Ok(());
			}
			// graphs from before this setting keep their code
			if n.params.contains_key("both") && c.pb(n, "both") {
				c.lib("surf_add");
				let pick = if c.opt.blend { ".5" } else { "rnd1()" };
				c.line(&format!("var {v} = surf_add({a}, {b}, {pick}, {});", c.opt.blend));
				c.out(n, "Shader", Ty::Shader, &v);
				return Ok(());
			}
			// light adds up; of two scattering surfaces one is followed, at twice the weight
			c.line(&format!("var {v} = {a}; {v}.emit = {a}.emit + {b}.emit;"));
			c.line(&format!("if ({a}.alpha <= 0. && all({a}.thru <= vec3f(0.))) {{ let e = {v}.emit; {v} = {b}; {v}.emit = e; }}"));
			c.out(n, "Shader", Ty::Shader, &v);
			Ok(())
		},
	);

	// ---- inputs
	register(Def::new("value", "Value", "input").props([PropDef::new("value", 0.5)]).outputs([S::float("Value", 0.0)]).trees(VALUE_TREES), |c, n| {
		let e = c.pn(n, "value");
		c.out(n, "Value", Ty::Float, &e);
		Ok(())
	});
	register(Def::new("rgb", "RGB", "input").props([PropDef::color("color", [0.5f32, 0.5, 0.5, 1.0])]).outputs([S::color("Color", [0.0; 3])]).trees(VALUE_TREES), |c, n| {
		let v = c.param(n, "color").vec3().to_array();
		let e = c.vec(v);
		c.out(n, "Color", Ty::Vec, &e);
		Ok(())
	});
	register(
		Def::new("tex_coord", "Texture Coordinate", "input").props([PropDef::reference("object", DataKind::Object).desc("Whose space the Object output is in; empty = the one that is drawn")]).outputs(["Generated", "Normal", "UV", "Object", "Camera", "Window", "Reflection", "Pattern"].map(|s| S::plain(s, K::Vector))),
		|c, n| {
			c.lib("pattern");
			let s = c.sh.clone();
			for (o, e) in [
				("Generated", if matches!(c.target, super::Target::World | super::Target::Light) { format!("(*{s}).Po") } else { format!("generated({s})") }),
				("Normal", format!("normalize((*{s}).N * (*{s}).o2w)")),
				("UV", format!("vec3f((*{s}).uv, 0.)")),
				("Object", match c.param(n, "object") {
					Value::Ref(r) if c.used(n, "Object") => c.space_of(r).unwrap_or_else(|| format!("(*{s}).Po")),
					_ => format!("(*{s}).Po"),
				}),
				("Camera", format!("to_camera((*{s}).P)")),
				("Window", format!("to_window((*{s}).P)")),
				("Reflection", format!("reflect((*{s}).I, (*{s}).N)")),
				("Pattern", format!("pat_pos({s})")),
			] {
				if c.used(n, o) {
					c.out(n, o, Ty::Vec, &e);
				}
			}
			Ok(())
		},
	);
	register(
		Def::new("geometry", "Geometry", "input").props([PropDef::choice("tangent", &["uv", "radial"]).desc("Along U of the UV map, or round the middle of the mesh")]).outputs([
			S::plain("Position", K::Vector),
			S::plain("Normal", K::Vector),
			S::plain("True Normal", K::Vector),
			S::plain("Incoming", K::Vector),
			S::float("Backfacing", 0.0),
			S::float("Random Per Island", 0.0),
			S::plain("Tangent", K::Vector),
			S::plain("Parametric", K::Vector),
			S::float("Pointiness", 0.5).desc("Above 0.5 on edges that stick out, below in grooves; per vertex, so it needs a fine mesh. An attribute called pointiness takes its place"),
		]),
		|c, n| {
			let s = c.sh.clone();
			c.out(n, "Position", Ty::Vec, &format!("(*{s}).P"));
			c.out(n, "Normal", Ty::Vec, &format!("(*{s}).N"));
			c.out(n, "True Normal", Ty::Vec, &format!("(*{s}).Ng"));
			c.out(n, "Incoming", Ty::Vec, &format!("-(*{s}).I"));
			c.out(n, "Backfacing", Ty::Float, &format!("select(0., 1., (*{s}).back)"));
			if c.used(n, "Random Per Island") {
				let e = if c.has_place() && !c.volume() { format!("{}.x", c.attribute("island_random")) } else { "0.".into() };
				c.out(n, "Random Per Island", Ty::Float, &e);
			}
			input::more_geometry(c, n);
			Ok(())
		},
	);
	register(
		Def::new("object_info", "Object Info", "input").outputs([S::plain("Location", K::Vector), S::color("Color", [1.0; 3]), S::float("Alpha", 1.0), S::float("Opacity", 1.0), S::float("Object Index", 0.0), S::float("Random", 0.0), S::float("Material Index", 0.0)]),
		|c, n| {
			let i = format!("insts[(*{}).inst]", c.sh);
			if c.target == super::Target::World {
				["Location", "Color"].iter().for_each(|o| c.out(n, o, Ty::Vec, "vec3f(0.)"));
				["Alpha", "Opacity", "Object Index", "Random", "Material Index"].iter().for_each(|o| c.out(n, o, Ty::Float, "0."));
				return Ok(());
			}
			c.out(n, "Location", Ty::Vec, &format!("(*{s}).P - (*{s}).o2w * (*{s}).Po", s = c.sh));
			if c.target == super::Target::Light {
				// they lie behind the matrix of the lamp
				let k = format!("(*{}).mesh", c.sh);
				c.out(n, "Color", Ty::Vec, &format!("vec3f(mp({k} + 10u), mp({k} + 11u), mp({k} + 12u))"));
				for (o, e) in [("Alpha", format!("mp({k} + 13u)")), ("Opacity", "1.".into()), ("Object Index", format!("mp({k} + 14u)")), ("Random", format!("mp({k} + 15u)")), ("Material Index", "0.".into())] {
					c.out(n, o, Ty::Float, &e);
				}
				return Ok(());
			}
			c.out(n, "Color", Ty::Vec, &format!("{i}.color.rgb"));
			c.out(n, "Alpha", Ty::Float, &format!("{i}.color.a"));
			c.out(n, "Opacity", Ty::Float, &format!("{i}.opacity"));
			c.out(n, "Object Index", Ty::Float, &format!("f32({i}.pass_id)"));
			c.out(n, "Random", Ty::Float, &format!("{i}.random"));
			if c.used(n, "Material Index") {
				let e = super::float(c.material().map(|m| m.pass_index as f32).unwrap_or(0.0));
				c.out(n, "Material Index", Ty::Float, &e);
			}
			Ok(())
		},
	);
	register(
		Def::new("attribute", "Attribute", "input").props([PropDef::new("name", "Color"), PropDef::choice("type", &["geometry", "object", "instancer", "view_layer"]).desc("geometry = of the mesh or the volume; object = a custom property, color, location ... of the object; instancer = of what placed the copy, and what geometry nodes stored on it; view_layer = of the scene: a custom property, frame_current, render.fps ...")]).outputs([S::color("Color", [0.0; 3]), S::plain("Vector", K::Vector), S::float("Fac", 0.0), S::float("Alpha", 1.0)]),
		|c, n| {
			let a = c.ps(n, "name");
			let e = match c.ps(n, "type").as_str() {
				"object" if c.has_place() => c.own(&a, false),
				"instancer" if c.has_place() => c.own(&a, true),
				"object" | "instancer" => "vec4f(0.)".into(),
				"view_layer" => c.of_scene(&a),
				_ => c.attribute(&a),
			};
			let v = c.share(e);
			c.out(n, "Color", Ty::Vec, &format!("{v}.rgb"));
			c.out(n, "Vector", Ty::Vec, &format!("{v}.xyz"));
			c.out(n, "Fac", Ty::Float, &format!("dot({v}.rgb, vec3f(1. / 3.))"));
			c.out(n, "Alpha", Ty::Float, &format!("{v}.a"));
			Ok(())
		},
	);
	register(
		Def::new("light_path", "Light Path", "input").outputs(["Is Camera Ray", "Is Shadow Ray", "Is Diffuse Ray", "Is Glossy Ray", "Is Transmission Ray", "Ray Length", "Is Reflection Ray", "Is Volume Scatter Ray", "Ray Depth", "Diffuse Depth", "Glossy Depth", "Transmission Depth", "Transparent Depth", "Is Singular Ray", "Portal Depth"].map(|s| S::float(s, 0.0))),
		|c, n| {
			let s = c.sh.clone();
			for (o, k) in [("Is Camera Ray", "CAMERA"), ("Is Shadow Ray", "SHADOW"), ("Is Diffuse Ray", "DIFFUSE"), ("Is Glossy Ray", "GLOSSY"), ("Is Transmission Ray", "TRANSMISSION")] {
				c.out(n, o, Ty::Float, &format!("select(0., 1., (*{s}).kind == KIND_{k})"));
			}
			c.out(n, "Ray Length", Ty::Float, &format!("(*{s}).t"));
			input::more_light_path(c, n);
			Ok(())
		},
	);
	register(Def::new("fresnel", "Fresnel", "input").inputs([S::float("IOR", 1.45).range(1.0, 1000.0), normal()]).outputs([S::float("Fac", 0.0)]), |c, n| {
		c.lib("fresnel");
		let (i, nn) = (c.f(n, "IOR")?, c.v(n, "Normal")?);
		let s = c.sh.clone();
		c.out(n, "Fac", Ty::Float, &format!("fresnel(dot((*{s}).I, {nn}), select({i}, 1. / {i}, (*{s}).back))"));
		Ok(())
	});
	register(
		Def::new("layer_weight", "Layer Weight", "input").inputs([S::factor("Blend", 0.5), normal()]).outputs([S::float("Fresnel", 0.0), S::float("Facing", 0.0)]),
		|c, n| {
			c.lib("fresnel");
			let (b, nn) = (c.f(n, "Blend")?, c.v(n, "Normal")?);
			let s = c.sh.clone();
			let d = c.share(format!("abs(dot((*{s}).I, {nn}))"));
			c.out(n, "Fresnel", Ty::Float, &format!("fresnel({d}, 1. / max(1. - {b}, 1e-5))"));
			c.out(n, "Facing", Ty::Float, &format!("1. - pow({d}, select(2. * clamp({b}, 0., .99999), .5 / (1. - clamp({b}, 0., .99999)), {b} >= .5))"));
			Ok(())
		},
	);
	register(Def::new("tangent", "Tangent", "input").props([PropDef::choice("source", &["uv", "radial"]), PropDef::choice("axis", &["z", "x", "y"]).show_if("source=radial"), PropDef::new("around_box", false).show_if("source=radial").desc("Round the middle of the mesh instead of the origin of the object"), PropDef::new("uv_map", "").show_if("source=uv").desc("Empty = the active one")]).outputs([S::plain("Tangent", K::Vector)]), |c, n| {
		let s = c.sh.clone();
		let axis = c.ps(n, "axis");
		let map = c.ps(n, "uv_map");
		let e = if c.ps(n, "source") == "uv" && !map.is_empty() {
			map_tangent(c, &map).0
		} else if c.ps(n, "source") == "uv" {
			c.lib("tangent");
			format!("uv_tangent({s})")
		} else if c.pb(n, "around_box") || axis != "z" {
			c.lib("round_tangent");
			let from = if c.pb(n, "around_box") { format!("generated({s}) - .5") } else { format!("(*{s}).Po") };
			format!("round_tangent({s}, {from}, {}u)", match axis.as_str() { "x" => 0, "y" => 1, _ => 2 })
		} else {
			format!("normalize((*{s}).o2w * vec3f(-(*{s}).Po.y, (*{s}).Po.x + 1e-9, 0.))")
		};
		c.out(n, "Tangent", Ty::Vec, &e);
		Ok(())
	});

	// ---- maths
	register(
		Def::new("math", "Math", "converter")
			.props([PropDef::choice("operation", OPS), PropDef::new("clamp", false)])
			.inputs([S::float("A", 0.5), S::float("B", 0.5).show_if(TWO), S::float("C", 0.5).show_if("operation=multiply_add|compare|smooth_min|smooth_max|wrap")])
			.outputs([S::float("Value", 0.0)])
			.trees(VALUE_TREES),
		|c, n| {
			let (a, b, d) = (c.f(n, "A")?, c.f(n, "B")?, c.f(n, "C")?);
			let e = match c.ps(n, "operation").as_str() {
				"add" => format!("({a} + {b})"),
				"subtract" => format!("({a} - {b})"),
				"multiply" => format!("({a} * {b})"),
				"divide" => format!("safe_div({a}, {b})"),
				"multiply_add" => format!("({a} * {b} + {d})"),
				"power" => format!("safe_pow({a}, {b})"),
				"logarithm" => format!("safe_log({a}, {b})"),
				"sqrt" => format!("sqrt(max({a}, 0.))"),
				"inverse_sqrt" => format!("select(0., inverseSqrt({a}), {a} > 0.)"),
				"absolute" => format!("abs({a})"),
				"exponent" => format!("exp({a})"),
				"minimum" => format!("min({a}, {b})"),
				"maximum" => format!("max({a}, {b})"),
				"less_than" => format!("select(0., 1., {a} < {b})"),
				"greater_than" => format!("select(0., 1., {a} > {b})"),
				"sign" => format!("sign({a})"),
				"compare" => format!("select(0., 1., abs({a} - {b}) <= max({d}, 1e-5))"),
				"smooth_min" => format!("smooth_min({a}, {b}, {d})"),
				"smooth_max" => format!("-smooth_min(-({a}), -({b}), {d})"),
				"round" => format!("floor({a} + .5)"),
				"floor" => format!("floor({a})"),
				"ceil" => format!("ceil({a})"),
				"truncate" => format!("trunc({a})"),
				"fraction" => format!("fract({a})"),
				"modulo" => format!("({a} - {b} * trunc(safe_div({a}, {b})))"),
				"floored_modulo" => format!("({a} - {b} * floor(safe_div({a}, {b})))"),
				"wrap" => format!("({a} - ({b} - {d}) * floor(safe_div({a} - {d}, {b} - {d})))"),
				"snap" => format!("({b} * floor(safe_div({a}, {b})))"),
				"pingpong" => format!("abs(fract(safe_div({a} - {b}, 2. * {b})) * 2. * {b} - {b})"),
				"sine" => format!("sin({a})"),
				"cosine" => format!("cos({a})"),
				"tangent" => format!("tan({a})"),
				"arcsine" => format!("asin(clamp({a}, -1., 1.))"),
				"arccosine" => format!("acos(clamp({a}, -1., 1.))"),
				"arctangent" => format!("atan({a})"),
				"arctan2" => format!("atan2({a}, {b})"),
				"sinh" => format!("sinh({a})"),
				"cosh" => format!("cosh({a})"),
				"tanh" => format!("tanh({a})"),
				"radians" => format!("radians({a})"),
				_ => format!("degrees({a})"),
			};
			let e = if c.pb(n, "clamp") { format!("clamp({e}, 0., 1.)") } else { e };
			c.out(n, "Value", Ty::Float, &e);
			Ok(())
		},
	);
	register(
		Def::new("mix", "Mix", "color")
			.props([PropDef::choice("blend", &["mix", "darken", "multiply", "burn", "lighten", "screen", "dodge", "add", "overlay", "soft_light", "linear_light", "difference", "exclusion", "subtract", "divide", "hue", "saturation", "color", "value", "color_burn", "color_dodge"]).desc("color_burn and color_dodge: the factor weakens the second colour, not the result"), PropDef::new("clamp", false), PropDef::new("normalize", false).desc("Keep the length at one: for blending directions"), PropDef::new("clamp_factor", true)])
			.inputs([S::factor("Fac", 0.5), S::color("A", [0.5; 3]), S::color("B", [0.5; 3])])
			.outputs([S::color("Result", [0.0; 3])])
			.trees(VALUE_TREES),
		|c, n| {
			let (f, a, b) = (c.f(n, "Fac")?, c.v(n, "A")?, c.v(n, "B")?);
			let f = if c.pb(n, "clamp_factor") { format!("clamp({f}, 0., 1.)") } else { f };
			let (f, a, b) = (c.share(f), c.share(a), c.share(b));
			let x = match c.ps(n, "blend").as_str() {
				"darken" => format!("min({a}, {b})"),
				"multiply" => format!("{a} * {b}"),
				"burn" => format!("max(vec3f(0.), 1. - (1. - {a}) / max({b}, vec3f({EPS})))"),
				"lighten" => format!("max({a}, {b})"),
				"screen" => format!("1. - (1. - {a}) * (1. - {b})"),
				"dodge" => format!("min(vec3f(1.), {a} / max(1. - {b}, vec3f({EPS})))"),
				"add" => format!("{a} + {b}"),
				"overlay" => format!("select(1. - 2. * (1. - {a}) * (1. - {b}), 2. * {a} * {b}, {a} < vec3f(.5))"),
				"soft_light" => format!("(1. - {a}) * {b} * {a} + {a} * (1. - (1. - {b}) * (1. - {a}))"),
				"linear_light" => format!("{a} + 2. * {b} - 1."),
				"difference" => format!("abs({a} - {b})"),
				"exclusion" => format!("{a} + {b} - 2. * {a} * {b}"),
				"subtract" => format!("{a} - {b}"),
				"divide" => format!("{a} / max({b}, vec3f({EPS}))"),
				m @ ("hue" | "saturation" | "color" | "value") => {
					c.lib("mix_hsv");
					format!("mix_{}({a}, {b})", match m { "hue" => "hue", "saturation" => "sat", "color" => "col", _ => "val" })
				}
				_ => b.clone(),
			};
			let mut e = match c.ps(n, "blend").as_str() {
				m @ ("color_burn" | "color_dodge") => {
					c.lib("mix_burn");
					format!("mix_{m}({a}, {b}, {f})")
				}
				_ => format!("mix({a}, {x}, {f})"),
			};
			if c.pb(n, "clamp") {
				e = format!("clamp({e}, vec3f(0.), vec3f(1.))");
			}
			if c.pb(n, "normalize") {
				e = format!("normalize({e})");
			}
			c.out(n, "Result", Ty::Vec, &e);
			Ok(())
		},
	);
	register(
		Def::new("mix_float", "Mix Value", "converter").props([PropDef::new("clamp_factor", true)]).inputs([S::factor("Fac", 0.5), S::float("A", 0.0), S::float("B", 1.0)]).outputs([S::float("Result", 0.0)]).trees(VALUE_TREES),
		|c, n| {
			let fixed = ["Fac", "A", "B"].iter().all(|s| !c.linked(n, s));
			let (f, mut a, b) = (c.f(n, "Fac")?, c.f(n, "A")?, c.f(n, "B")?);
			if fixed {
				// three bare literals have no type of their own
				a = format!("f32({a})");
			}
			let f = if c.pb(n, "clamp_factor") { format!("clamp({f}, 0., 1.)") } else { f };
			c.out(n, "Result", Ty::Float, &format!("mix({a}, {b}, {f})"));
			Ok(())
		},
	);
	register(
		Def::new("mapping", "Mapping", "vector")
			.props([PropDef::choice("type", &["point", "texture", "vector", "normal"])])
			.inputs([vector(), S::vector("Location", [0.0; 3]), S::vector("Rotation", [0.0; 3]), S::vector("Scale", [1.0; 3])])
			.outputs([S::plain("Vector", K::Vector)])
			.trees(TEXTURE_TREES),
		|c, n| {
			let (v, l, r, s) = (c.v(n, "Vector")?, c.v(n, "Location")?, c.v(n, "Rotation")?, c.v(n, "Scale")?);
			let e = match c.ps(n, "type").as_str() {
				"texture" => format!("((({v}) - {l}) * euler3({r})) / {s}"),
				"vector" => format!("euler3({r}) * (({v}) * {s})"),
				"normal" => format!("normalize(euler3({r}) * (({v}) / {s}))"),
				_ => format!("euler3({r}) * (({v}) * {s}) + {l}"),
			};
			c.out(n, "Vector", Ty::Vec, &e);
			Ok(())
		},
	);
	register(
		Def::new("bump", "Bump", "vector")
			.props([PropDef::new("invert", false)])
			.inputs([S::factor("Strength", 1.0), S::float("Distance", 0.001).min(0.0).desc("Height of a value of 1, in scene units"), S::float("Height", 0.0), normal(), S::float("Filter Width", 1.0).min(0.0).desc("How far apart the heights are compared")])
			.outputs([S::plain("Normal", K::Vector)]),
		|c, n| {
			let nn = c.v(n, "Normal")?;
			if !c.linked(n, "Height") {
				c.out(n, "Normal", Ty::Vec, &nn);
				return Ok(());
			}
			let f = c.function(n, "Height", Ty::Float)?;
			let (k, d) = (c.f(n, "Strength")?, c.f(n, "Distance")?);
			let sign = if c.pb(n, "invert") { "-" } else { "" };
			let wide = if c.linked(n, "Filter Width") || c.constant(n, "Filter Width").f32() != 1.0 { format!(" * max({}, 1e-3)", c.f(n, "Filter Width")?) } else { String::new() };
			let (s, v) = (c.sh.clone(), c.fresh("b"));
			c.line(&format!("let {v}n = {nn}; let {v}x = any_tangent({v}n); let {v}y = cross({v}n, {v}x); let {v}e = bump_step({s}){wide};"));
			c.line(&format!("let {v}0 = {f}({s}, m); var {v}a = sh_move({s}, {v}x * {v}e); let {v}1 = {f}(&{v}a, m); var {v}b = sh_move({s}, {v}y * {v}e); let {v}2 = {f}(&{v}b, m);"));
			c.out(n, "Normal", Ty::Vec, &format!("normalize(mix({v}n, normalize({v}n - {sign}({v}x * ({v}1 - {v}0) + {v}y * ({v}2 - {v}0)) * {d} / {v}e), {k}))"));
			Ok(())
		},
	);
	register(
		Def::new("normal_map", "Normal Map", "vector")
			.props([PropDef::choice("space", &["tangent", "object", "world"]), PropDef::new("flip_green", false).desc("DirectX style maps"), PropDef::new("uv_map", "").show_if("space=tangent").desc("Empty = the active one")])
			.inputs([S::factor("Strength", 1.0), S::color("Color", [0.5, 0.5, 1.0])])
			.outputs([S::plain("Normal", K::Vector)]),
		|c, n| {
			let (k, col) = (c.f(n, "Strength")?, c.v(n, "Color")?);
			let g = if c.pb(n, "flip_green") { "* vec3f(1., -1., 1.)" } else { "" };
			let m = c.share(format!("({col} * 2. - 1.) {g}"));
			let s = c.sh.clone();
			let e = match c.ps(n, "space").as_str() {
				"object" => format!("(*{s}).o2w * {m}"),
				"world" => m.clone(),
				_ => {
					let map = c.ps(n, "uv_map");
					let t = if map.is_empty() {
						c.lib("tangent");
						format!("uv_frame({s})")
					} else {
						let (t, w) = map_tangent(c, &map);
						format!("vec4f({t}, {w})")
					};
					let t = c.share(t);
					format!("{t}.xyz * {m}.x + cross((*{s}).N, {t}.xyz) * ({t}.w * {m}.y) + (*{s}).N * {m}.z")
				}
			};
			c.out(n, "Normal", Ty::Vec, &format!("normalize(mix((*{s}).N, normalize({e}), {k}))"));
			Ok(())
		},
	);

	// ---- textures
	register(
		Def::new("tex_image", "Image Texture", "texture")
			.props([
				PropDef::reference("image", DataKind::Image),
				PropDef::choice("interpolation", &["linear", "closest", "cubic", "smart"]).desc("Smart = cubic when magnified"),
				PropDef::choice("extension", &["repeat", "extend", "clip", "mirror"]),
				PropDef::choice("projection", &["flat", "box", "sphere", "tube"]),
				PropDef::new("box_blend", 0.2).range(0.0, 1.0).show_if("projection=box"),
				PropDef::choice("box_style", &["soft", "edges"]).show_if("projection=box").desc("soft = the sides run into each other everywhere, edges = only near the edges and with top and bottom lying along Y").detail(),
			])
			.inputs([vector()])
			.outputs([S::color("Color", [0.0; 3]), S::float("Alpha", 1.0)])
			.trees(TEXTURE_TREES),
		|c, n| {
			let img = c.param(n, "image").as_ref().and_then(|r| r.id());
			let Some(t) = img.and_then(|i| c.image(i)) else {
				c.out(n, "Color", Ty::Vec, "vec3f(1., 0., 1.)");
				c.out(n, "Alpha", Ty::Float, "1.");
				return Ok(());
			};
			let v = c.v(n, "Vector")?;
			let mode = (c.ps(n, "interpolation") == "closest") as u32 + 2 * ["repeat", "extend", "clip", "mirror"].iter().position(|x| *x == c.ps(n, "extension")).unwrap_or(0) as u32;
			let smooth = matches!(c.ps(n, "interpolation").as_str(), "cubic" | "smart");
			if smooth {
				c.lib("image_more");
			}
			let look = if smooth { "image_cubic" } else { "image_at" };
			let proj = c.ps(n, "projection");
			let tiles = if proj == "flat" { textures::udim_tiles(c.doc, img.unwrap()) } else { Vec::new() };
			let e = if proj == "box" {
				let b = c.pn(n, "box_blend");
				let s = c.sh.clone();
				let nn = format!("normalize((*{s}).N * (*{s}).o2w)");
				if c.ps(n, "box_style") == "edges" {
					c.lib("image_more");
					format!("image_edges({t}, {v}, {nn}, {b}, {mode}u, {smooth})")
				} else {
					format!("image_box({t}, {v}, {nn}, {b}, {mode}u)")
				}
			} else if proj == "sphere" || proj == "tube" {
				c.lib("image_more");
				format!("{look}({t}, map_{proj}({v}), {mode}u)")
			} else if !tiles.is_empty() {
				// one square of the UV plane per picture, numbered from 1001 in rows of ten
				let (q, i) = (c.share(format!("({v}).xy")), c.fresh("t"));
				c.line(&format!("var {i} = {t}; let {i}n = 1001 + i32(floor({q}.x)) + 10 * i32(floor({q}.y));"));
				for (k, id) in &tiles {
					if let Some(e) = c.image(*id) {
						c.line(&format!("if ({i}n == {k}) {{ {i} = {e}; }}"));
					}
				}
				format!("{look}({i}, fract({q}), {}u)", mode & 1 | 2)
			} else {
				format!("{look}({t}, ({v}).xy, {mode}u)")
			};
			let x = c.share(e);
			c.out(n, "Color", Ty::Vec, &format!("{x}.rgb"));
			c.out(n, "Alpha", Ty::Float, &format!("{x}.a"));
			Ok(())
		},
	);
	register(textures::noise_def(), textures::noise);
	register(
		Def::new("tex_checker", "Checker Texture", "texture").props([PropDef::new("second_first", false).desc("The square at the origin has Color 2 instead of Color 1").detail()]).inputs([vector(), S::color("Color 1", [0.8; 3]), S::color("Color 2", [0.2; 3]), S::float("Scale", 5.0)]).outputs([S::color("Color", [0.0; 3]), S::float("Fac", 0.0)]).trees(TEXTURE_TREES),
		|c, n| {
			c.lib("checker");
			let (v, a, b, s) = (c.v(n, "Vector")?, c.v(n, "Color 1")?, c.v(n, "Color 2")?, c.f(n, "Scale")?);
			let k = c.share(format!("{}checker(({v}) * {s})", if c.pb(n, "second_first") { "!" } else { "" }));
			c.out(n, "Color", Ty::Vec, &format!("select({b}, {a}, {k})"));
			c.out(n, "Fac", Ty::Float, &format!("select(0., 1., {k})"));
			Ok(())
		},
	);
}
