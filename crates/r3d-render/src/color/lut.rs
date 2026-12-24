//! Tables of colours in `.cube` files (Adobe Cube LUT 1.0, and the files of DaVinci Resolve with both a curve and a cube).
use anyhow::{Context, Result, bail};
use glam::Vec3;
use parking_lot::Mutex;
use rustc_hash::FxHashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use std::time::SystemTime;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lut {
	pub title: String,
	/// a curve per channel, applied first
	pub line: Vec<Vec3>,
	pub line_range: (Vec3, Vec3),
	/// red runs fastest
	pub cube: Vec<Vec3>,
	pub size: usize,
	pub range: (Vec3, Vec3),
}
impl Lut {
	pub fn parse(text: &str) -> Result<Lut> {
		let mut l = Lut { line_range: (Vec3::ZERO, Vec3::ONE), range: (Vec3::ZERO, Vec3::ONE), ..Default::default() };
		let (mut n1, mut n3) = (0usize, 0usize);
		let mut rows: Vec<Vec3> = Vec::new();
		for (i, t) in text.lines().enumerate() {
			let t = t.trim();
			if t.is_empty() || t.starts_with('#') {
				continue;
			}
			let bad = || format!("line {}: '{}'", i + 1, t.chars().take(80).collect::<String>());
			let (word, rest) = t.split_once(char::is_whitespace).unwrap_or((t, ""));
			let nums = |s: &str| s.split_whitespace().map(|x| x.parse::<f32>()).collect::<Result<Vec<_>, _>>();
			let three = |s: &str| -> Result<Vec3> {
				match nums(s).with_context(bad)?.as_slice() {
					[a, b, c] => Ok(Vec3::new(*a, *b, *c)),
					_ => bail!("three numbers are needed in {}", bad()),
				}
			};
			match word {
				"TITLE" => l.title = rest.trim().trim_matches('"').into(),
				"LUT_1D_SIZE" => n1 = rest.trim().parse().with_context(bad)?,
				"LUT_3D_SIZE" => n3 = rest.trim().parse().with_context(bad)?,
				"DOMAIN_MIN" => (l.range.0, l.line_range.0) = (three(rest)?, three(rest)?),
				"DOMAIN_MAX" => (l.range.1, l.line_range.1) = (three(rest)?, three(rest)?),
				"LUT_1D_INPUT_RANGE" | "LUT_3D_INPUT_RANGE" => {
					let v = nums(rest).with_context(bad)?;
					let [a, b] = v.as_slice() else { bail!("two numbers are needed in {}", bad()) };
					let r = (Vec3::splat(*a), Vec3::splat(*b));
					if word == "LUT_1D_INPUT_RANGE" { l.line_range = r } else { l.range = r }
				}
				w if w.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '-' | '+' | '.')) => rows.push(three(t)?),
				// words other programs add
				_ => {}
			}
		}
		if n1 == 0 && n3 == 0 {
			bail!("no LUT_1D_SIZE and no LUT_3D_SIZE: this is no .cube file");
		}
		if n1 == 1 || n1 > 65536 || n3 == 1 || n3 > 256 {
			bail!("a table of {} points is not possible", n1.max(n3));
		}
		if rows.len() != n1 + n3 * n3 * n3 {
			bail!("{} rows of colours are needed, there are {}", n1 + n3 * n3 * n3, rows.len());
		}
		if rows.iter().any(|r| !r.is_finite()) {
			bail!("the table holds numbers that are none");
		}
		l.cube = rows.split_off(n1);
		(l.line, l.size) = (rows, n3);
		Ok(l)
	}
	/// Between the points of the cube along its tetrahedra: greys stay grey.
	pub fn at(&self, c: Vec3) -> Vec3 {
		let mut c = c;
		let unit = |v: Vec3, r: (Vec3, Vec3)| ((v - r.0) / (r.1 - r.0).max(Vec3::splat(1e-9))).clamp(Vec3::ZERO, Vec3::ONE);
		if !self.line.is_empty() {
			let p = unit(c, self.line_range) * (self.line.len() - 1) as f32;
			c = Vec3::from_array(std::array::from_fn(|k| {
				let i = (p[k] as usize).min(self.line.len() - 2);
				let (a, b) = (self.line[i][k], self.line[i + 1][k]);
				a + (b - a) * (p[k] - i as f32)
			}));
		}
		if self.size == 0 {
			return c;
		}
		cube(&self.cube, self.size, unit(c, self.range))
	}
	/// As text again.
	pub fn text(&self) -> String {
		use std::fmt::Write;
		let mut s = format!("TITLE \"{}\"\n", self.title.replace('"', "'"));
		let both = !self.line.is_empty() && self.size > 0;
		let r = |r: (Vec3, Vec3), w: &str| if both { format!("{w}_INPUT_RANGE {} {}\n", r.0.x, r.1.x) } else if r != (Vec3::ZERO, Vec3::ONE) { format!("DOMAIN_MIN {} {} {}\nDOMAIN_MAX {} {} {}\n", r.0.x, r.0.y, r.0.z, r.1.x, r.1.y, r.1.z) } else { String::new() };
		if !self.line.is_empty() {
			let _ = write!(s, "LUT_1D_SIZE {}\n{}", self.line.len(), r(self.line_range, "LUT_1D"));
		}
		if self.size > 0 {
			let _ = write!(s, "LUT_3D_SIZE {}\n{}", self.size, r(self.range, "LUT_3D"));
		}
		for v in self.line.iter().chain(&self.cube) {
			let _ = writeln!(s, "{:.6} {:.6} {:.6}", v.x, v.y, v.z);
		}
		s
	}
}
/// Look a colour (0 to 1) up in a cube of `n` points a side.
pub fn cube(t: &[Vec3], n: usize, c: Vec3) -> Vec3 {
	let p = c * (n - 1) as f32;
	let i = [0, 1, 2].map(|k| (p[k] as usize).min(n - 2));
	let f = Vec3::new(p.x - i[0] as f32, p.y - i[1] as f32, p.z - i[2] as f32);
	let v = |x: usize, y: usize, z: usize| t[i[0] + x + (i[1] + y) * n + (i[2] + z) * n * n];
	let (a, b) = (v(0, 0, 0), v(1, 1, 1));
	let (r, g, h) = (f.x, f.y, f.z);
	if r >= g {
		if g >= h {
			a * (1.0 - r) + v(1, 0, 0) * (r - g) + v(1, 1, 0) * (g - h) + b * h
		} else if r >= h {
			a * (1.0 - r) + v(1, 0, 0) * (r - h) + v(1, 0, 1) * (h - g) + b * g
		} else {
			a * (1.0 - h) + v(0, 0, 1) * (h - r) + v(1, 0, 1) * (r - g) + b * g
		}
	} else if h >= g {
		a * (1.0 - h) + v(0, 0, 1) * (h - g) + v(0, 1, 1) * (g - r) + b * r
	} else if h >= r {
		a * (1.0 - g) + v(0, 1, 0) * (g - h) + v(0, 1, 1) * (h - r) + b * r
	} else {
		a * (1.0 - g) + v(0, 1, 0) * (g - r) + v(1, 1, 0) * (r - h) + b * h
	}
}
/// A table from a file, read once and again when the file changes.
pub fn load(path: &Path) -> Result<Arc<Lut>> {
	type Read = Mutex<FxHashMap<PathBuf, (Option<SystemTime>, Arc<Lut>)>>;
	static READ: LazyLock<Read> = LazyLock::new(Default::default);
	let at = std::fs::metadata(path).with_context(|| format!("no file {}", path.display()))?.modified().ok();
	if let Some((t, l)) = READ.lock().get(path)
		&& *t == at
	{
		return Ok(l.clone());
	}
	let bytes = std::fs::read(path)?;
	let l = Arc::new(Lut::parse(&String::from_utf8_lossy(&bytes)).with_context(|| path.display().to_string())?);
	READ.lock().insert(path.into(), (at, l.clone()));
	Ok(l)
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn cubes() {
		let n = 5;
		let mut l = Lut { title: "Warm".into(), size: n, range: (Vec3::ZERO, Vec3::ONE), line_range: (Vec3::ZERO, Vec3::ONE), ..Default::default() };
		for b in 0..n {
			for g in 0..n {
				for r in 0..n {
					l.cube.push(Vec3::new(r as f32, g as f32, b as f32) / (n - 1) as f32 * Vec3::new(1.0, 0.9, 0.5));
				}
			}
		}
		let back = Lut::parse(&l.text()).unwrap();
		assert_eq!((back.size, &back.title[..]), (5, "Warm"));
		// linear tables are followed exactly, wherever one asks
		for i in 0..500 {
			let c = Vec3::new((i * 37 % 101) as f32, (i * 53 % 103) as f32, (i * 71 % 107) as f32) / 107.0;
			assert!((back.at(c) - c * Vec3::new(1.0, 0.9, 0.5)).abs().max_element() < 1e-5);
		}
		assert_eq!(back.at(Vec3::splat(7.0)), Vec3::new(1.0, 0.9, 0.5));
		// a curve in front of the cube
		let t = "LUT_1D_SIZE 2\nLUT_1D_INPUT_RANGE 0 2\nLUT_3D_SIZE 2\n0 0 0\n1 1 1\n0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n1 1 1\n";
		assert!((Lut::parse(t).unwrap().at(Vec3::new(1.0, 0.5, 2.0)) - Vec3::new(0.5, 0.25, 1.0)).length() < 1e-6);
		assert!(Lut::parse("LUT_3D_SIZE 3\n0 0 0\n").unwrap_err().to_string().contains("27 rows"));
		assert!(Lut::parse("hello").is_err());
	}
}
