//! Keyframes in a project file: column by column into shared binary blocks. A capture with millions of keys would
//! otherwise be gigabytes of JSON. Outside of a file (readable JSON, agents) they stay plain lists.
use crate::buf::{self, Shared};
use crate::{Easing, HandleType, Interp, KeyKind, Keyframe};
use serde::de::{Error, SeqAccess, Visitor};
use serde::{Deserializer, Serialize, Serializer};

const FLOATS: usize = 9;
const BYTES: usize = 8;
// The numbers of enums are their order in the source: new words go to the end (see the test).
fn numbers(k: &Keyframe) -> [f64; FLOATS] {
	[k.frame, k.value, k.left_x, k.left_y, k.right_x, k.right_y, k.back as f64, k.amplitude as f64, k.period as f64]
}
fn small(k: &Keyframe) -> [u8; BYTES] {
	[k.interp as u8, k.easing as u8, k.left_type as u8, k.right_type as u8, k.kind as u8, k.selected as u8, k.selected_left as u8, k.selected_right as u8]
}
fn key(f: &[f64; FLOATS], b: &[u8; BYTES]) -> Option<Keyframe> {
	Some(Keyframe {
		frame: f[0],
		value: f[1],
		left_x: f[2],
		left_y: f[3],
		right_x: f[4],
		right_y: f[5],
		back: f[6] as f32,
		amplitude: f[7] as f32,
		period: f[8] as f32,
		interp: *Interp::ALL.get(b[0] as usize)?,
		easing: *Easing::ALL.get(b[1] as usize)?,
		left_type: *HandleType::ALL.get(b[2] as usize)?,
		right_type: *HandleType::ALL.get(b[3] as usize)?,
		kind: *KeyKind::ALL.get(b[4] as usize)?,
		selected: b[5] != 0,
		selected_left: b[6] != 0,
		selected_right: b[7] != 0,
	})
}
/// Bytes of equal weight beside each other: packs far better.
fn planes(bytes: impl Iterator<Item = [u8; 8]> + Clone, width: usize, out: &mut Vec<u8>) {
	for p in 0..width {
		out.extend(bytes.clone().map(|b| b[p]));
	}
}
fn pack(l: &[Keyframe]) -> Vec<u8> {
	let mut out = Vec::with_capacity(l.len() * 16 + 64);
	out.extend((l.len() as u32).to_le_bytes());
	let n: Vec<_> = l.iter().map(numbers).collect();
	for c in 0..FLOATS {
		let col = n.iter().map(|x| x[c]);
		let first = n[0][c];
		if col.clone().all(|v| v.to_bits() == first.to_bits()) {
			out.push(0);
			out.extend(first.to_le_bytes());
		} else if col.clone().all(|v| (v as f32) as f64 == v) {
			out.push(1);
			planes(col.map(|v| { let b = (v as f32).to_le_bytes(); [b[0], b[1], b[2], b[3], 0, 0, 0, 0] }), 4, &mut out);
		} else {
			out.push(2);
			planes(col.map(f64::to_le_bytes), 8, &mut out);
		}
	}
	let n: Vec<_> = l.iter().map(small).collect();
	for c in 0..BYTES {
		if n.iter().all(|x| x[c] == n[0][c]) {
			out.extend([0, n[0][c]]);
		} else {
			out.push(1);
			out.extend(n.iter().map(|x| x[c]));
		}
	}
	out
}
fn unpack(b: &[u8]) -> Option<Vec<Keyframe>> {
	let mut p = 0usize;
	let mut take = |n: usize| {
		let r = b.get(p..p.checked_add(n)?);
		p += n;
		r
	};
	let n = u32::from_le_bytes(take(4)?.try_into().ok()?) as usize;
	// a constant column needs no room, so the count alone proves nothing
	if n > 1 << 28 {
		return None;
	}
	let mut f = vec![[0.0; FLOATS]; n];
	for c in 0..FLOATS {
		match take(1)?[0] {
			0 => {
				let v = f64::from_le_bytes(take(8)?.try_into().ok()?);
				f.iter_mut().for_each(|x| x[c] = v);
			}
			1 => {
				let s = take(4 * n)?;
				f.iter_mut().enumerate().for_each(|(i, x)| x[c] = f32::from_le_bytes(std::array::from_fn(|k| s[k * n + i])) as f64);
			}
			2 => {
				let s = take(8 * n)?;
				f.iter_mut().enumerate().for_each(|(i, x)| x[c] = f64::from_le_bytes(std::array::from_fn(|k| s[k * n + i])));
			}
			_ => return None,
		}
	}
	let mut s = vec![[0; BYTES]; n];
	for c in 0..BYTES {
		if take(1)?[0] == 0 {
			let v = take(1)?[0];
			s.iter_mut().for_each(|x| x[c] = v);
		} else {
			let l = take(n)?;
			s.iter_mut().zip(l).for_each(|(x, v)| x[c] = *v);
		}
	}
	f.iter().zip(&s).map(|(f, s)| key(f, s)).collect()
}

pub fn serialize<S: Serializer>(l: &Vec<Keyframe>, s: S) -> Result<S::Ok, S::Error> {
	// a few keys are easier to read than a reference to them
	if l.len() > 4
		&& let Some(r) = buf::put(|| pack(l))
	{
		return s.serialize_str(&r);
	}
	l.serialize(s)
}
pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Shared<Keyframe>, D::Error> {
	struct V;
	impl<'de> Visitor<'de> for V {
		type Value = Vec<Keyframe>;
		fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
			f.write_str("a list of keys")
		}
		fn visit_str<E: Error>(self, s: &str) -> Result<Self::Value, E> {
			buf::take(s, unpack).flatten().ok_or_else(|| E::custom("damaged keys"))
		}
		fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Self::Value, A::Error> {
			let mut l = Vec::new();
			while let Some(k) = a.next_element()? {
				l.push(k);
			}
			Ok(l)
		}
	}
	Ok(d.deserialize_any(V)?.into())
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn keys_come_back_as_they_were() {
		let l: Vec<Keyframe> = (0..500)
			.map(|i| Keyframe {
				frame: i as f64 * 0.1,
				value: (i as f64).sin(),
				left_y: i as f64 * 0.5,
				back: 0.3,
				interp: Interp::ALL[i % Interp::ALL.len()],
				left_type: HandleType::ALL[i % 5],
				kind: KeyKind::ALL[i % 6],
				selected_left: i % 3 == 0,
				..Default::default()
			})
			.collect();
		let b = pack(&l);
		assert_eq!(unpack(&b).unwrap(), l);
		assert!((0..b.len()).step_by(7).all(|n| unpack(&b[..n]).is_none()));
	}
	/// These numbers are written into project files.
	#[test]
	fn enum_numbers_stay() {
		assert!(words(Interp::ALL).starts_with("constant linear bezier monotone sine quad cubic quart quint expo circ back bounce elastic"));
		assert!(words(Easing::ALL).starts_with("auto ease_in ease_out ease_in_out"));
		assert!(words(HandleType::ALL).starts_with("free aligned vector auto auto_clamped"));
		assert!(words(KeyKind::ALL).starts_with("keyframe breakdown extreme jitter moving_hold generated"));
	}
	fn words<T: crate::Reflect>(l: &[T]) -> String {
		l.iter().map(|x| x.value().as_str().unwrap().to_string()).collect::<Vec<_>>().join(" ")
	}
}
