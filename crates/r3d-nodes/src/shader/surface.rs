//! Surfaces beyond the everyday ones, volumes, light and world.
use super::{Ctx, Ty, register, uses};
use anyhow::{Result, bail};
use r3d_core::defs::{Def, PropDef, SocketDef as S, SocketKind as K};
use r3d_core::{Node, TreeKind};

/// Numbers of the single surfaces in `Surf.lobe`; the kernel's lobes.wgsl knows them.
pub mod lobe {
	pub const TRANSLUCENT: u32 = 1;
	pub const REFRACT: u32 = 2;
	pub const TOON_DIFFUSE: u32 = 3;
	pub const TOON_GLOSSY: u32 = 4;
	pub const HAIR: u32 = 5;
	pub const HOLDOUT: u32 = 6;
	pub const BECKMANN: u32 = 7;
	pub const ASHIKHMIN: u32 = 8;
	pub const PORTAL: u32 = 9;
}
fn normal() -> S {
	S::plain("Normal", K::Vector)
}
fn bsdf() -> S {
	S::plain("BSDF", K::Shader)
}
fn color() -> S {
	S::color("Color", [0.8; 3])
}
fn extra(c: &mut Ctx, n: &Node, lobe: u32) -> Result<String> {
	c.uses(uses::EXTRA);
	let nn = if matches!(n.kind.as_str(), "holdout" | "bsdf_ray_portal") { format!("(*{}).N", c.sh) } else { c.v(n, "Normal")? };
	let v = c.fresh("s");
	c.line(&format!("var {v} = surf_new({nn}); {v}.lobe = {lobe}u;"));
	Ok(v)
}
/// Grain direction and unequal roughness from the usual two sockets.
pub(super) fn anisotropy(c: &mut Ctx, n: &Node, v: &str, amount: &str, rotation: &str) -> Result<()> {
	let a = c.f(n, amount)?;
	let a = c.share(format!("clamp({a}, -.99, .99)"));
	let across = c.ps(n, "stretch") == "across";
	let k = if across { format!("1. - abs({a})") } else { format!("sqrt(1. - .9 * abs({a}))") };
	let k = c.share(k);
	let k = c.share(if across { format!("1. / sqrt({k})") } else { format!("sqrt({k})") });
	c.line(&format!("{v}.r = select({v}.r * vec2f({k}, 1. / {k}), {v}.r * vec2f(1. / {k}, {k}), {a} >= 0.);"));
	let t = if c.linked(n, "Tangent") || n.inputs.contains_key("Tangent") {
		c.v(n, "Tangent")?
	} else {
		c.lib("tangent");
		format!("uv_tangent({})", c.sh)
	};
	let rot = c.f(n, rotation)?;
	let (t, rot) = (c.share(t), c.share(format!("6.2831853 * {rot}")));
	c.line(&format!("{v}.T = {t} * cos({rot}) + cross({v}.N, {t}) * sin({rot});"));
	Ok(())
}
/// Facets of a metal that are not the kernel's own (GGX), by the setting `distribution`.
pub(super) fn facets(c: &mut Ctx, n: &Node, v: &str) {
	let l = match c.ps(n, "distribution").as_str() {
		"beckmann" => lobe::BECKMANN,
		"ashikhmin_shirley" => lobe::ASHIKHMIN,
		_ => return,
	};
	c.uses(uses::EXTRA | uses::FACETS);
	c.line(&format!("{v}.lobe = {l}u;"));
}
/// What a thin film on the metallic part lies on. Setting for `film`.
pub(super) fn film_base() -> PropDef {
	PropDef::choice("film_base", &["plain", "conductor"]).desc("What a thin film on the metallic part lies on: conductor = turns the phase of the light as real metals do").detail()
}
/// How strongly smooth layers reflect. Setting for the Principled BSDF.
pub(super) fn fresnel() -> PropDef {
	PropDef::choice("fresnel", &["exact", "quick"]).desc("How the reflection grows towards the edge, and what light between the facets does: exact = the full rule of Fresnel, metals with their own colour just before the edge, and a colour that deepens with every bounce; quick = rules of thumb").detail()
}
/// Lay a thin film over what is there: bends the reflection colours for the present angle of view.
/// `constants`: refraction and extinction of the metal, if they are known.
pub(super) fn film(c: &mut Ctx, n: &Node, v: &str, constants: Option<(&str, &str)>) -> Result<()> {
	c.lib("film");
	let metal = c.ps(n, "film_base") == "conductor";
	// (on a clear body the exact sum as well)
	let clear = if metal { c.lib("film_glass"); format!("film_glass({{x}}c, {{x}}n, 1., {{x}}i, (1. + sqrt(min({v}.spec, .99))) / (1. - sqrt(min({v}.spec, .99))))") } else { format!("thin_film({{x}}c, {{x}}n, {{x}}i, vec3f({v}.spec))") };
	if metal {
		c.lib("film_metal");
	}
	let (nm, ior) = (c.f(n, "Thin Film Thickness")?, c.f(n, "Thin Film IOR")?);
	let (x, s) = (c.fresh("f"), c.sh.clone());
	c.line(&format!("let {x}c = clamp(abs(dot({v}.N, (*{s}).I)), .02, 1.); let {x}k = pow(1. - {x}c, 5.); let {x}n = {nm}; let {x}i = {ior};"));
	// the kernel bends f0 towards the rim colour again: take that out here, so that the present angle comes out right
	let clear = clear.replace("{x}", &x);
	c.line(&format!("if ({x}n > 0.) {{ let d = ({clear} - {x}k) / (1. - {x}k); let m = ({} - {v}.tint * {x}k) / (1. - {x}k);", match constants {
		Some((i, k)) if metal => format!("thin_on_metal({x}c, {x}n, {x}i, {i}, {k})"),
		_ if metal => format!("thin_metal({x}c, {x}n, {x}i, {v}.base, mix({v}.base, {v}.tint, .46266436))"),
		_ => format!("thin_film({x}c, {x}n, {x}i, {v}.base)"),
	}));
	c.line(&format!("\t{v}.base = mix({v}.base, max(m, vec3f(0.)), {v}.metallic); {v}.tint = mix(max(d, vec3f(0.)) / max({v}.spec, 1e-4), {v}.tint, {v}.metallic); }}"));
	Ok(())
}
fn volume(c: &mut Ctx, n: &Node, out: &str, f: impl FnOnce(&mut Ctx, &str) -> Result<()>) -> Result<()> {
	let v = c.fresh("s");
	c.line(&format!("var {v} = vol_new();"));
	f(c, &v)?;
	c.out(n, out, Ty::Shader, &v);
	Ok(())
}

pub(super) fn register_all() {
	register(
		Def::new("bsdf_refraction", "Refraction BSDF", "shader").desc("Only the light that goes through, without the reflection").props([PropDef::choice("distribution", &["ggx", "beckmann"]).desc("Shape of the facets when it is rough")]).inputs([S::color("Color", [1.0; 3]), S::factor("Roughness", 0.0), S::float("IOR", 1.45).range(1.0, 1000.0), normal()]).outputs([bsdf()]),
		|c, n| {
			let v = extra(c, n, lobe::REFRACT)?;
			let (x, r, i) = (c.v(n, "Color")?, c.f(n, "Roughness")?, c.f(n, "IOR")?);
			c.line(&format!("{v}.base = {x}; {v}.r = vec2f({r}); {v}.ior = {i};"));
			if c.ps(n, "distribution") == "beckmann" && (c.linked(n, "Roughness") || c.constant(n, "Roughness").f32() > 0.0) {
				c.uses(uses::FACETS);
				c.line(&format!("{v}.ex.x = 1.;"));
			}
			c.out(n, "BSDF", Ty::Shader, &v);
			Ok(())
		},
	);
	register(Def::new("bsdf_translucent", "Translucent BSDF", "shader").desc("Light from behind comes out evenly spread: paper, leaves, lampshades").inputs([color(), normal()]).outputs([bsdf()]), |c, n| {
		let v = extra(c, n, lobe::TRANSLUCENT)?;
		let x = c.v(n, "Color")?;
		c.line(&format!("{v}.base = {x};"));
		c.out(n, "BSDF", Ty::Shader, &v);
		Ok(())
	});
	register(
		Def::new("bsdf_toon", "Toon BSDF", "shader").desc("Even patches of light with a hard or soft rim").props([PropDef::choice("component", &["diffuse", "glossy"])]).inputs([color(), S::factor("Size", 0.5), S::factor("Smooth", 0.0), normal()]).outputs([bsdf()]),
		|c, n| {
			let v = extra(c, n, if c.ps(n, "component") == "glossy" { lobe::TOON_GLOSSY } else { lobe::TOON_DIFFUSE })?;
			let (x, a, b) = (c.v(n, "Color")?, c.f(n, "Size")?, c.f(n, "Smooth")?);
			c.line(&format!("{v}.base = {x}; {v}.ex = vec4f({a}, {b}, 0., 0.);"));
			c.out(n, "BSDF", Ty::Shader, &v);
			Ok(())
		},
	);
	register(Def::new("holdout", "Holdout", "shader").desc("Cuts a hole into the picture").outputs([S::plain("Holdout", K::Shader)]), |c, n| {
		let v = extra(c, n, lobe::HOLDOUT)?;
		c.out(n, "Holdout", Ty::Shader, &v);
		Ok(())
	});
	register(
		Def::new("bsdf_ray_portal", "Ray Portal BSDF", "shader")
			.desc("The ray goes on from another place, in another direction: portals, screens, folded space. Shadow rays stop here; counts as a transparent bounce")
			.inputs([S::color("Color", [1.0; 3]), S::plain("Position", K::Vector).desc("Where the ray goes on, in the world; not plugged in: here"), S::plain("Direction", K::Vector).desc("Not plugged in, or zero: straight on")])
			.outputs([bsdf()]),
		|c, n| {
			c.uses(uses::PORTAL | uses::ALPHA);
			let v = extra(c, n, lobe::PORTAL)?;
			let x = c.v(n, "Color")?;
			let at = if c.linked(n, "Position") { c.v(n, "Position")? } else { format!("(*{}).P", c.sh) };
			let mut way = format!("(*{}).I", c.sh);
			if c.linked(n, "Direction") {
				let d = c.v(n, "Direction")?;
				let d = c.share(d);
				way = format!("select({way}, {d} / max(length({d}), 1e-20), dot({d}, {d}) > 0.)");
			}
			c.line(&format!("{v}.base = max({x}, vec3f(0.)); {v}.T = {at}; {v}.ex = vec4f({way}, 0.);"));
			c.out(n, "BSDF", Ty::Shader, &v);
			Ok(())
		},
	);
	register(
		Def::new("bsdf_hair_principled", "Principled Hair BSDF", "shader")
			.desc("Light through and off a strand: reflection, through, and once round inside (Chiang et al. 2016)")
			.props([PropDef::choice("parametrization", &["color", "melanin", "absorption"])])
			.inputs([
				S::color("Color", [0.017513, 0.005763, 0.002059]).show_if("parametrization=color"),
				S::factor("Melanin", 0.8).show_if("parametrization=melanin").desc("0 white, 0.3 blond, 0.6 brown, 1 black"),
				S::factor("Melanin Redness", 1.0).show_if("parametrization=melanin"),
				S::color("Tint", [1.0; 3]).show_if("parametrization=melanin").desc("Dye"),
				S::vector("Absorption Coefficient", [0.245531, 0.52, 1.365]).show_if("parametrization=absorption"),
				S::factor("Roughness", 0.3).desc("Along the strand"),
				S::factor("Radial Roughness", 0.3).desc("Round the strand"),
				S::factor("Coat", 0.0).desc("Sharper first reflection"),
				S::float("IOR", 1.55).range(1.0, 1000.0),
				S::float("Offset", 0.0349066).desc("Tilt of the scales, in radians"),
				S::factor("Random Color", 0.0),
				S::factor("Random Roughness", 0.0),
				S::float("Random", 0.0).implicit(),
				S::plain("Tangent", K::Vector).desc("Direction of the strand; by itself: the attribute hair_tangent, else along the UV map"),
				normal(),
			])
			.outputs([bsdf()]),
		|c, n| {
			c.uses(uses::HAIR);
			c.lib("hair");
			let v = extra(c, n, lobe::HAIR)?;
			let random = if c.linked(n, "Random") { c.f(n, "Random")? } else { format!("{}.x", c.attribute("hair_random")) };
			let random = c.share(random);
			let t = if c.linked(n, "Tangent") {
				c.v(n, "Tangent")?
			} else {
				c.lib("tangent");
				let a = c.attribute("hair_tangent");
				let a = c.share(format!("{a}.xyz"));
				format!("select(uv_tangent({s}), (*{s}).o2w * {a}, dot({a}, {a}) > 0.)", s = c.sh)
			};
			let (rl, rr, rk) = (c.f(n, "Roughness")?, c.f(n, "Radial Roughness")?, c.f(n, "Random Roughness")?);
			let k = c.share(format!("1. + ({random} - .5) * 2. * {rk}"));
			c.line(&format!("{v}.T = {t}; {v}.r = clamp(vec2f({rl}, {rr}) * {k}, vec2f(.001), vec2f(1.));"));
			let sigma = match c.ps(n, "parametrization").as_str() {
				"absorption" => c.v(n, "Absorption Coefficient")?,
				"melanin" => {
					let (m, r, tint, q) = (c.f(n, "Melanin")?, c.f(n, "Melanin Redness")?, c.v(n, "Tint")?, c.f(n, "Random Color")?);
					format!("hair_melanin(clamp({m} * (1. + ({random} - .5) * 2. * {q}), 0., 1.), {r}) + hair_sigma({tint}, {v}.r.y)")
				}
				_ => {
					let x = c.v(n, "Color")?;
					format!("hair_sigma({x}, {v}.r.y)")
				}
			};
			let (i, o, coat) = (c.f(n, "IOR")?, c.f(n, "Offset")?, c.f(n, "Coat")?);
			c.line(&format!("{v}.absorb = {sigma}; {v}.ior = {i}; {v}.base = exp(-{v}.absorb * .5); {v}.ex = vec4f(hair_offset({v}.N, {v}.T, -(*{}).I), {o}, {coat}, 0.);", c.sh));
			c.out(n, "BSDF", Ty::Shader, &v);
			Ok(())
		},
	);

	// ---- light and world
	register(
		Def::new("background", "Background", "shader").desc("Light of the world").inputs([S::color("Color", [0.8; 3]), S::float("Strength", 1.0)]).outputs([S::plain("Background", K::Shader)]),
		|c, n| {
			c.uses(uses::EMIT);
			let (e, k) = (c.v(n, "Color")?, c.f(n, "Strength")?);
			let v = c.empty();
			c.line(&format!("{v}.emit = {e} * {k};"));
			c.out(n, "Background", Ty::Shader, &v);
			Ok(())
		},
	);
	register(Def::new("output_light", "Light Output", "output").props([PropDef::new("active", true).desc("Of several outputs the first active one counts")]).inputs([S::plain("Surface", K::Shader)]).trees(&[TreeKind::Shader]), |_, _| Ok(()));
	register(
		Def::new("shader_to_rgb", "Shader to RGB", "converter").desc("Lit colour of a surface, for toon looks; only in the realtime renderer").inputs([S::plain("Shader", K::Shader)]).outputs([S::color("Color", [0.0; 3]), S::float("Alpha", 1.0)]),
		|c, n| {
			if !c.opt.blend {
				bail!("Shader to RGB works only in the realtime renderer");
			}
			let e = c.s(n, "Shader")?;
			let v = c.share(format!("shade_now({}, {e})", c.sh));
			c.out(n, "Color", Ty::Vec, &format!("{v}.rgb"));
			c.out(n, "Alpha", Ty::Float, &format!("{v}.a"));
			Ok(())
		},
	);

	// ---- volumes
	register(
		Def::new("volume_absorption", "Volume Absorption", "shader").inputs([color(), S::float("Density", 1.0).min(0.0)]).outputs([S::plain("Volume", K::Volume)]),
		|c, n| {
			let (x, d) = (c.v(n, "Color")?, c.f(n, "Density")?);
			volume(c, n, "Volume", |c, v| {
				c.line(&format!("{v}.absorb = (1. - clamp({x}, vec3f(0.), vec3f(1.))) * max({d}, 0.);"));
				Ok(())
			})
		},
	);
	register(
		Def::new("volume_scatter", "Volume Scatter", "shader").props([super::more::phase_prop()]).inputs([color(), S::float("Density", 1.0).min(0.0), S::float("Anisotropy", 0.0).range(-0.99, 0.99).show_if("phase=henyey_greenstein|draine").desc("Backwards to forwards")]).inputs(super::more::phase_inputs()).outputs([S::plain("Volume", K::Volume)]),
		|c, n| {
			let (x, d, g) = (c.v(n, "Color")?, c.f(n, "Density")?, super::more::phase(c, n)?);
			volume(c, n, "Volume", |c, v| {
				c.line(&format!("{v}.scatter = max({x}, vec3f(0.)) * max({d}, 0.); {}", g.replace("@", v)));
				Ok(())
			})
		},
	);
	register(
		Def::new("volume_principled", "Principled Volume", "shader")
			.desc("Smoke, fire, clouds and fog in one node")
			.props([PropDef::new("density_attribute", "density"), PropDef::new("color_attribute", ""), PropDef::new("temperature_attribute", "temperature")])
			.inputs([
				S::color("Color", [0.5; 3]),
				S::float("Density", 1.0).min(0.0),
				S::float("Anisotropy", 0.0).range(-0.99, 0.99),
				S::color("Absorption Color", [0.0; 3]),
				S::float("Emission Strength", 0.0).min(0.0),
				S::color("Emission Color", [1.0; 3]),
				S::factor("Blackbody Intensity", 0.0),
				S::color("Blackbody Tint", [1.0; 3]),
				S::float("Temperature", 1000.0).min(0.0),
			])
			.outputs([S::plain("Volume", K::Volume)]),
		|c, n| {
			let on = |c: &Ctx, s: &str| c.linked(n, s) || c.constant(n, s).f32() > 0.0;
			let (x, d, g, a) = (c.v(n, "Color")?, c.f(n, "Density")?, c.f(n, "Anisotropy")?, c.v(n, "Absorption Color")?);
			c.scatters(n);
			volume(c, n, "Volume", |c, v| {
				let k = c.ps(n, "density_attribute");
				let k = if k.is_empty() { "1.".to_string() } else { format!("vol_or_one({}).x", c.grid(&k)) };
				let mut col = format!("max({x}, vec3f(0.))");
				let ca = c.ps(n, "color_attribute");
				if !ca.is_empty() {
					col = format!("{col} * vol_or_one({}).rgb", c.grid(&ca));
				}
				let w = c.fresh("w");
				c.line(&format!("let {w} = max({d} * {k}, 0.); let {w}c = {col}; {v}.scatter = {w}c * {w}; {v}.absorb = max(1. - {w}c, vec3f(0.)) * max(1. - sqrt(max({a}, vec3f(0.))), vec3f(0.)) * {w}; {v}.g = clamp({g}, -.99, .99);"));
				if on(c, "Emission Strength") {
					let (e, s) = (c.v(n, "Emission Color")?, c.f(n, "Emission Strength")?);
					c.line(&format!("{v}.emit += {e} * {s};"));
				}
				if on(c, "Blackbody Intensity") {
					c.lib("blackbody");
					let (i, t, q) = (c.f(n, "Blackbody Intensity")?, c.v(n, "Blackbody Tint")?, c.f(n, "Temperature")?);
					let ta = c.ps(n, "temperature_attribute");
					let q = if ta.is_empty() { q } else { format!("({q} * vol_or_one({}).x)", c.grid(&ta)) };
					// Stefan-Boltzmann, spread over the directions, a millionth of it as in the reference (measured from 600 to 10000 K)
					c.line(&format!("let {w}t = {q}; if ({w}t > 0.) {{ let q = {w}t * {w}t * 1e-6; {v}.emit += blackbody({w}t) * {t} * (1.8049357e-2 * q * q * {i}); }}"));
				}
				Ok(())
			})
		},
	);
}
