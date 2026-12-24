//! Opens a file with everything it refers to and works out what every prim says in the end:
//! sublayers, references, payloads, inherited classes, specialized prims and chosen variants.
use super::{Edit, Layer, Prim, Prop, Ref, Spec, V, bin, find, pack, text};
use anyhow::{Context, Result, ensure};
use rustc_hash::{FxHashMap, FxHashSet};
use std::path::Path;
use std::sync::Arc;

type Archive = Arc<FxHashMap<String, Vec<u8>>>;
/// Files on disk and inside archives, which are named `archive.usdz[inside.usdc]`.
#[derive(Default)]
pub struct Files {
	archives: FxHashMap<String, Archive>,
}
fn split(key: &str) -> Option<(&str, &str)> {
	key.strip_suffix(']')?.split_once('[')
}
/// "a/b/../c" without the detour.
fn tidy(p: &str) -> String {
	let mut o: Vec<&str> = Vec::new();
	for s in p.split('/') {
		match s {
			"." => {}
			".." if o.last().is_some_and(|l| !l.is_empty() && *l != "..") => drop(o.pop()),
			s => o.push(s),
		}
	}
	o.join("/")
}
impl Files {
	fn archive(&mut self, p: &str) -> Result<Archive> {
		if let Some(a) = self.archives.get(p) {
			return Ok(a.clone());
		}
		let b = std::fs::read(p).with_context(|| format!("cannot read '{p}'"))?;
		let a: Archive = Arc::new(pack::parse(&b)?.into_iter().collect());
		self.archives.insert(p.into(), a.clone());
		Ok(a)
	}
	pub fn read(&mut self, key: &str) -> Result<Vec<u8>> {
		match split(key) {
			Some((a, inside)) => self.archive(a)?.get(inside).cloned().with_context(|| format!("'{inside}' is not in the archive")),
			None => std::fs::read(key).with_context(|| format!("cannot read '{key}'")),
		}
	}
	/// The full name of a file that is named in another one.
	fn beside(of: &str, name: &str) -> String {
		let name = name.replace('\\', "/");
		let name = name.as_str();
		if name.is_empty() || name.contains("://") || name.starts_with('/') || name.as_bytes().get(1) == Some(&b':') {
			return name.into();
		}
		let folder = |p: &str| p.rfind('/').map_or(String::new(), |i| p[..=i].to_string());
		match split(of) {
			Some((a, inside)) => format!("{a}[{}]", tidy(&format!("{}{name}", folder(inside)))),
			None => tidy(&format!("{}{name}", folder(of))),
		}
	}
}

/// A layer with its sublayers in it.
struct Stack {
	name: String,
	layer: Layer,
	rate: f64,
}
pub struct Stage {
	/// flat: no references left
	pub layer: Layer,
	pub files: Files,
	pub notes: Vec<String>,
	stacks: FxHashMap<String, Arc<Stack>>,
	count: usize,
}
const MOST: usize = 4_000_000;

impl Stage {
	pub fn flat(layer: Layer, notes: Vec<String>) -> Stage {
		Stage { layer, files: Files::default(), notes, stacks: Default::default(), count: 0 }
	}
}
pub fn open(path: &Path) -> Result<Stage> {
	let mut s = Stage { layer: Layer::default(), files: Files::default(), notes: vec![], stacks: Default::default(), count: 0 };
	let key = path.to_string_lossy().replace('\\', "/");
	// deep trees need a deep stack
	std::thread::scope(|t| {
		let s = &mut s;
		std::thread::Builder::new().stack_size(256 << 20).spawn_scoped(t, move || s.compose(&key)).expect("a thread").join().unwrap_or_else(|_| Err(anyhow::anyhow!("the file could not be read")))
	})?;
	Ok(s)
}
impl Stage {
	fn compose(&mut self, key: &str) -> Result<()> {
		let root = self.stack(key, 0)?;
		self.layer.meta = root.layer.meta.clone();
		for p in &root.layer.prims {
			if p.spec == Spec::Class {
				continue;
			}
			let r = self.resolve(&root, &format!("/{}", p.name), p.clone(), &[], 0)?;
			self.layer.prims.push(r);
		}
		Ok(())
	}
	/// Reads one file and puts its sublayers under it.
	fn stack(&mut self, key: &str, depth: usize) -> Result<Arc<Stack>> {
		if let Some(s) = self.stacks.get(key) {
			return Ok(s.clone());
		}
		ensure!(depth < 64, "'{key}' refers to itself");
		let b = self.files.read(key)?;
		if b.starts_with(b"PK") {
			// the first file of a package is the scene
			let first = pack::parse(&b)?.into_iter().next().context("the package is empty")?.0;
			let s = self.stack(&format!("{key}[{first}]"), depth + 1)?;
			self.stacks.insert(key.into(), s.clone());
			return Ok(s);
		}
		let mut l = if b.starts_with(bin::MAGIC) { bin::parse(&b) } else { text::parse(&b) }.with_context(|| format!("'{key}'"))?;
		drop(b);
		let full = |p: &mut String| *p = Files::beside(key, p);
		l.meta.iter_mut().for_each(|m| m.1.files(&full));
		l.prims.iter_mut().for_each(|p| settle(p, "", &full));
		let own = rate(&l);
		let subs = l.meta.iter().position(|m| m.0 == "subLayers").map(|i| l.meta.remove(i).1);
		if let Some(V::Edit(Edit { items, .. })) = subs {
			for i in items {
				let r = match i {
					V::Ref(r) => r,
					V::Asset(file) | V::Word(file) => Ref { file, path: String::new(), offset: 0.0, scale: 1.0 },
					_ => continue,
				};
				let s = match self.stack(&r.file, depth + 1) {
					Ok(s) => s,
					Err(e) => {
						self.notes.push(format!("{e:#}"));
						continue;
					}
				};
				let mut prims = s.layer.prims.clone();
				let scale = r.scale * own / s.rate;
				prims.iter_mut().for_each(|p| shift(p, r.offset, scale));
				under(&mut l.prims, prims);
				for (k, v) in &s.layer.meta {
					if l.get(k).is_none() && k != "documentation" && k != "comment" {
						l.meta.push((k.clone(), v.clone()));
					}
				}
			}
		}
		let rate = rate(&l);
		let s = Arc::new(Stack { name: key.into(), layer: l, rate });
		self.stacks.insert(key.into(), s.clone());
		Ok(s)
	}
	/// `p` stands at `path` in the layers of `s`; `strong` are the opinions of those who refer to it.
	fn resolve(&mut self, s: &Arc<Stack>, path: &str, mut p: Prim, strong: &[&Prim], depth: usize) -> Result<Prim> {
		ensure!(depth < 400, "'{path}' of '{}' is nested too deep; it may refer to itself", s.name);
		self.count += 1;
		ensure!(self.count < MOST, "the scene has more than {MOST} parts");
		// ---- variants stand in the same layer
		let mut done: FxHashSet<String> = FxHashSet::default();
		while let Some(i) = p.variants.iter().position(|v| !done.contains(&v.0)) {
			let (set, list) = p.variants.swap_remove(i);
			let pick = strong.iter().copied().chain([&p]).find_map(|x| match x.meta("variantSelection") {
				Some(V::Dict(d)) => find(d, &set).and_then(V::word).map(String::from),
				_ => None,
			});
			done.insert(set);
			if let Some(mut v) = pick.and_then(|n| list.into_iter().find(|v| v.name == n)) {
				(v.name, v.spec) = (p.name.clone(), Spec::Over);
				blend(&mut p, v);
			}
		}
		p.variants.clear();
		// ---- what it refers to, strongest first
		let mut arcs: Vec<(Arc<Stack>, String, f64, f64)> = Vec::new();
		for k in ["inheritPaths", "references", "payload", "specializes"] {
			let Some(i) = p.meta.iter().position(|m| m.0 == k) else { continue };
			let V::Edit(e) = p.meta.remove(i).1 else { continue };
			for v in e.items {
				match v {
					V::Path(to) => arcs.push((s.clone(), to, 0.0, 1.0)),
					V::Ref(r) => {
						let t = if r.file.is_empty() {
							s.clone()
						} else {
							match self.stack(&r.file, 0) {
								Ok(t) => t,
								Err(e) => {
									let n = format!("{e:#}");
									if !self.notes.contains(&n) {
										self.notes.push(n);
									}
									continue;
								}
							}
						};
						let to = if r.path.is_empty() {
							match t.layer.get("defaultPrim").and_then(V::word).map(String::from).or_else(|| t.layer.prims.first().map(|p| p.name.clone())) {
								Some(n) => format!("/{}", n.trim_start_matches('/')),
								None => continue,
							}
						} else {
							r.path
						};
						let scale = r.scale * s.rate / t.rate;
						arcs.push((t, to, r.offset, scale));
					}
					_ => {}
				}
			}
		}
		let mut weak = Vec::new();
		if !arcs.is_empty() {
			let mut over: Vec<&Prim> = strong.to_vec();
			over.push(&p);
			for (t, to, offset, scale) in arcs {
				let Some(raw) = t.layer.prim(&to).cloned() else {
					let n = format!("'{path}' refers to '{to}', which is not in '{}'", t.name);
					if !self.notes.contains(&n) {
						self.notes.push(n);
					}
					continue;
				};
				let mut r = self.resolve(&t, &to, raw, &over, depth + 8)?;
				if to != path {
					rename(&mut r, &to, path);
				}
				shift(&mut r, offset, scale);
				weak.push(r);
			}
		}
		// ---- children
		for k in std::mem::take(&mut p.kids) {
			let over: Vec<&Prim> = strong.iter().filter_map(|x| x.kids.iter().find(|c| c.name == k.name)).collect();
			let at = format!("{path}/{}", k.name);
			let k = self.resolve(s, &at, k, &over, depth + 1)?;
			p.kids.push(k);
		}
		let spec = p.spec;
		for w in weak {
			// a prim that only inherits from a class is not a class itself
			let w = Prim { spec: if w.spec == Spec::Class { Spec::Over } else { w.spec }, ..w };
			blend(&mut p, w);
		}
		if spec == Spec::Class {
			p.spec = spec;
		}
		Ok(p)
	}
}
fn rate(l: &Layer) -> f64 {
	["timeCodesPerSecond", "framesPerSecond"].iter().find_map(|k| l.get(k)?.num()).filter(|v| *v > 0.0).unwrap_or(24.0)
}
/// Paths and file names of a fresh layer become whole.
fn settle(p: &mut Prim, up: &str, full: &dyn Fn(&mut String)) {
	let path = format!("{up}/{}", p.name);
	let whole = |to: &mut String| {
		if !to.is_empty() && !to.starts_with('/') {
			let mut base = path.as_str();
			let mut rest = to.as_str();
			while let Some(r) = rest.strip_prefix("..") {
				base = base.rfind('/').map_or("", |i| &base[..i]);
				rest = r.trim_start_matches('/');
			}
			*to = if rest.is_empty() { base.to_string() } else if rest.starts_with('.') { format!("{base}{rest}") } else { format!("{base}/{rest}") };
		}
	};
	for m in p.meta.iter_mut().chain(p.props.iter_mut().flat_map(|a| a.meta.iter_mut())) {
		m.1.files(full);
		m.1.paths(&whole);
	}
	for a in &mut p.props {
		a.value.iter_mut().chain(a.samples.iter_mut().map(|s| &mut s.1)).for_each(|v| v.files(full));
		if a.ty == "asset[]" {
			for v in a.value.iter_mut() {
				if let V::Words(l) = v {
					Arc::make_mut(l).iter_mut().for_each(full);
				}
			}
		}
		a.targets.iter_mut().for_each(|t| t.paths(&whole));
	}
	p.kids.iter_mut().for_each(|k| settle(k, &path, full));
	p.variants.iter_mut().flat_map(|v| v.1.iter_mut()).for_each(|v| {
		// what a variant says is said at the prim itself
		let own = std::mem::replace(&mut v.name, p.name.clone());
		settle(v, up, full);
		v.name = own;
	});
}
/// Paths below `from` move along to `to`.
fn rename(p: &mut Prim, from: &str, to: &str) {
	let f = |x: &mut String| {
		if let Some(r) = x.strip_prefix(from).filter(|r| r.is_empty() || r.starts_with(['/', '.'])) {
			*x = format!("{to}{r}");
		}
	};
	fn walk(p: &mut Prim, f: &dyn Fn(&mut String)) {
		p.props.iter_mut().filter_map(|a| a.targets.as_mut()).for_each(|t| t.paths(f));
		p.meta.iter_mut().for_each(|m| m.1.paths(f));
		p.kids.iter_mut().for_each(|k| walk(k, f));
	}
	walk(p, &f);
}
fn shift(p: &mut Prim, offset: f64, scale: f64) {
	if (offset, scale) == (0.0, 1.0) {
		return;
	}
	p.props.iter_mut().flat_map(|a| a.samples.iter_mut()).for_each(|s| s.0 = s.0 * scale + offset);
	p.kids.iter_mut().chain(p.variants.iter_mut().flat_map(|v| v.1.iter_mut())).for_each(|k| shift(k, offset, scale));
}
/// Lays `weak` under a list of prims.
fn under(l: &mut Vec<Prim>, weak: Vec<Prim>) {
	let at: FxHashMap<String, usize> = l.iter().enumerate().map(|(i, p)| (p.name.clone(), i)).collect();
	for w in weak {
		match at.get(&w.name) {
			Some(i) => blend(&mut l[*i], w),
			None => l.push(w),
		}
	}
}
fn blend(p: &mut Prim, w: Prim) {
	if p.kind.is_empty() {
		p.kind = w.kind;
	}
	if p.spec == Spec::Over {
		p.spec = w.spec;
	}
	for (k, v) in w.meta {
		match p.meta.iter_mut().find(|m| m.0 == k) {
			Some(m) => m.1 = std::mem::replace(&mut m.1, V::None).over(v),
			None => p.meta.push((k, v)),
		}
	}
	for a in w.props {
		match p.props.iter_mut().find(|b| b.name == a.name) {
			Some(b) => lay(b, a),
			None => p.props.push(a),
		}
	}
	for (set, l) in w.variants {
		match p.variants.iter_mut().find(|v| v.0 == set) {
			Some(v) => under(&mut v.1, l),
			None => p.variants.push((set, l)),
		}
	}
	under(&mut p.kids, w.kids);
}
fn lay(b: &mut Prop, a: Prop) {
	if b.ty.is_empty() {
		b.ty = a.ty;
	}
	b.uniform |= a.uniform;
	b.custom &= a.custom;
	if b.value.is_none() && b.samples.is_empty() {
		(b.value, b.samples) = (a.value, a.samples);
	}
	b.targets = match (b.targets.take(), a.targets) {
		(Some(x), Some(y)) => Some(x.over(y)),
		(x, y) => x.or(y),
	};
	for (k, v) in a.meta {
		if b.meta(&k).is_none() {
			b.meta.push((k, v));
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	fn stage(files: &[(&str, &str)]) -> Stage {
		let mut s = Stage { layer: Layer::default(), files: Files::default(), notes: vec![], stacks: Default::default(), count: 0 };
		s.files.archives.insert("t.usdz".into(), Arc::new(files.iter().map(|(n, t)| (n.to_string(), t.as_bytes().to_vec())).collect()));
		s.compose(&format!("t.usdz[{}]", files[0].0)).unwrap();
		s
	}
	#[test]
	fn everything_that_refers() {
		let s = stage(&[
			("a.usda", r##"#usda 1.0
(
    defaultPrim = "World"
    subLayers = [@sub/under.usda@ (offset = 10)]
    timeCodesPerSecond = 24
)
class "_Red" { color3f[] primvars:displayColor = [(1, 0, 0)] }
def Xform "World" {
    def "Car" (
        prepend references = @sub/car.usda@</Car>
        variants = { string paint = "blue" }
    ) {
        over "Wheel" (inherits = </_Red>) { double radius = 3 }
    }
    def "Twin" (prepend references = </World/Car>) {}
}
"##),
			("sub/under.usda", r#"#usda 1.0
(timeCodesPerSecond = 12)
over "World" {
    double x.timeSamples = { 0: 1, 12: 2 }
    def Sphere "Ball" { double radius = 2 }
}
"#),
			("sub/car.usda", r#"#usda 1.0
def Xform "Car" (variants = { string paint = "red" } prepend variantSets = "paint") {
    def Cylinder "Wheel" { double radius = 1  double height = 4  rel twin = </Car/Body>  asset file = @tex/a.png@ }
    def Cube "Body" (payload = @more.usda@) {}
    variantSet "paint" = {
        "red" { over "Body" { double size = 1 } }
        "blue" { over "Body" { double size = 7 } def Cube "Extra" {} }
    }
}
"#),
			("sub/more.usda", "#usda 1.0\n(defaultPrim = \"Top\")\ndef \"Top\" { double size = 5  def Cube \"Deep\" { rel up = <..> } }\n"),
		]);
		assert!(s.notes.is_empty(), "{:?}", s.notes);
		let p = |n: &str| s.layer.prim(n).unwrap_or_else(|| panic!("{n} is missing in {:#?}", s.layer));
		let w = p("/World/Car/Wheel");
		assert_eq!((w.kind.as_str(), w.spec), ("Cylinder", Spec::Def));
		assert_eq!((w.num("radius"), w.num("height")), (Some(3.0), Some(4.0)));
		assert_eq!(w.targets("twin"), ["/World/Car/Body"]);
		assert_eq!(w.word("file"), Some("t.usdz[sub/tex/a.png]"));
		assert_eq!(w.value("primvars:displayColor").unwrap().floats().unwrap()[..], [1.0, 0.0, 0.0]);
		assert_eq!(p("/World/Car/Body").num("size"), Some(7.0), "the variant is stronger than the payload");
		assert_eq!(p("/World/Car/Body/Deep").targets("up"), ["/World/Car/Body"]);
		assert_eq!(p("/World/Twin/Extra").kind, "Cube");
		assert_eq!(p("/World/Twin/Wheel").targets("twin"), ["/World/Twin/Body"]);
		assert_eq!(p("/World/Ball").num("radius"), Some(2.0));
		assert_eq!(p("/World").prop("x").unwrap().samples.iter().map(|s| s.0).collect::<Vec<_>>(), [10.0, 34.0], "times follow the rates of the layers");
		assert!(s.layer.prim("/_Red").is_none());
	}
	#[test]
	fn a_circle_is_refused() {
		let mut s = Stage { layer: Layer::default(), files: Files::default(), notes: vec![], stacks: Default::default(), count: 0 };
		s.files.archives.insert("t.usdz".into(), Arc::new([("a.usda".to_string(), b"#usda 1.0\ndef \"A\" (references = </A>) {}\n".to_vec())].into_iter().collect()));
		assert!(format!("{:#}", s.compose("t.usdz[a.usda]").unwrap_err()).contains("refer to itself"));
	}
	#[test]
	fn names() {
		assert_eq!(Files::beside("C:/x/y.usda", "../t/a.png"), "C:/t/a.png");
		assert_eq!(Files::beside("a.usdz[in/b.usda]", "./c.png"), "a.usdz[in/c.png]");
		assert_eq!(Files::beside("/x/y.usda", "C:\\a.png"), "C:/a.png");
	}
}
