//! Pictures beside the picture: depth, place, movement, numbers of things, coverage by name (cryptomatte) and light taken
//! apart. They come from rays of their own, so a plain render pays nothing for them.
use crate::tracer::Layers;
use anyhow::{Result, bail};
use glam::{Mat4, Vec3};
use r3d_core::{CameraKind, Document, Id, Lens, Material, Object};
use r3d_eval::{EvalScene, Evaluator, Instance, Moment, Options};
use r3d_geom::TriMesh;
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use std::sync::Arc;

/// One extra picture: values of all channels pixel by pixel, top row first.
#[derive(Clone, Debug)]
pub struct Pass {
	pub name: String,
	pub channels: Vec<&'static str>,
	pub data: Vec<f32>,
	/// names behind the numbers of a cryptomatte
	pub names: Option<Arc<Names>>,
}
#[derive(Clone, Debug)]
pub struct Names {
	/// `CryptoObject` and the like
	pub layer: String,
	pub list: Vec<(String, u32)>,
}

/// Words that may stand in `scene/render/passes`.
pub const LIST: &[(&str, &str)] = &[
	("albedo", "Colour of the surface without light"),
	("normal", "Direction of the surface, world space"),
	("depth", "Distance along the direction of view"),
	("mist", "0 near to 1 far, by the mist settings of the world"),
	("position", "Place in the world"),
	("uv", "Texture coordinates"),
	("motion", "Pixels back to where a point was in the frame before, and from the next frame to here"),
	("object_index", "Pass index of the object"),
	("material_index", "Pass index of the material"),
	("ao", "Share of open sky above the surface"),
	("diffuse", "Diffuse light: direct, indirect, colour"),
	("glossy", "Reflected light: direct, indirect, colour"),
	("transmission", "Light through glass: direct, indirect, colour"),
	("volume", "Light from smoke and fog: direct, indirect"),
	("emission", "Light of glowing surfaces"),
	("environment", "Light of the world seen directly"),
	("shadow_catcher", "Shadows and reflected light on shadow catchers: multiply what is behind them by it"),
	("cryptomatte", "Masks by name of object, material and asset"),
];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Wish {
	pub list: Vec<String>,
	/// words per pixel on the card
	pub words: u32,
	/// where the owners start; 0: not wanted
	pub crypto: u32,
	/// where the shares of light start; 0: not wanted
	pub split: u32,
	/// light on shadow catchers: three words without and three with the things around; 0: not wanted
	pub catch: u32,
	/// light by the group of its source, `group:Name`: names, and where they start with three words each
	pub groups: Vec<String>,
	pub groups_at: u32,
	/// what materials give out (AOV Output nodes): name, and whether it is a number; three words each from `aov_at` on
	pub aov: Vec<(String, bool)>,
	pub aov_at: u32,
	/// where the four words stand that say which corner of what is seen; 0: not wanted
	pub moves: u32,
}
/// diffuse, glossy, transmission, volume as direct and indirect; emission, environment; colours of the first three
pub const SHARES: u32 = 13;
impl Wish {
	/// `depth`: the place is needed even when no file asks for it.
	pub fn new(list: &[String], depth: bool) -> Result<Option<Wish>> {
		let mut l: Vec<String> = Vec::new();
		let mut groups: Vec<String> = Vec::new();
		let mut aov: Vec<(String, bool)> = Vec::new();
		// these names may have blanks and capitals
		for w in list.iter().filter_map(|w| w.trim().strip_prefix("aov:")) {
			let a = w.strip_suffix(":float").map_or((w.to_string(), false), |w| (w.to_string(), true));
			if !a.0.is_empty() && !aov.contains(&a) {
				aov.push(a);
			}
		}
		for w in list.iter().filter_map(|w| w.trim().strip_prefix("group:")).filter(|w| !w.is_empty()) {
			if !groups.iter().any(|g| g == w) {
				groups.push(w.to_string());
			}
		}
		for w in list.iter().filter(|w| !["aov:", "group:"].iter().any(|p| w.trim().starts_with(p))).flat_map(|w| w.split([' ', ','])).map(|w| w.trim().to_lowercase()).filter(|w| !w.is_empty()) {
			if !LIST.iter().any(|k| k.0 == w) {
				bail!("unknown pass '{w}'; there are {}, `aov:Name` and `group:Name`", LIST.iter().map(|k| k.0).collect::<Vec<_>>().join(", "));
			}
			if !l.contains(&w) {
				l.push(w);
			}
		}
		let has = |k: &[&str]| l.iter().any(|w| k.contains(&w.as_str()));
		let (crypto, split) = (has(&["cryptomatte"]), has(&["diffuse", "glossy", "transmission", "volume", "emission", "environment"]));
		if !depth && aov.is_empty() && groups.is_empty() && l.iter().all(|w| w == "albedo" || w == "normal") {
			return Ok(None);
		}
		let mut w = Wish { list: l, words: 9, ..Default::default() };
		if crypto {
			w.crypto = w.words;
			w.words += 32;
		}
		if split {
			w.split = w.words;
			w.words += SHARES * 3;
		}
		if w.has("shadow_catcher") {
			w.catch = w.words;
			w.words += 6;
		}
		if !groups.is_empty() {
			w.groups_at = w.words;
			w.words += groups.len() as u32 * 3;
			w.groups = groups;
		}
		if !aov.is_empty() {
			w.aov_at = w.words;
			w.words += aov.len() as u32 * 3;
			w.aov = aov;
		}
		if w.has("motion") {
			w.moves = w.words;
			w.words += 4;
		}
		Ok(Some(w))
	}
	/// Lines of the kernel that collect what materials give out.
	pub fn looks(&self) -> String {
		self.aov.iter().enumerate().map(|(i, (n, f))| { let at = self.aov_at + i as u32 * 3; format!("\t\t\t{{ let v = aov(&s, {}u) * w * a; aux_add(o + {at}u, v.x); aux_add(o + {}u, v.y); aux_add(o + {}u, v.z); }}\n", r3d_nodes::shader::aov_key(n, *f), at + 1, at + 2) }).collect()
	}
	/// Does following the paths fill words as well?
	pub fn on_the_way(&self) -> bool {
		self.split > 0 || self.groups_at > 0 || self.catch > 0
	}
	/// Number of a light group, counted from 1; 0: nobody asked for it.
	pub fn group(&self, name: &str) -> u32 {
		self.groups.iter().position(|g| g == name).map_or(0, |i| i as u32 + 1)
	}
	pub fn has(&self, n: &str) -> bool {
		self.list.iter().any(|w| w == n)
	}
}

/// What is needed to read the numbers from the card, kept until they arrive.
pub struct Facts {
	pub wish: Wish,
	/// samples behind the sums: rays of the lens, paths
	pub rays: u32,
	pub paths: u32,
	lens: Lens,
	/// lens a frame earlier and later
	near: [Lens; 2],
	/// what is in the picture, by number
	objects: FxHashMap<u32, Id<Object>>,
	materials: FxHashMap<u32, Id<Material>>,
	/// what every record of the kernel is now, a frame before and a frame later; empty when nothing moves
	moves: Vec<Move>,
	doc: Document,
	size: (u32, u32),
	origin: (u32, u32),
}
struct Move {
	now: (Mat4, Arc<TriMesh>),
	/// corners stay away when they are the same as now
	near: [Option<(Mat4, Option<Arc<TriMesh>>)>; 2],
}
/// The scene a frame before or after.
pub struct Near<'a> {
	pub moment: &'a Moment,
	/// evaluated anew, when more than whole objects moves
	pub scene: Option<EvalScene>,
}
impl Move {
	fn new(i: &Instance, s: &EvalScene, around: &[Near], known: &[FxHashMap<(Id<Object>, Id<Object>, u64), usize>], eval: &Evaluator, o: &Options) -> Move {
		let near = std::array::from_fn(|k| {
			let (n, known) = (around.get(k)?, known.get(k)?);
			let whole = n.moment.world.matrix(i.root) * s.world.matrix(i.root).inverse() * i.matrix;
			let fits = |m: &Arc<TriMesh>| !Arc::ptr_eq(m, &i.mesh) && m.verts() == i.mesh.verts() && m.indices.len() == i.mesh.indices.len();
			if eval.flies(i) {
				return Some((whole, eval.mesh_in_motion(i, n.moment, o).filter(fits)));
			}
			Some(match n.scene.as_ref().zip(known.get(&i.who())).map(|(s, j)| &s.instances[*j]) {
				Some(j) => (j.matrix, Some(j.mesh.clone()).filter(fits)),
				None => (whole, None),
			})
		});
		Move { now: (i.matrix, i.mesh.clone()), near }
	}
	/// Where the place `p` on triangle `t` is on the other side `k`.
	fn go(&self, k: usize, p: Vec3, t: usize, b: [f32; 2]) -> Vec3 {
		let Some((m, mesh)) = &self.near[k] else { return p };
		let own = self.now.0.inverse().transform_point3(p);
		let at = |m: &TriMesh| m.indices.get(t).map(|i| { let q = i.map(|v| m.positions[v as usize]); q[0] * (1.0 - b[0] - b[1]) + q[1] * b[0] + q[2] * b[1] });
		let step = mesh.as_ref().and_then(|x| Some(at(x)? - at(&self.now.1)?)).unwrap_or_default();
		m.transform_point3(own + step)
	}
}
impl Facts {
	/// `things`: which instance of the scene every record of the kernel is; `around`: a frame before and after, or nothing
	#[allow(clippy::too_many_arguments)]
	pub fn new(wish: Wish, s: &EvalScene, lens: Lens, around: &[Near], (things, eval, o): (&[u32], &Evaluator, &Options), size: (u32, u32), origin: (u32, u32)) -> Facts {
		let objects: FxHashMap<u32, Id<Object>> = s.instances.iter().map(|i| (i.object.idx, i.object)).collect();
		let materials = s.instances.iter().flat_map(|i| i.materials.iter().flatten()).map(|m| (m.idx, *m)).collect();
		let mut near = [lens; 2];
		if let [a, b] = around {
			near = [a.moment.camera.unwrap_or(lens), b.moment.camera.unwrap_or(lens)];
		}
		let known: Vec<FxHashMap<_, usize>> = around.iter().map(|n| n.scene.iter().flat_map(|s| s.instances.iter().enumerate().map(|(k, i)| (i.who(), k))).collect()).collect();
		let moves = if around.is_empty() { Vec::new() } else { things.par_iter().map(|t| Move::new(&s.instances[*t as usize], s, around, &known, eval, o)).collect() };
		Facts { wish, rays: 0, paths: 0, lens, near, objects, materials, moves, doc: s.doc.clone(), size, origin }
	}
	/// Pixel of a point, y down; None behind the lens.
	fn pixel(&self, l: &Lens, p: Vec3) -> Option<(f32, f32)> {
		let (w, h) = (self.size.0 as f32, self.size.1 as f32);
		let c = l.projection(w / h) * l.view() * p.extend(1.0);
		(c.w > 1e-9).then(|| ((c.x / c.w * 0.5 + 0.5) * w, (0.5 - c.y / c.w * 0.5) * h))
	}

	/// Distance along the view (or from the eye for round pictures) out of the words of the card; infinite where nothing is.
	pub fn depth(&self, aux: &[u32]) -> Vec<f32> {
		let (eye, ahead, round) = (self.lens.position(), self.lens.forward(), self.lens.kind == CameraKind::Panoramic);
		aux.par_chunks_exact(self.wish.words as usize).map(|a| if a[3] == 0 { f32::INFINITY } else if round { (place(a) - eye).length() } else { (place(a) - eye).dot(ahead) }).collect()
	}
	/// The pictures that were asked for.
	pub fn passes(&self, aux: &[u32], l: &Layers) -> Vec<Pass> {
		let n = self.wish.words as usize;
		let px = || aux.par_chunks_exact(n);
		let mut out = Vec::new();
		let mut put = |name: &str, channels: &[&'static str], data: Vec<f32>| out.push(Pass { name: name.into(), channels: channels.to_vec(), data, names: None });
		const XYZ: [&str; 3] = ["X", "Y", "Z"];
		const RGB: [&str; 3] = ["R", "G", "B"];
		let rays = 1.0 / self.rays.max(1) as f32;
		let paths = 1.0 / self.paths.max(1) as f32;
		let sum = |at: u32| -> Vec<f32> {
			let at = at as usize;
			px().flat_map_iter(|a| a[at..at + 3].iter().map(|v| f32::from_bits(*v) * paths)).collect()
		};
		let share = |i: u32| sum(self.wish.split + i * 3);
		for w in &self.wish.list {
			match w.as_str() {
				"albedo" => put("Albedo", &RGB, l.albedo.clone()),
				"normal" => put("Normal", &XYZ, l.normal.clone()),
				"depth" => put("Depth", &["Z"], self.depth(aux).into_iter().map(|d| d.min(1e10)).collect()),
				"mist" => put("Mist", &["Z"], px().map(|a| f32::from_bits(a[7]) * rays).collect()),
				"ao" => put("AO", &RGB, px().flat_map_iter(|a| [f32::from_bits(a[8]) * rays; 3]).collect()),
				"position" => put("Position", &XYZ, px().flat_map_iter(|a| place(a).to_array()).collect()),
				"uv" => put("UV", &["U", "V", "A"], px().flat_map_iter(|a| [f32::from_bits(a[5]), f32::from_bits(a[6]), (a[3] != 0) as u32 as f32]).collect()),
				"object_index" => put("Object Index", &["X"], px().map(|a| self.object(a[3]).map_or(0.0, |o| o.pass_index as f32)).collect()),
				"material_index" => put("Material Index", &["X"], px().map(|a| self.material(a[4]).map_or(0.0, |m| m.pass_index as f32)).collect()),
				"motion" => {
					let w = l.width as u32;
					let v = px().enumerate().flat_map_iter(|(i, a)| {
						let at = ((i as u32 % w + self.origin.0) as f32 + 0.5, (i as u32 / w + self.origin.1) as f32 + 0.5);
						let mut o = [0.0; 4];
						if a[3] != 0 {
							let p = place(a);
							let own = &a[self.wish.moves as usize..][..4];
							let m = self.moves.get(own[0].wrapping_sub(1) as usize);
							for k in 0..2 {
								if let Some(q) = self.pixel(&self.near[k], m.map_or(p, |m| m.go(k, p, own[1] as usize, [f32::from_bits(own[2]), f32::from_bits(own[3])]))) {
									// up is positive, and both ways point back in time, as in other programs
									let s = if k == 0 { 1.0 } else { -1.0 };
									(o[k * 2], o[k * 2 + 1]) = (s * (q.0 - at.0), s * (at.1 - q.1));
								}
							}
						}
						o
					});
					put("Vector", &["X", "Y", "Z", "W"], v.collect())
				}
				"shadow_catcher" => {
					let (open, shade) = (sum(self.wish.catch), sum(self.wish.catch + 3));
					put("Shadow Catcher", &RGB, shade.iter().zip(&open).map(|(s, o)| if *o > 0.0 { s / o } else { 1.0 }).collect());
				}
				"emission" => put("Emission", &RGB, share(8)),
				"environment" => put("Environment", &RGB, share(9)),
				"volume" => {
					put("Volume Direct", &RGB, share(6));
					put("Volume Indirect", &RGB, share(7));
				}
				"diffuse" | "glossy" | "transmission" => {
					let (k, name) = [("diffuse", "Diffuse"), ("glossy", "Glossy"), ("transmission", "Transmission")].iter().enumerate().find(|x| x.1.0 == w).map(|x| (x.0 as u32, x.1.1)).unwrap();
					let color = share(10 + k);
					for (i, n) in [(0, "Direct"), (1, "Indirect")] {
						let mut v = share(k * 2 + i);
						v.par_iter_mut().zip(&color).for_each(|(v, c)| *v = if *c > 1e-5 { *v / c } else { 0.0 });
						put(&format!("{name} {n}"), &RGB, v);
					}
					put(&format!("{name} Color"), &RGB, color);
				}
				_ => {}
			}
		}
		for (i, n) in self.wish.groups.iter().enumerate() {
			put(&format!("Combined_{n}"), &RGB, sum(self.wish.groups_at + i as u32 * 3));
		}
		for (i, (n, float)) in self.wish.aov.iter().enumerate() {
			let at = self.wish.aov_at as usize + i * 3;
			let c = if *float { 1 } else { 3 };
			let data = px().flat_map_iter(|a| a[at..at + c].iter().map(|v| f32::from_bits(*v) * rays)).collect();
			out.push(Pass { name: n.clone(), channels: if *float { vec!["X"] } else { RGB.to_vec() }, data, names: None });
		}
		if self.wish.crypto > 0 {
			self.crypto(aux, &mut out);
		}
		out
	}
	/// By the numbers the card keeps, which are one higher: 0 is nothing.
	fn object(&self, n: u32) -> Option<&Object> {
		self.objects.get(&n.wrapping_sub(1)).and_then(|o| self.doc.objects.get(*o))
	}
	fn material(&self, n: u32) -> Option<&Material> {
		self.materials.get(&n.wrapping_sub(1)).and_then(|m| self.doc.materials.get(*m))
	}
	/// Cryptomatte 1.2 (Friedman and Jones 2015): ids are hashes of names, six ranks in three pictures each.
	fn crypto(&self, aux: &[u32], out: &mut Vec<Pass>) {
		let at = self.wish.crypto as usize;
		let k = 1.0 / self.rays.max(1) as f32;
		let name = |o: Id<Object>| self.doc.objects.get(o).map(|o| o.name.clone()).unwrap_or_default();
		let top = |mut o: Id<Object>| {
			while let Some(p) = self.doc.objects.get(o).map(|o| o.parent).filter(|p| self.doc.objects.get(*p).is_some()) {
				o = p;
			}
			o
		};
		let objects: Vec<(u32, String)> = self.objects.iter().map(|(k, o)| (k + 1, name(*o))).collect();
		let assets: Vec<(u32, String)> = self.objects.iter().map(|(k, o)| (k + 1, name(top(*o)))).collect();
		let materials: Vec<(u32, String)> = self.materials.iter().map(|(k, m)| (k + 1, self.doc.materials.get(*m).map(|m| m.name.clone()).unwrap_or_default())).chain([(0, "None".to_string())]).collect();
		for (layer, first, who) in [("CryptoObject", at, objects), ("CryptoMaterial", at + 16, materials), ("CryptoAsset", at, assets)] {
			let of: FxHashMap<u32, u32> = who.iter().map(|(k, n)| (*k, hash(n))).collect();
			let mut list: Vec<(String, u32)> = who.into_iter().map(|(_, n)| { let h = hash(&n); (n, h) }).collect();
			list.sort();
			list.dedup();
			let ranks: Vec<[(f32, f32); 6]> = aux
				.par_chunks_exact(self.wish.words as usize)
				.map(|a| {
					let mut v: Vec<(u32, f32)> = Vec::with_capacity(8);
					for e in a[first..first + 16].as_chunks::<2>().0.iter().take_while(|e| e[1] != 0) {
						let (h, w) = (of.get(&e[0]).copied().unwrap_or(0), f32::from_bits(e[1]) * k);
						match v.iter_mut().find(|x| x.0 == h) {
							Some(x) => x.1 += w,
							None => v.push((h, w)),
						}
					}
					v.sort_by(|a, b| b.1.total_cmp(&a.1));
					std::array::from_fn(|i| v.get(i).map_or((0.0, 0.0), |x| (f32::from_bits(x.0), x.1)))
				})
				.collect();
			let names = Arc::new(Names { layer: layer.into(), list });
			for i in 0..3 {
				let data = ranks.par_iter().flat_map_iter(|r| [r[i * 2].0, r[i * 2].1, r[i * 2 + 1].0, r[i * 2 + 1].1]).collect();
				out.push(Pass { name: format!("{layer}{i:02}"), channels: vec!["R", "G", "B", "A"], data, names: Some(names.clone()) });
			}
		}
	}
}
fn place(a: &[u32]) -> Vec3 {
	Vec3::new(f32::from_bits(a[0]), f32::from_bits(a[1]), f32::from_bits(a[2]))
}

/// MurmurHash3 (32 bits, seed 0) of a name, bent so that it is an ordinary float: what a cryptomatte calls a thing.
pub fn hash(name: &str) -> u32 {
	let mut h = murmur(name.as_bytes());
	let e = h >> 23 & 255;
	if e == 0 || e == 255 {
		h ^= 1 << 23;
	}
	h
}
pub fn murmur(b: &[u8]) -> u32 {
	let (c1, c2) = (0xcc9e_2d51u32, 0x1b87_3593u32);
	let mix = |k: u32| k.wrapping_mul(c1).rotate_left(15).wrapping_mul(c2);
	let mut h = 0u32;
	let (words, r) = b.as_chunks::<4>();
	for w in words {
		h = (h ^ mix(u32::from_le_bytes(*w))).rotate_left(13).wrapping_mul(5).wrapping_add(0xe654_6b64);
	}
	if !r.is_empty() {
		h ^= mix(r.iter().rev().fold(0, |k, x| k << 8 | *x as u32));
	}
	h ^= b.len() as u32;
	h = (h ^ h >> 16).wrapping_mul(0x85eb_ca6b);
	h = (h ^ h >> 13).wrapping_mul(0xc2b2_ae35);
	h ^ h >> 16
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn names_become_numbers() {
		// reference values of MurmurHash3_x86_32 with seed 0
		assert_eq!(murmur(b""), 0);
		assert_eq!(murmur(b"hello"), 0x248b_fa47);
		assert_eq!(murmur(b"hello, world"), 0x149b_bb7f);
		assert_eq!(murmur(b"The quick brown fox jumps over the lazy dog"), 0x2e4f_f723);
		for n in ["Cube", "Suzanne", "a", "Leather.001"] {
			assert!(f32::from_bits(hash(n)).is_normal());
		}
	}
	#[test]
	fn wishes() {
		assert!(Wish::new(&["normal".into()], false).unwrap().is_none());
		assert_eq!(Wish::new(&[], true).unwrap().unwrap().words, 9);
		let w = Wish::new(&["Depth, cryptomatte".into(), "glossy".into()], false).unwrap().unwrap();
		assert_eq!((w.crypto, w.split, w.words), (9, 41, 80));
		assert!(Wish::new(&["nonsense".into()], false).is_err());
		let w = Wish::new(&["group:Key Light".into(), "group:Sky".into(), "group:Sky".into()], false).unwrap().unwrap();
		assert_eq!((w.group("Sky"), w.group("Fill"), w.groups_at, w.words), (2, 0, 9, 15));
	}
}
