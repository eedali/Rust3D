//! What a simulation shows at one frame: named columns of numbers. All kinds share it, so memory, disk and the time
//! line need to know only one thing.
use anyhow::{Context, Result, bail};
use bytemuck::Pod;
use glam::{Vec3, Vec4};
use std::path::Path;

#[derive(Clone, Debug, PartialEq)]
pub enum Col {
	F(Vec<f32>),
	V(Vec<Vec3>),
	Q(Vec<Vec4>),
	U(Vec<u32>),
	/// half floats
	H(Vec<u16>),
	B(Vec<u8>),
}
impl Col {
	fn raw(&self) -> &[u8] {
		match self {
			Col::F(v) => bytemuck::cast_slice(v),
			Col::V(v) => bytemuck::cast_slice(v),
			Col::Q(v) => bytemuck::cast_slice(v),
			Col::U(v) => bytemuck::cast_slice(v),
			Col::H(v) => bytemuck::cast_slice(v),
			Col::B(v) => v,
		}
	}
	fn tag(&self) -> u8 {
		match self {
			Col::F(_) => 0,
			Col::V(_) => 1,
			Col::Q(_) => 2,
			Col::U(_) => 3,
			Col::H(_) => 4,
			Col::B(_) => 5,
		}
	}
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Frame {
	pub cols: Vec<(String, Col)>,
}
const EMPTY: &[Vec3] = &[];
impl Frame {
	pub fn with(mut self, name: &str, c: Col) -> Self {
		self.cols.push((name.into(), c));
		self
	}
	pub fn col(&self, name: &str) -> Option<&Col> {
		self.cols.iter().find(|c| c.0 == name).map(|c| &c.1)
	}
	pub fn f(&self, name: &str) -> &[f32] {
		match self.col(name) {
			Some(Col::F(v)) => v,
			_ => &[],
		}
	}
	pub fn v(&self, name: &str) -> &[Vec3] {
		match self.col(name) {
			Some(Col::V(v)) => v,
			_ => EMPTY,
		}
	}
	pub fn q(&self, name: &str) -> &[Vec4] {
		match self.col(name) {
			Some(Col::Q(v)) => v,
			_ => &[],
		}
	}
	pub fn u(&self, name: &str) -> &[u32] {
		match self.col(name) {
			Some(Col::U(v)) => v,
			_ => &[],
		}
	}
	pub fn h(&self, name: &str) -> &[u16] {
		match self.col(name) {
			Some(Col::H(v)) => v,
			_ => &[],
		}
	}
	pub fn b(&self, name: &str) -> &[u8] {
		match self.col(name) {
			Some(Col::B(v)) => v,
			_ => &[],
		}
	}
	pub fn bytes(&self) -> usize {
		self.cols.iter().map(|c| c.1.raw().len() + 64).sum::<usize>() + 64
	}

	pub fn pack(&self) -> Result<Vec<u8>> {
		let mut out = MAGIC.to_vec();
		let mut z = zstd::stream::Encoder::new(&mut out, 3)?;
		use std::io::Write;
		z.write_all(&(self.cols.len() as u32).to_le_bytes())?;
		for (n, c) in &self.cols {
			let raw = c.raw();
			z.write_all(&(n.len() as u32).to_le_bytes())?;
			z.write_all(n.as_bytes())?;
			z.write_all(&[c.tag()])?;
			z.write_all(&(raw.len() as u64).to_le_bytes())?;
			z.write_all(raw)?;
		}
		z.finish()?;
		Ok(out)
	}
	pub fn unpack(b: &[u8]) -> Result<Frame> {
		let Some(b) = b.strip_prefix(MAGIC) else { bail!("this is not a simulation file") };
		let b = zstd::stream::decode_all(b)?;
		let mut at = 0usize;
		let mut take = |n: usize| {
			let s = b.get(at..at.checked_add(n)?)?;
			at += n;
			Some(s)
		};
		let short = "the simulation file is cut off";
		let n = u32::from_le_bytes(take(4).context(short)?.try_into()?);
		let mut f = Frame::default();
		for _ in 0..n {
			let l = u32::from_le_bytes(take(4).context(short)?.try_into()?) as usize;
			let name = String::from_utf8_lossy(take(l).context(short)?).into_owned();
			let tag = take(1).context(short)?[0];
			let l = u64::from_le_bytes(take(8).context(short)?.try_into()?) as usize;
			let raw = take(l).context(short)?;
			let c = match tag {
				0 => Col::F(typed(raw)),
				1 => Col::V(typed(raw)),
				2 => Col::Q(typed(raw)),
				3 => Col::U(typed(raw)),
				4 => Col::H(typed(raw)),
				_ => Col::B(raw.to_vec()),
			};
			f.cols.push((name, c));
		}
		Ok(f)
	}
	/// Written beside the target and moved over it: a stopped bake leaves no half frame.
	pub fn save(&self, p: &Path) -> Result<()> {
		let tmp = p.with_extension("part");
		std::fs::write(&tmp, self.pack()?).with_context(|| format!("cannot write {}", tmp.display()))?;
		std::fs::rename(&tmp, p).with_context(|| format!("cannot write {}", p.display()))
	}
	pub fn load(p: &Path) -> Result<Frame> {
		Frame::unpack(&std::fs::read(p).with_context(|| format!("cannot read {}", p.display()))?).with_context(|| p.display().to_string())
	}
}
const MAGIC: &[u8] = b"R3DSIM1\0";
fn typed<T: Pod>(raw: &[u8]) -> Vec<T> {
	let n = raw.len() / size_of::<T>();
	let mut v = vec![T::zeroed(); n];
	bytemuck::cast_slice_mut::<T, u8>(&mut v).copy_from_slice(&raw[..n * size_of::<T>()]);
	v
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn frames_survive_packing() {
		let f = Frame::default().with("pos", Col::V(vec![Vec3::X, Vec3::Y])).with("id", Col::U(vec![7, 9, 11])).with("d", Col::H(vec![1])).with("e", Col::B(vec![])).with("r", Col::Q(vec![Vec4::W])).with("s", Col::F(vec![0.1]));
		let b = f.pack().unwrap();
		assert_eq!(Frame::unpack(&b).unwrap(), f);
		assert!(Frame::unpack(&b[..20]).is_err() && Frame::unpack(b"nothing").is_err());
	}
}
