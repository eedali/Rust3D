//! Numbers, choices, rotations and matrices.
use super::*;
use glam::{Mat4, Quat, Vec3, Vec4};
use r3d_core::Value;
use r3d_nodes::field::{Elem, euler, items, to_euler};
use r3d_nodes::tex::hash::{jenkins, unit};

fn op(l: &[&str]) -> PropDef {
	PropDef::choice("operation", l)
}
fn rot(name: &str) -> S {
	S::plain(name, K::Rotation)
}
fn mat(name: &str) -> S {
	S::plain(name, K::Matrix)
}
fn gcd(a: i32, b: i32) -> i32 {
	let (mut a, mut b) = (a.unsigned_abs(), b.unsigned_abs());
	while b != 0 {
		(a, b) = (b, a % b);
	}
	a as i32
}
fn int_op(o: &str) -> fn(i32, i32, i32) -> i32 {
	match o {
		"subtract" => |a, b, _| a.wrapping_sub(b),
		"multiply" => |a, b, _| a.wrapping_mul(b),
		"divide" => |a, b, _| a.checked_div(b).unwrap_or(0),
		"multiply_add" => |a, b, c| a.wrapping_mul(b).wrapping_add(c),
		"absolute" => |a, _, _| a.wrapping_abs(),
		"negate" => |a, _, _| a.wrapping_neg(),
		"power" => |a, b, _| if b >= 0 { a.wrapping_pow(b as u32) } else { 0 },
		"minimum" => |a, b, _| a.min(b),
		"maximum" => |a, b, _| a.max(b),
		"sign" => |a, _, _| a.signum(),
		"divide_round" => |a, b, _| if b == 0 { 0 } else { (a as f64 / b as f64).round() as i32 },
		"divide_floor" => |a, b, _| if b == 0 { 0 } else { (a as f64 / b as f64).floor() as i32 },
		"divide_ceil" => |a, b, _| if b == 0 { 0 } else { (a as f64 / b as f64).ceil() as i32 },
		"floored_modulo" => |a, b, _| if b == 0 { 0 } else { (a as i64 - (a as f64 / b as f64).floor() as i64 * b as i64) as i32 },
		"modulo" => |a, b, _| a.checked_rem(b).unwrap_or(0),
		"gcd" => |a, b, _| gcd(a, b),
		"lcm" => |a, b, _| if a == 0 || b == 0 { 0 } else { (a / gcd(a, b)).wrapping_mul(b).wrapping_abs() },
		_ => |a, b, _| a.wrapping_add(b),
	}
}
/// What the Hash Value node makes of a value and a seed.
fn hashed(c: Cell, seed: i32) -> i32 {
	let b = f32::to_bits;
	let row = |v: Vec4| jenkins(v.to_array().map(b));
	let h = match c {
		Cell::Float(x) => jenkins([b(x)]),
		Cell::Int(x) => jenkins([x as u32]),
		Cell::Bool(x) => jenkins([x as u32]),
		Cell::Vec(x) => jenkins(x.to_array().map(b)),
		Cell::Color(x) => row(x),
		Cell::Rot(q) => jenkins([q.w, q.x, q.y, q.z].map(b)),
		Cell::Mat(m) => jenkins(m.to_cols_array_2d().map(|c| row(c.into()))),
	};
	jenkins([h, seed as u32]) as i32
}
/// Turn that brings `axis` of `q` towards `v` by a share of the way.
fn align(q: Quat, share: f32, v: Vec3, axis: Vec3, pivot: Option<Vec3>) -> Quat {
	let v = v.normalize_or_zero();
	if v == Vec3::ZERO {
		return q;
	}
	let from = q * axis;
	match pivot {
		None => {
			let c = from.cross(v);
			let angle = c.length().atan2(from.dot(v));
			// straight back: any axis across will do
			let about = c.try_normalize().unwrap_or_else(|| q * if axis.z.abs() > 0.5 { Vec3::X } else { Vec3::Z });
			(Quat::from_axis_angle(about, angle * share) * q).normalize()
		}
		Some(p) => {
			let p = q * p;
			let (a, b) = (from.reject_from_normalized(p), v.reject_from_normalized(p));
			if a.length_squared() < 1e-12 || b.length_squared() < 1e-12 {
				return q;
			}
			let angle = p.dot(a.cross(b)).atan2(a.dot(b));
			(Quat::from_axis_angle(p, angle * share) * q).normalize()
		}
	}
}
fn axis_of(s: &str) -> Option<Vec3> {
	match s {
		"x" => Some(Vec3::X),
		"y" => Some(Vec3::Y),
		"z" => Some(Vec3::Z),
		_ => None,
	}
}
/// Rotation whose axis `a` points along `p` and whose axis `b` comes as near to `s` as it can.
fn axes(p: Vec3, s: Vec3, a: usize, b: usize) -> Quat {
	let p = p.normalize_or(Vec3::Z);
	let s = s.reject_from_normalized(p).try_normalize().unwrap_or_else(|| p.any_orthonormal_vector());
	let c = 3 - a - b;
	let mut m = [Vec3::ZERO; 3];
	m[a] = p;
	m[b] = s;
	m[c] = if (a + 1) % 3 == b { p.cross(s) } else { s.cross(p) };
	Quat::from_mat3(&glam::Mat3::from_cols(m[0], m[1], m[2])).normalize()
}
pub fn combine(t: Vec3, r: Quat, s: Vec3) -> Mat4 {
	Mat4::from_scale_rotation_translation(s, r, t)
}

pub(super) fn init() {
	// ---- numbers
	reg(
		node("boolean_math", "Boolean Math", "utility").props([op(&["and", "or", "not", "not_and", "nor", "equal", "not_equal", "imply", "subtract"])]).inputs([S::bool("A", false), S::bool("B", false).show_if("operation=and|or|not_and|nor|equal|not_equal|imply|subtract")]).outputs([S::bool("Boolean", false)]),
		|r, n| {
			let (a, b) = (r.field(n, "A", Kind::Bool)?, r.field(n, "B", Kind::Bool)?);
			let f: fn(bool, bool) -> bool = match r.ps(n, "operation").as_str() {
				"or" => |a, b| a | b,
				"not" => |a, _| !a,
				"not_and" => |a, b| !(a & b),
				"nor" => |a, b| !(a | b),
				"equal" => |a, b| a == b,
				"not_equal" => |a, b| a != b,
				"imply" => |a, b| !a | b,
				"subtract" => |a, b| a & !b,
				_ => |a, b| a & b,
			};
			r.out(n, "Boolean", a.zip(&b, f));
			Ok(())
		},
	);
	const TWO: &str = "operation=add|subtract|multiply|divide|multiply_add|power|minimum|maximum|divide_round|divide_floor|divide_ceil|floored_modulo|modulo|gcd|lcm";
	reg(
		node("integer_math", "Integer Math", "utility")
			.props([op(&["add", "subtract", "multiply", "divide", "multiply_add", "absolute", "negate", "power", "minimum", "maximum", "sign", "divide_round", "divide_floor", "divide_ceil", "floored_modulo", "modulo", "gcd", "lcm"])])
			.inputs([S::int("A", 0), S::int("B", 0).show_if(TWO), S::int("C", 0).show_if("operation=multiply_add")])
			.outputs([S::int("Value", 0)]),
		|r, n| {
			let (a, b, c) = (r.field(n, "A", Kind::Int)?, r.field(n, "B", Kind::Int)?, r.field(n, "C", Kind::Int)?);
			let f = int_op(&r.ps(n, "operation"));
			r.out(n, "Value", Field::zip3(&a, &b, &c, f));
			Ok(())
		},
	);
	reg(
		node("bit_math", "Bit Math", "utility").props([op(&["and", "or", "xor", "not", "shift", "rotate"])]).inputs([S::int("A", 0), S::int("B", 0).show_if("operation=and|or|xor"), S::int("Shift", 0).show_if("operation=shift|rotate").desc("Left when positive")]).outputs([S::int("Value", 0)]),
		|r, n| {
			let o = r.ps(n, "operation");
			let second = if o == "shift" || o == "rotate" { "Shift" } else { "B" };
			let (a, b) = (r.field(n, "A", Kind::Int)?, r.field(n, second, Kind::Int)?);
			let f: fn(i32, i32) -> i32 = match o.as_str() {
				"or" => |a, b| a | b,
				"xor" => |a, b| a ^ b,
				"not" => |a, _| !a,
				"shift" => |a, b| (if b >= 0 { (a as u32).checked_shl(b as u32) } else { (a as u32).checked_shr(b.unsigned_abs()) }).unwrap_or(0) as i32,
				"rotate" => |a, b| (a as u32).rotate_left(b.rem_euclid(32) as u32) as i32,
				_ => |a, b| a & b,
			};
			r.out(n, "Value", a.zip(&b, f));
			Ok(())
		},
	);
	reg(
		node("compare", "Compare", "utility")
			.props([
				PropDef::choice("data_type", &["float", "int", "vector", "color", "string", "menu", "object", "collection", "material", "image", "font", "sound"]),
				op(&["greater_than", "less_than", "less_equal", "greater_equal", "equal", "not_equal", "brighter", "darker"]),
				PropDef::choice("mode", &["element", "length", "average", "dot_product", "direction"]).show_if("data_type=vector"),
			])
			.inputs([any("A"), any("B"), S::float("C", 0.9).show_if("mode=dot_product"), S::float("Angle", 0.087_266_5).show_if("mode=direction"), S::float("Epsilon", 0.001).min(0.0).show_if("operation=equal|not_equal")])
			.outputs([S::bool("Result", false)]),
		|r, n| {
			let (t, o) = (r.ps(n, "data_type"), r.ps(n, "operation"));
			if !["float", "int", "vector", "color", "string", "menu"].contains(&t.as_str()) {
				// things can only be the same or not
				let id = |v: Val| if let Val::Ref(r) = v { Some(r) } else { None };
				let same = id(r.input(n, "A")?) == id(r.input(n, "B")?);
				r.out(n, "Result", same != (o == "not_equal"));
				return Ok(());
			}
			if t == "string" || t == "menu" {
				let (a, b) = (r.text(n, "A")?, r.text(n, "B")?);
				r.out(n, "Result", match o.as_str() {
					"not_equal" => a != b,
					"less_than" => a < b,
					"greater_than" => a > b,
					"less_equal" => a <= b,
					"greater_equal" => a >= b,
					_ => a == b,
				});
				return Ok(());
			}
			let k = Kind::parse(&t);
			let (a, b) = (r.field(n, "A", k)?, r.field(n, "B", k)?);
			if k == Kind::Int {
				let f: fn(i32, i32) -> bool = match o.as_str() {
					"less_than" => |a, b| a < b,
					"less_equal" => |a, b| a <= b,
					"greater_equal" => |a, b| a >= b,
					"equal" => |a, b| a == b,
					"not_equal" => |a, b| a != b,
					_ => |a, b| a > b,
				};
				r.out(n, "Result", a.zip(&b, f));
				return Ok(());
			}
			let e = r.field(n, "Epsilon", Kind::Float)?;
			let less = |o: &str| -> fn(f32, f32, f32) -> bool {
				match o {
					"less_than" | "darker" => |a, b, _| a < b,
					"less_equal" => |a, b, _| a <= b,
					"greater_equal" => |a, b, _| a >= b,
					"equal" => |a, b, e| (a - b).abs() <= e,
					"not_equal" => |a, b, e| (a - b).abs() > e,
					_ => |a, b, _| a > b,
				}
			};
			let f = less(&o);
			if k == Kind::Float {
				r.out(n, "Result", Field::zip3(&a, &b, &e, f));
				return Ok(());
			}
			if k == Kind::Color {
				let c = if o == "brighter" || o == "darker" {
					let l = |f: &Field| f.map(|c: Vec4| c.truncate().dot(Vec3::new(0.2126, 0.7152, 0.0722)));
					l(&a).zip(&l(&b), move |a: f32, b: f32| f(a, b, 0.0))
				} else {
					// equal when every channel is, different when any is
					let any = o == "not_equal";
					Field::zip3(&a, &b, &e, move |a: Vec4, b: Vec4, e: f32| if any { (0..3).any(|i| f(a[i], b[i], e)) } else { (0..3).all(|i| f(a[i], b[i], e)) })
				};
				r.out(n, "Result", c);
				return Ok(());
			}
			let c = match r.ps(n, "mode").as_str() {
				"length" => a.map(|a: Vec3| a.length()).zip(&b.map(|a: Vec3| a.length()), |a: f32, b: f32| glam::Vec2::new(a, b).extend(0.0)),
				"average" => a.zip(&b, |a: Vec3, b: Vec3| Vec3::new(a.element_sum() / 3.0, b.element_sum() / 3.0, 0.0)),
				"dot_product" => Field::zip3(&a, &b, &r.field(n, "C", Kind::Float)?, |a: Vec3, b: Vec3, c: f32| Vec3::new(a.dot(b), c, 0.0)),
				"direction" => Field::zip3(&a, &b, &r.field(n, "Angle", Kind::Float)?, |a: Vec3, b: Vec3, c: f32| Vec3::new(a.angle_between(b), c, 0.0)),
				_ => {
					let any = o == "not_equal";
					r.out(n, "Result", Field::zip3(&a, &b, &e, move |a: Vec3, b: Vec3, e: f32| if any { (0..3).any(|i| f(a[i], b[i], e)) } else { (0..3).all(|i| f(a[i], b[i], e)) }));
					return Ok(());
				}
			};
			r.out(n, "Result", c.zip(&e, move |v: Vec3, e: f32| f(v.x, v.y, e)));
			Ok(())
		},
	);
	reg(
		node("random_value", "Random Value", "utility")
			.desc("A number that belongs to the id of each element")
			.props([PropDef::choice("data_type", &["float", "int", "vector", "bool"])])
			.inputs([any("Min").show_if("data_type=float|int|vector"), S::new("Max", K::Any, 1.0f32).show_if("data_type=float|int|vector").desc("Included, for whole numbers"), S::factor("Probability", 0.5).show_if("data_type=bool"), implied("ID", K::Int), S::int("Seed", 0)])
			.outputs([S::plain("Value", K::Any)]),
		|r, n| {
			let k = kind_of(r, n);
			let id = r.field_or(n, "ID", || Field::named(Kind::Int, "id"), Kind::Int)?;
			let seed = r.field(n, "Seed", Kind::Int)?;
			// the numbers of the reference, see tex/hash.rs
			let draw = |s: i32, i: i32| unit(jenkins([s as u32, i as u32]));
			let out = if k == Kind::Bool {
				Field::zip3(&seed, &id, &r.field(n, "Probability", Kind::Float)?, move |s: i32, i: i32, p: f32| draw(i, s) < p)
			} else {
				let (a, b) = (r.field(n, "Min", k)?, r.field(n, "Max", k)?);
				match k {
					Kind::Int => Field::zip3(&id.zip(&seed, |i: i32, s: i32| jenkins([i as u32, s as u32]) as i32), &a, &b, |h: i32, a: i32, b: i32| {
						let (a, b) = (a.min(b) as i64, a.max(b) as i64);
						(a + h as u32 as i64 % (b - a + 1)) as i32
					}),
					Kind::Vec => Field::zip3(&seed.zip(&id, |s: i32, i: i32| Vec3::from_array([0, 1, 2].map(|k| unit(jenkins([s as u32, i as u32, k]))))), &a, &b, |v: Vec3, a: Vec3, b: Vec3| a + (b - a) * v),
					_ => Field::zip3(&seed.zip(&id, draw), &a, &b, |v: f32, a: f32, b: f32| a + (b - a) * v),
				}
			};
			r.out(n, "Value", out);
			Ok(())
		},
	);
	reg(
		node("hash_value", "Hash Value", "utility").desc("A whole number that looks random, the same for the same value").props([PropDef::choice("data_type", &["int", "float", "vector", "color", "rotation", "matrix", "string"])]).inputs([any("Value"), S::int("Seed", 0)]).outputs([S::int("Hash", 0)]),
		|r, n| {
			let s = r.field(n, "Seed", Kind::Int)?;
			if r.ps(n, "data_type") == "string" {
				let h = r3d_core::random::of_name(&r.text(n, "Value")?);
				r.out(n, "Hash", s.map(move |s: i32| jenkins([h, s as u32]) as i32));
				return Ok(());
			}
			let k = kind_of(r, n);
			let v = r.field(n, "Value", k)?;
			macro_rules! go {
				($t:ty) => {
					v.zip(&s, |v: $t, s: i32| hashed(v.cell(), s))
				};
			}
			let h = match k {
				Kind::Float => go!(f32),
				Kind::Vec => go!(Vec3),
				Kind::Color => go!(Vec4),
				Kind::Rot => go!(Quat),
				Kind::Mat => go!(Mat4),
				_ => go!(i32),
			};
			r.out(n, "Hash", h);
			Ok(())
		},
	);
	reg(node("float_to_integer", "Float to Integer", "utility").props([PropDef::choice("mode", &["round", "floor", "ceil", "truncate"])]).inputs([float("Float")]).outputs([S::int("Integer", 0)]), |r, n| {
		let v = r.field(n, "Float", Kind::Float)?;
		let f: fn(f32) -> i32 = match r.ps(n, "mode").as_str() {
			"floor" => |v| v.floor() as i32,
			"ceil" => |v| v.ceil() as i32,
			"truncate" => |v| v as i32,
			_ => |v| v.round() as i32,
		};
		r.out(n, "Integer", v.map(f));
		Ok(())
	});

	// ---- choices: what is not chosen is not worked out
	reg(node("switch", "Switch", "utility").desc("One of two things; numbers may be chosen element by element").props([all_types()]).inputs([S::bool("Switch", false), any("False"), any("True")]).outputs([S::plain("Output", K::Any)]), |r, n| {
		let s = r.field(n, "Switch", Kind::Bool)?;
		let t = r.def(&n.kind).map(|d| data_type(&d, n)).unwrap_or_default();
		let v = match (s.fixed_as::<bool>(), Kind::of(t)) {
			(Some(b), _) => r.input(n, if b { "True" } else { "False" })?,
			(None, Some(k)) => Field::select(&s, &r.field(n, "False", k)?, &r.field(n, "True", k)?).into(),
			_ => {
				r.warn(n, "Switch must be one value for this kind of thing");
				let b = eval::<bool>(&r3d_nodes::field::Nothing(1), &s).at(0);
				r.input(n, if b { "True" } else { "False" })?
			}
		};
		let v = into_kind(v, t);
		r.out(n, "Output", v);
		Ok(())
	});
	graph::register_dynamic("index_switch", |_, _, n| {
		let d = defs::def(DefKind::Node, &n.kind).unwrap();
		let k = data_type(&d, n);
		let mut i = d.inputs.clone();
		i.extend((0..d.get(&n.params, "count").as_i64().unwrap_or(2).clamp(1, 256)).map(|i| S::new(&i.to_string(), k, graph::start_value(k))));
		Sockets { inputs: i, outputs: vec![S::plain("Output", k)] }
	});
	reg(node("index_switch", "Index Switch", "utility").desc("One of many things by number").props([all_types(), PropDef::new("count", 2i64).range(1.0, 256.0)]).inputs([S::int("Index", 0)]).outputs([S::plain("Output", K::Any)]), |r, n| {
		let count = r.pi(n, "count").clamp(1, 256) as i32;
		let names: Vec<String> = (0..count).map(|i| i.to_string()).collect();
		let i = r.field(n, "Index", Kind::Int)?;
		choose(r, n, i, &names)
	});
	graph::register_dynamic("menu_switch", |_, _, n| {
		let d = defs::def(DefKind::Node, &n.kind).unwrap();
		let k = data_type(&d, n);
		let mut i = d.inputs.clone();
		let l = items(&d.get(&n.params, "items"));
		i.extend(l.iter().map(|(s, _)| S::new(s, k, graph::start_value(k))));
		let mut o = vec![S::plain("Output", k)];
		o.extend(l.iter().filter(|x| x.0 != "Output").map(|(s, _)| S::plain(s, K::Bool).desc("Is this one chosen?")));
		Sockets { inputs: i, outputs: o }
	});
	reg(
		node("menu_switch", "Menu Switch", "utility").desc("One of many things by name").props([with_shader(all_types()), PropDef::new("items", Value::List(vec!["A".into(), "B".into()])).desc("Names to choose from")]).inputs([S::new("Menu", K::Menu, "A")]).outputs([S::plain("Output", K::Any)]),
		|r, n| {
			let names: Vec<String> = items(&r.param(n, "items")).into_iter().map(|x| x.0).collect();
			let m = r.text(n, "Menu")?;
			let i = names.iter().position(|x| **x == *m).unwrap_or_else(|| {
				r.warn(n, format!("'{m}' is not in the menu ({})", names.join(", ")));
				0
			});
			for (k, s) in names.iter().enumerate().filter(|x| x.1 != "Output") {
				r.out(n, s, k == i);
			}
			choose(r, n, (i as i32).into(), &names)
		},
	);

	// ---- rotations
	reg(node("euler_to_rotation", "Euler to Rotation", "rotation").inputs([vector("Euler")]).outputs([rot("Rotation")]), |r, n| {
		let e = r.field(n, "Euler", Kind::Vec)?;
		r.out(n, "Rotation", e.map(euler));
		Ok(())
	});
	reg(node("rotation_to_euler", "Rotation to Euler", "rotation").inputs([turn("Rotation")]).outputs([S::plain("Euler", K::Vector)]), |r, n| {
		let e = r.field(n, "Rotation", Kind::Rot)?;
		r.out(n, "Euler", e.map(to_euler));
		Ok(())
	});
	reg(node("axis_angle_to_rotation", "Axis Angle to Rotation", "rotation").inputs([S::vector("Axis", [0.0, 0.0, 1.0]), float("Angle")]).outputs([rot("Rotation")]), |r, n| {
		let (a, b) = (r.field(n, "Axis", Kind::Vec)?, r.field(n, "Angle", Kind::Float)?);
		r.out(n, "Rotation", a.zip(&b, |a: Vec3, b: f32| a.try_normalize().map_or(Quat::IDENTITY, |a| Quat::from_axis_angle(a, b))));
		Ok(())
	});
	reg(node("rotation_to_axis_angle", "Rotation to Axis Angle", "rotation").inputs([turn("Rotation")]).outputs([S::plain("Axis", K::Vector), S::plain("Angle", K::Float)]), |r, n| {
		let q = r.field(n, "Rotation", Kind::Rot)?;
		r.out(n, "Axis", q.map(|q: Quat| q.to_axis_angle().0));
		r.out(n, "Angle", q.map(|q: Quat| q.to_axis_angle().1));
		Ok(())
	});
	reg(node("quaternion_to_rotation", "Quaternion to Rotation", "rotation").inputs([S::float("W", 1.0), float("X"), float("Y"), float("Z")]).outputs([rot("Rotation")]), |r, n| {
		let l = ["X", "Y", "Z", "W"].iter().map(|s| r.field(n, s, Kind::Float)).collect::<Result<Vec<_>>>()?;
		let f = Field::kernel(Kind::Rot, l, |a, o| {
			let [x, y, z, w] = [0, 1, 2, 3].map(|i| a.get::<f32>(i));
			for (i, o) in Quat::block(o).iter_mut().enumerate().take(a.n) {
				let v = Vec4::new(x[i], y[i], z[i], w[i]);
				*o = if v.length_squared() < 1e-20 { Quat::IDENTITY } else { Quat::from_vec4(v.normalize()) };
			}
		});
		r.out(n, "Rotation", f);
		Ok(())
	});
	reg(node("rotation_to_quaternion", "Rotation to Quaternion", "rotation").inputs([turn("Rotation")]).outputs(["W", "X", "Y", "Z"].map(|s| S::plain(s, K::Float))), |r, n| {
		let q = r.field(n, "Rotation", Kind::Rot)?;
		r.out(n, "W", q.map(|q: Quat| q.w));
		r.out(n, "X", q.map(|q: Quat| q.x));
		r.out(n, "Y", q.map(|q: Quat| q.y));
		r.out(n, "Z", q.map(|q: Quat| q.z));
		Ok(())
	});
	reg(
		node("rotate_rotation", "Rotate Rotation", "rotation").props([PropDef::choice("space", &["global", "local"])]).inputs([turn("Rotation"), turn("Rotate By")]).outputs([rot("Rotation")]),
		|r, n| {
			let (a, b) = (r.field(n, "Rotation", Kind::Rot)?, r.field(n, "Rotate By", Kind::Rot)?);
			let local = r.ps(n, "space") == "local";
			r.out(n, "Rotation", a.zip(&b, move |a: Quat, b: Quat| (if local { a * b } else { b * a }).normalize()));
			Ok(())
		},
	);
	reg(node("rotate_vector", "Rotate Vector", "rotation").inputs([vector("Vector"), turn("Rotation")]).outputs([S::plain("Vector", K::Vector)]), |r, n| {
		let (a, b) = (r.field(n, "Vector", Kind::Vec)?, r.field(n, "Rotation", Kind::Rot)?);
		r.out(n, "Vector", a.zip(&b, |a: Vec3, b: Quat| b * a));
		Ok(())
	});
	reg(node("invert_rotation", "Invert Rotation", "rotation").inputs([turn("Rotation")]).outputs([rot("Rotation")]), |r, n| {
		let a = r.field(n, "Rotation", Kind::Rot)?;
		r.out(n, "Rotation", a.map(|a: Quat| a.conjugate()));
		Ok(())
	});
	reg(node("mix_rotation", "Mix Rotation", "rotation").props([PropDef::new("clamp_factor", true).desc("Never beyond A and B")]).inputs([S::factor("Factor", 0.5), turn("A"), turn("B")]).outputs([rot("Rotation")]), |r, n| {
		let (f, a, b) = (r.field(n, "Factor", Kind::Float)?, r.field(n, "A", Kind::Rot)?, r.field(n, "B", Kind::Rot)?);
		let clamp = r.pb(n, "clamp_factor");
		r.out(n, "Rotation", Field::zip3(&f, &a, &b, move |f: f32, a: Quat, b: Quat| a.slerp(b, if clamp { f.clamp(0.0, 1.0) } else { f })));
		Ok(())
	});
	reg(
		node("align_rotation_to_vector", "Align Rotation to Vector", "rotation")
			.props([PropDef::choice("axis", &["z", "x", "y"]).desc("Axis that shall point along the vector"), PropDef::choice("pivot", &["auto", "x", "y", "z"]).desc("Turn only about this axis")])
			.inputs([turn("Rotation"), S::factor("Factor", 1.0), S::vector("Vector", [0.0, 0.0, 1.0])])
			.outputs([rot("Rotation")]),
		|r, n| {
			let (q, f, v) = (r.field(n, "Rotation", Kind::Rot)?, r.field(n, "Factor", Kind::Float)?, r.field(n, "Vector", Kind::Vec)?);
			let (a, p) = (axis_of(&r.ps(n, "axis")).unwrap(), axis_of(&r.ps(n, "pivot")));
			r.out(n, "Rotation", if p == Some(a) { q } else { Field::zip3(&q, &f, &v, move |q: Quat, f: f32, v: Vec3| align(q, f, v, a, p)) });
			Ok(())
		},
	);
	reg(
		node("axes_to_rotation", "Axes to Rotation", "rotation")
			.props([PropDef::choice("primary", &["z", "x", "y"]), PropDef::choice("secondary", &["x", "y", "z"])])
			.inputs([S::vector("Primary Axis", [0.0, 0.0, 1.0]), S::vector("Secondary Axis", [1.0, 0.0, 0.0])])
			.outputs([rot("Rotation")]),
		|r, n| {
			let (p, s) = (r.field(n, "Primary Axis", Kind::Vec)?, r.field(n, "Secondary Axis", Kind::Vec)?);
			let i = |s: String| "xyz".find(&s).unwrap_or(2);
			let (a, b) = (i(r.ps(n, "primary")), i(r.ps(n, "secondary")));
			if a == b {
				r.warn(n, "the two axes must differ");
				r.out(n, "Rotation", Quat::IDENTITY);
				return Ok(());
			}
			r.out(n, "Rotation", p.zip(&s, move |p: Vec3, s: Vec3| axes(p, s, a, b)));
			Ok(())
		},
	);

	// ---- matrices
	reg(node("combine_transform", "Combine Transform", "matrix").inputs([vector("Translation"), turn("Rotation"), S::vector("Scale", [1.0; 3])]).outputs([mat("Transform")]), |r, n| {
		let (t, q, s) = (r.field(n, "Translation", Kind::Vec)?, r.field(n, "Rotation", Kind::Rot)?, r.field(n, "Scale", Kind::Vec)?);
		r.out(n, "Transform", Field::zip3(&t, &q, &s, combine));
		Ok(())
	});
	reg(node("separate_transform", "Separate Transform", "matrix").inputs([mat("Transform")]).outputs([S::plain("Translation", K::Vector), rot("Rotation"), S::plain("Scale", K::Vector)]), |r, n| {
		let m = matrix(r, n, "Transform")?;
		r.out(n, "Translation", m.map(|m: Mat4| m.w_axis.truncate()));
		r.out(n, "Rotation", m.map(|m: Mat4| split(m).1));
		r.out(n, "Scale", m.map(|m: Mat4| split(m).2));
		Ok(())
	});
	let names = || (0..16).map(|i| format!("Column {} Row {}", i / 4 + 1, i % 4 + 1));
	reg(node("combine_matrix", "Combine Matrix", "matrix").inputs(names().enumerate().map(|(i, s)| S::float(&s, if i % 5 == 0 { 1.0 } else { 0.0 }))).outputs([mat("Matrix")]), |r, n| {
		let l = (0..16).map(|i| r.field(n, &format!("Column {} Row {}", i / 4 + 1, i % 4 + 1), Kind::Float)).collect::<Result<Vec<_>>>()?;
		let f = Field::kernel(Kind::Mat, l, |a, o| {
			let c: [&[f32]; 16] = std::array::from_fn(|i| a.get::<f32>(i));
			for (i, o) in Mat4::block(o).iter_mut().enumerate().take(a.n) {
				*o = Mat4::from_cols_array(&c.map(|c| c[i]));
			}
		});
		r.out(n, "Matrix", f);
		Ok(())
	});
	reg(node("separate_matrix", "Separate Matrix", "matrix").inputs([mat("Matrix")]).outputs(names().map(|s| S::plain(&s, K::Float))), |r, n| {
		let m = matrix(r, n, "Matrix")?;
		for i in 0..16 {
			r.out(n, &format!("Column {} Row {}", i / 4 + 1, i % 4 + 1), m.map(move |m: Mat4| m.col(i / 4)[i % 4]));
		}
		Ok(())
	});
	reg(node("invert_matrix", "Invert Matrix", "matrix").inputs([mat("Matrix")]).outputs([mat("Matrix"), S::bool("Invertible", false)]), |r, n| {
		let m = matrix(r, n, "Matrix")?;
		let ok = |m: Mat4| m.determinant().abs() > 1e-20;
		r.out(n, "Matrix", m.map(move |m: Mat4| if ok(m) { m.inverse() } else { Mat4::IDENTITY }));
		r.out(n, "Invertible", m.map(ok));
		Ok(())
	});
	reg(node("multiply_matrices", "Multiply Matrices", "matrix").inputs([mat("A"), mat("B")]).outputs([mat("Matrix")]), |r, n| {
		let (a, b) = (matrix(r, n, "A")?, matrix(r, n, "B")?);
		r.out(n, "Matrix", a.zip(&b, |a: Mat4, b: Mat4| a * b));
		Ok(())
	});
	reg(node("transpose_matrix", "Transpose Matrix", "matrix").inputs([mat("Matrix")]).outputs([mat("Matrix")]), |r, n| {
		let m = matrix(r, n, "Matrix")?;
		r.out(n, "Matrix", m.map(|m: Mat4| m.transpose()));
		Ok(())
	});
	reg(node("matrix_determinant", "Matrix Determinant", "matrix").inputs([mat("Matrix")]).outputs([S::plain("Determinant", K::Float)]), |r, n| {
		let m = matrix(r, n, "Matrix")?;
		r.out(n, "Determinant", m.map(|m: Mat4| m.determinant()));
		Ok(())
	});
	reg(node("transform_point", "Transform Point", "matrix").inputs([vector("Vector"), mat("Transform")]).outputs([S::plain("Vector", K::Vector)]), |r, n| {
		let (v, m) = (r.field(n, "Vector", Kind::Vec)?, matrix(r, n, "Transform")?);
		r.out(n, "Vector", v.zip(&m, |v: Vec3, m: Mat4| m.transform_point3(v)));
		Ok(())
	});
	reg(node("transform_direction", "Transform Direction", "matrix").inputs([vector("Direction"), mat("Transform")]).outputs([S::plain("Direction", K::Vector)]), |r, n| {
		let (v, m) = (r.field(n, "Direction", Kind::Vec)?, matrix(r, n, "Transform")?);
		r.out(n, "Direction", v.zip(&m, |v: Vec3, m: Mat4| m.transform_vector3(v)));
		Ok(())
	});
	reg(node("project_point", "Project Point", "matrix").desc("With perspective: divided by the fourth coordinate").inputs([vector("Vector"), mat("Transform")]).outputs([S::plain("Vector", K::Vector)]), |r, n| {
		let (v, m) = (r.field(n, "Vector", Kind::Vec)?, matrix(r, n, "Transform")?);
		r.out(n, "Vector", v.zip(&m, |v: Vec3, m: Mat4| m.project_point3(v)));
		Ok(())
	});
}
/// A matrix input; nothing means no change.
fn matrix(r: &mut Run, n: &Node, s: &str) -> Result<Field> {
	r.field_or(n, s, || Mat4::IDENTITY.into(), Kind::Mat)
}
pub(super) fn into_kind(v: Val, k: K) -> Val {
	match (v, Kind::of(k)) {
		(Val::Field(f), Some(k)) => f.to(k).into(),
		(v, _) => v,
	}
}
/// One of the inputs by number; out of range gives nothing.
fn choose(r: &mut Run, n: &Node, i: Field, names: &[String]) -> Result<()> {
	let t = r.def(&n.kind).map(|d| data_type(&d, n)).unwrap_or_default();
	let nothing = |k: Kind| Field::one(if k == Kind::Mat { Cell::Mat(Mat4::ZERO) } else { Cell::zero(k) });
	let one = match (i.fixed_as::<i32>(), Kind::of(t)) {
		(Some(i), _) => i,
		(None, Some(k)) => {
			let mut o = nothing(k);
			for (j, s) in names.iter().enumerate() {
				let j = j as i32;
				o = Field::select(&i.map(move |i: i32| i == j), &o, &r.field(n, s, k)?);
			}
			r.out(n, "Output", o);
			return Ok(());
		}
		_ => {
			r.warn(n, "the choice must be one value for this kind of thing");
			eval::<i32>(&r3d_nodes::field::Nothing(1), &i).at(0)
		}
	};
	let v = match names.get(one as usize).filter(|_| one >= 0) {
		Some(s) => into_kind(r.input(n, s)?, t),
		None => Kind::of(t).map_or(Val::None, |k| nothing(k).into()),
	};
	r.out(n, "Output", v);
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn whole_numbers() {
		let f = |o: &str, a, b| int_op(o)(a, b, 0);
		assert_eq!([f("modulo", -7, 3), f("floored_modulo", -7, 3), f("divide_floor", -7, 2), f("divide_ceil", -7, 2), f("divide", 1, 0), f("gcd", 12, -18), f("lcm", 4, 6), f("power", 3, 4)], [-1, 2, -4, -3, 0, 6, 12, 81]);
	}
	#[test]
	fn turns() {
		for (a, b) in [(0, 1), (1, 2), (2, 0), (0, 2), (1, 0), (2, 1)] {
			let (p, s) = (Vec3::new(1.0, 2.0, 0.5), Vec3::new(-0.3, 0.2, 1.0));
			let q = axes(p, s, a, b);
			let e = [Vec3::X, Vec3::Y, Vec3::Z];
			assert!((q * e[a]).dot(p.normalize()) > 0.9999, "{a} {b}");
			assert!((q * e[b]).dot(p).abs() < 1e-3 && (q * e[b]).dot(s) > 0.0);
		}
		let q = align(Quat::from_rotation_y(0.4), 1.0, Vec3::new(1.0, 1.0, 0.0), Vec3::Z, None);
		assert!((q * Vec3::Z).dot(Vec3::new(1.0, 1.0, 0.0).normalize()) > 0.9999);
		assert!((align(Quat::IDENTITY, 1.0, -Vec3::Z, Vec3::Z, None) * Vec3::Z).z < -0.9999);
		let q = align(Quat::IDENTITY, 1.0, Vec3::new(1.0, 1.0, 7.0), Vec3::X, Some(Vec3::Z));
		assert!((q * Vec3::X).distance(Vec3::new(1.0, 1.0, 0.0).normalize()) < 1e-5);
	}
}
