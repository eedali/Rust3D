//! Nodes for whole geometries of any kind.
use super::mesh_edit::{Cut, NONE, clusters, keep, weld};
use super::*;
use glam::{DVec3, Mat4, Vec3};
use r3d_core::{Domain, Mesh, Value};
use r3d_nodes::field::{Col, Space, picked};
use rustc_hash::{FxHashMap, FxHashSet};

/// Everything a geometry shows as points, instances included.
fn cloud(g: &Geo, look: &dyn Fn(Id<Object>) -> Option<Arc<Geo>>) -> Vec<Vec3> {
	let g = realize_all(g, look);
	let mut p = Vec::new();
	if let Some(m) = &g.mesh {
		p.extend_from_slice(&m.positions);
	}
	if let Some(c) = &g.curves {
		p.extend_from_slice(&c.evaluated().positions);
	}
	if let Some(c) = &g.points {
		p.extend_from_slice(&c.positions);
	}
	p
}
/// Something made of a geometry and, one by one, of everything its instances show.
fn parts(g: &Geo, look: &dyn Fn(Id<Object>) -> Option<Arc<Geo>>, f: &mut dyn FnMut(&Geo) -> Option<Geo>) -> Geo {
	let mut o = f(g).unwrap_or_default();
	if let Some(i) = &g.inst {
		let mut i = (**i).clone();
		for w in &mut i.what {
			let inner = match w {
				Source::Geo(g) => Some(g.clone()),
				Source::Object(o) => look(*o),
			};
			if let Some(g) = inner {
				*w = Source::Geo(Arc::new(parts(&g, look, f)));
			}
		}
		o.inst = Some(Arc::new(i));
	}
	o
}
/// Convex hull by quickhull (Barber, Dobkin, Huhdanpaa 1996). Outward triangles, or nothing for flat input.
pub fn hull(pts: &[Vec3]) -> Vec<[u32; 3]> {
	let p: Vec<DVec3> = pts.iter().map(|p| p.as_dvec3()).collect();
	let n = p.len();
	if n < 4 {
		return Vec::new();
	}
	let (lo, hi) = p.iter().fold((p[0], p[0]), |(a, b), q| (a.min(*q), b.max(*q)));
	let eps = (hi - lo).max_element() * 1e-9 + 1e-300;
	let far = |f: &dyn Fn(DVec3) -> f64| (0..n).max_by(|a, b| f(p[*a]).total_cmp(&f(p[*b]))).unwrap();
	let axis = [DVec3::X, DVec3::Y, DVec3::Z].into_iter().max_by(|a, b| a.dot(hi - lo).total_cmp(&b.dot(hi - lo))).unwrap();
	let a = far(&|q| -q.dot(axis));
	let b = far(&|q| q.distance_squared(p[a]));
	let ab = p[b] - p[a];
	let c = far(&|q| ab.cross(q - p[a]).length_squared());
	let nn = ab.cross(p[c] - p[a]);
	let d = far(&|q| nn.dot(q - p[a]).abs());
	if nn.length() <= eps * ab.length() || nn.dot(p[d] - p[a]).abs() <= eps * nn.length() * 100.0 {
		return Vec::new();
	}
	let (b, c) = if nn.dot(p[d] - p[a]) > 0.0 { (c, b) } else { (b, c) };
	struct Face {
		v: [usize; 3],
		n: DVec3,
		w: f64,
		out: Vec<usize>,
		dead: bool,
	}
	let make = |v: [usize; 3]| {
		let n = (p[v[1]] - p[v[0]]).cross(p[v[2]] - p[v[0]]).normalize_or_zero();
		Face { v, n, w: n.dot(p[v[0]]), out: Vec::new(), dead: false }
	};
	let mut faces = vec![make([a, b, c]), make([a, d, b]), make([b, d, c]), make([c, d, a])];
	let mut across: FxHashMap<(usize, usize), usize> = FxHashMap::default();
	for (i, f) in faces.iter().enumerate() {
		for k in 0..3 {
			across.insert((f.v[k], f.v[(k + 1) % 3]), i);
		}
	}
	let give = |faces: &mut Vec<Face>, from: usize, list: Vec<usize>| {
		for q in list {
			if let Some(f) = faces[from..].iter_mut().filter(|f| !f.dead).find(|f| f.n.dot(p[q]) - f.w > eps) {
				f.out.push(q);
			}
		}
	};
	give(&mut faces, 0, (0..n).filter(|i| ![a, b, c, d].contains(i)).collect());
	let mut at = 0;
	while at < faces.len() {
		if faces[at].dead || faces[at].out.is_empty() {
			at += 1;
			continue;
		}
		let f = &faces[at];
		let top = *f.out.iter().max_by(|a, b| f.n.dot(p[**a]).total_cmp(&f.n.dot(p[**b]))).unwrap();
		// all faces the point sees, and the line round them
		let (mut see, mut rim, mut stack) = (vec![at], Vec::new(), vec![at]);
		faces[at].dead = true;
		while let Some(i) = stack.pop() {
			for k in 0..3 {
				let e = (faces[i].v[k], faces[i].v[(k + 1) % 3]);
				let o = across[&(e.1, e.0)];
				if faces[o].dead {
					continue;
				}
				if faces[o].n.dot(p[top]) - faces[o].w > eps {
					faces[o].dead = true;
					see.push(o);
					stack.push(o);
				} else {
					rim.push(e);
				}
			}
		}
		// edges found before their neighbour died are inside after all
		let dead = |faces: &Vec<Face>, e: &(usize, usize)| faces[across[&(e.1, e.0)]].dead;
		rim.retain(|e| !dead(&faces, e));
		let list: Vec<usize> = see.iter().flat_map(|i| std::mem::take(&mut faces[*i].out)).filter(|q| *q != top).collect();
		let from = faces.len();
		for e in rim {
			let i = faces.len();
			faces.push(make([e.0, e.1, top]));
			across.insert(e, i);
			across.insert((e.1, top), i);
			across.insert((top, e.0), i);
		}
		give(&mut faces, from, list);
		at += 1;
	}
	faces.iter().filter(|f| !f.dead).map(|f| f.v.map(|v| v as u32)).collect()
}
pub(super) fn mesh_of(p: &[Vec3], t: &[[u32; 3]]) -> Mesh {
	let mut to = vec![NONE; p.len()];
	let mut q = Vec::new();
	let f: Vec<[u32; 3]> = t
		.iter()
		.map(|t| {
			t.map(|v| {
				if to[v as usize] == NONE {
					to[v as usize] = q.len() as u32;
					q.push(p[v as usize]);
				}
				to[v as usize]
			})
		})
		.collect();
	Mesh::from_faces("Mesh", q, &f)
}

/// Keep the selected elements of a domain, in every part that has it.
pub(super) fn keep_geo(g: &Geo, d: Dom, s: &Field, invert: bool, mode: &str) -> Geo {
	let mut out = g.clone();
	for at in g.places(d) {
		let v = vals::<bool>(&at, s);
		let k: Vec<bool> = v.iter().map(|x| *x != invert).collect();
		if k.iter().all(|x| *x) {
			continue;
		}
		let list = || (0..k.len() as u32).filter(|i| k[*i as usize]).collect::<Vec<_>>();
		match at.on {
			On::Mesh(on) => {
				let m = keep(g.mesh.as_ref().unwrap(), on, &k, mode);
				out.mesh = (m.verts() > 0).then(|| Arc::new(m.into()));
			}
			On::Point => {
				let c = g.curves.as_ref().unwrap().keep_points(&k);
				out.curves = (c.curves() > 0).then(|| Arc::new(c));
			}
			On::Spline => {
				let l = list();
				out.curves = (!l.is_empty()).then(|| Arc::new(g.curves.as_ref().unwrap().gather(&l)));
			}
			On::Cloud => {
				let l = list();
				out.points = (!l.is_empty()).then(|| Arc::new(g.points.as_ref().unwrap().gather(&l)));
			}
			On::Instance => {
				let l = list();
				out.inst = (!l.is_empty()).then(|| Arc::new(g.inst.as_ref().unwrap().gather(&l)));
			}
		}
	}
	out
}
fn repeat(count: &[i32]) -> (Vec<u32>, Vec<i32>) {
	let sizes: Vec<u32> = count.iter().map(|c| (*c).max(0) as u32).collect();
	(pieces(&sizes, |i, o: &mut [u32]| o.fill(i as u32)), pieces(&sizes, |_, o: &mut [i32]| o.iter_mut().enumerate().for_each(|(k, o)| *o = k as i32)))
}
/// Copies of single edges or faces, each with vertices of its own.
fn loose_copies(m: &Shape, on: Domain, list: &[u32]) -> Mesh {
	let mut c = Cut::new();
	for &i in list {
		let base = c.verts.len() as u32;
		if on == Domain::Vertex {
			c.verts.push(i);
		} else if on == Domain::Edge {
			c.verts.extend(m.edges[i as usize]);
			c.edge(base, base + 1, i);
		} else {
			let r = m.face_range(i as usize);
			let n = r.len() as u32;
			for (k, x) in r.clone().enumerate() {
				c.verts.push(m.corner_verts[x]);
				c.edge(base + k as u32, base + (k as u32 + 1) % n, m.corner_edges[x]);
			}
			c.face(i, r.enumerate().map(|(k, x)| (base + k as u32, x as u32)));
		}
	}
	c.finish(m)
}
/// Points that join become one in their middle: `root[i]` is the one that stays for i.
pub(super) fn merge_points(p: &Points, root: &[u32]) -> Points {
	let mut to = vec![NONE; p.len()];
	let mut k = 0;
	for i in 0..p.len() {
		if root[i] == i as u32 {
			to[i] = k;
			k += 1;
		}
	}
	let c = Csr::new(k as usize, || root.iter().enumerate().map(|(i, r)| (to[*r as usize], i as u32)));
	let mix = Mixer { from: c.list.iter().map(|i| (*i, 1.0)).collect(), start: c.start };
	Points { positions: mix.run(&p.positions).into(), attrs: p.attrs.iter().map(|(k, c)| (k.clone(), mix.col(c))).collect(), materials: p.materials.clone(), ..Default::default() }
}
/// Put elements into another order: entry i of the result is `order[i]`.
fn reorder(g: &Geo, on: On, order: &[u32]) -> Geo {
	let mut out = g.clone();
	let back = |n: usize| {
		let mut b = vec![0u32; n];
		order.iter().enumerate().for_each(|(i, o)| b[*o as usize] = i as u32);
		b
	};
	match on {
		On::Mesh(d) => {
			let m = g.mesh.as_ref().unwrap();
			let ident = |n: usize| (0..n as u32).collect::<Vec<_>>();
			let mut c = Cut { verts: ident(m.verts()), edges: m.edges.to_vec(), edge_src: ident(m.edges.len()), ..Cut::new() };
			let b = back(order.len());
			let vert = |v: u32| if d == Domain::Vertex { b[v as usize] } else { v };
			match d {
				Domain::Vertex => {
					c.verts = order.to_vec();
					c.edges.iter_mut().for_each(|e| *e = [vert(e[0]), vert(e[1])]);
				}
				Domain::Edge => {
					c.edge_src = order.to_vec();
					c.edges = order.iter().map(|e| m.edges[*e as usize]).collect();
				}
				_ => {}
			}
			let faces = if d == Domain::Face { order.to_vec() } else { ident(m.faces()) };
			for f in faces {
				c.face(f, m.face_range(f as usize).map(|k| (vert(m.corner_verts[k]), k as u32)).collect::<Vec<_>>());
			}
			out.mesh = Some(Arc::new(c.finish(m).into()));
		}
		On::Point => {
			// points stay inside their curve
			let c = g.curves.as_ref().unwrap();
			let own = c.owner();
			let mut order = order.to_vec();
			order.sort_by_key(|i| own[*i as usize]);
			let (o, p) = (r3d_nodes::field::gather(&c.positions, &order), gather_attrs(&c.point, &order));
			out.curves = Some(Arc::new(c.edit(|c| {
				c.positions = o.into();
				c.point = p;
			})));
		}
		On::Spline => out.curves = Some(Arc::new(g.curves.as_ref().unwrap().gather(order))),
		On::Cloud => out.points = Some(Arc::new(g.points.as_ref().unwrap().gather(order))),
		On::Instance => out.inst = Some(Arc::new(g.inst.as_ref().unwrap().gather(order))),
	}
	out
}
/// Move points of any part.
pub(super) fn set_positions(at: &At, s: &Field, p: &Field, off: &Field) -> Geo {
	let mut f = p.zip(off, |a: Vec3, b: Vec3| a + b);
	if s.fixed_as::<bool>() != Some(true) {
		f = Field::select(s, &Field::position(), &f);
	}
	let v = vals::<Vec3>(at, &f);
	at.geo.store(at.on, "position", Col::Vec(v))
}

pub(super) fn init() {
	reg(node("join_geometry", "Join Geometry", "geometry").desc("Several geometries as one. The materials and settings of the first come first").inputs([geo_in("Geometry").many()]).outputs([geo_in("Geometry")]), |r, n| {
		let l: Vec<Geo> = r.inputs(n, "Geometry")?.iter().filter_map(geo_of).collect();
		put(r, n, "Geometry", join(&l));
		Ok(())
	});
	reg(
		node("transform_geometry", "Transform Geometry", "geometry")
			.props([PropDef::choice("mode", &["components", "matrix"])])
			.inputs([geo_in("Geometry"), vector("Translation").show_if("mode=components"), turn("Rotation").show_if("mode=components"), S::vector("Scale", [1.0; 3]).show_if("mode=components"), S::plain("Transform", K::Matrix).show_if("mode=matrix")])
			.outputs([geo_in("Geometry")]),
		|r, n| {
			let g = geo(r, n, "Geometry")?;
			let t = if r.ps(n, "mode") == "matrix" {
				match r.input(n, "Transform")? {
					Val::Field(_) => r.one::<Mat4>(n, "Transform")?,
					_ => Mat4::IDENTITY,
				}
			} else {
				Mat4::from_scale_rotation_translation(r.one::<Vec3>(n, "Scale")?, r.one::<glam::Quat>(n, "Rotation")?, r.one::<Vec3>(n, "Translation")?)
			};
			put(r, n, "Geometry", g.transform(t));
			Ok(())
		},
	);
	reg(
		node("set_position", "Set Position", "geometry").desc("Move vertices, curve points, loose points and instances").inputs([geo_in("Geometry"), selection(), implied("Position", K::Vector), vector("Offset")]).outputs([geo_in("Geometry")]),
		|r, n| {
			let mut g = geo(r, n, "Geometry")?;
			let (s, p, o) = (sel(r, n)?, r.field_or(n, "Position", Field::position, Kind::Vec)?, r.field(n, "Offset", Kind::Vec)?);
			let places: Vec<On> = g.places(Dom::Point).into_iter().chain(g.places(Dom::Instance)).map(|a| a.on).collect();
			for on in places {
				g = set_positions(&g.at(on), &s, &p, &o);
			}
			put(r, n, "Geometry", g);
			Ok(())
		},
	);
	reg(
		node("bounding_box", "Bounding Box", "geometry")
			.desc("The box round a geometry; what instances show gets a box of its own")
			.inputs([geo_in("Geometry"), S::bool("Use Radius", true).desc("Points and curves are as thick as their radius")])
			.outputs([geo_in("Bounding Box"), S::plain("Min", K::Vector).desc("Without the instances"), S::plain("Max", K::Vector)]),
		|r, n| {
			let (g, thick) = (geo(r, n, "Geometry")?, r.one::<bool>(n, "Use Radius")?);
			let own = |g: &Geo| Geo { inst: None, ..g.clone() }.bounds_with(&|_| None, thick);
			let o = parts(&g, &look(r.host), &mut |g| {
				let (a, z) = own(g)?;
				let mut m = r3d_geom::prim::cube(1.0);
				m.positions.make_mut().iter_mut().for_each(|p| *p = a + (*p + 0.5) * (z - a));
				Some(m.into())
			});
			put(r, n, "Bounding Box", o);
			let (a, z) = own(&g).unwrap_or_default();
			r.out(n, "Min", a);
			r.out(n, "Max", z);
			Ok(())
		},
	);
	reg(node("convex_hull", "Convex Hull", "geometry").inputs([geo_in("Geometry")]).outputs([geo_in("Convex Hull")]), |r, n| {
		let g = geo(r, n, "Geometry")?;
		let mut flat = false;
		let o = parts(&g, &look(r.host), &mut |g| {
			let p = cloud(&Geo { inst: None, ..g.clone() }, &|_| None);
			let t = hull(&p);
			flat |= t.is_empty() && !p.is_empty();
			(!t.is_empty()).then(|| mesh_of(&p, &t).into())
		});
		if flat {
			r.warn(n, "the points lie in one plane, so there is no hull");
		}
		put(r, n, "Convex Hull", o);
		Ok(())
	});
	reg(node("separate_geometry", "Separate Geometry", "geometry").props([domains("point", &["corner"])]).inputs([geo_in("Geometry"), selection()]).outputs([geo_in("Selection"), geo_in("Inverted")]), |r, n| {
		let (g, d, s) = (geo(r, n, "Geometry")?, dom(r, n), sel(r, n)?);
		if r.used(n, "Selection") {
			put(r, n, "Selection", keep_geo(&g, d, &s, false, "all"));
		}
		if r.used(n, "Inverted") {
			put(r, n, "Inverted", keep_geo(&g, d, &s, true, "all"));
		}
		Ok(())
	});
	reg(
		node("delete_geometry", "Delete Geometry", "geometry")
			.props([domains("point", &["corner"]), PropDef::choice("mode", &["all", "edge_face", "only_face"]).desc("What goes with it in a mesh: everything, edges and faces, or faces only")])
			.inputs([geo_in("Geometry"), selection()])
			.outputs([geo_in("Geometry")]),
		|r, n| {
			let (g, d, s, m) = (geo(r, n, "Geometry")?, dom(r, n), sel(r, n)?, r.ps(n, "mode"));
			put(r, n, "Geometry", keep_geo(&g, d, &s, true, &m));
			Ok(())
		},
	);
	reg(
		node("duplicate_elements", "Duplicate Elements", "geometry")
			.desc("Copies of points, edges, faces, curves or instances; the originals are not part of the result")
			.props([domains("point", &["corner"])])
			.inputs([geo_in("Geometry"), selection(), S::int("Amount", 1).min(0.0)])
			.outputs([geo_in("Geometry"), S::int("Duplicate Index", 0)]),
		|r, n| {
			let (g, d, s, a) = (geo(r, n, "Geometry")?, dom(r, n), sel(r, n)?, r.field(n, "Amount", Kind::Int)?);
			let a = Field::select(&s, &0i32.into(), &a);
			let name = secret(r, n, "copy");
			let mut parts = Vec::new();
			for at in g.places(d) {
				let count = vals::<i32>(&at, &a);
				limit(count.iter().map(|c| (*c).max(0) as f64).sum(), 2e8, "copies")?;
				let (from, copy) = repeat(&count);
				let copy = Col::Int(copy.into());
				let (o, on): (Geo, On) = match at.on {
					On::Mesh(Domain::Vertex) => {
						let m = g.mesh.as_ref().unwrap();
						(loose_copies(m, Domain::Vertex, &from).into(), at.on)
					}
					On::Mesh(x) => (loose_copies(g.mesh.as_ref().unwrap(), x, &from).into(), at.on),
					On::Point => {
						let c = g.curves.as_ref().unwrap();
						(Points { positions: r3d_nodes::field::gather(&c.positions, &from).into(), attrs: gather_attrs(&c.point, &from), materials: c.materials.clone(), ..Default::default() }.into(), On::Cloud)
					}
					On::Spline => (g.curves.as_ref().unwrap().gather(&from).into(), at.on),
					On::Cloud => (g.points.as_ref().unwrap().gather(&from).into(), at.on),
					On::Instance => (g.inst.as_ref().unwrap().gather(&from).into(), at.on),
				};
				parts.push(o.store(on, &name, copy));
			}
			put(r, n, "Geometry", join(&parts));
			r.out(n, "Duplicate Index", attribute(Kind::Int, &name));
			Ok(())
		},
	);
	reg(
		node("merge_by_distance", "Merge by Distance", "geometry").props([PropDef::choice("mode", &["all", "connected"]).desc("connected: only along edges")]).inputs([geo_in("Geometry"), selection(), S::float("Distance", 0.001).min(0.0)]).outputs([geo_in("Geometry")]),
		|r, n| {
			let (g, s, d) = (geo(r, n, "Geometry")?, sel(r, n)?, r.one::<f32>(n, "Distance")?);
			let along = r.ps(n, "mode") == "connected";
			let out = g.deep(&mut |g| {
				let mut o = g.clone();
				if let Some(m) = &g.mesh {
					let pick = vals::<bool>(&g.at(On::Mesh(Domain::Vertex)), &s);
					let root = if along {
						let short = m.edges.iter().filter(|e| pick[e[0] as usize] && pick[e[1] as usize] && m.positions[e[0] as usize].distance(m.positions[e[1] as usize]) <= d).copied();
						// one edge after the other, and never further than the distance from the vertex that stays
						let mut root: Vec<u32> = (0..m.verts() as u32).collect();
						let mut kids: FxHashMap<u32, Vec<u32>> = FxHashMap::default();
						for e in short {
							let (a, b) = (root[e[0] as usize].min(root[e[1] as usize]), root[e[0] as usize].max(root[e[1] as usize]));
							if a != b && m.positions[a as usize].distance(m.positions[b as usize]) <= d {
								let mut l = kids.remove(&b).unwrap_or_default();
								l.push(b);
								l.iter().for_each(|v| root[*v as usize] = a);
								kids.entry(a).or_default().extend(l);
							}
						}
						root
					} else {
						clusters(&m.positions, m.point_bvh(), d, &|i| pick[i])
					};
					if root.iter().enumerate().any(|(i, r)| *r != i as u32) {
						o.mesh = Some(Arc::new(weld(m, &root).into()));
					}
				}
				if let Some(p) = &g.points {
					let pick = vals::<bool>(&g.at(On::Cloud), &s);
					o.points = Some(Arc::new(merge_points(p, &clusters(&p.positions, p.bvh(), d, &|i| pick[i]))));
				}
				o
			});
			put(r, n, "Geometry", out);
			Ok(())
		},
	);
	reg(
		node("sort_elements", "Sort Elements", "geometry").desc("Another order of points, edges, faces, curves or instances").props([domains("point", &["corner"])]).inputs([geo_in("Geometry"), selection(), implied("Group ID", K::Int), implied("Sort Weight", K::Float)]).outputs([geo_in("Geometry")]),
		|r, n| {
			let (mut g, d, s) = (geo(r, n, "Geometry")?, dom(r, n), sel(r, n)?);
			let id = r.field(n, "Group ID", Kind::Int)?;
			let w = r.field_or(n, "Sort Weight", Field::index, Kind::Float)?;
			for on in g.places(d).into_iter().map(|a| a.on).collect::<Vec<_>>() {
				let at = g.at(on);
				let v = evaluate(&at, &[&s, &id, &w]);
				let (s, id, w) = (v[0].typed::<bool>(), v[1].typed::<i32>(), v[2].typed::<f32>());
				// unselected elements stay where they are
				let slots: Vec<u32> = (0..at.len() as u32).filter(|i| s.at(*i as usize)).collect();
				let mut l = slots.clone();
				l.sort_by(|a, b| id.at(*a as usize).cmp(&id.at(*b as usize)).then(w.at(*a as usize).total_cmp(&w.at(*b as usize))));
				let mut order: Vec<u32> = (0..at.len() as u32).collect();
				slots.iter().zip(l).for_each(|(a, b)| order[*a as usize] = b);
				g = reorder(&g, on, &order);
			}
			put(r, n, "Geometry", g);
			Ok(())
		},
	);
	reg(
		node("separate_components", "Separate Components", "geometry").inputs([geo_in("Geometry")]).outputs([geo_in("Mesh"), geo_in("Curve"), geo_in("Point Cloud"), geo_in("Volume"), geo_in("Instances")]),
		|r, n| {
			let g = geo(r, n, "Geometry")?;
			put(r, n, "Mesh", Geo { mesh: g.mesh, ..Default::default() });
			put(r, n, "Curve", Geo { curves: g.curves, ..Default::default() });
			put(r, n, "Point Cloud", Geo { points: g.points, ..Default::default() });
			put(r, n, "Volume", Geo { volume: g.volume, ..Default::default() });
			put(r, n, "Instances", Geo { inst: g.inst, ..Default::default() });
			Ok(())
		},
	);
	reg(node("geometry_to_instance", "Geometry to Instance", "geometry").desc("Every geometry plugged in becomes one instance, cheap to copy and to pick from").inputs([geo_in("Geometry").many()]).outputs([geo_in("Instances")]), |r, n| {
		let l: Vec<Source> = r.inputs(n, "Geometry")?.iter().filter_map(geo_of).map(|g| Source::Geo(Arc::new(g))).collect();
		let i = Instances { index: (0..l.len() as u32).collect(), matrix: vec![Mat4::IDENTITY; l.len()].into(), what: l, ..Default::default() };
		put(r, n, "Instances", if i.is_empty() { Geo::default() } else { i.into() });
		Ok(())
	});
	reg(
		node("split_to_instances", "Split to Instances", "geometry").desc("One instance per group of elements").props([domains("point", &["corner"])]).inputs([geo_in("Geometry"), selection(), implied("Group ID", K::Int)]).outputs([geo_in("Instances"), S::int("Group ID", 0)]),
		|r, n| {
			let (g, d, s, id) = (geo(r, n, "Geometry")?, dom(r, n), sel(r, n)?, r.field(n, "Group ID", Kind::Int)?);
			let mut ids: Vec<i32> = Vec::new();
			let mut seen = FxHashSet::default();
			let mut per: FxHashMap<i32, Vec<Geo>> = FxHashMap::default();
			for at in g.places(d) {
				let v = vals::<i32>(&at, &id);
				let part = match at.on {
					On::Mesh(_) => Geo { mesh: g.mesh.clone(), ..Default::default() },
					On::Point | On::Spline => Geo { curves: g.curves.clone(), ..Default::default() },
					On::Cloud => Geo { points: g.points.clone(), ..Default::default() },
					On::Instance => Geo { inst: g.inst.clone(), ..Default::default() },
				};
				let mut lists: FxHashMap<i32, Vec<u32>> = FxHashMap::default();
				for i in picked(&at, &s) {
					let k = v[i as usize];
					if seen.insert(k) {
						ids.push(k);
					}
					lists.entry(k).or_default().push(i);
				}
				limit(lists.len() as f64, 1e6, "groups")?;
				let n = at.len();
				let made: Vec<(i32, Geo)> = {
					use rayon::prelude::*;
					let l: Vec<_> = lists.into_iter().collect();
					l.into_par_iter()
						.map(|(k, l)| {
							let g = match at.on {
								On::Cloud => part.points.as_ref().unwrap().gather(&l).into(),
								On::Instance => part.inst.as_ref().unwrap().gather(&l).into(),
								On::Spline => part.curves.as_ref().unwrap().gather(&l).into(),
								_ => {
									let mut m = vec![false; n];
									l.iter().for_each(|i| m[*i as usize] = true);
									match at.on {
										On::Point => part.curves.as_ref().unwrap().keep_points(&m).into(),
										On::Mesh(on) => only(part.mesh.as_ref().unwrap(), on, &m).into(),
										_ => unreachable!(),
									}
								}
							};
							(k, g)
						})
						.collect()
				};
				for (k, g) in made {
					per.entry(k).or_default().push(g);
				}
			}
			ids.sort_unstable();
			let what: Vec<Source> = ids.iter().map(|k| Source::Geo(Arc::new(join(&per[k])))).collect();
			let name = secret(r, n, "group");
			let i = Instances { index: (0..what.len() as u32).collect(), matrix: vec![Mat4::IDENTITY; what.len()].into(), what, attrs: [(name.clone(), Col::Int(ids.into()))].into() };
			put(r, n, "Instances", if i.is_empty() { Geo::default() } else { i.into() });
			r.out(n, "Group ID", attribute(Kind::Int, &name));
			Ok(())
		},
	);
	reg(node("set_id", "Set ID", "geometry").desc("Numbers that stay with elements: random values go by them").inputs([geo_in("Geometry"), selection(), implied("ID", K::Int)]).outputs([geo_in("Geometry")]), |r, n| {
		let (mut g, s, id) = (geo(r, n, "Geometry")?, sel(r, n)?, r.field_or(n, "ID", Field::index, Kind::Int)?);
		let f = Field::select(&s, &Field::named(Kind::Int, "id"), &id);
		for on in g.places(Dom::Point).into_iter().chain(g.places(Dom::Instance)).map(|a| a.on).collect::<Vec<_>>() {
			let v = vals::<i32>(&g.at(on), &f);
			g = g.store(on, "id", Col::Int(v));
		}
		put(r, n, "Geometry", g);
		Ok(())
	});
	let show = PropDef::new("show", false).desc("Show this in the viewport in place of the result; renders are not touched");
	let more = |doc: &str| PropDef::new("items", Value::List(Vec::new())).desc(doc);
	for id in ["bake", "viewer"] {
		graph::register_dynamic(id, |_, _, n| {
			let d = defs::def(DefKind::Node, &n.kind).unwrap();
			let l = super::attributes::item_sockets(&d.get(&n.params, "items"));
			let with = |v: &[S], on: bool| v.iter().cloned().chain(l.iter().filter(|_| on).cloned()).collect();
			Sockets { inputs: with(&d.inputs, true), outputs: with(&d.outputs, n.kind == "bake") }
		});
	}
	reg(
		node("bake", "Bake", "geometry")
			.desc("Hands on what comes in, fields as values that stay with the geometry in front of them. Keeps the last result while nothing before it changes")
			.props([more("What goes through beside the geometry: [[name, kind], ...]")])
			.inputs([geo_in("Geometry")])
			.outputs([geo_in("Geometry")]),
		super::zones::bake,
	);
	reg(node("viewer", "Viewer", "geometry").desc("Shows what arrives here in the viewport").props([show, more("Values to look at: [[name, kind], ...]")]).inputs([geo_in("Geometry")]).outputs([geo_in("Geometry")]), |r, n| {
		let v = r.input(n, "Geometry")?;
		r.out(n, "Geometry", v);
		Ok(())
	});
	reg(node("set_geometry_name", "Set Geometry Name", "geometry").inputs([geo_in("Geometry"), S::new("Name", K::String, "")]).outputs([geo_in("Geometry")]), |r, n| {
		let mut g = geo(r, n, "Geometry")?;
		g.name = r.text(n, "Name")?.to_string();
		put(r, n, "Geometry", g);
		Ok(())
	});
	reg(
		node("warning", "Warning", "utility").props([PropDef::choice("type", &["warning", "error", "info"])]).inputs([S::bool("Show", true), S::new("Message", K::String, "")]).outputs([S::bool("Show", true)]),
		|r, n| {
			let show = r.one::<bool>(n, "Show")?;
			if show {
				let m = r.text(n, "Message")?;
				let error = r.ps(n, "type") == "error";
				r.tell(n, m.to_string(), error);
			}
			r.out(n, "Show", show);
			Ok(())
		},
	);
}
/// The selected elements and nothing else, not even loose ends.
fn only(m: &Shape, on: Domain, s: &[bool]) -> Mesh {
	let mut v = vec![false; m.verts()];
	let mut e = vec![false; m.edges.len()];
	let f;
	match on {
		Domain::Face => {
			f = s.to_vec();
			(0..m.faces()).filter(|i| s[*i]).for_each(|i| {
				m.face_range(i).for_each(|c| {
					v[m.corner_verts[c] as usize] = true;
					e[m.corner_edges[c] as usize] = true;
				})
			});
		}
		Domain::Edge => {
			e = s.to_vec();
			(0..e.len()).filter(|i| s[*i]).for_each(|i| m.edges[i].iter().for_each(|x| v[*x as usize] = true));
			f = (0..m.faces()).map(|i| m.face_range(i).all(|c| e[m.corner_edges[c] as usize])).collect();
		}
		_ => return keep(m, on, s, "all"),
	}
	super::mesh_edit::filter(m, &v, &e, &f)
}
