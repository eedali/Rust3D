//! Things that hold other things: bundles, lists and closures.
use super::attributes::{item_list, item_sockets};
use super::*;
use r3d_core::Value;
use r3d_nodes::field::{Closure, Col, Input, Nothing, Space, items, partner};
use rustc_hash::FxHashMap;
use std::any::Any;

/// Values under names; a name with slashes reaches into bundles inside.
#[derive(Clone, Default)]
pub struct Bundle(pub Vec<(String, Val)>);
impl Bundle {
	pub fn of(v: &Val) -> Option<Arc<Bundle>> {
		if let Val::Ext(x) = v { x.clone().downcast().ok() } else { None }
	}
	pub fn get(&self, path: &str) -> Option<Val> {
		if let Some(v) = self.0.iter().find(|i| i.0 == path) {
			return Some(v.1.clone());
		}
		let (a, b) = path.split_once('/')?;
		Bundle::of(&self.0.iter().find(|i| i.0 == a)?.1)?.get(b)
	}
	/// With a value at a path, or without the one that is there.
	pub fn with(&self, path: &str, v: Option<Val>) -> Bundle {
		let mut b = self.clone();
		let (name, v) = match path.split_once('/') {
			Some((a, rest)) => {
				let old = b.0.iter().find(|i| i.0 == a).and_then(|i| Bundle::of(&i.1));
				if old.is_none() && v.is_none() {
					return b;
				}
				(a, Some(Val::Ext(Arc::new(old.unwrap_or_default().with(rest, v)))))
			}
			None => (path, v),
		};
		match (b.0.iter().position(|i| i.0 == name), v) {
			(Some(i), Some(v)) => b.0[i].1 = v,
			(None, Some(v)) => b.0.push((name.into(), v)),
			(Some(i), None) => drop(b.0.remove(i)),
			_ => {}
		}
		b
	}
	/// What a bundle says it is.
	pub fn kind(&self) -> Option<Arc<str>> {
		self.0.iter().find(|i| i.0 == "Type").and_then(|i| if let Val::Str(s) = &i.1 { Some(s.clone()) } else { None })
	}
	/// All items down to bundles that have a type; those without one are only folders.
	pub fn walk(&self, at: &str, f: &mut dyn FnMut(&str, &Val)) {
		for (name, v) in &self.0 {
			let path = if at.is_empty() { name.clone() } else { format!("{at}/{name}") };
			match Bundle::of(v).filter(|b| b.kind().is_none()) {
				Some(b) => b.walk(&path, f),
				None => f(&path, v),
			}
		}
	}
}
/// A list whose items are not numbers.
#[derive(Clone, Default)]
pub struct Things(pub Vec<Val>);
/// Numbers one after another. As a field it is the value with the number of the element.
pub struct List(pub Col);
struct ListInput(Arc<List>);
impl Input for ListInput {
	fn column(&self, at: &dyn Space) -> Arr {
		let (n, have) = (at.len(), self.0.0.len());
		Arr::Many(if n == have { self.0.0.clone() } else { self.0.0.gather(&(0..n as u32).map(|i| if (i as usize) < have { i } else { u32::MAX }).collect::<Vec<_>>()) })
	}
	fn key(&self) -> String {
		format!("list {:p}", Arc::as_ptr(&self.0))
	}
	fn thing(&self) -> Option<Arc<dyn Any + Send + Sync>> {
		Some(self.0.clone())
	}
}
pub fn list_field(c: Col) -> Field {
	Field::input(c.kind(), ListInput(Arc::new(List(c))))
}
fn things(v: Vec<Val>) -> Val {
	Val::Ext(Arc::new(Things(v)))
}
/// The items behind a link. A single value is no list and has none.
fn list_of(v: &Val) -> Vec<Val> {
	match v {
		Val::Field(_) => {
			let c = numbers(v);
			(0..c.as_ref().map_or(0, Col::len)).map(|i| Val::Field(Field::one(c.as_ref().unwrap().get(i)))).collect()
		}
		Val::Ext(x) => x.downcast_ref::<Things>().map(|l| l.0.clone()).unwrap_or_default(),
		_ => Vec::new(),
	}
}
/// A list of numbers as a column; what was worked out from several is as long as the longest.
fn numbers(v: &Val) -> Option<Col> {
	let Val::Field(f) = v else { return None };
	let n = f.things::<List>().iter().map(|l| l.0.len()).max()?;
	Some(evaluate(&Nothing(n), &[f]).pop().unwrap().col(n))
}
fn is_numbers(v: &Val) -> bool {
	matches!(v, Val::Field(_))
}
fn gathered(v: &Val, which: &[u32]) -> Val {
	match numbers(v) {
		Some(c) => list_field(c.gather(which)).into(),
		None => {
			let l = list_of(v);
			things(which.iter().map(|i| l[*i as usize].clone()).collect())
		}
	}
}

fn bundle(r: &mut Run, n: &Node, s: &str) -> Result<Arc<Bundle>> {
	Ok(Bundle::of(&r.input(n, s)?).unwrap_or_default())
}
fn put_bundle(r: &mut Run, n: &Node, b: Bundle) {
	r.out(n, "Bundle", Val::Ext(Arc::new(b)));
}
/// Is this value of the kind somebody asks for? Numbers of all kinds turn into each other.
fn as_asked(v: Val, k: K) -> Option<Val> {
	let ok = match &v {
		Val::Field(_) => Kind::of(k).is_some(),
		Val::Str(_) => matches!(k, K::String | K::Menu),
		Val::Ref(_) => matches!(k, K::Object | K::Collection | K::Material | K::Image | K::Font | K::Sound),
		Val::Ext(x) => match k {
			K::Geometry => x.is::<Geo>(),
			K::Bundle => x.is::<Bundle>(),
			K::Closure => x.is::<Closure>(),
			_ => x.is::<Things>(),
		},
		Val::None => true,
	};
	ok.then(|| super::utility::into_kind(v, k))
}
fn kind_name(v: &Val) -> &'static str {
	match v {
		Val::Field(f) => f.kind().name(),
		Val::Str(_) => "string",
		Val::Ref(r) => match r.kind {
			DataKind::Object => "object",
			DataKind::Collection => "collection",
			DataKind::Material => "material",
			DataKind::Image => "image",
			_ => "font",
		},
		Val::Ext(x) if x.is::<Geo>() => "geometry",
		Val::Ext(x) if x.is::<Bundle>() => "bundle",
		Val::Ext(x) if x.is::<Closure>() => "closure",
		_ => "",
	}
}
use r3d_core::DataKind;

/// Sockets from a list in the settings of the node, or of the end of a zone.
fn listed(_: &Document, t: &NodeTree, n: &Node) -> Sockets {
	let d = defs::def(DefKind::Node, &n.kind).unwrap();
	let get = |n: &Node, p: &str| {
		let d = defs::def(DefKind::Node, &n.kind).unwrap();
		if d.prop(p).is_some() { item_sockets(&d.get(&n.params, p)) } else { Vec::new() }
	};
	let (mut i, mut o) = (d.inputs.clone(), d.outputs.clone());
	match n.kind.as_str() {
		"closure_input" => o.extend(partner(t, n, "closure_output").map(|e| get(e, "inputs")).unwrap_or_default()),
		"closure_output" => i.extend(get(n, "outputs")),
		"separate_bundle" | "closure_to_list" => o.extend(get(n, "items")),
		"combine_bundle" => i.extend(get(n, "items")),
		"field_to_list" => {
			i.extend(get(n, "items"));
			o.extend(get(n, "items"));
		}
		_ => {
			i.extend(get(n, "inputs"));
			o.extend(get(n, "outputs"));
		}
	}
	Sockets { inputs: i, outputs: o }
}
fn regl(d: Def, f: Emit) {
	let id = d.id.clone();
	graph::register_dynamic(&id, listed);
	reg(d, f);
}
fn list_prop(name: &str, l: &[(&str, &str)]) -> PropDef {
	PropDef::new(name, item_list(l)).desc("Sockets: [[name, kind], ...]")
}
fn zone_prop() -> PropDef {
	PropDef::new("zone", "zone 1").desc("Both ends of a zone have the same name here")
}
fn any_types() -> PropDef {
	all_types()
}
fn asked(r: &mut Run, n: &Node) -> K {
	r.def(&n.kind).map(|d| data_type(&d, n)).unwrap_or_default()
}
fn string(name: &str) -> S {
	S::new(name, K::String, "")
}
fn names(v: Vec<String>) -> Val {
	things(v.into_iter().map(Val::from).collect())
}
/// Lengths of lists made by a person's number.
fn count(r: &mut Run, n: &Node) -> Result<usize> {
	limit(r.one::<i32>(n, "Count")? as f64, 1e8, "items")
}
fn run_closure(r: &mut Run, n: &Node, c: &Closure, round: u64, v: FxHashMap<String, Val>, want: &dyn Fn(&str) -> bool) -> Result<FxHashMap<String, Val>> {
	match r.call(c, round, v, want)? {
		Some(v) => Ok(v),
		None => {
			r.warn(n, "this closure was made in another modifier or frame and cannot run here");
			Ok(FxHashMap::default())
		}
	}
}

pub(super) fn init() {
	// ---- bundles
	regl(node("combine_bundle", "Combine Bundle", "bundle").desc("Many values on one link, each with a name").props([list_prop("items", &[("Item", "float")])]).outputs([S::plain("Bundle", K::Bundle)]), |r, n| {
		let l = items(&r.param(n, "items"));
		let mut b = Bundle::default();
		for (name, k) in l {
			let v = super::utility::into_kind(r.input(n, &name)?, k);
			b = b.with(&name, Some(v));
		}
		put_bundle(r, n, b);
		Ok(())
	});
	regl(node("separate_bundle", "Separate Bundle", "bundle").desc("Values of a bundle by their names").props([list_prop("items", &[("Item", "float")])]).inputs([S::plain("Bundle", K::Bundle)]), |r, n| {
		let b = bundle(r, n, "Bundle")?;
		for (name, k) in items(&r.param(n, "items")) {
			let v = b.get(&name).and_then(|v| as_asked(v, k));
			if v.is_none() && !b.0.is_empty() && r.used(n, &name) {
				r.warn(n, format!("the bundle has no {} '{name}'", k.name()));
			}
			r.out(n, &name, v.unwrap_or_else(|| r3d_nodes::field::val_from(&graph::start_value(k), k)));
		}
		Ok(())
	});
	let path = || string("Path").desc("Name of the item; a/b is b in the bundle a");
	reg(node("get_bundle_item", "Get Bundle Item", "bundle").props([any_types()]).inputs([S::plain("Bundle", K::Bundle), path(), S::bool("Remove", false)]).outputs([S::plain("Bundle", K::Bundle), any("Item"), S::plain("Exists", K::Bool)]), |r, n| {
		let (b, path, k) = (bundle(r, n, "Bundle")?, r.text(n, "Path")?, asked(r, n));
		let found = b.get(&path);
		let v = found.clone().and_then(|v| as_asked(v, k));
		if found.is_some() && v.is_none() {
			r.warn(n, format!("'{path}' is not a {}", k.name()));
		}
		r.out(n, "Exists", v.is_some());
		let b = if r.one::<bool>(n, "Remove")? && v.is_some() { Arc::new(b.with(&path, None)) } else { b };
		r.out(n, "Bundle", Val::Ext(b));
		r.out(n, "Item", v.unwrap_or_else(|| r3d_nodes::field::val_from(&graph::start_value(k), k)));
		Ok(())
	});
	reg(node("store_bundle_item", "Store Bundle Item", "bundle").props([any_types()]).inputs([S::plain("Bundle", K::Bundle), path(), any("Item")]).outputs([S::plain("Bundle", K::Bundle)]), |r, n| {
		let (b, path, k) = (bundle(r, n, "Bundle")?, r.text(n, "Path")?, asked(r, n));
		if path.is_empty() || path.split('/').any(str::is_empty) {
			r.warn(n, "the item needs a name");
			r.out(n, "Bundle", Val::Ext(b));
			return Ok(());
		}
		let v = super::utility::into_kind(r.input(n, "Item")?, k);
		put_bundle(r, n, b.with(&path, Some(v)));
		Ok(())
	});
	reg(node("join_bundle", "Join Bundle", "bundle").desc("Items of all bundles; of equal names the last one stays").inputs([S::plain("Bundle", K::Bundle).many()]).outputs([S::plain("Bundle", K::Bundle)]), |r, n| {
		let mut b = Bundle::default();
		for v in r.inputs(n, "Bundle")? {
			for (k, v) in Bundle::of(&v).iter().flat_map(|b| b.0.clone()) {
				b = b.with(&k, Some(v));
			}
		}
		put_bundle(r, n, b);
		Ok(())
	});
	reg(
		node("get_nested_bundle_paths", "Get Nested Bundle Paths", "bundle")
			.desc("Paths of the items of a bundle and of the bundles in it. Bundles with a text named Type are found, the others only searched")
			.props([
				PropDef::choice("mode", &["all", "bundle_type", "data_type"]),
				PropDef::choice("pattern", &["exact", "wildcard"]).show_if("mode=bundle_type"),
				PropDef { name: "of".into(), ..any_types() }.show_if("mode=data_type"),
			])
			.inputs([S::plain("Bundle", K::Bundle), string("Bundle Type").show_if("mode=bundle_type")])
			.outputs([S::plain("Paths", K::String)]),
		|r, n| {
			let b = bundle(r, n, "Bundle")?;
			let (mode, kind, wild, of) = (r.ps(n, "mode"), r.text(n, "Bundle Type")?, r.ps(n, "pattern") == "wildcard", r.ps(n, "of"));
			let mut out = Vec::new();
			b.walk("", &mut |p, v| {
				if match mode.as_str() {
					"all" => true,
					"data_type" => kind_name(v) == of,
					_ => Bundle::of(v).and_then(|b| b.kind()).is_some_and(|k| if wild { super::text::wild(&kind, &k) } else { k == kind }),
				} {
					out.push(p.to_string());
				}
			});
			r.out(n, "Paths", names(out));
			Ok(())
		},
	);
	reg(node("get_geometry_bundle", "Get Geometry Bundle", "bundle").desc("The bundle a geometry carries").inputs([geo_in("Geometry"), S::bool("Remove", false)]).outputs([geo_in("Geometry"), S::plain("Bundle", K::Bundle)]), |r, n| {
		let mut g = geo(r, n, "Geometry")?;
		let b = g.bundle.clone().unwrap_or_default();
		if r.one::<bool>(n, "Remove")? {
			g.bundle = None;
		}
		put(r, n, "Geometry", g);
		r.out(n, "Bundle", Val::Ext(b));
		Ok(())
	});
	reg(node("set_geometry_bundle", "Set Geometry Bundle", "bundle").desc("Let a geometry carry a bundle").inputs([geo_in("Geometry"), S::plain("Bundle", K::Bundle)]).outputs([geo_in("Geometry")]), |r, n| {
		let mut g = geo(r, n, "Geometry")?;
		let b = bundle(r, n, "Bundle")?;
		g.bundle = (!b.0.is_empty()).then_some(b);
		put(r, n, "Geometry", g);
		Ok(())
	});

	// ---- closures
	regl(node("closure_input", "Closure Input", "closure").desc("What a closure is given when it runs").props([zone_prop()]), |_, _| Err(anyhow!("a closure runs through Evaluate Closure")));
	regl(
		node("closure_output", "Closure Output", "closure")
			.desc("Nodes between Closure Input and this one as a thing that others can run")
			.props([zone_prop(), list_prop("inputs", &[]), list_prop("outputs", &[])])
			.outputs([S::plain("Closure", K::Closure)]),
		|r, n| {
			let c = r.closure(n);
			r.out(n, "Closure", Val::Ext(Arc::new(c)));
			Ok(())
		},
	);
	regl(node("evaluate_closure", "Evaluate Closure", "closure").desc("Run a closure with these values").props([list_prop("inputs", &[]), list_prop("outputs", &[])]).inputs([S::plain("Closure", K::Closure)]), |r, n| {
		let (i, o) = (items(&r.param(n, "inputs")), items(&r.param(n, "outputs")));
		let c = if let Val::Ext(c) = r.input(n, "Closure")? { c.downcast::<Closure>().ok() } else { None };
		let mut v = FxHashMap::default();
		for (name, k) in &i {
			v.insert(name.clone(), super::utility::into_kind(r.input(n, name)?, *k));
		}
		// without a closure values go on to the results of the same name
		let Some(c) = c else {
			for (name, k) in &o {
				if let Some(v) = v.remove(name).and_then(|v| as_asked(v, *k)) {
					r.out(n, name, v);
				}
			}
			return Ok(());
		};
		let want: Vec<String> = o.iter().filter(|o| r.used(n, &o.0)).map(|o| o.0.clone()).collect();
		let mut got = run_closure(r, n, &c, n.id as u64, v, &|s| want.iter().any(|w| w == s))?;
		for (name, k) in &o {
			let v = got.remove(name).and_then(|v| as_asked(v, *k));
			r.out(n, name, v.unwrap_or_else(|| r3d_nodes::field::val_from(&graph::start_value(*k), *k)));
		}
		Ok(())
	});

	// ---- lists
	regl(node("field_to_list", "Field to List", "list").desc("Values of fields for the numbers 0, 1, 2 ... as lists").props([list_prop("items", &[("Value", "float")])]).inputs([S::int("Count", 1).min(0.0)]), |r, n| {
		let c = count(r, n)?;
		for (name, k) in items(&r.param(n, "items")) {
			let v = super::utility::into_kind(r.input(n, &name)?, k);
			let v = match &v {
				Val::Field(f) => list_field(evaluate(&Nothing(c), &[f]).pop().unwrap().col(c)).into(),
				v => things(vec![v.clone(); c.min(1 << 20)]),
			};
			r.out(n, &name, v);
		}
		Ok(())
	});
	regl(node("closure_to_list", "Closure to List", "list").desc("Run a closure for the numbers 0, 1, 2 ..., which it gets as Index, and collect its results").props([list_prop("items", &[("Value", "float")])]).inputs([S::int("Count", 1).min(0.0), S::plain("Closure", K::Closure)]), |r, n| {
		let l = items(&r.param(n, "items"));
		let times = limit(r.one::<i32>(n, "Count")? as f64, 1e5, "runs")?;
		let c = if let Val::Ext(c) = r.input(n, "Closure")? { c.downcast::<Closure>().ok() } else { None };
		let mut out: Vec<Vec<Val>> = vec![Vec::new(); l.len()];
		for i in 0..c.as_ref().map_or(0, |_| times) {
			let v = [("Index".to_string(), Val::from(i as i32))].into_iter().collect();
			let mut got = run_closure(r, n, c.as_ref().unwrap(), i as u64, v, &|s| l.iter().any(|l| l.0 == s))?;
			for (o, (name, k)) in out.iter_mut().zip(&l) {
				o.push(got.remove(name).and_then(|v| as_asked(v, *k)).unwrap_or_else(|| r3d_nodes::field::val_from(&graph::start_value(*k), *k)));
			}
		}
		for (o, (name, k)) in out.into_iter().zip(&l) {
			let v = match Kind::of(*k) {
				Some(k) => {
					let c: Vec<Cell> = o.iter().map(|v| if let Val::Field(f) = v { evaluate(&Nothing(1), &[f])[0].get(0) } else { Cell::zero(k) }).collect();
					list_field(cells(k, &c)).into()
				}
				None => things(o),
			};
			r.out(n, name, v);
		}
		Ok(())
	});
	reg(node("list_get_item", "Get List Item", "list").props([any_types()]).inputs([any("List"), S::int("Index", 0)]).outputs([any("Value")]), |r, n| {
		let k = asked(r, n);
		let l = r.input(n, "List")?;
		let none = || r3d_nodes::field::val_from(&graph::start_value(k), k);
		let v = if is_numbers(&l) {
			let i = r.field(n, "Index", Kind::Int)?;
			match numbers(&l) {
				Some(c) => {
					let c = Arc::new(c);
					let f = i.map(move |i: i32| i);
					super::utility::into_kind(picked_from(c, f).into(), k)
				}
				None => none(),
			}
		} else {
			let i = r.one::<i32>(n, "Index")?;
			list_of(&l).into_iter().nth(i.max(-1) as usize).and_then(|v| as_asked(v, k)).unwrap_or_else(none)
		};
		r.out(n, "Value", v);
		Ok(())
	});
	reg(node("list_length", "List Length", "list").props([any_types()]).inputs([any("List")]).outputs([S::plain("Length", K::Int)]), |r, n| {
		let l = r.input(n, "List")?;
		let c = if is_numbers(&l) { numbers(&l).map_or(0, |c| c.len()) } else { list_of(&l).len() };
		r.out(n, "Length", c as i32);
		Ok(())
	});
	reg(node("filter_list", "Filter List", "list").props([any_types()]).inputs([any("List"), S::bool("Selection", true)]).outputs([any("Selection"), any("Inverted")]), |r, n| {
		let l = r.input(n, "List")?;
		let s = r.field(n, "Selection", Kind::Bool)?;
		let c = numbers(&l).map_or_else(|| list_of(&l).len(), |c| c.len());
		let s = eval::<bool>(&Nothing(c), &s);
		let (a, b): (Vec<u32>, Vec<u32>) = (0..c as u32).partition(|i| s.at(*i as usize));
		r.out(n, "Selection", gathered(&l, &a));
		r.out(n, "Inverted", gathered(&l, &b));
		Ok(())
	});
	reg(node("sort_list", "Sort List", "list").desc("Smallest weight first, group by group; what is not selected stays where it is").props([any_types()]).inputs([any("List"), S::bool("Selection", true), S::int("Group ID", 0), S::float("Sort Weight", 0.0)]).outputs([any("List")]), |r, n| {
		let l = r.input(n, "List")?;
		let c = numbers(&l).map_or_else(|| list_of(&l).len(), |c| c.len());
		let f = [r.field(n, "Selection", Kind::Bool)?, r.field(n, "Group ID", Kind::Int)?, r.field(n, "Sort Weight", Kind::Float)?];
		let v = evaluate(&Nothing(c), &[&f[0], &f[1], &f[2]]);
		let (s, g, w) = (v[0].typed::<bool>(), v[1].typed::<i32>(), v[2].typed::<f32>());
		let places: Vec<u32> = (0..c as u32).filter(|i| s.at(*i as usize)).collect();
		let mut order = places.clone();
		order.sort_by(|a, b| (g.at(*a as usize).cmp(&g.at(*b as usize))).then(w.at(*a as usize).total_cmp(&w.at(*b as usize))));
		let mut map: Vec<u32> = (0..c as u32).collect();
		places.iter().zip(&order).for_each(|(p, o)| map[*p as usize] = *o);
		r.out(n, "List", gathered(&l, &map));
		Ok(())
	});
	reg(node("split_string", "Split String", "text").inputs([string("String"), string("Separator")]).outputs([S::plain("List", K::String)]), |r, n| {
		let (s, by) = (r.text(n, "String")?, r.text(n, "Separator")?);
		let l = if by.is_empty() { vec![s.to_string()] } else { s.split(&*by).map(String::from).collect() };
		r.out(n, "List", names(l));
		Ok(())
	});
	let mut kinds = PropDef { name: "of".into(), ..types() }.show_if("filter_type=true");
	kinds.options.push(("string".into(), "String".into()));
	reg(
		node("get_attribute_names", "Get Attribute Names", "attribute")
			.props([PropDef::new("filter_type", false), kinds, PropDef::new("filter_domain", false), domains("point", &[]).show_if("filter_domain=true")])
			.inputs([geo_in("Geometry")])
			.outputs([S::plain("Names", K::String)]),
		|r, n| {
			let g = geo(r, n, "Geometry")?;
			let of = r.pb(n, "filter_type").then(|| r.ps(n, "of"));
			let on = r.pb(n, "filter_domain").then(|| dom(r, n));
			let mut l: Vec<String> = Vec::new();
			for d in [Dom::Point, Dom::Edge, Dom::Face, Dom::Corner, Dom::Curve, Dom::Instance] {
				if on.is_some_and(|o| o != d) {
					continue;
				}
				for at in g.places(d) {
					for name in at.names() {
						let ok = of.as_ref().is_none_or(|k| at.stored(&name).is_some_and(|a| a.kind().name() == k));
						if ok && !name.starts_with('@') && !l.contains(&name) {
							l.push(name);
						}
					}
				}
			}
			r.out(n, "Names", names(l));
			Ok(())
		},
	);
	reg(node("collection_children", "Collection Children", "input").inputs([S::plain("Collection", K::Collection), S::bool("Recursive", false)]).outputs([S::plain("Collections", K::Collection), S::plain("Objects", K::Object)]), |r, n| {
		let all = r.one::<bool>(n, "Recursive")?;
		let (mut c, mut o) = (Vec::new(), Vec::new());
		let mut todo: Vec<Id<r3d_core::Collection>> = r.reference(n, "Collection")?.into_iter().collect();
		let mut seen = Vec::new();
		while let Some(x) = todo.pop() {
			if seen.contains(&x) {
				continue;
			}
			seen.push(x);
			let Some(k) = r.doc.collections.get(x) else { continue };
			for i in &k.objects {
				if !o.contains(i) {
					o.push(*i);
				}
			}
			c.extend(k.children.iter().copied());
			if all {
				todo.extend(k.children.iter().rev().copied());
			}
		}
		r.out(n, "Collections", things(c.into_iter().map(|i| Val::Ref(i.into())).collect()));
		r.out(n, "Objects", things(o.into_iter().map(|i| Val::Ref(i.into())).collect()));
		Ok(())
	});
	reg(node("tag_filter", "Tag Filter", "text").desc("Is one of these tags in the filter? Both are lists with commas; an empty filter lets everything through").inputs([string("Tag Filter"), string("Tags")]).outputs([S::plain("Match", K::Bool)]), |r, n| {
		let (f, t) = (r.text(n, "Tag Filter")?, r.text(n, "Tags")?);
		let list = |s: &str| s.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect::<Vec<_>>();
		let (f, t) = (list(&f), list(&t));
		r.out(n, "Match", f.is_empty() || f.iter().any(|f| t.contains(f)));
		Ok(())
	});
}
/// Cells of one kind as a column.
fn cells(k: Kind, l: &[Cell]) -> Col {
	macro_rules! by {
		($($k:ident $t:ty),*) => { match k { $(Kind::$k => <$t as r3d_nodes::field::Elem>::col(l.iter().map(|c| <$t as r3d_nodes::field::Elem>::uncell(&r3d_nodes::field::convert(*c, k)).unwrap_or_default()).collect::<Vec<_>>().into())),* } };
	}
	by!(Float f32, Int i32, Bool bool, Vec glam::Vec3, Color glam::Vec4, Rot glam::Quat, Mat glam::Mat4)
}
/// Value of a column by number, zero beyond its ends.
fn picked_from(c: Arc<Col>, i: Field) -> Field {
	macro_rules! by {
		($($k:ident),*) => { match &*c { $(Col::$k(b) => { let b = b.clone(); i.map(move |i: i32| if i < 0 { Default::default() } else { b.get(i as usize).copied().unwrap_or_default() }) }),* } };
	}
	by!(Float, Int, Bool, Vec, Color, Rot, Mat)
}
/// Names of settings that hold a value, for tests and tools.
#[allow(dead_code)]
pub fn describe(v: &Val) -> Value {
	match Bundle::of(v) {
		Some(b) => Value::List(b.0.iter().map(|(k, v)| Value::List(vec![k.as_str().into(), describe(v)])).collect()),
		None => kind_name(v).into(),
	}
}
