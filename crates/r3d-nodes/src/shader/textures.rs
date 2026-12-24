//! Procedural and image textures.
use super::{Ctx, Ty, register};
use anyhow::{Result, anyhow};
use r3d_core::defs::{Def, PropDef, SocketDef as S, SocketKind as K};
use r3d_core::{DataKind, Document, Id, Image, ImageSource, Node, TreeKind};

pub(crate) const VALUE_TREES: &[TreeKind] = &[TreeKind::Shader, TreeKind::Geometry, TreeKind::Texture, TreeKind::Compositor];
pub(crate) const TEXTURE_TREES: &[TreeKind] = &[TreeKind::Shader, TreeKind::Geometry, TreeKind::Texture, TreeKind::Compositor];

fn vector() -> S {
	S::plain("Vector", K::Vector)
}
fn w() -> S {
	S::float("W", 0.0).desc("Fourth coordinate: an animation or a seed").show_if("dimensions=1d|4d")
}
pub(super) fn dims(c: &Ctx, n: &Node) -> usize {
	match c.ps(n, "dimensions").as_str() {
		"1d" => 1,
		"2d" => 2,
		"4d" => 4,
		_ => 3,
	}
}
/// Coordinates times scale, in the type of the dimension.
fn point(c: &mut Ctx, n: &Node, d: usize, scale: &str) -> Result<String> {
	let e = match d {
		1 => {
			let w = c.f(n, "W")?;
			format!("({w} * {scale})")
		}
		2 => {
			let v = c.v(n, "Vector")?;
			format!("(({v}).xy * {scale})")
		}
		3 => {
			let v = c.v(n, "Vector")?;
			format!("(({v}) * {scale})")
		}
		_ => {
			let (v, w) = (c.v(n, "Vector")?, c.f(n, "W")?);
			format!("(vec4f({v}, {w}) * {scale})")
		}
	};
	Ok(c.share(e))
}
fn wide(p: &str, d: usize) -> String {
	match d {
		1 => format!("vec4f({p}, 0., 0., 0.)"),
		2 => format!("vec4f({p}, 0., 0.)"),
		3 => format!("vec4f({p}, 0.)"),
		_ => p.into(),
	}
}

pub(super) fn noise_def() -> Def {
	Def::new("tex_noise", "Noise Texture", "texture")
		.desc("Fractal gradient noise: clouds, dirt, terrain")
		.props([
			PropDef::choice("dimensions", &["3d", "1d", "2d", "4d"]),
			PropDef::choice("type", &["fbm", "multifractal", "ridged", "hybrid", "hetero"]).desc("How the octaves are combined"),
			PropDef::new("normalize", true).desc("Keep the result between 0 and 1").show_if("type=fbm"),
		])
		.inputs([
			vector(),
			S::float("Scale", 5.0),
			S::float("Detail", 2.0).range(0.0, 15.0).desc("Octaves of ever finer noise"),
			S::factor("Roughness", 0.5).desc("Strength of every octave against the one before"),
			S::float("Lacunarity", 2.0).desc("Scale of every octave against the one before"),
			S::float("Distortion", 0.0),
			w(),
			S::float("Offset", 0.0).show_if("type=ridged|hybrid|hetero"),
			S::float("Gain", 1.0).show_if("type=ridged|hybrid"),
		])
		.outputs([S::float("Fac", 0.0), S::color("Color", [0.0; 3])])
		.trees(TEXTURE_TREES)
}
/// Shift of the coordinates for one more noise of the same texture.
fn shift(d: usize, seed: usize) -> String {
	use crate::tex::hash::shift;
	let list = |v: &[f32]| v.iter().map(|x| format!("{x:?}")).collect::<Vec<_>>().join(", ");
	match d {
		1 => list(&shift::<1>(seed)),
		2 => format!("vec2f({})", list(&shift::<2>(seed))),
		3 => format!("vec3f({})", list(&shift::<3>(seed))),
		_ => format!("vec4f({})", list(&shift::<4>(seed))),
	}
}
pub(super) fn noise(c: &mut Ctx, n: &Node) -> Result<()> {
	let d = dims(c, n);
	let s = c.f(n, "Scale")?;
	let mut p = point(c, n, d, &s)?;
	let (de, ro, la) = (c.f(n, "Detail")?, c.f(n, "Roughness")?, c.f(n, "Lacunarity")?);
	let per = format!("perlin{d}");
	if c.linked(n, "Distortion") || c.constant(n, "Distortion").f32() != 0.0 {
		c.lib(&per);
		let k = c.f(n, "Distortion")?;
		let parts = (0..d).map(|a| format!("{per}({p} + {})", shift(d, a))).collect::<Vec<_>>().join(", ");
		p = c.share(format!("{p} + {k} * {}({parts})", super::libgen::ty(d)));
	}
	let kind = c.ps(n, "type");
	let (f, extra) = match kind.as_str() {
		"multifractal" => ("multifractal", String::new()),
		"hetero" => ("hetero", format!(", {}", c.f(n, "Offset")?)),
		"ridged" | "hybrid" => (if kind == "ridged" { "ridged" } else { "hybrid" }, format!(", {}, {}", c.f(n, "Offset")?, c.f(n, "Gain")?)),
		_ => (if c.pb(n, "normalize") { "fbmn" } else { "fbm_raw" }, String::new()),
	};
	let f = format!("{f}{d}");
	c.lib(&f);
	let e = |o: &str| format!("{f}({p}{o}, {de}, {ro}, {la}{extra})");
	let fac = c.share(e(""));
	c.out(n, "Fac", Ty::Float, &fac);
	if c.used(n, "Color") {
		let (a, b) = (e(&format!(" + {}", shift(d, d))), e(&format!(" + {}", shift(d, d + 1))));
		c.out(n, "Color", Ty::Vec, &format!("vec3f({fac}, {a}, {b})"));
	}
	Ok(())
}

/// Tiles of a UDIM picture: other images with the same name and the tile number behind it, or the same file pattern.
pub fn udim_tiles(doc: &Document, id: Id<Image>) -> Vec<(i32, Id<Image>)> {
	let Some(i) = doc.images.get(id).filter(|i| i.source == ImageSource::Tiled || !i.tiles.is_empty()) else { return Vec::new() };
	let base = i.name.trim_end_matches(".1001").to_string();
	i.tiles
		.iter()
		.filter(|t| **t != 1001)
		.filter_map(|t| {
			let file = if i.path.contains("<UDIM>") { i.path.replace("<UDIM>", &t.to_string()) } else { i.path.replace("1001", &t.to_string()) };
			let hit = doc.images.find(&format!("{base}.{t}")).or_else(|| doc.images.iter().find(|(k, x)| *k != id && !x.path.is_empty() && x.path == file).map(|x| x.0))?;
			Some((*t, hit))
		})
		.collect()
}

/// The table a sky needs: see `sky_light` in tex.wgsl. Shared with the processor's version.
pub fn sky_table(elevation: f32, rotation: f32, t: f32, disk: f32, size: f32) -> [f32; 29] {
	use std::f32::consts::PI;
	let s = glam::Vec3::new(elevation.cos() * rotation.sin(), elevation.cos() * rotation.cos(), elevation.sin());
	let ts = (PI * 0.5 - elevation).clamp(0.0, PI * 0.5 - 0.005);
	let rows = [
		[0.1787 * t - 1.4630, -0.3554 * t + 0.4275, -0.0227 * t + 5.3251, 0.1206 * t - 2.5771, -0.0670 * t + 0.3703],
		[-0.0193 * t - 0.2592, -0.0665 * t + 0.0008, -0.0004 * t + 0.2125, -0.0641 * t - 0.8989, -0.0033 * t + 0.0452],
		[-0.0167 * t - 0.2608, -0.0950 * t + 0.0092, -0.0079 * t + 0.2102, -0.0441 * t - 1.6537, -0.0109 * t + 0.0529],
	];
	let chi = (4.0 / 9.0 - t / 120.0) * (PI - 2.0 * ts);
	let (a, b, c) = (ts * ts * ts, ts * ts, ts);
	let zenith = [
		((4.0453 * t - 4.9710) * chi.tan() - 0.2155 * t + 2.4192).max(0.1),
		t * t * (0.00166 * a - 0.00375 * b + 0.00209 * c) + t * (-0.02903 * a + 0.06377 * b - 0.03202 * c + 0.00394) + (0.11693 * a - 0.21196 * b + 0.06052 * c + 0.25886),
		t * t * (0.00275 * a - 0.00610 * b + 0.00317 * c) + t * (-0.04214 * a + 0.08970 * b - 0.04153 * c + 0.00516) + (0.15346 * a - 0.26756 * b + 0.06670 * c + 0.26688),
	];
	let perez = |c: [f32; 5], th: f32, g: f32| (1.0 + c[0] * (c[1] / th.cos().max(0.01)).exp()) * (1.0 + c[2] * (c[3] * g).exp() + c[4] * g.cos().powi(2));
	let deg = (PI * 0.5 - elevation).to_degrees().min(93.0);
	let m = 1.0 / (elevation.max(0.0).sin() + 0.15 * (93.885 - deg).max(0.1).powf(-1.253));
	let beta = 0.04608 * t - 0.04586;
	let loss = |l: f32| (-0.008735 * l.powf(-4.08) * m).exp() * (-beta * l.powf(-1.3) * m).exp();
	let half = (size * 0.5).max(1e-4);
	// light of the sun on a surface that faces it, spread over the disk
	let sun = glam::Vec3::new(loss(0.65), loss(0.55) * 0.98, loss(0.45) * 0.95) * 3.2 * (elevation * 40.0).clamp(0.0, 1.0) * disk / (2.0 * PI * (1.0 - half.cos())).max(1e-9);
	let mut o = [0.0; 29];
	for i in 0..3 {
		o[i * 5..i * 5 + 5].copy_from_slice(&rows[i]);
		o[15 + i] = zenith[i];
		o[18 + i] = 1.0 / perez(rows[i], 0.0, ts);
	}
	o[21..24].copy_from_slice(&s.to_array());
	o[24..27].copy_from_slice(&sun.to_array());
	o[27] = 0.045 * ((elevation + 0.1) / 0.1).clamp(0.0, 1.0);
	o[28] = half.cos();
	o
}

/// The air of a sky that traces it.
pub fn sky_air(model: &str, mut p: impl FnMut(&str) -> f32) -> Option<crate::tex::air::Air> {
	matches!(model, "single" | "multiple").then(|| crate::tex::air::Air { multiple: model == "multiple", elevation: p("sun_elevation"), altitude: p("altitude"), air: p("air"), aerosol: p("aerosol"), ozone: p("ozone") })
}
/// Scale of the printed formulas, as other programs use it.
pub fn sky_gain(model: &str) -> Option<[f32; 3]> {
	match model {
		"preetham" => Some([0.06; 3]),
		"hosek" => Some([0.0071, 0.0081, 0.0081]),
		_ => None,
	}
}

/// Light distribution of a real lamp (IESNA LM-63) for `ies_at`: number of angles round the axis and along it, the angles,
/// then a row of strengths per angle round the axis. A watt is 177.83 lm here, as in .blend files.
pub fn ies_table(text: &str) -> Result<Vec<f32>> {
	let bad = || anyhow!("this is not an IES file");
	let at = text.find("TILT=").ok_or_else(bad)?;
	let rest = text[at..].split_once('\n').ok_or_else(bad)?;
	let mut nums = rest.1.split(|c: char| c.is_whitespace() || c == ',').filter_map(|w| w.parse::<f32>().ok());
	if rest.0.trim() == "TILT=INCLUDE" {
		nums.next();
		let n = nums.next().ok_or_else(bad)? as usize;
		nums.by_ref().take(n * 2).for_each(drop);
	}
	// lamps, lumens, factor, angles, angles, kind, unit, three sizes, ballast, spare, watts
	let head: Vec<f32> = nums.by_ref().take(13).collect();
	if head.len() < 13 || !(1.0..=4096.0).contains(&head[3]) || !(1.0..=4096.0).contains(&head[4]) {
		return Err(bad());
	}
	let (nv, nh) = (head[3] as usize, head[4] as usize);
	let mut v: Vec<f32> = nums.by_ref().take(nv).collect();
	let mut h: Vec<f32> = nums.by_ref().take(nh).collect();
	let k = head[2] * head[10] * 4.0 * std::f32::consts::PI / 177.83;
	let cd: Vec<f32> = nums.take(nv * nh).map(|x| x * k).collect();
	let rising = |l: &[f32]| l.windows(2).all(|w| w[0] < w[1]);
	if cd.len() < nv * nh || !rising(&v) || !rising(&h) {
		return Err(bad());
	}
	let mut rows: Vec<Vec<f32>> = cd.chunks(nv).map(<[f32]>::to_vec).collect();
	// the other half, or the other three quarters
	let mirror = |h: &mut Vec<f32>, rows: &mut Vec<Vec<f32>>| {
		let last = *h.last().unwrap();
		for i in (0..h.len() - 1).rev() {
			h.push(2.0 * last - h[i]);
			rows.push(rows[i].clone());
		}
	};
	let turn = |rows: &[Vec<f32>]| -> Vec<Vec<f32>> { (0..rows[0].len()).map(|i| rows.iter().map(|r| r[i]).collect()).collect() };
	if head[5] == 1.0 {
		let start = h[0];
		h.iter_mut().for_each(|x| *x -= start);
		for full in [90.0, 180.0] {
			if *h.last().unwrap() == full {
				mirror(&mut h, &mut rows);
			}
		}
		if *h.last().unwrap() < 360.0 {
			h.push(360.0);
			rows.push(rows[0].clone());
		}
	} else {
		// kinds A and B turn about an axis that lies across: what they call up and down is round the axis of the lamp
		let half = |l: &mut Vec<f32>, rows: &mut Vec<Vec<f32>>| {
			if l[0] == 0.0 {
				let n = l.len();
				let below: Vec<f32> = l[1..].iter().rev().map(|x| -x).collect();
				l.splice(0..0, below);
				let more: Vec<Vec<f32>> = (1..n).rev().map(|i| rows[i].clone()).collect();
				rows.splice(0..0, more);
			}
		};
		half(&mut h, &mut rows);
		rows = turn(&rows);
		if head[5] == 2.0 {
			half(&mut v, &mut rows);
			v.iter_mut().for_each(|x| *x += 90.0);
			h.iter_mut().for_each(|x| *x += 90.0);
			// now a row per angle round the axis, over the height
			(h, v) = (v, h);
		} else {
			// kind A: across is `h`, and it runs the other way
			let across: Vec<f32> = h.iter().rev().map(|x| 180.0 - x).collect();
			v.iter_mut().for_each(|x| *x += 90.0);
			rows = turn(&rows);
			rows.reverse();
			h = across;
		}
	}
	Ok([h.len() as f32, v.len() as f32].into_iter().chain(h).chain(v).chain(rows.into_iter().flatten()).collect())
}
/// Text of the IES node: a file, or a text of the project.
pub fn ies_source(doc: &Document, n: &Node) -> Result<Vec<f32>> {
	let s = |k: &str| n.params.get(k).and_then(|v| v.as_str()).unwrap_or_default().to_string();
	let text = match n.params.get("text").and_then(|v| v.as_ref()).and_then(|r| r.id::<r3d_core::Text>()).and_then(|t| doc.texts.get(t)) {
		Some(t) => t.body.clone(),
		None if !s("path").is_empty() => String::from_utf8_lossy(&std::fs::read(s("path")).map_err(|e| anyhow!("{}: {e}", s("path")))?).into_owned(),
		None => return Err(anyhow!("choose an IES file")),
	};
	ies_table(&text)
}

pub(super) fn register_all() {
	register(
		Def::new("tex_voronoi", "Voronoi Texture", "texture")
			.desc("Cells round scattered points: stone, scales, cracks, bubbles")
			.props([
				PropDef::choice("dimensions", &["3d", "1d", "2d", "4d"]),
				PropDef::choice("feature", &["f1", "f2", "smooth_f1", "distance_to_edge", "n_sphere_radius"]),
				PropDef::choice("metric", &["euclidean", "manhattan", "chebychev", "minkowski"]).desc("How distance is measured").show_if("feature=f1|f2|smooth_f1"),
				PropDef::new("normalize", false).desc("Bring the distance to 0..1"),
			])
			.inputs([
				vector(),
				w(),
				S::float("Scale", 5.0),
				S::float("Detail", 0.0).range(0.0, 15.0),
				S::factor("Roughness", 0.5),
				S::float("Lacunarity", 2.0),
				S::factor("Smoothness", 1.0).show_if("feature=smooth_f1"),
				S::float("Exponent", 0.5).range(0.0, 32.0).show_if("metric=minkowski"),
				S::factor("Randomness", 1.0),
			])
			.outputs([S::float("Distance", 0.0), S::color("Color", [0.0; 3]), S::plain("Position", K::Vector), S::float("W", 0.0), S::float("Radius", 0.0)])
			.trees(TEXTURE_TREES),
		|c, n| {
			let d = dims(c, n);
			let feat = c.ps(n, "feature");
			let s = c.f(n, "Scale")?;
			let p = point(c, n, d, &s)?;
			let r = c.f(n, "Randomness")?;
			let r = c.share(format!("clamp({r}, 0., 1.)"));
			let metric = ["euclidean", "manhattan", "chebychev", "minkowski"].iter().position(|m| *m == c.ps(n, "metric")).unwrap_or(0);
			let e = if metric == 3 { format!("max({}, 1e-3)", c.f(n, "Exponent")?) } else { "1.".into() };
			let soft = if feat == "smooth_f1" { format!("(clamp({}, 0., 1.) * .5)", c.f(n, "Smoothness")?) } else { "0.".into() };
			let name = match feat.as_str() {
				"f2" => "f2",
				"smooth_f1" => "smooth",
				"distance_to_edge" => "edge",
				"n_sphere_radius" => "radius",
				_ => "f1",
			};
			let deep = name != "radius" && (c.linked(n, "Detail") || c.constant(n, "Detail").f32() > 0.0);
			let f = format!("voro_{name}_{d}{}", if deep { "_octaves" } else { "" });
			c.lib(&f);
			let q = wide(&p, d);
			let x = if deep {
				let (a, b, l) = (c.f(n, "Detail")?, c.f(n, "Roughness")?, c.f(n, "Lacunarity")?);
				c.share(format!("{f}({q}, {a}, {b}, {l}, {r}, {metric}u, {e}, {soft}, {})", c.pb(n, "normalize")))
			} else {
				c.share(format!("{f}({q}, {r}, {metric}u, {e}, {soft})"))
			};
			let mask = ["vec4f(1., 0., 0., 0.)", "vec4f(1., 1., 0., 0.)", "vec4f(1., 1., 1., 0.)", "vec4f(1.)"][d - 1];
			if c.pb(n, "normalize") && !(deep && name == "edge") {
				let k = if name == "edge" { "(.5 + .5 * ".to_string() + &r + ")" } else { format!("(voro_len({mask} * (.5 + .5 * {r}), {metric}u, {e}) * {})", if name == "f2" { "2." } else { "1." }) };
				c.out(n, "Distance", Ty::Float, &format!("{x}.d / {k}"));
			} else {
				c.out(n, "Distance", Ty::Float, &format!("{x}.d"));
			}
			c.out(n, "Radius", Ty::Float, &format!("{x}.d"));
			c.out(n, "Color", Ty::Vec, &format!("{x}.c"));
			c.out(n, "Position", Ty::Vec, &if d == 1 { "vec3f(0.)".into() } else { format!("safe_div3({x}.p.xyz, vec3f({s}))") });
			c.lib("vmath");
			c.out(n, "W", Ty::Float, &format!("safe_div({x}.p.{}, {s})", if d == 1 { "x" } else { "w" }));
			Ok(())
		},
	);
	register(
		Def::new("tex_wave", "Wave Texture", "texture")
			.desc("Bands or rings, bent by noise: wood, marble, ripples")
			.props([PropDef::choice("type", &["bands", "rings"]), PropDef::choice("direction", &["x", "y", "z", "diagonal"]).desc("Of the bands; rings run round this axis, diagonal = spheres"), PropDef::choice("profile", &["sine", "saw", "triangle"])])
			.inputs([vector(), S::float("Scale", 5.0), S::float("Distortion", 0.0), S::float("Detail", 2.0).range(0.0, 15.0), S::float("Detail Scale", 1.0), S::factor("Detail Roughness", 0.5), S::float("Phase Offset", 0.0)])
			.outputs([S::color("Color", [0.0; 3]), S::float("Fac", 0.0)])
			.trees(TEXTURE_TREES),
		|c, n| {
			c.lib("wave");
			let (v, s) = (c.v(n, "Vector")?, c.f(n, "Scale")?);
			let p = c.share(format!("({v}) * {s}"));
			let rings = c.ps(n, "type") == "rings";
			let e = match (rings, c.ps(n, "direction").as_str()) {
				(false, "y") => format!("{p}.y * 20."),
				(false, "z") => format!("{p}.z * 20."),
				(false, "diagonal") => format!("({p}.x + {p}.y + {p}.z) * 10."),
				(false, _) => format!("{p}.x * 20."),
				(true, "y") => format!("length({p}.xz) * 20."),
				(true, "z") => format!("length({p}.xy) * 20."),
				(true, "diagonal") => format!("length({p}) * 20."),
				(true, _) => format!("length({p}.yz) * 20."),
			};
			let ph = c.f(n, "Phase Offset")?;
			let mut e = format!("{e} + {ph}");
			if c.linked(n, "Distortion") || c.constant(n, "Distortion").f32() != 0.0 {
				c.lib("fbmn3");
				let (k, d, ds, r) = (c.f(n, "Distortion")?, c.f(n, "Detail")?, c.f(n, "Detail Scale")?, c.f(n, "Detail Roughness")?);
				e = format!("{e} + {k} * (fbmn3({p} * {ds}, {d}, {r}, 2.) * 2. - 1.)");
			}
			let profile = ["sine", "saw", "triangle"].iter().position(|x| *x == c.ps(n, "profile")).unwrap_or(0);
			let f = c.share(format!("wave_shape({e}, {profile}u)"));
			c.out(n, "Color", Ty::Vec, &format!("vec3f({f})"));
			c.out(n, "Fac", Ty::Float, &f);
			Ok(())
		},
	);
	register(
		Def::new("tex_magic", "Magic Texture", "texture").desc("Psychedelic swirls of colour").props([PropDef::new("depth", 2).range(0.0, 10.0)]).inputs([vector(), S::float("Scale", 5.0), S::float("Distortion", 1.0)]).outputs([S::color("Color", [0.0; 3]), S::float("Fac", 0.0)]).trees(TEXTURE_TREES),
		|c, n| {
			c.lib("magic");
			let (v, s, d) = (c.v(n, "Vector")?, c.f(n, "Scale")?, c.f(n, "Distortion")?);
			let depth = c.param(n, "depth").as_i64().unwrap_or(2).clamp(0, 10);
			let x = c.share(format!("magic(({v}) * {s}, {depth}, {d})"));
			c.out(n, "Color", Ty::Vec, &x);
			c.out(n, "Fac", Ty::Float, &format!("({x}.x + {x}.y + {x}.z) / 3."));
			Ok(())
		},
	);
	register(
		Def::new("tex_gradient", "Gradient Texture", "texture").props([PropDef::choice("type", &["linear", "quadratic", "easing", "diagonal", "spherical", "quadratic_sphere", "radial"])]).inputs([vector()]).outputs([S::color("Color", [0.0; 3]), S::float("Fac", 0.0)]).trees(TEXTURE_TREES),
		|c, n| {
			c.lib("gradient");
			let k = ["linear", "quadratic", "easing", "diagonal", "spherical", "quadratic_sphere", "radial"].iter().position(|x| *x == c.ps(n, "type")).unwrap_or(0);
			let v = c.v(n, "Vector")?;
			let x = c.share(format!("gradient({v}, {k}u)"));
			c.out(n, "Color", Ty::Vec, &format!("vec3f({x})"));
			c.out(n, "Fac", Ty::Float, &x);
			Ok(())
		},
	);
	register(
		Def::new("tex_brick", "Brick Texture", "texture")
			.props([
				PropDef::new("offset", 0.5).range(0.0, 1.0).desc("Shift of every other row"),
				PropDef::new("offset_frequency", 2).range(1.0, 99.0),
				PropDef::new("squash", 1.0).range(0.0, 99.0).desc("Width of the bricks in some rows"),
				PropDef::new("squash_frequency", 2).range(1.0, 99.0),
			])
			.inputs([
				vector(),
				S::color("Color 1", [0.8; 3]),
				S::color("Color 2", [0.2; 3]),
				S::color("Mortar", [0.0; 3]),
				S::float("Scale", 5.0),
				S::float("Mortar Size", 0.02).range(0.0, 0.125),
				S::factor("Mortar Smooth", 0.1),
				S::float("Bias", 0.0).range(-1.0, 1.0).desc("Towards the first or the second colour"),
				S::float("Brick Width", 0.5).range(0.01, 100.0),
				S::float("Row Height", 0.25).range(0.01, 100.0),
			])
			.outputs([S::color("Color", [0.0; 3]), S::float("Fac", 0.0)])
			.trees(TEXTURE_TREES),
		|c, n| {
			c.lib("brick");
			let (v, a, b, m, s) = (c.v(n, "Vector")?, c.v(n, "Color 1")?, c.v(n, "Color 2")?, c.v(n, "Mortar")?, c.f(n, "Scale")?);
			let (ms, sm, bi, w, h) = (c.f(n, "Mortar Size")?, c.f(n, "Mortar Smooth")?, c.f(n, "Bias")?, c.f(n, "Brick Width")?, c.f(n, "Row Height")?);
			let (o, q) = (c.pn(n, "offset"), c.pn(n, "squash"));
			let (of, qf) = (c.param(n, "offset_frequency").as_i64().unwrap_or(2), c.param(n, "squash_frequency").as_i64().unwrap_or(2));
			let x = c.share(format!("brick(({v}) * {s}, {o}, {of}, {q}, {qf}, {ms}, {sm}, {bi}, max({w}, 1e-4), max({h}, 1e-4))"));
			c.out(n, "Color", Ty::Vec, &format!("mix(mix({a}, {b}, {x}.tint), {m}, {x}.mortar)"));
			c.out(n, "Fac", Ty::Float, &format!("{x}.mortar"));
			Ok(())
		},
	);
	register(
		Def::new("tex_white_noise", "White Noise Texture", "texture").desc("A different random number at every place").props([PropDef::choice("dimensions", &["3d", "1d", "2d", "4d"])]).inputs([vector(), w()]).outputs([S::float("Value", 0.0), S::color("Color", [0.0; 3])]).trees(TEXTURE_TREES),
		|c, n| {
			c.lib("white");
			let d = dims(c, n);
			let p = point(c, n, d, "1.")?;
			let x = c.share(format!("white_{d}({p})"));
			c.out(n, "Value", Ty::Float, &format!("{x}.x"));
			c.out(n, "Color", Ty::Vec, &x);
			Ok(())
		},
	);
	register(
		Def::new("tex_gabor", "Gabor Texture", "texture")
			.desc("Noise with a chosen frequency and direction: cloth, brushed and rippled surfaces")
			.props([PropDef::choice("dimensions", &["2d", "3d"])])
			.inputs([
				vector(),
				S::float("Scale", 5.0),
				S::float("Frequency", 2.0).min(0.0).desc("Waves per cell"),
				S::factor("Anisotropy", 1.0).desc("1 = all waves run in one direction"),
				S::float("Orientation", std::f64::consts::FRAC_PI_4).desc("Angle in the plane").show_if("dimensions=2d"),
				S::vector("Direction", [1.0, 1.0, 0.0]).show_if("dimensions=3d"),
			])
			.outputs([S::float("Value", 0.0), S::float("Phase", 0.0), S::float("Intensity", 0.0)])
			.trees(TEXTURE_TREES),
		|c, n| {
			c.lib("gabor");
			let (v, s, f, a) = (c.v(n, "Vector")?, c.f(n, "Scale")?, c.f(n, "Frequency")?, c.f(n, "Anisotropy")?);
			let x = if c.ps(n, "dimensions") == "3d" {
				let d = c.v(n, "Direction")?;
				c.share(format!("gabor3(({v}) * {s}, {f}, 1. - clamp({a}, 0., 1.), {d})"))
			} else {
				let o = c.f(n, "Orientation")?;
				c.share(format!("gabor2(({v}).xy * {s}, {f}, 1. - clamp({a}, 0., 1.), {o})"))
			};
			c.out(n, "Value", Ty::Float, &format!("({x}.y * .5 + .5)"));
			c.out(n, "Phase", Ty::Float, &format!("(atan2({x}.y, {x}.x) / 6.2831853 + .5)"));
			c.out(n, "Intensity", Ty::Float, &format!("length({x})"));
			Ok(())
		},
	);
	register(
		Def::new("tex_environment", "Environment Texture", "texture")
			.desc("A picture of the whole surroundings, looked up by direction")
			.props([PropDef::reference("image", DataKind::Image), PropDef::choice("projection", &["equirectangular", "mirror_ball"]), PropDef::choice("interpolation", &["linear", "closest", "cubic"])])
			.inputs([vector()])
			.outputs([S::color("Color", [0.0; 3])])
			.trees(TEXTURE_TREES),
		|c, n| {
			let Some(t) = c.param(n, "image").as_ref().and_then(|r| r.id()).and_then(|i| c.image(i)) else {
				c.out(n, "Color", Ty::Vec, "vec3f(1., 0., 1.)");
				return Ok(());
			};
			c.lib("env_uv2");
			let v = c.v(n, "Vector")?;
			let f = if c.ps(n, "projection") == "mirror_ball" { "env_ball" } else { "env_equi" };
			let i = c.ps(n, "interpolation");
			let call = if i == "cubic" {
				c.lib("image_more");
				"image_cubic"
			} else {
				"image_at"
			};
			c.out(n, "Color", Ty::Vec, &format!("{call}({t}, {f}({v}), {}u).rgb", (i == "closest") as u32));
			Ok(())
		},
	);
	register(
		Def::new("tex_sky", "Sky Texture", "texture")
			.desc("Clear daylight for a place of the sun")
			.props([
				PropDef::choice("model", &["daylight", "single", "multiple", "preetham", "hosek"]).desc("Daylight = Preetham 1999 with ground and sun; the scatterings trace real air; Hosek / Wilkie is Preetham at its brightness"),
				PropDef::new("sun_elevation", 0.7).unit("angle"),
				PropDef::new("sun_rotation", 0.0).unit("angle"),
				PropDef::new("turbidity", 2.2).range(1.0, 10.0).desc("Haze: 2 = clear, 6 = murky").show_if("model=daylight|preetham|hosek"),
				PropDef::new("altitude", 100.0).range(0.0, 59000.0).unit("length").desc("Height above the sea").show_if("model=single|multiple"),
				PropDef::new("air", 1.0).range(0.0, 10.0).desc("Density of the air; 1 = clear day").show_if("model=single|multiple"),
				PropDef::new("aerosol", 1.0).range(0.0, 10.0).desc("Dust and droplets").show_if("model=single|multiple"),
				PropDef::new("ozone", 1.0).range(0.0, 10.0).desc("More = bluer sky").show_if("model=single|multiple"),
				PropDef::new("sun_disk", true),
				PropDef::new("sun_size", 0.00925).unit("angle").show_if("sun_disk=true"),
				PropDef::new("sun_intensity", 1.0).min(0.0).show_if("sun_disk=true"),
			])
			.inputs([vector()])
			.outputs([S::color("Color", [0.0; 3])])
			.trees(TEXTURE_TREES),
		|c, n| {
			let v = c.v(n, "Vector")?;
			let disk = if c.pb(n, "sun_disk") { c.pf(n, "sun_intensity") } else { 0.0 };
			let mut t = sky_table(c.pf(n, "sun_elevation"), c.pf(n, "sun_rotation"), c.pf(n, "turbidity"), disk, c.pf(n, "sun_size"));
			let model = c.ps(n, "model");
			if let Some(a) = sky_air(&model, |k| c.pf(n, k)) {
				c.lib("sky_air");
				let k = c.table(&crate::tex::air::table(&a, c.pf(n, "sun_rotation"), disk, c.pf(n, "sun_size")));
				c.out(n, "Color", Ty::Vec, &format!("sky_air({v}, {k})"));
				return Ok(());
			}
			if let Some(g) = sky_gain(&model) {
				c.lib("sky_plain");
				t[24..27].copy_from_slice(&g);
				let k = c.table(&t);
				c.out(n, "Color", Ty::Vec, &format!("sky_perez({v}, {k})"));
				return Ok(());
			}
			c.lib("sky");
			let k = c.table(&t);
			c.out(n, "Color", Ty::Vec, &format!("sky_light({v}, {k})"));
			Ok(())
		},
	);
	register(
		Def::new("tex_ies", "IES Texture", "texture")
			.desc("Light distribution of a real lamp, for the strength of a light")
			.props([PropDef::new("path", "").desc("An .ies file"), PropDef::reference("text", DataKind::Text).desc("Or a text of the project")])
			.inputs([vector(), S::float("Strength", 1.0)])
			.outputs([S::float("Fac", 0.0)]),
		|c, n| {
			c.lib("ies");
			let t = ies_source(c.doc, n)?;
			let k = c.table(&t);
			let s = c.f(n, "Strength")?;
			// by itself it looks along the ray that leaves the lamp
			let v = if c.linked(n, "Vector") { c.v(n, "Vector")? } else { format!("(-(*{s}).I * (*{s}).o2w)", s = c.sh) };
			c.out(n, "Fac", Ty::Float, &format!("ies_at({k}, {v}) * {s}"));
			Ok(())
		},
	);
}
