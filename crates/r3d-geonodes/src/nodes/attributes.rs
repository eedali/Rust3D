//! Attributes: storing and catching them, numbers about them, spreading them; and materials.
use super::*;
use glam::Vec3;
use r3d_core::{AttrData, Domain, Material, Value, attr};
use r3d_nodes::field::{Col, Elem, Space, items, picked};
use rayon::prelude::*;
use rustc_hash::FxHashMap;

/// Items that a node hands through, as sockets.
pub(super) fn item_sockets(v: &Value) -> Vec<S> {
	items(v).into_iter().map(|(n, k)| S::new(&n, k, graph::start_value(k))).collect()
}
pub(super) fn item_list(l: &[(&str, &str)]) -> Value {
	Value::List(l.iter().map(|(a, b)| Value::List(vec![(*a).into(), (*b).into()])).collect())
}
fn typed_choice(l: &[&str]) -> PropDef {
	PropDef::choice("data_type", l)
}

/// Numbers that can be added up.
trait Sum: Elem + std::ops::Add<Output = Self> + std::ops::Sub<Output = Self> {
	fn low(self, o: Self) -> Self;
	fn high(self, o: Self) -> Self;
	fn wide(self) -> [f64; 3];
	fn narrow(v: [f64; 3]) -> Self;
}
macro_rules! sum {
	($t:ty, $lo:expr, $hi:expr, $wide:expr, $narrow:expr) => {
		impl Sum for $t {
			fn low(self, o: Self) -> Self { $lo(self, o) }
			fn high(self, o: Self) -> Self { $hi(self, o) }
			fn wide(self) -> [f64; 3] { $wide(self) }
			fn narrow(v: [f64; 3]) -> Self { $narrow(v) }
		}
	};
}
sum!(f32, f32::min, f32::max, |a| [a as f64, 0.0, 0.0], |v: [f64; 3]| v[0] as f32);
sum!(i32, Ord::min, Ord::max, |a| [a as f64, 0.0, 0.0], |v: [f64; 3]| v[0] as i32);
sum!(Vec3, Vec3::min, Vec3::max, |a: Vec3| [a.x as f64, a.y as f64, a.z as f64], |v: [f64; 3]| Vec3::new(v[0] as f32, v[1] as f32, v[2] as f32));

/// Run the same code for each kind that can be added up.
macro_rules! by_kind {
	($k:expr, $t:ident => $e:expr) => {
		match $k {
			Kind::Int => {
				type $t = i32;
				$e
			}
			Kind::Vec => {
				type $t = Vec3;
				$e
			}
			_ => {
				type $t = f32;
				$e
			}
		}
	};
}
fn add(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
	[a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

/// Mean, median, sum, least, most, range, deviation, variance.
fn statistic<T: Sum>(mut v: Vec<T>) -> [T; 8] {
	let z = T::default();
	if v.is_empty() {
		return [z; 8];
	}
	let n = v.len() as f64;
	let total = v.par_iter().with_min_len(4096).map(|x| x.wide()).reduce(|| [0.0; 3], add);
	let mean = total.map(|x| x / n);
	let var = v
		.par_iter()
		.with_min_len(4096)
		.map(|x| {
			let w = x.wide();
			std::array::from_fn(|i| (w[i] - mean[i]).powi(2))
		})
		.reduce(|| [0.0; 3], add)
		.map(|x| x / n);
	let (lo, hi) = v.iter().fold((v[0], v[0]), |(a, b), x| (a.low(*x), b.high(*x)));
	// the median of each axis on its own
	let half = v.len() / 2;
	let median = std::array::from_fn(|i| {
		if i > 0 && T::KIND != Kind::Vec {
			return 0.0;
		}
		let (a, m, _) = v.select_nth_unstable_by(half, |a, b| a.wide()[i].total_cmp(&b.wide()[i]));
		let m = m.wide()[i];
		if n as usize % 2 == 1 { m } else { (m + a.iter().map(|x| x.wide()[i]).fold(f64::MIN, f64::max)) * 0.5 }
	});
	[T::narrow(mean), T::narrow(median), T::narrow(total), lo, hi, hi - lo, T::narrow(var.map(f64::sqrt)), T::narrow(var)]
}

/// Values of a group of elements: (group number per element, number of groups).
fn groups(at: &At, id: &Arr) -> (Vec<u32>, usize) {
	let n = at.len();
	if let Arr::One(_) = id {
		return (vec![0; n], 1.min(n));
	}
	let id = id.typed::<i32>();
	let mut seen: FxHashMap<i32, u32> = FxHashMap::default();
	let g = (0..n)
		.map(|i| {
			let k = seen.len() as u32;
			*seen.entry(id.at(i)).or_insert(k)
		})
		.collect();
	(g, seen.len())
}
fn accumulate<T: Sum>(at: &At, v: &[Arr], what: u8) -> Arr {
	let n = at.len();
	let (g, k) = groups(at, &v[1]);
	let v = v[0].typed::<T>();
	let mut sum = vec![[0.0f64; 3]; k];
	let mut o = Vec::with_capacity(n);
	for (i, g) in g.iter().enumerate() {
		let s = &mut sum[*g as usize];
		let before = *s;
		*s = add(*s, v.at(i).wide());
		o.push(T::narrow(if what == 0 { *s } else { before }));
	}
	if what == 2 {
		o = par(n, |i| T::narrow(sum[g[i] as usize]));
	}
	Arr::from(o)
}
/// Transforms one after the other, each in the space of those before.
fn transforms(at: &At, v: &[Arr], what: u8) -> Arr {
	let (g, k) = groups(at, &v[1]);
	let v = v[0].typed::<glam::Mat4>();
	let mut now = vec![glam::Mat4::IDENTITY; k];
	let mut o = Vec::with_capacity(at.len());
	for (i, g) in g.iter().enumerate() {
		let m = &mut now[*g as usize];
		let before = *m;
		*m *= v.at(i);
		o.push(if what == 0 { *m } else { before });
	}
	if what == 2 {
		o = g.iter().map(|g| now[*g as usize]).collect();
	}
	Arr::from(o)
}
/// Something about each group, given to all its members.
fn per_group<T: Sum>(at: &At, v: &[Arr], f: impl Fn(Vec<T>) -> T + Sync) -> Arr {
	let (g, k) = groups(at, &v[1]);
	let v = v[0].typed::<T>();
	let rows = Csr::new(k, || g.iter().enumerate().map(|(i, g)| (*g, i as u32)));
	let r = par(k, |i| f(rows.row(i).iter().map(|x| v.at(*x as usize)).collect()));
	if k == 1 {
		return Arr::from(r[0]);
	}
	Arr::from(par(g.len(), |i| r[g[i] as usize]))
}
fn blur<T: Blend>(at: &At, v: &[Arr], rounds: i32) -> Arr {
	let n = at.len();
	let w = v[1].typed::<f32>();
	let mut x = v[0].typed::<T>().buf(n).to_vec();
	if n == 0 || rounds <= 0 {
		return Arr::from(x);
	}
	let mut near: Csr = Csr::default();
	let mut line = None;
	match at.on {
		On::Mesh(d) => {
			let m = at.geo.mesh.as_ref().unwrap();
			near = match d {
				Domain::Vertex => {
					let e = m.vert_edges();
					Csr { start: e.start.clone(), list: par(e.list.len(), |i| e.list[i]) }
				}
				Domain::Edge => Csr::new(n, || (0..n as u32).flat_map(|e| m.edges[e as usize].into_iter().flat_map(move |v| m.vert_edges().row(v as usize).iter().filter(move |o| **o != e).map(move |o| (e, *o))))),
				Domain::Face => Csr::new(n, || (0..m.corners()).flat_map(|c| m.edge_corners().row(m.corner_edges[c] as usize).iter().filter(move |o| **o != c as u32).map(move |o| (m.corner_face()[c], m.corner_face()[*o as usize])))),
				Domain::Corner => Csr::new(n, || (0..n).flat_map(|c| [(c as u32, m.next(c) as u32), (c as u32, m.prev(c) as u32)])),
			};
			if d == Domain::Vertex {
				// edges to the vertex at their other end
				let start = near.start.clone();
				for v in 0..n {
					for e in &mut near.list[start[v] as usize..start[v + 1] as usize] {
						let [a, b] = m.edges[*e as usize];
						*e = if a as usize == v { b } else { a };
					}
				}
			}
		}
		On::Point => {
			let c = at.geo.curves.as_ref().unwrap();
			let (owner, cyc) = (c.owner(), c.of_curve::<bool>("cyclic"));
			line = Some((0..n).map(|i| {
				let r = c.range(owner[i] as usize);
				let round = cyc.at(owner[i] as usize) && r.len() > 2;
				(if i > r.start { i - 1 } else if round { r.end - 1 } else { i }, if i + 1 < r.end { i + 1 } else if round { r.start } else { i })
			}).collect::<Vec<_>>());
		}
		_ => return Arr::from(x),
	}
	for _ in 0..rounds {
		x = par(n, |i| {
			let k = w.at(i).max(0.0);
			let own = std::iter::once((x[i], 1.0f32));
			match &line {
				Some(l) => T::blend(own.chain([l[i].0, l[i].1].into_iter().filter(|j| *j != i).map(|j| (x[j], k)))),
				None => T::blend(own.chain(near.row(i).iter().map(|j| (x[*j as usize], k)))),
			}
		});
	}
	Arr::from(x)
}

/// Slot of a material in a list; a new one at the end when it is not there yet.
fn slot(list: &mut Vec<Id<Material>>, m: Id<Material>) -> i32 {
	// nothing in the list still means that slot 0 is what the elements wear
	if list.is_empty() {
		list.push(Id::NONE);
	}
	list.iter().position(|x| *x == m).unwrap_or_else(|| {
		list.push(m);
		list.len() - 1
	}) as i32
}

/// What is asked of elements that are not there: a matrix is then empty, not the one that changes nothing.
fn nothing(k: Kind) -> Option<Arr> {
	(k == Kind::Mat).then_some(Arr::One(Cell::Mat(glam::Mat4::ZERO)))
}

pub(super) fn init() {
	reg(
		node("store_named_attribute", "Store Named Attribute", "attribute")
			.desc("Write values under a name, for materials and other graphs. vector2 on corners makes a UV map")
			.props([typed_choice(&["float", "int", "bool", "vector", "vector2", "color", "rotation", "matrix"]), domains("point", &[])])
			.inputs([geo_in("Geometry"), selection(), S::new("Name", K::String, ""), any("Value")])
			.outputs([geo_in("Geometry")]),
		|r, n| {
			let g = geo(r, n, "Geometry")?;
			let name = r.text(n, "Name")?.to_string();
			if name.is_empty() {
				r.warn(n, "the attribute needs a name");
				put(r, n, "Geometry", g);
				return Ok(());
			}
			let two = r.ps(n, "data_type") == "vector2";
			let (k, d) = (kind_of(r, n), dom(r, n));
			let k = if two { Kind::Vec } else { k };
			let (s, v) = (sel(r, n)?, r.field(n, "Value", k)?);
			let f = Field::select(&s, &attribute(k, &name), &v);
			let mut found = false;
			let o = g.deep(&mut |g| {
				let mut g = g.clone();
				for at in g.places(d) {
					found = true;
					let c = evaluate(&at, &[&f]).pop().unwrap().col(at.len());
					g = match at.on {
						On::Mesh(d) if two => {
							let mut g = g.clone();
							g.mesh = g.mesh.map(|m| {
								Arc::new(m.with(|m| {
									m.set_attr(&name, d, flat2(&c));
									if d == Domain::Corner && m.active_uv.is_empty() {
										m.active_uv = name.clone();
									}
								}))
							});
							g
						}
						on => g.store(on, &name, c),
					};
				}
				g
			});
			if !found && !g.is_empty() {
				r.warn(n, "the geometry has no such elements");
			}
			put(r, n, "Geometry", o);
			Ok(())
		},
	);
	reg(
		node("remove_named_attribute", "Remove Named Attribute", "attribute").props([PropDef::choice("mode", &["exact", "wildcard"]).desc("wildcard: * stands for anything")]).inputs([geo_in("Geometry"), S::new("Name", K::String, "")]).outputs([geo_in("Geometry")]),
		|r, n| {
			let g = geo(r, n, "Geometry")?;
			let name = r.text(n, "Name")?.to_string();
			let wild = r.ps(n, "mode") == "wildcard";
			let hit = |k: &str| if wild { super::text::wild(&name, k) } else { k == name };
			let gone = std::cell::Cell::new(false);
			let o = g.strip(&|k| {
				let h = !k.starts_with('@') && hit(k);
				gone.set(gone.get() | h);
				h
			});
			if !gone.get() && !g.is_empty() {
				r.warn(n, format!("there is no attribute '{name}'"));
			}
			put(r, n, "Geometry", o);
			Ok(())
		},
	);
	graph::register_dynamic("capture_attribute", |_, _, n| {
		let d = defs::def(DefKind::Node, &n.kind).unwrap();
		let l = item_sockets(&d.get(&n.params, "items"));
		let with = |mut v: Vec<S>| {
			v.extend(l.iter().cloned());
			v
		};
		Sockets { inputs: with(d.inputs.clone()), outputs: with(d.outputs.clone()) }
	});
	reg(
		node("capture_attribute", "Capture Attribute", "attribute")
			.desc("Work out fields here and carry the values along, whatever happens to the geometry later")
			.props([domains("point", &[]), PropDef::new("items", item_list(&[("Value", "float")])).desc("Values to capture: [[name, kind], ...]")])
			.inputs([geo_in("Geometry"), selection().desc("The others get zeros")])
			.outputs([geo_in("Geometry"), S::bool("Selection", false)]),
		|r, n| {
			let g = geo(r, n, "Geometry")?;
			let d = dom(r, n);
			let l = items(&r.param(n, "items"));
			let s = sel(r, n)?;
			let every = s.fixed_as::<bool>() == Some(true);
			let mut f = Vec::new();
			for (name, k) in &l {
				let k = Kind::of(*k).unwrap_or_default();
				let v = r.field(n, name, k)?;
				f.push((secret(r, n, name), if every { v } else { Field::select(&s, &Field::one(Cell::zero(k)), &v) }, k));
			}
			let picked = r.used(n, "Selection").then(|| secret(r, n, "selected"));
			f.extend(picked.iter().map(|p| (p.clone(), s.clone(), Kind::Bool)));
			let o = g.deep(&mut |g| {
				let mut o = g.clone();
				for at in g.places(d) {
					let v = evaluate(&at, &f.iter().map(|x| &x.1).collect::<Vec<_>>());
					for (a, v) in f.iter().zip(v) {
						o = o.store(at.on, &a.0, v.col(at.len()));
					}
				}
				o
			});
			put(r, n, "Geometry", o);
			for ((name, _), a) in l.iter().zip(&f) {
				r.out(n, name, attribute(a.2, &a.0));
			}
			if let Some(p) = &picked {
				r.out(n, "Selection", attribute(Kind::Bool, p));
			}
			Ok(())
		},
	);
	const STATS: [&str; 8] = ["Mean", "Median", "Sum", "Min", "Max", "Range", "Standard Deviation", "Variance"];
	reg(
		node("attribute_statistic", "Attribute Statistic", "attribute").props([typed_choice(&["float", "vector", "int"]), domains("point", &[])]).inputs([geo_in("Geometry"), selection(), any("Attribute")]).outputs(STATS.map(|s| S::plain(s, K::Any))),
		|r, n| {
			let g = geo(r, n, "Geometry")?;
			let (k, d) = (kind_of(r, n), dom(r, n));
			let (s, f) = (sel(r, n)?, r.field(n, "Attribute", k)?);
			by_kind!(k, T => {
				let mut l: Vec<T> = Vec::new();
				for at in g.places(d) {
					let v = vals::<T>(&at, &f);
					if s.fixed_as::<bool>() == Some(true) {
						l.extend_from_slice(&v);
					} else {
						l.extend(picked(&at, &s).iter().map(|i| v[*i as usize]));
					}
				}
				for (name, v) in STATS.iter().zip(statistic(l)) {
					r.out(n, name, v);
				}
			});
			Ok(())
		},
	);
	const COUNTS: [(&str, &str); 6] = [("Point Count", "component=mesh|curve|points"), ("Edge Count", "component=mesh"), ("Face Count", "component=mesh"), ("Face Corner Count", "component=mesh"), ("Spline Count", "component=curve"), ("Instance Count", "component=instances")];
	reg(
		node("domain_size", "Domain Size", "attribute").desc("How many elements there are").props([PropDef::choice("component", &["mesh", "curve", "points", "instances"])]).inputs([geo_in("Geometry")]).outputs(COUNTS.map(|c| S::int(c.0, 0).show_if(c.1))),
		|r, n| {
			let c = geo(r, n, "Geometry")?.element_counts();
			let p = match r.ps(n, "component").as_str() {
				"curve" => c[4],
				"points" => c[6],
				"instances" => 0,
				_ => c[0],
			};
			for (s, v) in COUNTS.iter().zip([p, c[1], c[2], c[3], c[5], c[7]]) {
				r.out(n, s.0, v as i32);
			}
			Ok(())
		},
	);
	reg(
		node("blur_attribute", "Blur Attribute", "attribute")
			.desc("Mix values with those of neighbours, again and again")
			.props([typed_choice(&["float", "int", "vector", "color"])])
			.inputs([any("Value"), S::int("Iterations", 1).min(0.0), S::factor("Weight", 1.0)])
			.outputs([S::plain("Value", K::Any)]),
		|r, n| {
			let k = kind_of(r, n);
			let (v, w) = (r.field(n, "Value", k)?, r.field(n, "Weight", Kind::Float)?);
			let c = r.one::<i32>(n, "Iterations")?.min(10_000);
			let f = asks(k, "", move |at| {
				let a = evaluate(at, &[&v, &w]);
				if let Arr::One(_) = a[0] {
					return Some(a[0].clone());
				}
				Some(match k {
					Kind::Vec => blur::<Vec3>(at, &a, c),
					Kind::Color => blur::<glam::Vec4>(at, &a, c),
					// whole numbers would stand still, so they are blurred as fractions
					_ => blur::<f32>(at, &a, c).to(k),
				})
			});
			r.out(n, "Value", f);
			Ok(())
		},
	);
	reg(
		node("accumulate_field", "Accumulate Field", "attribute")
			.desc("Running total in the order of the elements, for each group on its own")
			.props([typed_choice(&["float", "int", "vector", "matrix"]), domains("point", &[])])
			.inputs([any("Value"), S::int("Group ID", 0)])
			.outputs([S::plain("Leading", K::Any).desc("Total including this element"), S::plain("Trailing", K::Any).desc("Total of those before"), S::plain("Total", K::Any)]),
		|r, n| {
			let (k, d) = (kind_of(r, n), dom(r, n));
			let l = vec![r.field(n, "Value", k)?, r.field(n, "Group ID", Kind::Int)?];
			for (i, s) in ["Leading", "Trailing", "Total"].into_iter().enumerate() {
				if r.used(n, s) {
					let f = if k == Kind::Mat {
						let f = over(k, d, l.clone(), move |at, v| transforms(at, &v, i as u8));
						asks(k, "", move |at| if beside(at, d).is_none() { nothing(k) } else { evaluate(at, &[&f]).pop() })
					} else {
						over(k, d, l.clone(), move |at, v| by_kind!(k, T => accumulate::<T>(at, &v, i as u8)))
					};
					r.out(n, s, f);
				}
			}
			Ok(())
		},
	);
	reg(
		node("field_at_index", "Evaluate at Index", "attribute").desc("The value another element has").props([types(), domains("point", &[])]).inputs([any("Value"), S::int("Index", 0)]).outputs([S::plain("Value", K::Any)]),
		|r, n| {
			let (k, d) = (kind_of(r, n), dom(r, n));
			let (v, i) = (r.field(n, "Value", k)?, r.field(n, "Index", Kind::Int)?);
			// the index is asked where the result is wanted, the value on its own elements
			let f = asks(k, "", move |at| {
				let Some(on) = beside(at, d) else { return nothing(k) };
				let v = evaluate(&on, &[&v]).pop()?;
				evaluate(at, &[&super::sample::pick_from(v, &i)]).pop()
			});
			r.out(n, "Value", f);
			Ok(())
		},
	);
	reg(
		node("field_on_domain", "Evaluate on Domain", "attribute").desc("Work a field out on other elements, then spread it to these").props([types(), domains("point", &[])]).inputs([any("Value")]).outputs([S::plain("Value", K::Any)]),
		|r, n| {
			let (k, d) = (kind_of(r, n), dom(r, n));
			let f = field_on(d, r.field(n, "Value", k)?);
			r.out(n, "Value", if k == Kind::Mat { asks(k, "", move |at| if beside(at, d).is_none() { nothing(k) } else { evaluate(at, &[&f]).pop() }) } else { f });
			Ok(())
		},
	);
	let about = |id: &str, label: &str, out: &[&str], f: Emit| {
		reg(node(id, label, "attribute").desc("Of all elements with the same group ID").props([typed_choice(&["float", "int", "vector"]), domains("point", &[])]).inputs([any("Value"), S::int("Group ID", 0)]).outputs(out.iter().map(|s| S::plain(s, K::Any))), f);
	};
	fn numbers(r: &mut Run, n: &Node, outs: &[(&str, usize)]) -> Result<()> {
		let (k, d) = (kind_of(r, n), dom(r, n));
		let l = vec![r.field(n, "Value", k)?, r.field(n, "Group ID", Kind::Int)?];
		for (s, i) in outs {
			if r.used(n, s) {
				let i = *i;
				let f = over(k, d, l.clone(), move |at, v| by_kind!(k, T => per_group::<T>(at, &v, |l| statistic(l)[i])));
				r.out(n, s, f);
			}
		}
		Ok(())
	}
	about("field_min_max", "Field Min & Max", &["Min", "Max"], |r, n| numbers(r, n, &[("Min", 3), ("Max", 4)]));
	about("field_average", "Field Average", &["Mean", "Median"], |r, n| numbers(r, n, &[("Mean", 0), ("Median", 1)]));
	about("field_variance", "Field Variance", &["Standard Deviation", "Variance"], |r, n| numbers(r, n, &[("Standard Deviation", 6), ("Variance", 7)]));

	// ---- materials
	reg(
		node("set_material", "Set Material", "material").desc("Give faces, curves or points a material").inputs([geo_in("Geometry"), selection(), S::plain("Material", K::Material)]).outputs([geo_in("Geometry")]),
		|r, n| {
			let g = geo(r, n, "Geometry")?;
			let s = sel(r, n)?;
			let id = r.reference::<Material>(n, "Material")?.unwrap_or(Id::NONE);
			let o = g.deep(&mut |g| {
				let mut o = g.clone();
				if let Some(m) = &g.mesh {
					let at = g.at(On::Mesh(Domain::Face));
					let pick = eval::<bool>(&at, &s);
					// what is wholly covered needs no other material any more
					let all = (0..m.faces()).all(|i| pick.at(i));
					o.mesh = Some(Arc::new(m.with(|x| {
						if all {
							x.materials.clear();
							x.materials.push(id);
						}
						let k = slot(&mut x.materials, id);
						let v = par(m.faces(), |i| if pick.at(i) { k } else { m.material_of(i) as i32 });
						x.set_attr(attr::MATERIAL, Domain::Face, AttrData::I32(v.into()));
					})));
				}
				if let Some(c) = &g.curves {
					let at = g.at(On::Spline);
					let (pick, old) = (eval::<bool>(&at, &s), c.of_curve::<i32>("material_index"));
					o.curves = Some(Arc::new(c.edit(|x| {
						let k = slot(&mut x.materials, id);
						x.curve.insert("material_index".into(), Col::Int(par(c.curves(), |i| if pick.at(i) { k } else { old.at(i) }).into()));
					})));
				}
				if let Some(p) = &g.points {
					let pick = eval::<bool>(&g.at(On::Cloud), &s);
					let old = p.attrs.get("material_index").cloned().unwrap_or(Col::Int(vec![0; p.len()].into()));
					let mut p = (**p).clone();
					let k = slot(&mut p.materials, id);
					let old = Arr::Many(old).typed::<i32>();
					p.attrs.insert("material_index".into(), Col::Int(par(p.len(), |i| if pick.at(i) { k } else { old.at(i) }).into()));
					o.points = Some(Arc::new(p));
				}
				if let Some(v) = &g.volume {
					let mut v = (**v).clone();
					v.materials = vec![id];
					o.volume = Some(Arc::new(v));
				}
				o
			});
			put(r, n, "Geometry", o);
			Ok(())
		},
	);
	reg(
		node("replace_material", "Replace Material", "material").inputs([geo_in("Geometry"), S::plain("Old", K::Material), S::plain("New", K::Material)]).outputs([geo_in("Geometry")]),
		|r, n| {
			let g = geo(r, n, "Geometry")?;
			let (a, b) = (r.reference::<Material>(n, "Old")?.unwrap_or(Id::NONE), r.reference::<Material>(n, "New")?.unwrap_or(Id::NONE));
			let swap = |l: &mut Vec<Id<Material>>| l.iter_mut().filter(|x| **x == a).for_each(|x| *x = b);
			let o = g.deep(&mut |g| {
				let mut g = g.clone();
				if let Some(m) = g.mesh.as_mut().filter(|m| m.mesh.materials.contains(&a)) {
					*m = Arc::new(m.with(|m| swap(&mut m.materials)));
				}
				if let Some(m) = g.curves.as_mut().filter(|m| m.materials.contains(&a)) {
					*m = Arc::new(m.edit(|m| swap(&mut m.materials)));
				}
				if let Some(m) = g.points.as_mut().filter(|m| m.materials.contains(&a)) {
					swap(&mut Arc::make_mut(m).materials);
				}
				if let Some(m) = g.volume.as_mut().filter(|m| m.materials.contains(&a)) {
					swap(&mut Arc::make_mut(m).materials);
				}
				g
			});
			put(r, n, "Geometry", o);
			Ok(())
		},
	);
	reg(
		node("set_material_index", "Set Material Index", "material").inputs([geo_in("Geometry"), selection(), S::int("Material Index", 0).min(0.0)]).outputs([geo_in("Geometry")]),
		|r, n| {
			let g = geo(r, n, "Geometry")?;
			let f = Field::select(&sel(r, n)?, &Field::named(Kind::Int, attr::MATERIAL), &r.field(n, "Material Index", Kind::Int)?.map(|v: i32| v.max(0)));
			let o = g.deep(&mut |g| {
				let mut o = g.clone();
				for at in g.places(Dom::Face).into_iter().chain(g.places(Dom::Curve)).chain(g.points.as_ref().map(|_| g.at(On::Cloud))) {
					o = o.store(at.on, attr::MATERIAL, Col::Int(vals::<i32>(&at, &f)));
				}
				o
			});
			put(r, n, "Geometry", o);
			Ok(())
		},
	);
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn numbers_about_numbers() {
		let s = statistic(vec![4.0f32, 1.0, 3.0, 2.0]);
		assert_eq!(s[..6], [2.5, 2.5, 10.0, 1.0, 4.0, 3.0]);
		assert!((s[7] - 1.25).abs() < 1e-6);
		assert_eq!(statistic(vec![5i32, 1, 9])[1], 5);
	}
}
