//! What a shader can ask about the place it is at, and nodes that bend the surface.
use super::{Ctx, Ty, register, uses};
use anyhow::bail;
use r3d_core::defs::{Def, PropDef, SocketDef as S, SocketKind as K};
use r3d_core::{Node, Value};

fn normal() -> S {
	S::plain("Normal", K::Vector)
}
fn vector(n: &str) -> S {
	S::plain(n, K::Vector)
}
/// Outputs that cost something are written only when somebody looks at them.
fn lazy(c: &mut Ctx, n: &Node, o: &str, ty: Ty, f: impl FnOnce(&mut Ctx) -> String) {
	if c.used(n, o) {
		let e = f(c);
		c.out(n, o, ty, &e);
	}
}
fn from_attribute(c: &mut Ctx, n: &Node, list: &[(&str, &str, Ty)]) {
	for (o, a, ty) in list {
		lazy(c, n, o, *ty, |c| {
			let e = c.attribute(a);
			if *ty == Ty::Float { format!("{e}.x") } else { format!("{e}.xyz") }
		});
	}
}

pub(super) fn more_geometry(c: &mut Ctx, n: &Node) {
	let s = c.sh.clone();
	let round = c.ps(n, "tangent") == "radial";
	lazy(c, n, "Tangent", Ty::Vec, |c| {
		if round {
			return c.place("radial");
		}
		c.lib("tangent");
		format!("uv_tangent({s})")
	});
	lazy(c, n, "Pointiness", Ty::Float, |c| {
		if c.target == super::Target::Light {
			return "0.".into();
		}
		let a = c.attribute("pointiness");
		let a = c.share(format!("{a}.x"));
		format!("select(.5, {a}, {a} > 0.)")
	});
	lazy(c, n, "Parametric", Ty::Vec, |_| format!("vec3f((*{s}).bary, 0.)"));
}
pub(super) fn more_light_path(c: &mut Ctx, n: &Node) {
	let s = c.sh.clone();
	lazy(c, n, "Is Reflection Ray", Ty::Float, |_| format!("select(0., 1., (*{s}).kind == KIND_GLOSSY)"));
	lazy(c, n, "Is Volume Scatter Ray", Ty::Float, |_| format!("select(0., 1., (*{s}).kind == KIND_VOLUME)"));
	lazy(c, n, "Is Singular Ray", Ty::Float, |c| {
		if c.target == super::Target::Light {
			return "0.".into();
		}
		c.uses(uses::PATH);
		format!("select(0., path_count(6u), (*{s}).kind == KIND_GLOSSY || (*{s}).kind == KIND_TRANSMISSION)")
	});
	for (i, o) in ["Ray Depth", "Diffuse Depth", "Glossy Depth", "Transmission Depth", "Transparent Depth", "Portal Depth"].iter().enumerate() {
		lazy(c, n, o, Ty::Float, |c| {
			c.uses(uses::PATH);
			// a lamp is one step farther than the surface that asks it
			if i == 0 && c.target == super::Target::Light { format!("(path_count(0u) + f32((*{}).tri))", c.sh) } else { format!("path_count({i}u)") }
		});
	}
}

pub(super) fn register_all() {
	register(Def::new("camera_data", "Camera Data", "input").outputs([vector("View Vector"), S::float("View Z Depth", 0.0), S::float("View Distance", 0.0)]), |c, n| {
		let v = c.share(format!("to_camera((*{}).P)", c.sh));
		c.out(n, "View Vector", Ty::Vec, &format!("normalize({v})"));
		c.out(n, "View Z Depth", Ty::Float, &format!("{v}.z"));
		c.out(n, "View Distance", Ty::Float, &format!("length({v})"));
		Ok(())
	});
	register(
		Def::new("uv_map", "UV Map", "input").props([PropDef::new("name", "").desc("Empty = the active one")]).outputs([vector("UV")]),
		|c, n| {
			let a = c.ps(n, "name");
			let e = if a.is_empty() { format!("vec3f((*{}).uv, 0.)", c.sh) } else { format!("vec3f({}.xy, 0.)", c.attribute(&a)) };
			c.out(n, "UV", Ty::Vec, &e);
			Ok(())
		},
	);
	register(
		Def::new("vertex_color", "Color Attribute", "input").props([PropDef::new("name", "Color")]).outputs([S::color("Color", [0.0; 3]), S::float("Alpha", 1.0)]),
		|c, n| {
			let a = c.ps(n, "name");
			let e = c.attribute(&a);
			let v = c.share(e);
			c.out(n, "Color", Ty::Vec, &format!("{v}.rgb"));
			c.out(n, "Alpha", Ty::Float, &format!("{v}.a"));
			Ok(())
		},
	);
	register(
		Def::new("wireframe", "Wireframe", "input").desc("1 along the edges of the triangles").props([PropDef::new("pixel_size", false).desc("Size in pixels instead of scene units")]).inputs([S::float("Size", 0.01).min(0.0)]).outputs([S::float("Fac", 0.0)]),
		|c, n| {
			c.lib("wire");
			let k = c.f(n, "Size")?;
			let e = format!("wireframe({}, {k}, {})", c.sh, c.pb(n, "pixel_size"));
			c.out(n, "Fac", Ty::Float, &e);
			Ok(())
		},
	);
	register(
		Def::new("bevel", "Bevel", "input").desc("Rounds sharp edges by bending the normal; costs no geometry").inputs([S::float("Radius", 0.05).min(0.0)]).outputs([normal(), S::float("Edge", 0.0).desc("1 at the edge, 0 from the radius on")]),
		|c, n| {
			c.lib("edges");
			if c.linked(n, "Radius") {
				bail!("the radius must be a fixed number: edges are found once per mesh");
			}
			let r = c.constant(n, "Radius").f32();
			c.need_edges(r);
			let r = c.f(n, "Radius")?;
			let v = c.share(format!("edge_round({}, {r})", c.sh));
			c.out(n, "Normal", Ty::Vec, &format!("{v}.N"));
			c.out(n, "Edge", Ty::Float, &format!("{v}.w"));
			Ok(())
		},
	);
	register(
		Def::new("ambient_occlusion", "Ambient Occlusion", "input")
			.desc("How much of the surroundings is hidden: dirt in corners, worn edges with `inside`")
			.props([PropDef::new("inside", false).desc("Look into the object: finds edges"), PropDef::new("only_local", false).desc("Only this object hides")])
			.inputs([S::color("Color", [1.0; 3]), S::float("Distance", 1.0).min(0.0), normal()])
			.outputs([S::color("Color", [0.0; 3]), S::float("AO", 0.0)]),
		|c, n| {
			c.uses(uses::AO);
			let (x, d, nn) = (c.v(n, "Color")?, c.f(n, "Distance")?, c.v(n, "Normal")?);
			let v = c.share(format!("occlusion({}, {nn}, {d}, {}, {})", c.sh, c.pb(n, "inside"), c.pb(n, "only_local")));
			c.out(n, "Color", Ty::Vec, &format!("{x} * {v}"));
			c.out(n, "AO", Ty::Float, &v);
			Ok(())
		},
	);
	register(
		Def::new("hair_info", "Curves Info", "input").desc("Reads the attributes hair_intercept, hair_length, hair_thickness, hair_tangent and hair_random of meshes made from hair").outputs([S::float("Is Strand", 0.0), S::float("Intercept", 0.0), S::float("Length", 0.0), S::float("Thickness", 0.0), vector("Tangent"), S::float("Random", 0.0)]),
		|c, n| {
			lazy(c, n, "Is Strand", Ty::Float, |c| format!("select(0., 1., {}.x > 0.)", c.attribute("hair_length")));
			from_attribute(c, n, &[("Intercept", "hair_intercept", Ty::Float), ("Length", "hair_length", Ty::Float), ("Thickness", "hair_thickness", Ty::Float), ("Tangent", "hair_tangent", Ty::Vec), ("Random", "hair_random", Ty::Float)]);
			Ok(())
		},
	);
	register(
		Def::new("uv_along_stroke", "UV Along Stroke", "input").desc("U from the root of a strand to its tip, V across it; for meshes made from hair").props([PropDef::new("use_tips", false).desc("Kept for graphs of .blend files: strands have no tips of their own")]).outputs([vector("UV")]),
		|c, n| {
			if !c.has_place() || c.volume() {
				c.out(n, "UV", Ty::Vec, "vec3f(0.)");
				return Ok(());
			}
			c.lib("hair");
			let (u, t) = (c.attribute("hair_intercept"), c.attribute("hair_tangent"));
			let e = format!("vec3f({u}.x, .5 + .5 * hair_offset((*{s}).N, (*{s}).o2w * {t}.xyz, -(*{s}).I), 0.)", s = c.sh);
			c.out(n, "UV", Ty::Vec, &e);
			Ok(())
		},
	);
	crate::graph::register_dynamic("shader_raycast", |_, _, n| {
		let d = r3d_core::defs::def(r3d_core::defs::DefKind::Node, "shader_raycast").unwrap();
		let more = n.params.get("items").map(crate::field::items).unwrap_or_default().into_iter().flat_map(|(s, k)| {
			let alpha = (k == K::Color).then(|| S::float(&format!("{s} Alpha"), 1.0));
			[Some(S::new(&s, k, crate::graph::start_value(k))), alpha].into_iter().flatten()
		});
		crate::graph::Sockets { inputs: d.inputs.clone(), outputs: d.outputs.iter().cloned().chain(more).collect() }
	});
	register(
		Def::new("shader_raycast", "Raycast", "input")
			.desc("What a ray sent from here meets: distance, place, normal, and attributes of that mesh. Glass and hidden objects count as well")
			.props([
				PropDef::new("only_local", false).desc("Only this object is met"),
				PropDef::new("items", Value::List(Vec::new())).desc("Attributes to read there: [[name of the output, kind, name of the attribute], ...]; kind = float, vector or color; without the last one it has the name of the output"),
			])
			.inputs([vector("Position").desc("Not plugged in: here"), vector("Direction").desc("Not plugged in: along the normal. Its length is the unit of Length and Hit Distance"), S::float("Length", 1.0).min(0.0).desc("How far to look")])
			.outputs([S::float("Is Hit", 0.0), S::float("Self Hit", 0.0).desc("It met this very object"), S::float("Hit Distance", 0.0).desc("Length when it met nothing"), vector("Hit Position"), vector("Hit Normal")]),
		|c, n| {
			let items: Vec<(String, K, String)> = match c.param(n, "items") {
				Value::List(l) => l.iter().filter_map(|i| {
					let (s, k) = crate::field::items(&Value::List(vec![i.clone()])).pop()?;
					let a = if let Value::List(p) = i { p.get(2).and_then(Value::as_str).unwrap_or_default() } else { "" };
					Some((s.clone(), k, if a.is_empty() { s } else { a.into() }))
				}).collect(),
				_ => Vec::new(),
			};
			let len = c.f(n, "Length")?;
			let v = c.fresh("ray");
			if !c.has_place() {
				// nothing can be asked from outside
				c.line(&format!("let {v}q = vec4f(0.);"));
				for o in ["Is Hit", "Self Hit"] {
					c.out(n, o, Ty::Float, "0.");
				}
				c.out(n, "Hit Distance", Ty::Float, &len);
				for o in ["Hit Position", "Hit Normal"] {
					c.out(n, o, Ty::Vec, "vec3f(0.)");
				}
			} else {
				c.uses(uses::RAYCAST);
				let s = c.sh.clone();
				let at = if c.linked(n, "Position") { c.v(n, "Position")? } else { format!("(*{s}).P") };
				let way = if c.linked(n, "Direction") { c.v(n, "Direction")? } else { format!("(*{s}).N") };
				let local = c.pb(n, "only_local");
				c.line(&format!("var {v} = shader_ray({s}, {at}, {way}, {len}, {local});"));
				c.out(n, "Is Hit", Ty::Float, &format!("select(0., 1., {v}.hit)"));
				c.out(n, "Self Hit", Ty::Float, &format!("select(0., 1., {v}.hit && {v}.s.inst == (*{s}).inst)"));
				c.out(n, "Hit Distance", Ty::Float, &format!("{v}.t"));
				c.out(n, "Hit Position", Ty::Vec, &format!("{v}.s.P"));
				c.out(n, "Hit Normal", Ty::Vec, &format!("{v}.s.N"));
				if !items.is_empty() {
					c.line(&format!("var {v}s = {v}.s;"));
				}
			}
			for (k, (name, kind, a)) in items.iter().enumerate() {
				let q = if c.has_place() {
					c.lib("attr");
					c.need_far(a);
					c.line(&format!("var {v}q{k} = vec4f(0.); if ({v}.hit) {{ {v}q{k} = attr4(&{v}s, {}u); }}", super::attr_key(a)));
					format!("{v}q{k}")
				} else {
					format!("{v}q")
				};
				match kind {
					K::Float | K::Int | K::Bool => c.out(n, name, Ty::Float, &format!("dot({q}.rgb, vec3f(1. / 3.))")),
					_ => c.out(n, name, Ty::Vec, &format!("{q}.rgb")),
				}
				if *kind == K::Color {
					c.out(n, &format!("{name} Alpha"), Ty::Float, &format!("{q}.a"));
				}
			}
			Ok(())
		},
	);
	register(
		Def::new("particle_info", "Particle Info", "input").desc("Reads the attributes particle_index, particle_age, ... of what was placed by a particle system").outputs([
			S::float("Index", 0.0),
			S::float("Random", 0.0),
			S::float("Age", 0.0),
			S::float("Lifetime", 0.0),
			vector("Location"),
			S::float("Size", 0.0),
			vector("Velocity"),
			vector("Angular Velocity"),
		]),
		|c, n| {
			lazy(c, n, "Random", Ty::Float, |c| format!("insts[(*{}).inst].random", c.sh));
			from_attribute(
				c,
				n,
				&[
					("Index", "particle_index", Ty::Float),
					("Age", "particle_age", Ty::Float),
					("Lifetime", "particle_lifetime", Ty::Float),
					("Location", "particle_location", Ty::Vec),
					("Size", "particle_size", Ty::Float),
					("Velocity", "particle_velocity", Ty::Vec),
					("Angular Velocity", "particle_spin", Ty::Vec),
				],
			);
			Ok(())
		},
	);
	register(Def::new("point_info", "Point Info", "input").outputs([vector("Position"), S::float("Radius", 0.0), S::float("Random", 0.0)]), |c, n| {
		lazy(c, n, "Position", Ty::Vec, |c| {
			c.lib("to_world");
			format!("origin_of({})", c.sh)
		});
		from_attribute(c, n, &[("Radius", "radius", Ty::Float)]);
		lazy(c, n, "Random", Ty::Float, |c| format!("insts[(*{}).inst].random", c.sh));
		Ok(())
	});
	register(Def::new("volume_info", "Volume Info", "input").outputs([S::color("Color", [0.0; 3]), S::float("Density", 0.0), S::float("Flame", 0.0), S::float("Temperature", 0.0)]), |c, n| {
		for (o, a, ty) in [("Color", "color", Ty::Vec), ("Density", "density", Ty::Float), ("Flame", "flame", Ty::Float), ("Temperature", "temperature", Ty::Float)] {
			lazy(c, n, o, ty, |c| {
				let e = c.grid(a);
				if ty == Ty::Float { format!("{e}.x") } else { format!("{e}.rgb") }
			});
		}
		Ok(())
	});

	// ---- surfaces that are not where the mesh is
	register(
		Def::new("displacement", "Displacement", "vector")
			.desc("Moves the surface along its normal: for the Displacement socket of the output")
			.props([PropDef::choice("space", &["object", "world"])])
			.inputs([S::float("Height", 0.0), S::float("Midlevel", 0.5), S::float("Scale", 1.0), normal()])
			.outputs([vector("Displacement")]),
		|c, n| {
			let (h, m, k, nn) = (c.f(n, "Height")?, c.f(n, "Midlevel")?, c.f(n, "Scale")?, c.v(n, "Normal")?);
			let size = if c.ps(n, "space") == "world" { String::new() } else { format!(" / (*{}).size", c.sh) };
			c.out(n, "Displacement", Ty::Vec, &format!("{nn} * (({h} - {m}) * {k}{size})"));
			Ok(())
		},
	);
	register(
		Def::new("vector_displacement", "Vector Displacement", "vector")
			.props([PropDef::choice("space", &["tangent", "object", "world"])])
			.inputs([S::color("Vector", [0.0; 3]), S::float("Midlevel", 0.0), S::float("Scale", 1.0)])
			.outputs([vector("Displacement")]),
		|c, n| {
			let (v, m, k) = (c.v(n, "Vector")?, c.f(n, "Midlevel")?, c.f(n, "Scale")?);
			let v = c.share(format!("({v} - {m}) * {k}"));
			let s = c.sh.clone();
			let e = match c.ps(n, "space").as_str() {
				"world" => v,
				"object" => {
					c.lib("to_world");
					format!("dir_world({s}, {v})")
				}
				_ => {
					c.lib("tangent");
					let t = c.share(format!("uv_tangent({s})"));
					format!("({t} * {v}.x + (*{s}).N * {v}.y + cross((*{s}).N, {t}) * {v}.z) / (*{s}).size")
				}
			};
			c.out(n, "Displacement", Ty::Vec, &e);
			Ok(())
		},
	);
	register(
		Def::new("vector_transform", "Vector Transform", "vector")
			.props([PropDef::choice("type", &["vector", "point", "normal"]), PropDef::choice("from", &["world", "object", "camera"]), PropDef::choice("to", &["object", "world", "camera"])])
			.inputs([S::vector("Vector", [0.5; 3])])
			.outputs([vector("Vector")]),
		|c, n| {
			let (kind, from, to) = (c.ps(n, "type"), c.ps(n, "from"), c.ps(n, "to"));
			let v = c.v(n, "Vector")?;
			if from == to {
				c.out(n, "Vector", Ty::Vec, &v);
				return Ok(());
			}
			c.lib("to_world");
			let (s, point) = (c.sh.clone(), kind == "point");
			let w = match from.as_str() {
				"object" => format!("dir_world({s}, {v}){}", if point { format!(" + origin_of({s})") } else { String::new() }),
				"camera" => format!("camera_dir({v}){}", if point { " + cams[cur].pos" } else { "" }),
				_ => v,
			};
			let w = c.share(w);
			let mut e = match to.as_str() {
				"object" => format!("dir_object({s}, {w}{})", if point { format!(" - origin_of({s})") } else { String::new() }),
				"camera" => format!("dir_camera({w}{})", if point { " - cams[cur].pos" } else { "" }),
				_ => w,
			};
			if kind == "normal" {
				e = format!("normalize({e})");
			}
			c.out(n, "Vector", Ty::Vec, &e);
			Ok(())
		},
	);
}
