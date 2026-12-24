//! Where .blend files keep their properties. The table was measured from the outside, see tools/blend_map.py.
use super::file::At;
use rustc_hash::FxHashMap;
use serde_json::Value as Json;
use std::sync::OnceLock;

pub struct Type {
	pub dna: String,
	pub props: serde_json::Map<String, Json>,
}
pub enum Got {
	Bool(bool),
	Bools(Vec<bool>),
	Int(i64),
	Num(f64),
	Nums(Vec<f64>),
	Word(String),
	Words(Vec<String>),
	Text(String),
	/// address of a datablock
	Ref(u64),
}

pub fn table() -> &'static FxHashMap<String, Type> {
	static T: OnceLock<FxHashMap<String, Type>> = OnceLock::new();
	T.get_or_init(|| {
		let j: serde_json::Map<String, Json> = serde_json::from_str(include_str!("../../data/blend_props.json")).expect("table of properties");
		j.into_iter().map(|(k, mut v)| (k, Type { dna: v["dna"].as_str().unwrap_or("").into(), props: std::mem::take(v["props"].as_object_mut().unwrap()) })).collect()
	})
}
/// Modifiers, constraints: the type by the struct it is saved in.
pub fn by_struct(dna: &str) -> Option<&'static str> {
	static T: OnceLock<FxHashMap<&'static str, &'static str>> = OnceLock::new();
	T.get_or_init(|| table().iter().filter(|t| t.1.dna.ends_with("ModifierData") || t.1.dna.ends_with("Constraint")).map(|(k, t)| (t.dna.as_str(), k.as_str())).collect()).get(dna).copied()
}
pub fn get(a: &At, ty: &str, prop: &str) -> Option<Got> {
	read(a, table().get(ty)?.props.get(prop)?)
}
pub fn read(a: &At, w: &Json) -> Option<Got> {
	let field = w[0].as_str()?;
	let bits = |f: &str| a.num(f).map(|v| v as i64 as u32);
	let many = |n: usize| -> Option<Vec<f64>> {
		// arrays, and values that only follow each other
		let l = a.leaf(field)?;
		(0..n).map(|i| {
			let o = l.offset + i * 4;
			let b: [u8; 4] = a.data().get(o..o + 4)?.try_into().ok()?;
			Some(match l.ty { "int" => i32::from_le_bytes(b) as f64, "float" => f32::from_le_bytes(b) as f64, _ => return None })
		}).collect()
	};
	Some(match w[1].as_str()? {
		"b" => Got::Bool((bits(field)? & w[2].as_u64()? as u32 != 0) != (w[3] == 1)),
		"B" => Got::Bools(w[2].as_array()?.iter().map(|x| Some((bits(x[0].as_str()?)? & x[1].as_u64()? as u32 != 0) != (x[2] == 1))).collect::<Option<_>>()?),
		"i" => match w[2].as_u64() {
			Some(n) => Got::Nums(many(n as usize)?),
			None => Got::Int(a.num(field)? as i64),
		},
		"f" => match w[2].as_u64() {
			Some(n) => Got::Nums(many(n as usize)?),
			None => Got::Num(a.num(field)?),
		},
		"x" => Got::Num(a.num(field)? * w[2].as_f64()?),
		"e" => {
			let v = a.num(field)? as i64;
			let v = w[3].as_u64().map_or(v, |m| v & m as i64);
			Got::Word(w[2].as_object()?.iter().find(|(_, x)| x.as_i64() == Some(v))?.0.clone())
		}
		"s" => {
			let v = bits(field)?;
			Got::Words(w[2].as_object()?.iter().filter(|(_, x)| x.as_u64().is_some_and(|x| v & x as u32 != 0)).map(|(k, _)| k.clone()).collect())
		}
		"t" => Got::Text(a.str(field)),
		"p" => Got::Ref(a.key(field)),
		_ => return None,
	})
}
/// Shorthands for plain use.
pub fn word(a: &At, ty: &str, prop: &str) -> String {
	match get(a, ty, prop) {
		Some(Got::Word(w)) => w,
		_ => String::new(),
	}
}
pub fn yes(a: &At, ty: &str, prop: &str) -> bool {
	matches!(get(a, ty, prop), Some(Got::Bool(true)))
}
