//! Values taken from another geometry: nearest things, rays, places on surfaces.
use super::*;
use crate::any_col;
use crate::bvh::Bvh;
use glam::{Vec3, Vec4};
use r3d_core::Domain;
use r3d_nodes::field::{Args, Block, Col, Elem};

/// Element `index` of a column; out of range gives zero.
pub(super) fn pick_from(values: Arr, index: &Field) -> Field {
	match values {
		Arr::One(c) => Field::one(c),
		Arr::Many(Col::Mat(b)) => index.map(move |i: i32| b.get(i.max(-1) as usize).copied().unwrap_or(glam::Mat4::ZERO)),
		Arr::Many(c) => any_col!(&c, b => {
			let b = b.clone();
			index.map(move |i: i32| if i < 0 { Default::default() } else { b.get(i as usize).copied().unwrap_or_default() })
		}),
	}
}
/// A triangle and the place on it, packed: number in two parts, two weights. No triangle: x is -1.
fn pack(prim: u32, w: Vec3) -> Vec4 {
	Vec4::new((prim >> 12) as f32, (prim & 4095) as f32, w.y, w.z)
}
fn unpack(v: Vec4) -> Option<(usize, Vec3)> {
	(v.x >= 0.0).then(|| (((v.x as usize) << 12) + v.y as usize, Vec3::new(1.0 - v.z - v.w, v.z, v.w)))
}
/// Values on the corners of a mesh, blended over the triangle found.
fn blend_on(g: &Geo, m: &Arc<Shape>, value: &Field, at: &Field) -> Field {
	let v = evaluate(&g.at(On::Mesh(Domain::Corner)), &[value]).pop().unwrap();
	match v {
		Arr::One(c) => Field::one(c),
		Arr::Many(Col::Mat(b)) => {
			let m = m.clone();
			at.map(move |v: Vec4| unpack(v).map_or(glam::Mat4::ZERO, |(t, w)| Blend::blend(m.tris().0[t].iter().zip(w.to_array()).map(|(i, w)| (b[*i as usize], w)))))
		}
		Arr::Many(c) => any_col!(&c, b => {
			let (b, m) = (b.clone(), m.clone());
			at.map(move |v: Vec4| match unpack(v) {
				Some((t, w)) => {
					let t = m.tris().0[t];
					Blend::blend((0..3).map(|i| (b[t[i] as usize], w[i])))
				}
				None => Default::default(),
			})
		}),
	}
}
fn valid(at: &Field) -> Field {
	at.map(|v: Vec4| v.x >= 0.0)
}
fn mesh_of(g: &Geo, r: &mut Run, n: &Node) -> Option<Arc<Shape>> {
	let m = g.mesh.clone().filter(|m| m.faces() > 0);
	if m.is_none() && !g.is_empty() {
		r.warn(n, "the target has no faces");
	}
	m
}
fn kernel<T: Elem>(args: Vec<Field>, f: impl Fn(&Args, usize) -> T + Send + Sync + 'static) -> Field {
	Field::kernel(T::KIND, args, move |a, o: &mut Block| T::block(o)[..a.n].iter_mut().enumerate().for_each(|(i, o)| *o = f(a, i)))
}

pub(super) fn init() {
	reg(
		node("proximity", "Geometry Proximity", "sample")
			.desc("The nearest place on another geometry")
			.props([PropDef::choice("target", &["faces", "edges", "points"])])
			.inputs([geo_in("Geometry"), implied("Group ID", K::Int).desc("Only look at the group that the sample asks for"), implied("Sample Position", K::Vector), S::int("Sample Group ID", 0)])
			.outputs([S::plain("Position", K::Vector), S::float("Distance", 0.0), S::bool("Is Valid", false)]),
		|r, n| {
			let g = geo(r, n, "Geometry")?;
			let g = if g.inst.is_some() { realize_all(&g, &look(r.host)) } else { g };
			let what = r.ps(n, "target");
			let p = r.field_or(n, "Sample Position", Field::position, Kind::Vec)?;
			let sid = r.field(n, "Sample Group ID", Kind::Int)?;
			let grouped = r.linked(n, "Group ID");
			let gid = r.field(n, "Group ID", Kind::Int)?;
			// (group per element, the tree and where its parts belong)
			type Target = (Box<dyn Fn(Vec3, i32) -> Option<(Vec3, f32)> + Send + Sync>,);
			let mut all: Vec<Target> = Vec::new();
			let ids = |at: At| -> Option<r3d_core::Buf<i32>> { grouped.then(|| vals::<i32>(&at, &gid)) };
			let find = |b: &Bvh, p: Vec3, ok: &dyn Fn(u32) -> bool| b.nearest(p, f32::INFINITY, ok).map(|x| (x.point, x.dist2));
			if let Some(m) = g.mesh.clone() {
				match what.as_str() {
					"faces" => {
						let id = ids(g.at(On::Mesh(Domain::Face)));
						all.push((Box::new(move |p, k| find(m.bvh(), p, &|t| id.as_ref().is_none_or(|id| id[m.tris().1[t as usize] as usize] == k))),));
					}
					"edges" => {
						let id = ids(g.at(On::Mesh(Domain::Edge)));
						all.push((Box::new(move |p, k| find(m.edge_bvh(), p, &|t| id.as_ref().is_none_or(|id| id[t as usize] == k))),));
					}
					_ => {
						let id = ids(g.at(On::Mesh(Domain::Vertex)));
						all.push((Box::new(move |p, k| find(m.point_bvh(), p, &|t| id.as_ref().is_none_or(|id| id[t as usize] == k))),));
					}
				}
			}
			if let Some(c) = g.points.clone().filter(|_| what == "points") {
				let id = ids(g.at(On::Cloud));
				all.push((Box::new(move |p, k| find(c.bvh(), p, &|t| id.as_ref().is_none_or(|id| id[t as usize] == k))),));
			}
			if let Some(c) = g.curves.clone().filter(|_| what != "faces") {
				// along the line, whatever its kind
				let e = c.evaluated();
				let mut seg = Vec::new();
				for i in 0..c.curves() {
					let r = e.range(i);
					for k in r.clone() {
						let next = if k + 1 < r.end { k + 1 } else if e.cyclic[i] { r.start } else { continue };
						seg.push([e.positions[k], e.positions[next], e.positions[next]]);
					}
				}
				let b = if what == "points" { Bvh::points(&c.positions) } else { Bvh::new(seg) };
				all.push((Box::new(move |p, _| find(&b, p, &|_| true)),));
			}
			if all.is_empty() && !g.is_empty() {
				r.warn(n, format!("the target has no {what}"));
			}
			let near = kernel(vec![p, sid], move |a, i| {
				let (p, k) = (a.get::<Vec3>(0)[i], a.get::<i32>(1)[i]);
				let best = all.iter().filter_map(|t| t.0(p, k)).min_by(|a, b| a.1.total_cmp(&b.1));
				best.map_or(Vec4::new(0.0, 0.0, 0.0, -1.0), |(q, d)| q.extend(d.sqrt()))
			});
			r.out(n, "Position", near.map(|v: Vec4| v.truncate()));
			r.out(n, "Distance", near.map(|v: Vec4| v.w.max(0.0)));
			r.out(n, "Is Valid", near.map(|v: Vec4| v.w >= 0.0));
			Ok(())
		},
	);
	reg(
		node("raycast", "Raycast", "sample")
			.desc("Shoot a ray from every element at another geometry")
			.props([types(), PropDef::choice("mapping", &["interpolated", "nearest"])])
			.inputs([geo_in("Target Geometry"), S::plain("Attribute", K::Any), implied("Source Position", K::Vector), S::vector("Ray Direction", [0.0, 0.0, -1.0]), S::float("Ray Length", 100.0).min(0.0)])
			.outputs([S::bool("Is Hit", false), S::plain("Hit Position", K::Vector), S::plain("Hit Normal", K::Vector), S::float("Hit Distance", 0.0), S::plain("Attribute", K::Any)]),
		|r, n| {
			let g = geo(r, n, "Target Geometry")?;
			let g = if g.inst.is_some() { realize_all(&g, &look(r.host)) } else { g };
			let k = kind_of(r, n);
			let (p, d, l) = (r.field_or(n, "Source Position", Field::position, Kind::Vec)?, r.field(n, "Ray Direction", Kind::Vec)?, r.field(n, "Ray Length", Kind::Float)?);
			let Some(m) = mesh_of(&g, r, n) else {
				r.out(n, "Is Hit", false);
				return Ok(());
			};
			let near = r.ps(n, "mapping") == "nearest";
			let s = m.clone();
			let hit = kernel(vec![p.clone(), d.clone(), l.clone()], move |a, i| {
				let d = a.get::<Vec3>(1)[i].normalize_or_zero();
				match s.bvh().ray(a.get::<Vec3>(0)[i], d, a.get::<f32>(2)[i]) {
					Some(h) => {
						pack(h.prim, h.bary)
					}
					None => Vec4::new(-1.0, 0.0, 0.0, 0.0),
				}
			});
			let s = m.clone();
			let place = hit.map(move |v: Vec4| match unpack(v) {
				Some((t, w)) => {
					let t = s.tri(t);
					t[0] * w.x + t[1] * w.y + t[2] * w.z
				}
				None => Vec3::ZERO,
			});
			let s = m.clone();
			r.out(n, "Hit Normal", hit.map(move |v: Vec4| unpack(v).map_or(Vec3::ZERO, |(t, _)| s.face_normals()[s.tris().1[t] as usize])));
			let way = Field::zip3(&place, &p, &l, |a: Vec3, b: Vec3, l: f32| Vec4::new(a.distance(b), l, 0.0, 0.0));
			r.out(n, "Hit Distance", way.zip(&valid(&hit), |w: Vec4, ok: bool| if ok { w.x } else { w.y }));
			r.out(n, "Hit Position", place);
			r.out(n, "Is Hit", valid(&hit));
			if r.used(n, "Attribute") {
				let f = r.field(n, "Attribute", k)?;
				// the value of the nearest corner, not mixed
				let corner = |v: Vec4| match unpack(v) {
					Some((t, w)) => pack(t as u32, [Vec3::X, Vec3::Y, Vec3::Z][(0..3).max_by(|a, b| w[*a].total_cmp(&w[*b])).unwrap()]),
					None => v,
				};
				r.out(n, "Attribute", blend_on(&g, &m, &f, &if near { hit.map(corner) } else { hit }));
			}
			Ok(())
		},
	);
	reg(
		node("sample_index", "Sample Index", "sample")
			.desc("The value an element of another geometry has")
			.props([types(), domains("point", &[]), PropDef::new("clamp", false).desc("Numbers past the end take the last element")])
			.inputs([geo_in("Geometry"), S::plain("Value", K::Any), S::int("Index", 0)])
			.outputs([S::plain("Value", K::Any)]),
		|r, n| {
			let (g, d, k) = (geo(r, n, "Geometry")?, dom(r, n), kind_of(r, n));
			let (v, mut i) = (r.field(n, "Value", k)?, r.field(n, "Index", Kind::Int)?);
			let Some(at) = g.place(d) else {
				if !g.is_empty() {
					r.warn(n, "the geometry has no elements of this kind");
				}
				r.out(n, "Value", Field::one(Cell::zero(k)));
				return Ok(());
			};
			let len = r3d_nodes::field::Space::len(&at) as i32;
			if r.pb(n, "clamp") {
				i = i.map(move |i: i32| i.clamp(0, len - 1));
			}
			let v = evaluate(&at, &[&v]).pop().unwrap();
			let v = Arr::Many(v.col(len as usize));
			r.out(n, "Value", pick_from(v, &i));
			Ok(())
		},
	);
	reg(
		node("sample_nearest", "Sample Nearest", "sample").desc("Number of the nearest element").props([domains("point", &["curve", "instance"])]).inputs([geo_in("Geometry"), implied("Sample Position", K::Vector)]).outputs([S::int("Index", 0)]),
		|r, n| {
			let (g, d) = (geo(r, n, "Geometry")?, dom(r, n));
			let p = r.field_or(n, "Sample Position", Field::position, Kind::Vec)?;
			let out = match (&g.mesh, d) {
				(Some(m), Dom::Face) if m.faces() > 0 => {
					let m = m.clone();
					p.map(move |p: Vec3| m.bvh().nearest(p, f32::INFINITY, |_| true).map_or(-1, |x| m.tris().1[x.prim as usize] as i32))
				}
				(Some(m), Dom::Edge) => {
					let m = m.clone();
					p.map(move |p: Vec3| m.edge_bvh().nearest(p, f32::INFINITY, |_| true).map_or(-1, |x| x.prim as i32))
				}
				_ => match g.place(d) {
					Some(at) => {
						let b = Bvh::points(&at.positions());
						p.map(move |p: Vec3| b.nearest(p, f32::INFINITY, |_| true).map_or(-1, |x| x.prim as i32))
					}
					None => {
						if !g.is_empty() {
							r.warn(n, "the geometry has no elements of this kind");
						}
						Field::from(0i32)
					}
				},
			};
			r.out(n, "Index", out);
			Ok(())
		},
	);
	reg(
		node("sample_nearest_surface", "Sample Nearest Surface", "sample")
			.desc("The value at the nearest place of a surface")
			.props([types()])
			.inputs([geo_in("Mesh"), S::plain("Value", K::Any), implied("Group ID", K::Int), implied("Sample Position", K::Vector), S::int("Sample Group ID", 0)])
			.outputs([S::plain("Value", K::Any), S::bool("Is Valid", false)]),
		|r, n| {
			let (g, k) = (geo(r, n, "Mesh")?, kind_of(r, n));
			let v = r.field(n, "Value", k)?;
			let p = r.field_or(n, "Sample Position", Field::position, Kind::Vec)?;
			let sid = r.field(n, "Sample Group ID", Kind::Int)?;
			let gid = if r.linked(n, "Group ID") { Some(r.field(n, "Group ID", Kind::Int)?) } else { None };
			let Some(m) = mesh_of(&g, r, n) else {
				r.out(n, "Value", Field::one(Cell::zero(k)));
				r.out(n, "Is Valid", false);
				return Ok(());
			};
			let id = gid.map(|f| vals::<i32>(&g.at(On::Mesh(Domain::Face)), &f));
			let s = m.clone();
			let hit = kernel(vec![p, sid], move |a, i| {
				let k = a.get::<i32>(1)[i];
				let ok = |t: u32| id.as_ref().is_none_or(|id| id[s.tris().1[t as usize] as usize] == k);
				s.bvh().nearest(a.get::<Vec3>(0)[i], f32::INFINITY, ok).map_or(Vec4::new(-1.0, 0.0, 0.0, 0.0), |x| pack(x.prim, x.bary))
			});
			r.out(n, "Value", blend_on(&g, &m, &v, &hit));
			r.out(n, "Is Valid", valid(&hit));
			Ok(())
		},
	);
	reg(
		node("sample_uv_surface", "Sample UV Surface", "sample")
			.desc("The value where the UV map has a given place")
			.props([types()])
			.inputs([geo_in("Mesh"), S::plain("Value", K::Any), implied("Source UV Map", K::Vector), implied("Sample UV", K::Vector)])
			.outputs([S::plain("Value", K::Any), S::bool("Is Valid", false)]),
		|r, n| {
			let (g, k) = (geo(r, n, "Mesh")?, kind_of(r, n));
			let v = r.field(n, "Value", k)?;
			let uv = r.field_or(n, "Source UV Map", || Field::named(Kind::Vec, "uv"), Kind::Vec)?;
			let q = r.field_or(n, "Sample UV", || Field::named(Kind::Vec, "uv"), Kind::Vec)?;
			let Some(m) = mesh_of(&g, r, n) else {
				r.out(n, "Value", Field::one(Cell::zero(k)));
				r.out(n, "Is Valid", false);
				return Ok(());
			};
			let uv = vals::<Vec3>(&g.at(On::Mesh(Domain::Corner)), &uv);
			let t = &m.tris().0;
			let b = Bvh::new(par(t.len(), |i| t[i].map(|c| uv[c as usize].with_z(0.0))));
			let hit = q.map(move |p: Vec3| b.nearest(p.with_z(0.0), 1e-4, |_| true).map_or(Vec4::new(-1.0, 0.0, 0.0, 0.0), |x| pack(x.prim, x.bary)));
			r.out(n, "Value", blend_on(&g, &m, &v, &hit));
			r.out(n, "Is Valid", valid(&hit));
			Ok(())
		},
	);
}
