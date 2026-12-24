//! Options of the command line.
use anyhow::{Context, Result, bail};
use r3d_core::Document;

/// Options after the fixed arguments.
pub struct Args {
	pub fixed: Vec<String>,
	opts: Vec<(String, Option<String>)>,
}
impl Args {
	/// `flags` are options without a value.
	pub fn new(a: &[String], flags: &[&str]) -> Args {
		let (mut fixed, mut opts) = (Vec::new(), Vec::new());
		let mut i = 0;
		while i < a.len() {
			match a[i].strip_prefix("--") {
				Some(k) if flags.contains(&k) => opts.push((k.to_string(), None)),
				Some(k) => {
					opts.push((k.to_string(), a.get(i + 1).cloned()));
					i += 1;
				}
				None => fixed.push(a[i].clone()),
			}
			i += 1;
		}
		Args { fixed, opts }
	}
	/// A mistyped option must not start an hour of rendering.
	pub fn only(&self, known: &[&str]) -> Result<()> {
		match self.opts.iter().find(|o| !known.contains(&o.0.as_str())) {
			Some(o) => bail!("no option --{}; there are {}", o.0, known.iter().map(|k| format!("--{k}")).collect::<Vec<_>>().join(" ")),
			None => Ok(()),
		}
	}
	pub fn has(&self, k: &str) -> bool {
		self.opts.iter().any(|o| o.0 == k)
	}
	pub fn get(&self, k: &str) -> Option<&str> {
		self.opts.iter().rev().find(|o| o.0 == k).and_then(|o| o.1.as_deref())
	}
	pub fn all(&self, k: &str) -> impl Iterator<Item = &str> {
		self.opts.iter().filter(move |o| o.0 == k).filter_map(|o| o.1.as_deref())
	}
	/// Apply every `--set path=value`.
	pub fn set(&self, d: &mut Document) -> Result<()> {
		for s in self.all("set") {
			let (p, v) = s.split_once('=').with_context(|| format!("--set {s}: write it as path=value"))?;
			let v = serde_json::from_str(v).unwrap_or_else(|_| v.into());
			d.set_json(p, &v).map_err(|e| anyhow::anyhow!("--set {s}: {e}"))?;
		}
		Ok(())
	}
	pub fn number<T: std::str::FromStr>(&self, k: &str) -> Result<Option<T>> {
		self.get(k).map(|v| v.parse().map_err(|_| anyhow::anyhow!("--{k} {v}: not a number"))).transpose()
	}
	pub fn size(&self) -> Result<Option<(u32, u32)>> {
		self.get("size").map(|v| v.split_once('x').and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?))).with_context(|| format!("--size {v}: write it as 1920x1080"))).transpose()
	}
}
