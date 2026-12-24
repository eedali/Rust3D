//! Questions about neighbours in a mesh.
use super::mesh_edit::{face_groups, islands};
use super::*;
use r3d_core::{Buf, Domain};
use r3d_nodes::field::Col;

/// A query by element number: `f` answers for the whole mesh and all numbers asked.
fn query(r: &mut Run, n: &Node, out: &str, kind: Kind, args: Vec<Field>, f: impl Fn(&Shape, &[Arr], usize) -> Arr + Send + Sync + 'static) {
	let v = asks(kind, "", move |at| {
		let (m, _) = at.mesh()?;
		let a = evaluate(at, &args.iter().collect::<Vec<_>>());
		Some(f(m, &a, r3d_nodes::field::Space::len(at)))
	});
	r.out(n, out, v);
}
/// Corners of an element sorted by weight, and the one with a given number.
fn sorted(r: &mut Run, n: &Node, index: &str, outs: [&str; 2], own: Domain, rows: fn(&Shape) -> &Csr, of: Domain) -> Result<()> {
	let i = r.field_or(n, index, Field::index, Kind::Int)?;
	let (w, k) = (r.field(n, "Weights", Kind::Float)?, r.field(n, "Sort Index", Kind::Int)?);
	let (i2, w2) = (i.clone(), w.clone());
	let f = asks(Kind::Int, "", move |at| {
		let (m, _) = at.mesh()?;
		let len = r3d_nodes::field::Space::len(at);
		let a = evaluate(at, &[&i, &k]);
		let (i, k) = (a[0].typed::<i32>(), a[1].typed::<i32>());
		let same = w2.is_constant();
		let w = evaluate(&at.geo.at(On::Mesh(of)), &[&w]).pop().unwrap().typed::<f32>();
		let c = rows(m);
		let total = m.domain_len(own) as i32;
		Some(Arr::from(par(len, |x| {
			let e = i.at(x);
			if e < 0 || e >= total {
				return 0;
			}
			let row = c.row(e as usize);
			if row.is_empty() {
				return 0;
			}
			let at = k.at(x).rem_euclid(row.len() as i32) as usize;
			if same {
				return row[at] as i32;
			}
			let mut l = row.to_vec();
			l.sort_by(|a, b| w.at(*a as usize).total_cmp(&w.at(*b as usize)));
			l[at] as i32
		})))
	});
	r.out(n, outs[0], f);
	let i = i2;
	query(r, n, outs[1], Kind::Int, vec![i], move |m, a, len| {
		let (i, c, total) = (a[0].typed::<i32>(), rows(m), m.domain_len(own) as i32);
		Arr::from(par(len, |x| {
			let e = i.at(x);
			if e < 0 || e >= total { 0 } else { c.row(e as usize).len() as i32 }
		}))
	});
	Ok(())
}
fn ints(r: &mut Run, n: &Node, out: &str, on: Domain, key: &str, f: impl Fn(&Shape, usize) -> i32 + Send + Sync + 'static) {
	r.out(n, out, of_mesh(Kind::Int, key, on, move |m| Arr::from(par(m.domain_len(on), |i| f(m, i)))));
}
/// Numbers and counts that mean nothing on other elements: they are 0 there.
fn own_ints(r: &mut Run, n: &Node, out: &str, on: Domain, key: &str, f: impl Fn(&Shape, usize) -> i32 + Send + Sync + 'static) {
	r.out(n, out, asks(Kind::Int, format!("own {key}"), move |at| at.mesh().filter(|x| x.1 == on).map(|(m, _)| Arr::from(par(m.domain_len(on), |i| f(m, i))))));
}
fn floats(r: &mut Run, n: &Node, out: &str, on: Domain, key: &str, f: impl Fn(&Shape, usize) -> f32 + Send + Sync + 'static) {
	r.out(n, out, of_mesh(Kind::Float, key, on, move |m| Arr::from(par(m.domain_len(on), |i| f(m, i)))));
}
/// Angle between the two faces at an edge: positive where the surface bulges.
fn edge_angle(m: &Shape, e: usize) -> f32 {
	let row = m.edge_corners().row(e);
	let [a, b] = row else { return 0.0 };
	let (cf, fnrm) = (m.corner_face(), m.face_normals());
	let (fa, fb) = (cf[*a as usize] as usize, cf[*b as usize] as usize);
	let (na, nb) = (fnrm[fa], fnrm[fb]);
	// the edge runs forwards in face a, so what lies across it is to its right
	let d = m.positions[m.corner_verts[m.next(*a as usize)] as usize] - m.positions[m.corner_verts[*a as usize] as usize];
	let s = na.cross(nb).dot(d.normalize_or_zero());
	na.cross(nb).length().atan2(na.dot(nb)) * if s < 0.0 { -1.0 } else { 1.0 }
}
fn index_in(name: &str) -> S {
	implied(name, K::Int)
}
/// The field `f` of an index, computed by a plain function of the mesh.
fn lookup(r: &mut Run, n: &Node, index: &str, outs: &[(&str, fn(&Shape, usize) -> i32)], own: Domain) -> Result<()> {
	let i = r.field_or(n, index, Field::index, Kind::Int)?;
	for (o, f) in outs {
		let f = *f;
		query(r, n, o, Kind::Int, vec![i.clone()], move |m, a, len| {
			let (i, total) = (a[0].typed::<i32>(), m.domain_len(own) as i32);
			Arr::from(par(len, |x| {
				let e = i.at(x);
				if e < 0 || e >= total { 0 } else { f(m, e as usize) }
			}))
		});
	}
	Ok(())
}

pub(super) fn init() {
	let pick = || [S::float("Weights", 0.0).desc("Order in which they are counted"), S::int("Sort Index", 0)];
	reg(node("corners_of_edge", "Corners of Edge", "mesh topology").inputs([index_in("Edge Index")]).inputs(pick()).outputs([S::int("Corner Index", 0), S::int("Total", 0)]), |r, n| {
		sorted(r, n, "Edge Index", ["Corner Index", "Total"], Domain::Edge, |m| m.edge_corners(), Domain::Corner)
	});
	reg(node("corners_of_vertex", "Corners of Vertex", "mesh topology").inputs([index_in("Vertex Index")]).inputs(pick()).outputs([S::int("Corner Index", 0), S::int("Total", 0)]), |r, n| {
		sorted(r, n, "Vertex Index", ["Corner Index", "Total"], Domain::Vertex, |m| m.vert_corners(), Domain::Corner)
	});
	reg(node("edges_of_vertex", "Edges of Vertex", "mesh topology").inputs([index_in("Vertex Index")]).inputs(pick()).outputs([S::int("Edge Index", 0), S::int("Total", 0)]), |r, n| {
		sorted(r, n, "Vertex Index", ["Edge Index", "Total"], Domain::Vertex, |m| m.vert_edges(), Domain::Edge)
	});
	reg(node("corners_of_face", "Corners of Face", "mesh topology").inputs([index_in("Face Index")]).inputs(pick()).outputs([S::int("Corner Index", 0), S::int("Total", 0)]), |r, n| {
		let i = r.field_or(n, "Face Index", Field::index, Kind::Int)?;
		let (w, k) = (r.field(n, "Weights", Kind::Float)?, r.field(n, "Sort Index", Kind::Int)?);
		query(r, n, "Total", Kind::Int, vec![i.clone()], |m, a, len| {
			let i = a[0].typed::<i32>();
			Arr::from(par(len, |x| if i.at(x) < 0 || i.at(x) >= m.faces() as i32 { 0 } else { m.face_range(i.at(x) as usize).len() as i32 }))
		});
		let f = asks(Kind::Int, "", move |at| {
			let (m, _) = at.mesh()?;
			let a = evaluate(at, &[&i, &k]);
			let (i, k) = (a[0].typed::<i32>(), a[1].typed::<i32>());
			let w = evaluate(&at.geo.at(On::Mesh(Domain::Corner)), &[&w]).pop().unwrap();
			let same = matches!(w, Arr::One(_));
			let w = w.typed::<f32>();
			Some(Arr::from(par(r3d_nodes::field::Space::len(at), |x| {
				let f = i.at(x);
				if f < 0 || f >= m.faces() as i32 {
					return 0;
				}
				let row = m.face_range(f as usize);
				let j = k.at(x).rem_euclid(row.len() as i32) as usize;
				if same {
					return (row.start + j) as i32;
				}
				let mut l: Vec<usize> = row.collect();
				l.sort_by(|a, b| w.at(*a).total_cmp(&w.at(*b)));
				l[j] as i32
			})))
		});
		r.out(n, "Corner Index", f);
		Ok(())
	});
	reg(node("edges_of_corner", "Edges of Corner", "mesh topology").inputs([index_in("Corner Index")]).outputs([S::int("Next Edge Index", 0), S::int("Previous Edge Index", 0)]), |r, n| {
		lookup(r, n, "Corner Index", &[("Next Edge Index", |m, c| m.corner_edges[c] as i32), ("Previous Edge Index", |m, c| m.corner_edges[m.prev(c)] as i32)], Domain::Corner)
	});
	reg(node("face_of_corner", "Face of Corner", "mesh topology").inputs([index_in("Corner Index")]).outputs([S::int("Face Index", 0), S::int("Index in Face", 0)]), |r, n| {
		lookup(r, n, "Corner Index", &[("Face Index", |m, c| m.corner_face()[c] as i32), ("Index in Face", |m, c| c as i32 - m.face_offsets[m.corner_face()[c] as usize] as i32)], Domain::Corner)
	});
	reg(node("vertex_of_corner", "Vertex of Corner", "mesh topology").inputs([index_in("Corner Index")]).outputs([S::int("Vertex Index", 0)]), |r, n| lookup(r, n, "Corner Index", &[("Vertex Index", |m, c| m.corner_verts[c] as i32)], Domain::Corner));
	reg(node("offset_corner_in_face", "Offset Corner in Face", "mesh topology").inputs([index_in("Corner Index"), S::int("Offset", 0)]).outputs([S::int("Corner Index", 0)]), |r, n| {
		let (i, o) = (r.field_or(n, "Corner Index", Field::index, Kind::Int)?, r.field(n, "Offset", Kind::Int)?);
		query(r, n, "Corner Index", Kind::Int, vec![i, o], |m, a, len| {
			let (i, o) = (a[0].typed::<i32>(), a[1].typed::<i32>());
			Arr::from(par(len, |x| {
				let c = i.at(x);
				if c < 0 || c >= m.corners() as i32 {
					return 0;
				}
				let f = m.face_range(m.corner_face()[c as usize] as usize);
				(f.start as i32) + (c - f.start as i32 + o.at(x)).rem_euclid(f.len() as i32)
			}))
		});
		Ok(())
	});

	// ---- measures
	reg(node("edge_angle", "Edge Angle", "mesh read").outputs([S::float("Unsigned Angle", 0.0), S::float("Signed Angle", 0.0).desc("Positive where the surface bulges")]), |r, n| {
		floats(r, n, "Signed Angle", Domain::Edge, "edge angle", edge_angle);
		floats(r, n, "Unsigned Angle", Domain::Edge, "edge angle abs", |m, e| edge_angle(m, e).abs());
		Ok(())
	});
	reg(node("edge_neighbors", "Edge Neighbors", "mesh read").outputs([S::int("Face Count", 0)]), |r, n| {
		ints(r, n, "Face Count", Domain::Edge, "edge faces", |m, e| m.edge_corners().row(e).len() as i32);
		Ok(())
	});
	reg(node("edge_vertices", "Edge Vertices", "mesh read").outputs([S::int("Vertex Index 1", 0), S::int("Vertex Index 2", 0), S::plain("Position 1", K::Vector), S::plain("Position 2", K::Vector)]), |r, n| {
		for (k, a, b) in [(0, "Vertex Index 1", "Position 1"), (1, "Vertex Index 2", "Position 2")] {
			own_ints(r, n, a, Domain::Edge, &format!("edge vert {k}"), move |m, e| m.edges[e][k] as i32);
			r.out(n, b, of_mesh(Kind::Vec, format!("edge pos {k}"), Domain::Edge, move |m| Arr::from(par(m.edges.len(), |e| m.positions[m.edges[e][k] as usize]))));
		}
		Ok(())
	});
	reg(node("edge_length", "Edge Length", "mesh read").outputs([S::float("Length", 0.0)]), |r, n| {
		floats(r, n, "Length", Domain::Edge, "edge length", |m, e| m.positions[m.edges[e][0] as usize].distance(m.positions[m.edges[e][1] as usize]));
		Ok(())
	});
	reg(node("face_area", "Face Area", "mesh read").outputs([S::float("Area", 0.0)]), |r, n| {
		floats(r, n, "Area", Domain::Face, "face area", |m, f| m.face_area(f));
		Ok(())
	});
	reg(node("face_neighbors", "Face Neighbors", "mesh read").outputs([S::int("Vertex Count", 0), S::int("Face Count", 0)]), |r, n| {
		ints(r, n, "Vertex Count", Domain::Face, "face verts", |m, f| m.face_range(f).len() as i32);
		ints(r, n, "Face Count", Domain::Face, "face faces", |m, f| m.face_range(f).map(|c| m.edge_corners().row(m.corner_edges[c] as usize).len() as i32 - 1).sum());
		Ok(())
	});
	reg(node("vertex_neighbors", "Vertex Neighbors", "mesh read").outputs([S::int("Vertex Count", 0), S::int("Face Count", 0)]), |r, n| {
		own_ints(r, n, "Vertex Count", Domain::Vertex, "vert edges", |m, v| m.vert_edges().row(v).len() as i32);
		own_ints(r, n, "Face Count", Domain::Vertex, "vert faces", |m, v| m.vert_corners().row(v).len() as i32);
		Ok(())
	});
	reg(node("face_is_planar", "Is Face Planar", "mesh read").inputs([S::float("Threshold", 0.01).min(0.0).desc("Twice as far as the vertices may lie apart across the face")]).outputs([S::bool("Planar", false)]), |r, n| {
		let t = r.field(n, "Threshold", Kind::Float)?;
		let off = of_mesh(Kind::Float, "face bend", Domain::Face, |m| {
			Arr::from(par(m.faces(), |f| {
				let nn = m.face_normals()[f];
				let (a, b) = m.face_verts(f).iter().map(|v| m.positions[*v as usize].dot(nn)).fold((f32::MAX, f32::MIN), |(a, b), x| (a.min(x), b.max(x)));
				b - a
			}))
		});
		r.out(n, "Planar", field_on(Dom::Face, off.zip(&t, |a: f32, b: f32| a * 2.0 <= b)));
		Ok(())
	});
	reg(node("mesh_island", "Mesh Island", "mesh read").desc("Parts of the mesh that do not touch").outputs([S::int("Island Index", 0), S::int("Island Count", 0)]), |r, n| {
		r.out(
			n,
			"Island Index",
			asks(Kind::Int, "island", |at| {
				let (m, d) = at.mesh()?;
				let id = islands(m.verts(), m.edges.iter().copied()).0;
				// all of an element lies in one island, so its first vertex tells
				Some(Arr::from(par(m.domain_len(d), |i| {
					id[match d {
						Domain::Vertex => i,
						Domain::Edge => m.edges[i][0] as usize,
						Domain::Face => m.face_verts(i)[0] as usize,
						Domain::Corner => m.corner_verts[i] as usize,
					}] as i32
				})))
			}),
		);
		r.out(n, "Island Count", asks(Kind::Int, "islands", |at| at.mesh().map(|(m, _)| Arr::from(islands(m.verts(), m.edges.iter().copied()).1 as i32))));
		Ok(())
	});
	reg(node("edges_to_face_groups", "Edges to Face Groups", "mesh read").desc("Numbers for the regions that edges cut a surface into").inputs([S::bool("Boundary Edges", false)]).outputs([S::int("Face Group ID", 0)]), |r, n| {
		let b = r.field(n, "Boundary Edges", Kind::Bool)?;
		let f = asks(Kind::Int, "", move |at| {
			let (m, d) = at.mesh()?;
			let cut: Buf<bool> = vals::<bool>(&at.geo.at(On::Mesh(Domain::Edge)), &b);
			let id = face_groups(m, &|e| cut[e]).0;
			Some(Arr::Many(adapt(m, &Col::Int(par(id.len(), |i| id[i] as i32).into()), Domain::Face, d)))
		});
		r.out(n, "Face Group ID", f);
		Ok(())
	});
	reg(node("face_group_boundaries", "Face Group Boundaries", "mesh read").inputs([S::int("Face Group ID", 0)]).outputs([S::bool("Boundary Edges", false)]), |r, n| {
		let b = r.field(n, "Face Group ID", Kind::Int)?;
		let f = asks(Kind::Bool, "", move |at| {
			let (m, d) = at.mesh()?;
			let id = vals::<i32>(&at.geo.at(On::Mesh(Domain::Face)), &b);
			let (ec, cf) = (m.edge_corners(), m.corner_face());
			let on = par(m.edges.len(), |e| ec.row(e).windows(2).any(|w| id[cf[w[0] as usize] as usize] != id[cf[w[1] as usize] as usize]));
			Some(Arr::Many(adapt(m, &Col::Bool(on.into()), Domain::Edge, d)))
		});
		r.out(n, "Boundary Edges", f);
		Ok(())
	});
}
