//! Left and right in names.

/// Where the side is written in a name: range of bytes and what the other side is called.
fn side(n: &str) -> Option<(usize, usize, String)> {
	// a copy number at the end does not count
	let body = match n.rfind('.') {
		Some(i) if i > 0 && n.len() - i >= 3 && n[i + 1..].bytes().all(|b| b.is_ascii_digit()) => i,
		_ => n.len(),
	};
	let s = &n[..body];
	let b = s.as_bytes();
	let sep = |c: u8| matches!(c, b'.' | b'_' | b'-' | b' ' | b':');
	let swap = |c: char| match c {
		'l' => 'r',
		'L' => 'R',
		'r' => 'l',
		_ => 'L',
	};
	let k = b.len();
	if k >= 2 && matches!(b[k - 1], b'l' | b'L' | b'r' | b'R') && sep(b[k - 2]) {
		return Some((k - 1, k, swap(b[k - 1] as char).to_string()));
	}
	if k >= 2 && matches!(b[0], b'l' | b'L' | b'r' | b'R') && sep(b[1]) {
		return Some((0, 1, swap(b[0] as char).to_string()));
	}
	// lThigh, rHand
	if k >= 3 && matches!(b[0], b'l' | b'r') && b[1].is_ascii_uppercase() && b[2].is_ascii_lowercase() {
		return Some((0, 1, swap(b[0] as char).to_string()));
	}
	// a side between two separators: upper_l_arm, mixamorig:Left...
	for i in 1..k.saturating_sub(1) {
		if matches!(b[i], b'l' | b'L' | b'r' | b'R') && sep(b[i - 1]) && sep(b[i + 1]) {
			return Some((i, i + 1, swap(b[i] as char).to_string()));
		}
	}
	for (w, o) in [("left", "right"), ("Left", "Right"), ("LEFT", "RIGHT"), ("right", "left"), ("Right", "Left"), ("RIGHT", "LEFT")] {
		for (i, _) in s.match_indices(w) {
			let before = i == 0 || sep(b[i - 1]) || (w.starts_with(|c: char| c.is_ascii_uppercase()) && b[i - 1].is_ascii_lowercase()) || b[i - 1].is_ascii_digit();
			let e = i + w.len();
			// "bright", "leftover"
			let after = e == k || !b[e].is_ascii_lowercase() || i == 0 && !matches!(b[e], b'o' | b'y' | b'i' | b'n');
			if before && after {
				return Some((i, e, o.into()));
			}
		}
	}
	None
}
/// The name on the other side, or the same name when it has no side.
pub fn flip(n: &str) -> String {
	match side(n) {
		Some((a, b, o)) => format!("{}{o}{}", &n[..a], &n[b..]),
		None => n.into(),
	}
}
/// -1 right, 1 left, 0 neither.
pub fn side_of(n: &str) -> i32 {
	match side(n) {
		Some((_, _, o)) => if o.starts_with(['r', 'R']) { 1 } else { -1 },
		None => 0,
	}
}
/// The name without its side, lower case and without separators: what is the same in different naming styles.
pub fn plain(n: &str) -> String {
	let s = match side(n) {
		Some((a, b, _)) => format!("{}{}", &n[..a], &n[b..]),
		None => n.into(),
	};
	let s = s.rsplit(':').next().unwrap_or(&s).to_string();
	s.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase()
}
/// `name.side`, ready to be numbered: `arm.L`, or `arm` for the middle.
pub fn with_side(n: &str, side: i32) -> String {
	match side {
		1 => format!("{n}.L"),
		-1 => format!("{n}.R"),
		_ => n.into(),
	}
}

pub use r3d_core::rename::unique;

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn flips_there_and_back() {
		for (a, b) in [("arm.L", "arm.R"), ("arm_l", "arm_r"), ("L_arm", "R_arm"), ("LeftArm", "RightArm"), ("mixamorig:LeftFoot", "mixamorig:RightFoot"), ("hand.L.001", "hand.R.001"), ("thumb.01.L", "thumb.01.R"), ("upper_l_arm", "upper_r_arm"), ("eye left", "eye right"), ("leg-R", "leg-L"), ("left_leg", "right_leg"), ("armLeft", "armRight"), ("lThumb1", "rThumb1")] {
			assert_eq!(flip(a), b);
			assert_eq!(flip(b), a);
			assert_eq!(side_of(a), -side_of(b));
			assert_ne!(side_of(a), 0);
		}
		for n in ["spine", "bright", "leftover", "pelvis", "ball", "tail.001", "copyright"] {
			assert_eq!(flip(n), n);
		}
		assert_eq!(plain("mixamorig:LeftUpLeg"), plain("UpLeg.R"));
		assert_eq!(unique("a.001", |n| n == "a.001"), "a.002");
	}
}
