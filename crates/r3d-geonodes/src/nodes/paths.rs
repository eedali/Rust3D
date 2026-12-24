//! Shortest ways along edges.
use super::*;
use r3d_core::Domain;
use r3d_nodes::field::{Col, picked};
use std::cmp::Ordering;
use std::collections::BinaryHeap;

#[derive(PartialEq)]
struct Next(f32, u32);
impl Eq for Next {}
impl PartialOrd for Next {
	fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
		Some(self.cmp(o))
	}
}
impl Ord for Next {
	fn cmp(&self, o: &Self) -> Ordering {
		o.0.total_cmp(&self.0).then(o.1.cmp(&self.1))
	}
}
/// Dijkstra from all goals at once: for every vertex the next one on the way, and what the way costs.
fn search(m: &Shape, goal: &[bool], cost: &dyn Fn(usize) -> f32) -> (Vec<i32>, Vec<f32>) {
	let n = m.verts();
	let mut next: Vec<i32> = (0..n as i32).collect();
	let mut dist = vec![f32::INFINITY; n];
	let mut heap = BinaryHeap::new();
	for v in 0..n {
		if goal[v] {
			dist[v] = 0.0;
			heap.push(Next(0.0, v as u32));
		}
	}
	let ve = m.vert_edges();
	while let Some(Next(d, v)) = heap.pop() {
		if d > dist[v as usize] {
			continue;
		}
		for &e in ve.row(v as usize) {
			let [a, b] = m.edges[e as usize];
			let o = if a == v { b } else { a } as usize;
			let c = d + cost(e as usize).max(0.0);
			if c < dist[o] {
				dist[o] = c;
				next[o] = v as i32;
				heap.push(Next(c, o as u32));
			}
		}
	}
	(next, dist.into_iter().map(|d| if d.is_finite() { d } else { 0.0 }).collect())
}
/// Follow the next-vertex numbers from a start until they stay, repeat or go nowhere.
fn follow(next: &[i32], v: u32) -> Vec<u32> {
	let mut l = vec![v];
	let mut seen = rustc_hash::FxHashSet::default();
	seen.insert(v);
	while let Some(k) = next.get(*l.last().unwrap() as usize).copied().filter(|k| *k >= 0 && (*k as usize) < next.len()) {
		if !seen.insert(k as u32) {
			break;
		}
		l.push(k as u32);
	}
	l
}

pub(super) fn init() {
	reg(
		node("shortest_edge_paths", "Shortest Edge Paths", "mesh read")
			.desc("From every vertex the next step on the cheapest way to one of the end vertices")
			.inputs([S::bool("End Vertex", false), S::float("Edge Cost", 1.0)])
			.outputs([S::int("Next Vertex Index", 0), S::float("Total Cost", 0.0)]),
		|r, n| {
			let (goal, cost) = (r.field(n, "End Vertex", Kind::Bool)?, r.field(n, "Edge Cost", Kind::Float)?);
			let out = |kind: Kind, col: fn(Vec<i32>, Vec<f32>) -> Col| {
				let (goal, cost) = (goal.clone(), cost.clone());
				asks(kind, "", move |at| {
					let (m, d) = at.mesh()?;
					let goal = vals::<bool>(&at.geo.at(On::Mesh(Domain::Vertex)), &goal);
					let cost = evaluate(&at.geo.at(On::Mesh(Domain::Edge)), &[&cost]).pop().unwrap().typed::<f32>();
					let (next, dist) = search(m, &goal, &|e| cost.at(e));
					Some(Arr::Many(adapt(m, &col(next, dist), Domain::Vertex, d)))
				})
			};
			r.out(n, "Next Vertex Index", out(Kind::Int, |n, _| Col::Int(n.into())));
			r.out(n, "Total Cost", out(Kind::Float, |_, d| Col::Float(d.into())));
			Ok(())
		},
	);
	reg(
		node("edge_paths_to_curves", "Edge Paths to Curves", "mesh").inputs([geo_in("Mesh"), S::bool("Start Vertices", true), S::int("Next Vertex Index", -1)]).outputs([geo_in("Curves")]),
		|r, n| {
			let (s, k) = (r.field(n, "Start Vertices", Kind::Bool)?, r.field(n, "Next Vertex Index", Kind::Int)?);
			let g = out_of_mesh(r, n, "Mesh", |_, g, m| {
				let at = g.at(On::Mesh(Domain::Vertex));
				let next = vals::<i32>(&at, &k);
				let l: Vec<Vec<u32>> = picked(&at, &s).into_iter().map(|v| follow(&next, v)).filter(|l| l.len() > 1).collect();
				let c = super::mesh_ops::curves_through(m, &l, &[]);
				Ok(Geo { curves: (c.curves() > 0).then(|| Arc::new(c)), ..Default::default() })
			})?;
			put(r, n, "Curves", g);
			Ok(())
		},
	);
	reg(
		node("edge_paths_to_selection", "Edge Paths to Selection", "mesh read").inputs([S::bool("Start Vertices", true), S::int("Next Vertex Index", -1)]).outputs([S::bool("Selection", false)]),
		|r, n| {
			let (s, k) = (r.field(n, "Start Vertices", Kind::Bool)?, r.field(n, "Next Vertex Index", Kind::Int)?);
			let f = asks(Kind::Bool, "", move |at| {
				let (m, d) = at.mesh()?;
				let verts = at.geo.at(On::Mesh(Domain::Vertex));
				let next = vals::<i32>(&verts, &k);
				let mut on = vec![false; m.edges.len()];
				let ve = m.vert_edges();
				let mut done = vec![false; m.verts()];
				for v in picked(&verts, &s) {
					for w in follow(&next, v).windows(2) {
						if std::mem::replace(&mut done[w[0] as usize], true) {
							break;
						}
						if let Some(e) = ve.row(w[0] as usize).iter().find(|e| m.edges[**e as usize].contains(&w[1])) {
							on[*e as usize] = true;
						}
					}
				}
				Some(Arr::Many(adapt(m, &Col::Bool(on.into()), Domain::Edge, d)))
			});
			r.out(n, "Selection", f);
			Ok(())
		},
	);
}
