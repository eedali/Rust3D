//! `.usdz`: a zip archive whose files are stored as they are, each at a multiple of 64 bytes.
use anyhow::{Context, Result, ensure};

fn u16_at(b: &[u8], i: usize) -> Result<usize> {
	Ok(u16::from_le_bytes(b.get(i..i + 2).context("the archive ends early")?.try_into()?) as usize)
}
fn u32_at(b: &[u8], i: usize) -> Result<usize> {
	Ok(u32::from_le_bytes(b.get(i..i + 4).context("the archive ends early")?.try_into()?) as usize)
}
/// Names and contents, in the order of the archive.
pub fn parse(b: &[u8]) -> Result<Vec<(String, Vec<u8>)>> {
	// the list of files stands at the end, behind it only a comment
	let low = b.len().saturating_sub(65557);
	let end = (low..b.len().saturating_sub(21)).rev().find(|i| b[*i..].starts_with(b"PK\x05\x06")).context("this is not a zip archive")?;
	let (n, mut i) = (u16_at(b, end + 10)?, u32_at(b, end + 16)?);
	let mut o = Vec::with_capacity(n);
	for _ in 0..n {
		ensure!(b.get(i..i + 4) == Some(b"PK\x01\x02"), "the list of the archive is broken");
		let (how, small, size) = (u16_at(b, i + 10)?, u32_at(b, i + 20)?, u32_at(b, i + 24)?);
		let (l, extra, note, at) = (u16_at(b, i + 28)?, u16_at(b, i + 30)?, u16_at(b, i + 32)?, u32_at(b, i + 42)?);
		let name = String::from_utf8_lossy(b.get(i + 46..i + 46 + l).context("the archive ends early")?).replace('\\', "/");
		i += 46 + l + extra + note;
		let from = at + 30 + u16_at(b, at + 26)? + u16_at(b, at + 28)?;
		let d = b.get(from..from + small).with_context(|| format!("'{name}' of the archive ends early"))?;
		let d = match how {
			0 => d.to_vec(),
			8 => {
				use std::io::Read;
				let mut v = Vec::with_capacity(size.min(small.saturating_mul(1100)));
				flate2::read::DeflateDecoder::new(d).take(size as u64 + 1).read_to_end(&mut v).with_context(|| format!("'{name}' of the archive is broken"))?;
				v
			}
			k => anyhow::bail!("'{name}' of the archive is packed in a way that is not read ({k})"),
		};
		if !name.ends_with('/') {
			o.push((name, d));
		}
	}
	Ok(o)
}
pub fn print(files: &[(String, Vec<u8>)]) -> Result<Vec<u8>> {
	let mut o: Vec<u8> = Vec::new();
	let mut list: Vec<u8> = Vec::new();
	for (name, d) in files {
		ensure!(d.len() < u32::MAX as usize && o.len() + d.len() < u32::MAX as usize, "a usdz package cannot be larger than 4 GB");
		let at = o.len();
		let mut crc = flate2::Crc::new();
		crc.update(d);
		// a filler field moves the contents to the next multiple of 64
		let bare = at + 30 + name.len();
		let fill = (bare + 4).next_multiple_of(64) - bare;
		let mut head: Vec<u8> = Vec::new();
		[20u16, 0, 0, 0, 0x21].iter().for_each(|v| head.extend(v.to_le_bytes()));
		[crc.sum(), d.len() as u32, d.len() as u32].iter().for_each(|v| head.extend(v.to_le_bytes()));
		head.extend((name.len() as u16).to_le_bytes());
		o.extend(b"PK\x03\x04");
		o.extend(&head);
		o.extend((fill as u16).to_le_bytes());
		o.extend(name.as_bytes());
		o.extend(0x1986u16.to_le_bytes());
		o.extend((fill as u16 - 4).to_le_bytes());
		o.resize(o.len() + fill - 4, 0);
		o.extend(d);
		list.extend(b"PK\x01\x02");
		list.extend(20u16.to_le_bytes());
		list.extend(&head);
		list.extend([0u8; 12]);
		list.extend((at as u32).to_le_bytes());
		list.extend(name.as_bytes());
	}
	let at = o.len() as u32;
	let n = files.len() as u16;
	let size = list.len() as u32;
	o.extend(list);
	o.extend(b"PK\x05\x06");
	[0u16, 0, n, n].iter().for_each(|v| o.extend(v.to_le_bytes()));
	[size, at].iter().for_each(|v| o.extend(v.to_le_bytes()));
	o.extend([0u8; 2]);
	Ok(o)
}
