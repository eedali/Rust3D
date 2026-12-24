//! Surfaces and volumes that are other ways to say what the basic ones already do, and small helpers for lamps.
use super::surface::{anisotropy, film};
use super::{Ctx, Ty, register, uses};
use anyhow::Result;
use r3d_core::defs::{Def, PropDef, SocketDef as S, SocketKind as K};
use r3d_core::Node;

fn normal() -> S {
	S::plain("Normal", K::Vector)
}
fn above(c: &Ctx, n: &Node, s: &str) -> bool {
	c.linked(n, s) || c.constant(n, s).f32() > 0.0
}

/// Ways to spread light in a cloud.
pub const PHASES: &[&str] = &["henyey_greenstein", "rayleigh", "draine", "fournier_forand", "mie"];
pub(super) fn phase_inputs() -> [S; 4] {
	[
		S::float("IOR", 1.33).range(1.0, 2.0).show_if("phase=fournier_forand").desc("Of the particles against the water round them"),
		S::float("Backscatter", 0.1).range(0.0, 0.5).show_if("phase=fournier_forand").desc("Share of the light thrown back"),
		S::float("Alpha", 0.5).range(0.0, 500.0).show_if("phase=draine").desc("0 = Henyey-Greenstein, 1 = Cornette-Shanks"),
		S::float("Diameter", 20.0).range(0.0, 50.0).show_if("phase=mie").desc("Of the drops, in micrometres"),
	]
}
pub(super) fn phase_prop() -> PropDef {
	PropDef::choice("phase", PHASES).desc("How a cloud spreads light: rayleigh = clean air, mie = drops of water, fournier_forand = the sea, draine = dust")
}
/// The chosen way to scatter as code; `@` stands for the volume.
pub(super) fn phase(c: &mut Ctx, n: &Node) -> Result<String> {
	let k = c.ps(n, "phase");
	if !matches!(k.as_str(), "rayleigh" | "draine" | "fournier_forand" | "mie") {
		let g = c.f(n, "Anisotropy")?;
		c.scatters(n);
		return Ok(format!("@.g = clamp({g}, -.99, .99);"));
	}
	c.uses(uses::PHASE);
	c.lib("phase");
	Ok(match k.as_str() {
		"rayleigh" => "@.ph = 1u;".into(),
		"draine" => format!("@.ph = 2u; @.pa = vec4f(clamp({}, -.99, .99), max({}, 0.), 0., 0.);", c.f(n, "Anisotropy")?, c.f(n, "Alpha")?),
		"fournier_forand" => format!("@.ph = 3u; @.pa = forand_fit({}, {});", c.f(n, "IOR")?, c.f(n, "Backscatter")?),
		_ => format!("@.ph = 4u; @.pa = mie_fit({});", c.f(n, "Diameter")?),
	})
}

pub(super) fn register_all() {
	register(
		Def::new("bsdf_metallic", "Metallic BSDF", "shader")
			.desc("A conductor, by its colour from the front and towards the rim, or by measured optical constants")
			.props([PropDef::choice("fresnel_type", &["f82", "physical"]).desc("physical = from the index of refraction and the extinction per channel"), super::surface::film_base(), super::surface::fresnel(), PropDef::choice("distribution", &["multi_ggx", "ggx", "beckmann"]).desc("multi_ggx gives back the light lost between the facets; beckmann has no long tail")])
			.inputs([
				S::color("Base Color", [0.617, 0.577, 0.540]).show_if("fresnel_type=f82"),
				S::color("Edge Tint", [0.695, 0.726, 0.770]).show_if("fresnel_type=f82").desc("Colour at 82 degrees, against that of a plain metal"),
				S::vector("IOR", [2.757, 2.513, 2.231]).min(0.0).show_if("fresnel_type=physical"),
				S::vector("Extinction", [3.867, 3.404, 3.009]).min(0.0).show_if("fresnel_type=physical"),
				S::factor("Roughness", 0.5),
				S::factor("Anisotropy", 0.0),
				S::factor("Rotation", 0.0),
				normal(),
				S::plain("Tangent", K::Vector),
				S::float("Thin Film Thickness", 0.0).range(0.0, 100000.0).desc("Nanometres"),
				S::float("Thin Film IOR", 1.33).range(1.0, 1000.0),
			])
			.outputs([S::plain("BSDF", K::Shader)]),
		|c, n| {
			c.uses(uses::METAL);
			c.lib("conductor");
			let nn = c.v(n, "Normal")?;
			let v = c.fresh("s");
			c.line(&format!("var {v} = surf_new({nn}); {v}.metallic = 1.;"));
			let mut constants = None;
			let exact = c.ps(n, "fresnel") == "exact" && !above(c, n, "Thin Film Thickness");
			if exact {
				c.uses(uses::FRESNEL);
				c.line(&format!("{v}.exact = 2u;"));
			}
			if c.ps(n, "fresnel_type") == "physical" {
				let (i, k) = (c.v(n, "IOR")?, c.v(n, "Extinction")?);
				let (i, k) = (c.share(i), c.share(k));
				c.line(&format!("{v}.base = conductor(1., {i}, {k}); {v}.tint = {};", if exact { format!("conductor(1. / 7., {i}, {k}) / mix({v}.base, vec3f(1.), METAL_RIM)") } else { format!("metal_rim({v}.base, conductor(1. / 7., {i}, {k}))") }));
				constants = Some((i, k));
			} else {
				let (b, e) = (c.v(n, "Base Color")?, c.v(n, "Edge Tint")?);
				c.line(&format!("{v}.base = clamp({b}, vec3f(0.), vec3f(1.)); {v}.tint = {};", if exact { format!("clamp({e}, vec3f(0.), vec3f(1.))") } else { format!("metal_rim({v}.base, clamp({e}, vec3f(0.), vec3f(1.)) * mix({v}.base, vec3f(1.), METAL_RIM))") }));
			}
			let r = c.f(n, "Roughness")?;
			c.line(&format!("{v}.r = vec2f(clamp({r}, 0., 1.));"));
			if c.ps(n, "distribution") == "multi_ggx" {
				c.line(&format!("{v}.fill = 1.;"));
			}
			super::surface::facets(c, n, &v);
			if above(c, n, "Anisotropy") {
				anisotropy(c, n, &v, "Anisotropy", "Rotation")?;
			}
			if above(c, n, "Thin Film Thickness") {
				film(c, n, &v, constants.as_ref().map(|(i, k)| (i.as_str(), k.as_str())))?;
			}
			c.out(n, "BSDF", Ty::Shader, &v);
			Ok(())
		},
	);
	register(
		Def::new("bsdf_specular", "Specular BSDF", "shader")
			.desc("Diffuse colour and mirror colour side by side, as in older workflows")
			.inputs([
				S::color("Base Color", [0.8; 3]),
				S::color("Specular", [0.03; 3]),
				S::factor("Roughness", 0.2),
				S::color("Emissive Color", [0.0; 3]),
				S::factor("Transparency", 0.0),
				normal(),
				S::factor("Clear Coat", 0.0),
				S::factor("Clear Coat Roughness", 0.0),
				S::plain("Clear Coat Normal", K::Vector),
			])
			.outputs([S::plain("BSDF", K::Shader)]),
		|c, n| {
			c.uses(uses::DIFFUSE | uses::DIELECTRIC);
			let (nn, b, k, r, e) = (c.v(n, "Normal")?, c.v(n, "Base Color")?, c.v(n, "Specular")?, c.f(n, "Roughness")?, c.v(n, "Emissive Color")?);
			let v = c.fresh("s");
			c.line(&format!("var {v} = surf_new({nn}); {v}.base = {b}; {v}.r = vec2f(clamp({r}, 0., 1.)); {v}.tint = {k}; {v}.spec = max({v}.tint.r, max({v}.tint.g, {v}.tint.b)); {v}.tint /= max({v}.spec, 1e-6);"));
			if c.linked(n, "Emissive Color") || c.constant(n, "Emissive Color").vec3() != r3d_core::glam::Vec3::ZERO {
				c.uses(uses::EMIT);
				c.line(&format!("{v}.emit = {e};"));
			}
			if above(c, n, "Transparency") {
				c.uses(uses::ALPHA);
				let t = c.f(n, "Transparency")?;
				c.line(&format!("{v}.alpha = 1. - clamp({t}, 0., 1.);"));
			}
			if above(c, n, "Clear Coat") {
				c.uses(uses::COAT);
				let (a, b, d) = (c.f(n, "Clear Coat")?, c.f(n, "Clear Coat Roughness")?, c.v(n, "Clear Coat Normal")?);
				c.line(&format!("{v}.coat = clamp({a}, 0., 1.); {v}.coat_r = {b}; {v}.coat_N = {d};"));
			}
			c.out(n, "BSDF", Ty::Shader, &v);
			Ok(())
		},
	);
	register(
		Def::new("volume_coefficients", "Volume Coefficients", "shader")
			.desc("A cloud by the numbers of physics: per unit of length and channel")
			.props([phase_prop()])
			.inputs([
				S::vector("Absorption Coefficients", [1.0; 3]).min(0.0),
				S::vector("Scatter Coefficients", [1.0; 3]).min(0.0),
				S::float("Anisotropy", 0.0).range(-0.99, 0.99).show_if("phase=henyey_greenstein|draine"),
			])
			.inputs(phase_inputs())
			.inputs([S::vector("Emission Coefficients", [0.0; 3]).min(0.0)])
			.outputs([S::plain("Volume", K::Volume)]),
		|c, n| {
			let (a, s, e) = (c.v(n, "Absorption Coefficients")?, c.v(n, "Scatter Coefficients")?, c.v(n, "Emission Coefficients")?);
			let g = phase(c, n)?;
			let v = c.fresh("s");
			c.line(&format!("var {v} = vol_new(); {v}.absorb = max({a}, vec3f(0.)); {v}.scatter = max({s}, vec3f(0.)); {v}.emit = max({e}, vec3f(0.)); {}", g.replace("@", &v)));
			c.out(n, "Volume", Ty::Shader, &v);
			Ok(())
		},
	);
	register(
		Def::new("light_falloff", "Light Falloff", "color")
			.desc("Strength of a lamp that fades slower than real light, or not at all")
			.inputs([S::float("Strength", 100.0).min(0.0), S::float("Smooth", 0.0).min(0.0).desc("Takes the glare off what is close to the lamp")])
			.outputs([S::float("Quadratic", 0.0).desc("As in nature"), S::float("Linear", 0.0), S::float("Constant", 0.0).desc("The same at every distance")]),
		|c, n| {
			let (k, q) = (c.f(n, "Strength")?, c.f(n, "Smooth")?);
			let mut t = c.share(format!("(*{}).t", c.sh));
			let mut q = q;
			if c.target == super::Target::Light {
				// nothing changes on the way from the sun
				q = c.share(format!("select({q}, 0., {t} > 1e30)"));
				t = c.share(format!("select({t}, 1., {t} > 1e30)"));
			}
			let k = if above(c, n, "Smooth") { format!("{k} * {t} * {t} / max({q} + {t} * {t}, 1e-9)") } else { k };
			let k = c.share(k);
			c.out(n, "Quadratic", Ty::Float, &k);
			c.out(n, "Linear", Ty::Float, &format!("{k} * {t}"));
			c.out(n, "Constant", Ty::Float, &format!("{k} * {t} * {t}"));
			Ok(())
		},
	);
	register(Def::new("squeeze", "Squeeze Value", "converter").desc("Presses any number between 0 and 1 (an S curve)").inputs([S::float("Value", 0.0), S::float("Width", 1.0), S::float("Center", 0.0)]).outputs([S::float("Value", 0.0)]), |c, n| {
		let (v, w, m) = (c.f(n, "Value")?, c.f(n, "Width")?, c.f(n, "Center")?);
		c.out(n, "Value", Ty::Float, &format!("1. / (1. + exp(-({v} - {m}) * {w}))"));
		Ok(())
	});
}
