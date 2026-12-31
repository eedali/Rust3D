//! Puts kernels together from their pieces: only what a scene really uses is compiled, so simple scenes get fast kernels.
use anyhow::{Result, bail};
use parking_lot::Mutex;
use r3d_gpu::Gpu;
use r3d_gpu::wgpu::*;
use r3d_nodes::shader::{self, Program, uses};
use rustc_hash::FxHashMap;
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

/// Names that `#if` lines ask for, and the constants of the kernel.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Defines(pub BTreeMap<String, u32>);
impl Defines {
	pub fn set(&mut self, n: &str, v: impl Into<u32>) -> &mut Self {
		self.0.insert(n.into(), v.into());
		self
	}
	pub fn get(&self, n: &str) -> u32 {
		self.0.get(n).copied().unwrap_or(0)
	}
	fn test(&self, e: &str) -> bool {
		e.split("||").any(|a| {
			a.split("&&").all(|t| {
				let t = t.trim();
				match t.strip_prefix('!') {
					Some(t) => self.get(t.trim()) == 0,
					None => self.get(t) != 0,
				}
			})
		})
	}
}

/// `#if A || B`, `#if A && !B`, `#else`, `#endif`, one per line; `#ray <RayDesc arguments>` starts query `q` at the present moment.
pub fn preprocess(src: &str, d: &Defines) -> Result<String> {
	let mut out = String::with_capacity(src.len());
	let mut stack: Vec<(bool, bool)> = Vec::new();
	for l in src.lines() {
		let t = l.trim();
		if let Some(e) = t.strip_prefix("#if ") {
			let on = stack.last().is_none_or(|s| s.0);
			let v = d.test(e);
			stack.push((on && v, on && !v));
		} else if t == "#else" {
			match stack.last_mut() {
				Some(s) => s.0 = s.1,
				None => bail!("#else without #if"),
			}
		} else if t == "#endif" {
			if stack.pop().is_none() {
				bail!("#endif without #if");
			}
		} else if let Some(desc) = t.strip_prefix("#ray ").filter(|_| stack.last().is_none_or(|s| s.0)) {
			// the shader compiler only takes fixed places in an array of ray tracing structures
			let n = d.get("BATCH").max(1);
			if d.get("ONE_TLAS") != 0 {
				out.push_str(&format!("rayQueryInitialize(&q, tlas, RayDesc({desc}));\n"));
			} else if n == 1 {
				out.push_str(&format!("rayQueryInitialize(&q, tlas[0], RayDesc({desc}));\n"));
			} else {
				let cases: String = (1..n).map(|i| format!("case {i}u: {{ rayQueryInitialize(&q, tlas[{i}], RayDesc({desc})); }} ")).collect();
				out.push_str(&format!("switch (cur) {{ {cases}default: {{ rayQueryInitialize(&q, tlas[0], RayDesc({desc})); }} }}\n"));
			}
		} else if stack.last().is_none_or(|s| s.0) {
			out.push_str(l);
			out.push('\n');
		}
	}
	if !stack.is_empty() {
		bail!("#if without #endif");
	}
	Ok(out)
}

/// For measurements: take kernel files from this folder instead of the built-in ones.
pub static OTHER: Mutex<Option<std::path::PathBuf>> = Mutex::new(None);
pub fn text(name: &str, own: &str) -> String {
	OTHER.lock().as_ref().and_then(|d| std::fs::read_to_string(d.join(name)).ok()).unwrap_or_else(|| own.to_string())
}

/// What a program describes.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Role {
	Surface,
	Volume,
	World,
	Light,
}
/// Programs of a scene; equal code is shared, and each material points at its own parameters.
#[derive(Default)]
pub struct Programs {
	/// keep every surface whole, for calling them one by one
	pub apart: bool,
	code: Vec<(Role, String)>,
	/// what the AOV Output nodes of each hand out
	aov: Vec<String>,
	index: FxHashMap<String, u32>,
	libs: BTreeSet<String>,
	pub uses: u32,
}
impl Programs {
	pub fn add(&mut self, role: Role, p: &Program) -> u32 {
		const LOBES: u32 = uses::DIFFUSE | uses::METAL | uses::DIELECTRIC | uses::GLASS | uses::COAT | uses::SHEEN | uses::SSS | uses::EMIT | uses::ALPHA;
		self.uses |= if role == Role::Surface { p.uses } else { p.uses & !LOBES };
		self.libs.extend(p.libs.iter().cloned());
		let key = p.code.clone() + &p.aov;
		if let Some(i) = self.index.get(&key) {
			return *i;
		}
		let i = self.code.len() as u32;
		self.code.push((role, p.code.clone()));
		self.aov.push(p.aov.clone());
		self.index.insert(key, i);
		i
	}
	pub fn defines(&self, d: &mut Defines) {
		let u = self.uses;
		let has = |f: u32| (u & f != 0) as u32;
		d.set("LAYERS", has(uses::DIFFUSE | uses::DIELECTRIC | uses::COAT | uses::SHEEN | uses::SSS));
		for (n, f) in [("GLASS", uses::GLASS), ("COAT", uses::COAT), ("SHEEN", uses::SHEEN), ("SSS", uses::SSS), ("EMIT", uses::EMIT), ("ALPHA", uses::ALPHA), ("EXTRA", uses::EXTRA), ("HAIR", uses::HAIR), ("ROUGH", uses::ROUGH), ("SSS_G", uses::SSS_G), ("AO", uses::AO), ("PATH", uses::PATH)] {
			d.set(n, has(f));
		}
		// named only when they are there: the text of a kernel without them stays the same to the letter
		for (n, f) in [("GLASS_PLUS", uses::GLASS_PLUS), ("FACETS", uses::FACETS), ("PHASE", uses::PHASE), ("CLOTH", uses::CLOTH), ("PORTAL", uses::PORTAL), ("RAYCAST", uses::RAYCAST), ("FRESNEL", uses::FRESNEL)] {
			if has(f) != 0 {
				d.set(n, 1u32);
			}
		}
	}
	/// Whole WGSL text of a kernel: `parts` between the shared code and the materials.
	pub fn source(&self, d: &Defines, parts: &[&str]) -> Result<String> {
		let mut s = String::from(if d.get("SOFT") == 0 { "enable wgpu_ray_query;\nenable wgpu_binding_array;\n" } else { "enable wgpu_binding_array;\n" });
		for (n, v) in &d.0 {
			s.push_str(&format!("const {n} = {v}u;\n"));
		}
		s.push_str(shader::SURF);
		s.push_str(&text("common.wgsl", include_str!("common.wgsl")));
		let cases = |r: Role, f: &str| -> String { self.code.iter().enumerate().filter(|(_, c)| c.0 == r).map(|(i, _)| format!("\t\tcase {i}u: {{ return {}; }}\n", f.replace("@@", &i.to_string()))).collect() };
		let world = self.code.iter().position(|c| c.0 == Role::World).map(|i| format!("\treturn world_{i}(d, kind, g.world_m);\n")).unwrap_or_default();
		let library = shader::library(self.libs.iter().cloned().chain(["mixh".to_string()]))?;
		// surfaces do their common work together, before they part
		let mut code: Vec<String> = self.code.iter().enumerate().map(|(i, (_, c))| c.replace("@@", &i.to_string())).collect();
		let own: Vec<(usize, String)> = self.code.iter().enumerate().filter(|(_, c)| c.0 == Role::Surface && !self.apart).map(|(i, _)| (i, code[i].clone())).collect();
		let (declare, before, less) = crate::fuse::fuse(&library, &own);
		for ((i, _), c) in own.iter().zip(less) {
			code[*i] = c;
		}
		s.push_str(&declare);
		let aov = |i: &usize| d.get("AOV") > 0 && !self.aov[*i].is_empty();
		let aovs: String = (0..code.len()).filter(aov).map(|i| format!("\t\tcase {i}u: {{ return aov_{i}(s, m, id); }}\n")).collect();
		for p in parts {
			let p = p.replace("//STAGES\n", &before).replace("//PROGRAMS\n", &cases(Role::Surface, "mat_@@(s, m)")).replace("//VOLUMES\n", &cases(Role::Volume, "vol_@@(s, m)")).replace("//LIGHTS\n", &cases(Role::Light, "light_@@(s, m)")).replace("//WORLD\n", &world).replace("//AOVS\n", &aovs);
			s.push_str(&p);
		}
		s.push_str(&library);
		// the last piece may end in a comment
		s.push('\n');
		for c in &code {
			s.push_str(c);
		}
		for i in (0..code.len()).filter(aov) {
			s.push_str(&self.aov[i].replace("@@", &i.to_string()));
		}
		// measurements: pieces to replace, `old` and `new` each ended by a line of ===
		for (n, w) in text("swap", "").split("\n===\n").collect::<Vec<_>>().as_chunks::<2>().0.iter().enumerate() {
			if !s.contains(w[0]) {
				bail!("piece {n} to replace is not there: {}", w[0]);
			}
			s = s.replace(w[0], w[1]);
		}
		preprocess(&s, d)
	}
}

/// Compiled kernels by their text.
#[derive(Default)]
pub struct KernelCache(Mutex<FxHashMap<u64, Arc<ComputePipeline>>>);
impl KernelCache {
	/// The one of a card: every view and every render uses the same kernels, and each takes seconds to compile.
	pub fn of(gpu: &Gpu) -> Arc<KernelCache> {
		static ALL: Mutex<Vec<(u64, Arc<KernelCache>)>> = Mutex::new(Vec::new());
		let mut l = ALL.lock();
		if let Some(c) = l.iter().find(|c| c.0 == gpu.id) {
			return c.1.clone();
		}
		l.push((gpu.id, Arc::default()));
		l.last().unwrap().1.clone()
	}
	pub fn get(&self, gpu: &Gpu, label: &str, src: &str, entry: &str, layouts: &[&BindGroupLayout]) -> Result<Arc<ComputePipeline>> {
		let mut h = rustc_hash::FxHasher::default();
		(src, entry, layouts.len()).hash(&mut h);
		let k = h.finish();
		if let Some(p) = self.0.lock().get(&k) {
			return Ok(p.clone());
		}
		let t = std::time::Instant::now();
		let m = gpu.shader(label, src)?;
		let p = Arc::new(gpu.compute(label, &m, entry, layouts)?);
		log::info!("{label}: compiled in {:.0} ms", t.elapsed().as_secs_f64() * 1e3);
		let mut c = self.0.lock();
		if c.len() > 64 {
			c.clear();
		}
		c.insert(k, p.clone());
		Ok(p)
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn conditions() {
		let mut d = Defines::default();
		d.set("A", 1u32).set("B", 0u32);
		let s = "#if A && !B\nyes\n#if B\nno\n#else\nalso\n#endif\n#else\nno\n#endif\n#if B || C\nno\n#endif\nend\n";
		assert_eq!(preprocess(s, &d).unwrap(), "yes\nalso\nend\n");
		assert!(preprocess("#if A\n", &d).is_err());
	}
}
