//! Loose points: making, scattering, turning into other things.
use super::*;
use crate::spline::Curves;
use glam::{IVec3, Quat, Vec3};
use r3d_core::{Domain, Mesh, attr};
use r3d_nodes::field::{Col, picked};
use r3d_nodes::tex::hash::{jenkins, unit};
use rayon::prelude::*;
use std::sync::atomic::{AtomicU8, Ordering};

/// The random numbers of the standard library of C (POSIX `drand48`), which the reference draws points with.
struct Drand(u64);
impl Drand {
	fn new(triangle: u32, seed: u32) -> Drand {
		Drand((jenkins([triangle, seed.wrapping_mul(5_383_843)]) as u64) << 16 | 0x330e)
	}
	#[inline(always)]
	fn f(&mut self) -> f32 {
		self.0 = self.0.wrapping_mul(0x5_deec_e66d).wrapping_add(0xb) & 0xffff_ffff_ffff;
		(self.0 >> 17) as f32 * (1.0 / 2147483648.0)
	}
}
/// Hash of the weights of a point: its name, together with the triangle.
fn name(u: f32, v: f32) -> u32 {
	jenkins([u, v, 1.0 - u - v].map(f32::to_bits))
}
/// Places on triangles: (triangle, weights of its first and second corner). They are where the reference puts them.
pub fn scatter(m: &Shape, density: &dyn Fn(usize) -> [f32; 3], seed: u32) -> Result<Vec<(u32, f32, f32)>> {
	let n = m.tris().0.len();
	let mean = |t: usize| density(t).iter().map(|x| if x.is_finite() { x.max(0.0) } else { 0.0 }).sum::<f32>() / 3.0;
	let want: Vec<f32> = (0..n)
		.map(|t| {
			let [a, b, c] = m.tri(t);
			(b - a).cross(c - a).length() * 0.5 * mean(t)
		})
		.collect();
	limit(want.iter().map(|x| *x as f64).sum(), 2e8, "points")?;
	// every triangle has its own numbers, so a point stays when others come and go
	let start = |t: usize| {
		let mut r = Drand::new(t as u32, seed);
		let k = want[t].floor();
		(k as u32 + (want[t] > 0.0 && r.f() < want[t] - k) as u32, r)
	};
	let sizes = par(n, |t| start(t).0);
	Ok(pieces(&sizes, |t, o: &mut [(u32, f32, f32)]| {
		let mut r = start(t).1;
		for o in o {
			let (u, v) = (r.f(), r.f());
			*o = if u + v > 1.0 { (t as u32, 1.0 - u, 1.0 - v) } else { (t as u32, u, v) };
		}
	}))
}
/// Which points stay when none may be closer than `r` to another: whoever comes first in the list stays
/// (all at once, after Luby's independent sets, with the place in the list as priority).
pub fn poisson(p: &[Vec3], r: f32) -> Vec<bool> {
	let n = p.len();
	if r <= 0.0 || n < 2 {
		return vec![true; n];
	}
	let inv = 1.0 / r;
	let cell = |p: Vec3| (p * inv).floor().as_ivec3();
	let mask = (n.next_power_of_two() - 1) as u32;
	let bucket = |c: IVec3| (c.x.wrapping_mul(73_856_093) ^ c.y.wrapping_mul(19_349_663) ^ c.z.wrapping_mul(83_492_791)) as u32 & mask;
	let keys = par(n, |i| bucket(cell(p[i])));
	let grid = Csr::new(mask as usize + 1, || keys.iter().enumerate().map(|(i, k)| (*k, i as u32)));
	// in the order of the buckets, so that neighbours lie together in memory
	let q: Vec<(Vec3, u32)> = par(n, |i| {
		let k = grid.list[i];
		(p[k as usize], k)
	});
	let state: Vec<AtomicU8> = (0..n).map(|_| AtomicU8::new(0)).collect();
	let mut open: Vec<u32> = (0..n as u32).collect();
	let r2 = r * r;
	while !open.is_empty() {
		open = open
			.par_chunks(2048)
			.flat_map_iter(|l| {
				l.iter().copied().filter(|&i| {
					let (x, first) = q[i as usize];
					let c = cell(x);
					let mut wait = false;
					for dz in -1..=1 {
						for dy in -1..=1 {
							for dx in -1..=1 {
								let b = bucket(c + IVec3::new(dx, dy, dz)) as usize;
								for j in grid.start[b]..grid.start[b + 1] {
									let (y, other) = q[j as usize];
									if other >= first || y.distance_squared(x) > r2 {
										continue;
									}
									match state[j as usize].load(Ordering::Relaxed) {
										1 => {
											state[i as usize].store(2, Ordering::Relaxed);
											return false;
										}
										0 => wait = true,
										_ => {}
									}
								}
							}
						}
					}
					if !wait {
						state[i as usize].store(1, Ordering::Relaxed);
					}
					wait
				})
			})
			.collect();
	}
	let mut keep = vec![false; n];
	for (i, s) in state.iter().enumerate() {
		keep[grid.list[i] as usize] = s.load(Ordering::Relaxed) == 1;
	}
	keep
}

/// Points where a grid says so, by the settings of a node that has them.
pub(super) fn points_in(r: &mut Run, n: &Node, v: &r3d_core::Grid) -> Result<Vec<Vec3>> {
	Ok(if r.ps(n, "mode") == "grid" {
		let step = r.one::<Vec3>(n, "Spacing")?.max(Vec3::splat(1e-4));
		let t = r.one::<f32>(n, "Threshold")?;
		let b = corners((Vec3::ZERO, v.dims.as_vec3())).map(|c| v.transform.transform_point3(c));
		let (a, z) = b.iter().fold((b[0], b[0]), |(a, z), p| (a.min(*p), z.max(*p)));
		let (lo, hi) = ((a / step).ceil().as_ivec3(), (z / step).floor().as_ivec3());
		let d = (hi - lo + 1).max(IVec3::ZERO);
		limit(d.x as f64 * d.y as f64 * d.z as f64, 1e9, "places")?;
		let probe = &super::volume::Probe::new(v, 0.0);
		(0..d.z)
			.into_par_iter()
			.flat_map_iter(|k| {
				(0..d.y * d.x).filter_map(move |i| {
					let p = (lo + IVec3::new(i % d.x, i / d.x, k)).as_vec3() * step;
					(probe.at(p) > t).then_some(p)
				})
			})
			.collect()
	} else {
		let (dens, seed) = (r.one::<f32>(n, "Density")?, r.one::<i32>(n, "Seed")? as u32 as u64);
		// every cell gives as many points as it holds
		let cell = v.transform.determinant().abs();
		let d = v.dims.as_ivec3();
		let total: f64 = v.data.iter().map(|x| x.max(0.0) as f64).sum::<f64>() * cell as f64 * dens as f64;
		limit(total, 2e8, "points")?;
		(0..d.z)
			.into_par_iter()
			.flat_map_iter(|k| {
				(0..d.y * d.x).flat_map(move |i| {
					let at = (k * d.y * d.x + i) as usize;
					let mut q = Rng::new(seed, at as u64);
					let c = (v.data[at].max(0.0) * cell * dens + q.f()).floor() as usize;
					let base = IVec3::new(i % d.x, i / d.x, k).as_vec3();
					(0..c).map(move |_| v.transform.transform_point3(base + q.f3()))
				})
			})
			.collect()
	})
}
pub(super) fn init() {
	reg(
		node("points", "Points", "points").desc("Loose points; position and radius may depend on the number").inputs([S::int("Count", 1).min(0.0), implied("Position", K::Vector), S::float("Radius", 0.1).min(0.0)]).outputs([geo_in("Points")]),
		|r, n| {
			let c = limit(r.one::<i32>(n, "Count")?.max(0) as f64, 2e8, "points")?;
			let (p, k) = (r.field(n, "Position", Kind::Vec)?, r.field(n, "Radius", Kind::Float)?);
			let v = evaluate(&r3d_nodes::field::Nothing(c), &[&p, &k]);
			let mut o = Points::new(v[0].typed::<Vec3>().buf(c));
			o.attrs.insert("radius".into(), v[1].col(c));
			put(r, n, "Points", o);
			Ok(())
		},
	);
	reg(
		node("distribute_points_on_faces", "Distribute Points on Faces", "points")
			.desc("Scatter points over a surface")
			.props([PropDef::choice("method", &["random", "poisson"]).desc("poisson: never closer than a distance")])
			.inputs([
				geo_in("Mesh"),
				selection(),
				S::float("Distance Min", 0.0).min(0.0).show_if("method=poisson"),
				S::float("Density Max", 10.0).min(0.0).show_if("method=poisson"),
				S::float("Density", 10.0).min(0.0).show_if("method=random").desc("Points per square unit"),
				S::factor("Density Factor", 1.0).show_if("method=poisson"),
				S::int("Seed", 0),
			])
			.outputs([geo_in("Points"), S::plain("Normal", K::Vector), S::plain("Rotation", K::Rotation)]),
		|r, n| {
			let disk = r.ps(n, "method") == "poisson";
			let g = realize_all(&geo(r, n, "Mesh")?, &look(r.host));
			let names = [secret(r, n, "normal"), secret(r, n, "rotation")];
			let seed = r.one::<i32>(n, "Seed")? as u32;
			let s = sel(r, n)?;
			let dens = if disk { r.field(n, "Density Max", Kind::Float)? } else { r.field(n, "Density", Kind::Float)? };
			let factor = if disk { r.field(n, "Density Factor", Kind::Float)? } else { 1.0f32.into() };
			let dist = if disk { r.one::<f32>(n, "Distance Min")? } else { 0.0 };
			let Some(m) = g.mesh.clone().filter(|m| m.faces() > 0) else {
				if !g.is_empty() {
					r.warn(n, "there are no faces to put points on");
				}
				put(r, n, "Points", Geo::default());
				return Ok(());
			};
			let at = g.at(On::Mesh(Domain::Corner));
			let faces = g.at(On::Mesh(Domain::Face));
			let pick = evaluate(&faces, &[&s]).pop().unwrap().typed::<bool>();
			// a corner of an unpicked face has no points, whatever its neighbours have
			let v = evaluate(&at, &[&dens, &factor]);
			let (d, f) = (v[0].typed::<f32>(), v[1].typed::<f32>());
			let (tris, of) = m.tris();
			let picked = |t: u32| pick.at(of[t as usize] as usize);
			// with a distance, points of unpicked faces push others away before they go
			let corners = |t: usize| if disk || picked(t as u32) { tris[t].map(|c| d.at(c as usize)) } else { [0.0; 3] };
			let mut pts = scatter(&m, &corners, seed)?;
			let place = |x: &(u32, f32, f32)| {
				let t = m.tri(x.0 as usize);
				t[0] * x.1 + t[1] * x.2 + t[2] * (1.0 - x.1 - x.2)
			};
			if disk {
				let p = par(pts.len(), |i| place(&pts[i]));
				let mut keep = poisson(&p, dist);
				keep.par_iter_mut().zip(&pts).for_each(|(k, x)| {
					let c = tris[x.0 as usize];
					let share = f.at(c[0] as usize) * x.1 + f.at(c[1] as usize) * x.2 + f.at(c[2] as usize) * (1.0 - x.1 - x.2);
					*k = *k && picked(x.0) && unit(name(x.1, x.2)) <= share;
				});
				// the last one takes the place of one that goes, from the end to the start
				for i in (0..pts.len()).rev().filter(|i| !keep[*i]) {
					pts.swap_remove(i);
				}
			}
			let k = pts.len();
			let mut o = Points::new(par(k, |i| place(&pts[i])));
			let rows = |by: &dyn Fn(u32) -> u32| -> Vec<([u32; 3], [f32; 3])> { pts.iter().map(|x| (tris[x.0 as usize].map(by), [x.1, x.2, 1.0 - x.1 - x.2])).collect() };
			let (mut on_v, mut on_c) = (None, None);
			for (name, a) in m.attrs.iter().filter(|a| !a.0.starts_with('.') && *a.0 != attr::NORMAL && !matches!(a.0.as_str(), attr::SHARP_FACE | attr::SHARP_EDGE | attr::SEAM | attr::MATERIAL)) {
				let c = col_of(&a.data);
				let v = match a.domain {
					Domain::Vertex => blend_rows(&c, on_v.get_or_insert_with(|| rows(&|c| m.corner_verts[c as usize]))),
					Domain::Face => c.gather(&pts.iter().map(|x| of[x.0 as usize]).collect::<Vec<_>>()),
					_ => blend_rows(&adapt(&m, &c, a.domain, Domain::Corner), on_c.get_or_insert_with(|| rows(&|c| c))),
				};
				o.attrs.insert(name.clone(), v);
			}
			o.attrs.insert("id".into(), Col::Int(par(k, |i| jenkins([name(pts[i].1, pts[i].2), pts[i].0]) as i32).into()));
			if r.used(n, "Normal") || r.used(n, "Rotation") {
				let fnrm = m.face_normals();
				let nn = par(k, |i| fnrm[of[pts[i].0 as usize] as usize]);
				if r.used(n, "Rotation") {
					o.attrs.insert(names[1].clone(), Col::Rot(par(k, |i| Quat::from_rotation_arc(Vec3::Z, nn[i])).into()));
				}
				o.attrs.insert(names[0].clone(), Col::Vec(nn.into()));
			}
			o.materials = m.mesh.materials.clone();
			put(r, n, "Points", if k == 0 { Geo::default() } else { o.into() });
			r.out(n, "Normal", attribute(Kind::Vec, &names[0]));
			r.out(n, "Rotation", attribute(Kind::Rot, &names[1]));
			Ok(())
		},
	);
	reg(
		node("distribute_points_in_volume", "Distribute Points in Volume", "points")
			.props([PropDef::choice("mode", &["random", "grid"]), PropDef::new("grid", "density").desc("Name of the grid to look at")])
			.inputs([geo_in("Volume"), S::float("Density", 1.0).min(0.0).show_if("mode=random"), S::int("Seed", 0).show_if("mode=random"), S::vector("Spacing", [0.3; 3]).show_if("mode=grid"), S::float("Threshold", 0.1).min(0.0).show_if("mode=grid")])
			.outputs([geo_in("Points")]),
		|r, n| {
			let g = geo(r, n, "Volume")?;
			let name = r.ps(n, "grid");
			let Some(v) = g.volume.as_ref().and_then(|v| v.grids.get(&name).or_else(|| v.grids.values().next())) else {
				if !g.is_empty() {
					r.warn(n, "there is no volume in this geometry");
				}
				put(r, n, "Points", Geo::default());
				return Ok(());
			};
			let p = points_in(r, n, v)?;
			put(r, n, "Points", if p.is_empty() { Geo::default() } else { Points::new(p).into() });
			Ok(())
		},
	);
	reg(node("points_to_vertices", "Points to Vertices", "points").inputs([geo_in("Points"), selection()]).outputs([geo_in("Mesh")]), |r, n| {
		let (g, s) = (geo(r, n, "Points")?, sel(r, n)?);
		let Some(p) = &g.points else {
			put(r, n, "Mesh", Geo { points: None, ..g });
			return Ok(());
		};
		let l = picked(&g.at(On::Cloud), &s);
		let p = if l.len() == p.len() { (**p).clone() } else { p.gather(&l) };
		let mut m = Mesh { positions: p.positions, materials: p.materials, ..Default::default() };
		for (k, c) in p.attrs {
			if let Some(d) = data_of(&c) {
				m.set_attr(&k, Domain::Vertex, d);
			}
		}
		put(r, n, "Mesh", Geo { points: None, mesh: Some(Arc::new(m.into())), ..g });
		Ok(())
	});
	reg(
		node("points_to_curves", "Points to Curves", "points").desc("Join the points of each group in the order of a weight").inputs([geo_in("Points"), S::int("Curve Group ID", 0), implied("Weight", K::Float)]).outputs([geo_in("Curves")]),
		|r, n| {
			let g = geo(r, n, "Points")?;
			let (id, w) = (r.field(n, "Curve Group ID", Kind::Int)?, r.field_or(n, "Weight", Field::index, Kind::Float)?);
			let Some(p) = &g.points else {
				put(r, n, "Curves", Geo { points: None, ..g });
				return Ok(());
			};
			let v = evaluate(&g.at(On::Cloud), &[&id, &w]);
			let (id, w) = (v[0].typed::<i32>(), v[1].typed::<f32>());
			let mut order: Vec<u32> = (0..p.len() as u32).collect();
			order.par_sort_by(|a, b| id.at(*a as usize).cmp(&id.at(*b as usize)).then(w.at(*a as usize).total_cmp(&w.at(*b as usize))));
			let mut off = vec![0u32];
			for i in 1..order.len() {
				if id.at(order[i] as usize) != id.at(order[i - 1] as usize) {
					off.push(i as u32);
				}
			}
			if !order.is_empty() {
				off.push(order.len() as u32);
			}
			let q = p.gather(&order);
			let c = Curves { positions: q.positions, offsets: off.into(), point: q.attrs, materials: q.materials, ..Default::default() };
			put(r, n, "Curves", Geo { points: None, curves: (c.curves() > 0).then(|| Arc::new(c)), ..g });
			Ok(())
		},
	);
	reg(node("set_point_radius", "Set Point Radius", "points").inputs([geo_in("Points"), selection(), S::float("Radius", 0.05).min(0.0)]).outputs([geo_in("Points")]), |r, n| {
		let (g, s, k) = (geo(r, n, "Points")?, sel(r, n)?, r.field(n, "Radius", Kind::Float)?);
		let g = match g.place(Dom::Point).filter(|a| a.on == On::Cloud) {
			Some(at) => {
				let f = Field::select(&s, &Field::named_or("radius", Cell::Float(0.05)), &k);
				let v = vals::<f32>(&at, &f);
				g.store(On::Cloud, "radius", Col::Float(v))
			}
			None => g,
		};
		put(r, n, "Points", g);
		Ok(())
	});
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn even_and_apart() {
		let m: Shape = super::super::mesh_make::grid(10.0, 10.0, 21, 21).into();
		let p = scatter(&m, &|_| [30.0; 3], 7).unwrap();
		assert!((p.len() as f32 - 3000.0).abs() < 200.0, "{}", p.len());
		let at = |x: &(u32, f32, f32)| {
			let t = m.tri(x.0 as usize);
			t[0] * x.1 + t[1] * x.2 + t[2] * (1.0 - x.1 - x.2)
		};
		let q: Vec<Vec3> = p.iter().map(at).collect();
		let half = q.iter().filter(|p| p.x < 0.0).count() as f32 / q.len() as f32;
		assert!((half - 0.5).abs() < 0.04);
		// a density that grows from left to right
		let c = m.tris().0.clone();
		let d = |t: usize| c[t].map(|c| m.positions[m.corner_verts[c as usize] as usize].x + 5.0);
		let n = scatter(&m, &d, 7).unwrap();
		assert!((n.len() as f32 - 500.0).abs() < 80.0, "{}", n.len());
		assert!(n.iter().filter(|x| at(x).x > 0.0).count() as f32 > 0.66 * n.len() as f32);
		// far enough apart, and no room for one more
		let k = poisson(&q, 0.4);
		let kept: Vec<Vec3> = q.iter().zip(&k).filter(|x| *x.1).map(|x| *x.0).collect();
		let near = |p: Vec3| kept.iter().map(|q| p.distance(*q)).filter(|d| *d > 0.0).fold(f32::MAX, f32::min);
		assert!(kept.iter().all(|p| near(*p) >= 0.4));
		assert!(q.iter().zip(&k).filter(|x| !x.1).all(|x| near(*x.0) <= 0.4));
	}
	/// Places measured in the reference: a square, 60 points per unit, seed 3.
	#[test]
	fn the_points_of_the_reference() {
		let m = Mesh::from_faces("Square", vec![Vec3::ZERO, Vec3::X, Vec3::new(1.0, 1.0, 0.0), Vec3::Y], &[[0u32, 1, 2, 3]]);
		let m: Shape = m.into();
		let p = scatter(&m, &|_| [60.0; 3], 3).unwrap();
		assert_eq!(p.len(), 60);
		let q: Vec<Vec3> = p.iter().map(|x| { let t = m.tri(x.0 as usize); t[0] * x.1 + t[1] * x.2 + t[2] * (1.0 - x.1 - x.2) }).collect();
		for (i, x, y) in [(0, 0.957120418548584, 0.4548110365867615), (1, 0.40326160192489624, 0.19180038571357727), (59, 0.14455364644527435, 0.671862781047821)] {
			assert!(q[i].distance(Vec3::new(x, y, 0.0)) < 1e-6, "{i}: {}", q[i]);
		}
		assert_eq!([0, 1, 59].map(|i| jenkins([name(p[i].1, p[i].2), p[i].0]) as i32), [1700034170, -1203392142, -922109194]);
		let mut l: Vec<usize> = (0..60).collect();
		let keep = poisson(&q, 0.1);
		(0..60).rev().filter(|i| !keep[*i]).for_each(|i| { l.swap_remove(i); });
		assert_eq!(l, [0, 1, 2, 33, 4, 5, 34, 7, 35, 47, 37, 11, 38, 39, 14, 15, 16, 17, 40, 19, 59, 52, 22, 50, 24, 44, 26, 27, 45, 46, 30, 31, 32]);
	}
}
