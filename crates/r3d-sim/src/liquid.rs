//! Liquid: drops carry the motion, a grid takes the pressure out of it.
//!
//! Drops hand their velocity to the faces of the grid and take the change back (FLIP, Zhu & Bridson 2005), mixed with the
//! affine transfer of Jiang et al. (2015) that keeps rotation without noise. The surface lies between cells (ghost fluid
//! as in Enright et al. 2003), walls may cut cells. A second solve moves drops apart where they crowd and together where
//! they thin out (after Kugelstadt et al. 2019), so that a full glass stays full.
//!
//! Where a wall cuts off part of the reach of a drop, densities are measured against the room that is left. Drops are
//! kept in the order of their cells; slabs of the grid are summed apart and added in order, so threads change nothing.
use crate::collide::Colliders;
use crate::engine::{Set, Solver, Step, View};
use crate::fluid::{FAR, Feeds, Part, Pushes, Solids, SourceKind, Steps, Tank};
use crate::forces::{Fields, Weights};
use crate::frame::{Col, Frame};
use crate::grid::{Dim, Faces, Poisson, flow, place, spot, spread, tri};
use crate::rnd;
use anyhow::{Result, bail};
use glam::{IVec3, Mat3, Mat4, Vec3};
use half::f16;
use r3d_core::{AttrData, Domain, Mesh, attr};
use r3d_eval::VELOCITY;
use r3d_geom::modifier::{Geometry, ModCtx};
use rayon::prelude::*;
use std::sync::Arc;

/// Place in cells of the tank, velocity in cells per second, and how that changes with the place.
#[derive(Clone, Copy, Debug, Default)]
struct Drop {
	p: Vec3,
	v: Vec3,
	c: Mat3,
}
/// Spray flies, foam floats, bubbles rise.
#[derive(Clone, Copy, Debug)]
struct Fleck {
	p: Vec3,
	v: Vec3,
	life: f32,
	id: u32,
	kind: u8,
}
#[derive(Clone)]
struct Liquid {
	tank: Tank,
	part: Part,
	l: Vec<Drop>,
	u: Faces,
	/// distance to the surface at the centres, in cells, half a cell deep
	phi: Vec<f32>,
	/// share of the reach of a drop in this cell that no wall takes
	room: Arc<Vec<f32>>,
	room_of: (Part, usize),
	col: Colliders,
	feeds: Feeds,
	solids: Solids,
	flecks: Vec<Fleck>,
	made: u32,
	fill: usize,
	mesh: Option<(usize, f32, usize)>,
	points: bool,
	ids: u32,
	/// length of the last step
	last: f32,
}
/// Drops by slabs of this many slices.
const SLAB: usize = 4;
const N: usize = 2048;

pub fn make(step: &Step) -> Result<Box<dyn Solver>> {
	let s = step.set();
	let tank = Tank::new(step, &s)?;
	let part = Part::new(IVec3::ZERO, tank.n);
	let fill = s.i("fill").clamp(1, 4) as usize;
	let mut l = Liquid { part, l: Vec::new(), u: Default::default(), phi: Vec::new(), room: Arc::default(), room_of: (Part::default(), 0), col: Colliders::default(), feeds: Feeds::default(), solids: Solids::default(), flecks: Vec::new(), made: 0, fill, mesh: None, points: false, ids: 0, last: 0.0, tank };
	l.looks(&s);
	l.col.update(step, step.object(), &s);
	l.feeds.update(step, true);
	l.solids.update(&l.col, &l.tank, &l.part, 1.0, 0.0);
	l.feed(1.0, true, 0.0, 1.0);
	l.fit();
	l.solids.update(&l.col, &l.tank, &l.part, 1.0, 0.0);
	l.sort();
	l.u = [0, 1, 2].map(|_| vec![0.0; l.part.d.len()]);
	Ok(Box::new(l))
}

impl Solver for Liquid {
	fn step(&mut self, step: &Step) -> Result<()> {
		let s = step.set();
		self.looks(&s);
		self.tank.follow(step);
		self.col.update(step, step.object(), &s);
		self.feeds.update(step, true);
		self.solids.stale();
		let fields = Fields::gather(step, &s);
		let w = Weights::of(&s);
		let g = step.gravity() * w.gravity;
		let mut steps = Steps::new(&s, step.dt);
		let fall = g.length() / self.tank.h;
		loop {
			let fastest = self.l.par_iter().with_min_len(N).map(|d| d.v.abs().max_element()).reduce(|| 0.0, f32::max).min(1e6);
			// at most what it falls in the step that this gives
			let Some((a, b)) = steps.next(&self.u, 0.0f32.max(fastest - self.u.iter().map(|u| crate::grid::most(u)).fold(0.0, f32::max)) + (fall * s.f("cfl") * 0.5).sqrt().min(fall * step.dt)) else { break };
			self.go(&s, a, b, step.dt, g, &fields, &w)?;
		}
		Ok(())
	}
	fn show(&self) -> Frame {
		let t = &self.tank;
		let mut f = Frame::default().with("box", Col::F(t.out().to_cols_array().to_vec())).with("h", Col::F(vec![t.h]));
		let half = |v: &mut dyn Iterator<Item = Vec3>| Col::H(v.flat_map(|v| (v * t.h).to_array().map(|x| f16::from_f32(x).to_bits())).collect());
		if let Some((k, r, smooth)) = self.mesh {
			let (v, q) = self.surface(k, r, smooth);
			let off = Vec3::ONE - self.part.lo.as_vec3();
			let d = self.part.d;
			let vel: Vec<Vec3> = v.par_iter().with_min_len(N).map(|p| flow(&self.u, &d, *p + off)).collect();
			f = f.with("v", Col::V(v)).with("q", Col::U(q.into_iter().flatten().collect())).with("s", half(&mut vel.into_iter()));
		}
		if self.points {
			f = f.with("p", Col::V(self.l.iter().map(|d| d.p).collect())).with("pv", half(&mut self.l.iter().map(|d| d.v)));
		}
		if !self.flecks.is_empty() {
			f = f
				.with("fp", Col::V(self.flecks.iter().map(|d| d.p).collect()))
				.with("fv", half(&mut self.flecks.iter().map(|d| d.v)))
				.with("fk", Col::B(self.flecks.iter().map(|d| d.kind).collect()))
				.with("fi", Col::U(self.flecks.iter().map(|d| d.id).collect()))
				.with("fl", Col::F(self.flecks.iter().map(|d| d.life).collect()));
		}
		f
	}
	fn copy(&self) -> Box<dyn Solver> {
		Box::new(self.clone())
	}
	fn bytes(&self) -> usize {
		self.l.len() * size_of::<Drop>() + self.part.d.len() * 20 + self.flecks.len() * size_of::<Fleck>() + self.solids.dist.len() * 4 + self.solids.speed.len() * 12 + self.solids.open.iter().map(|o| o.len() * 4).sum::<usize>()
	}
}

impl Liquid {
	fn looks(&mut self, s: &Set) {
		let show = s.s("show");
		self.mesh = (show != "points").then(|| (s.i("mesh_detail").clamp(1, 4) as usize, s.f("mesh_radius"), s.i("mesh_smooth").max(0) as usize));
		self.points = show != "surface";
	}
	fn full(&self) -> f32 {
		(self.fill * self.fill * self.fill) as f32
	}
	/// The box round all drops.
	fn fit(&mut self) {
		let (lo, hi) = self.l.par_iter().with_min_len(N).fold(|| (Vec3::MAX, Vec3::MIN), |m, d| (m.0.min(d.p), m.1.max(d.p))).reduce(|| (Vec3::MAX, Vec3::MIN), |a, b| (a.0.min(b.0), a.1.max(b.1)));
		let (mut a, mut b) = if self.l.is_empty() { (IVec3::ZERO, IVec3::ONE) } else { (lo.floor().as_ivec3() - 4, hi.floor().as_ivec3() + 5) };
		let snap = IVec3::splat(8);
		a = (a.div_euclid(snap) * 8).max(IVec3::ZERO).min(self.tank.n - 1);
		b = ((b + 7).div_euclid(snap) * 8).min(self.tank.n).max(a + 1);
		let old = self.part;
		// smaller only when it is worth it: walls have to be looked at again
		let volume = |p: IVec3| p.as_vec3().element_product();
		if a.cmpge(old.lo).all() && b.cmple(old.hi()).all() && volume(b - a) > 0.7 * volume(old.size()) {
			return;
		}
		if !(a.cmpge(old.lo).all() && b.cmple(old.hi()).all()) {
			(a, b) = (a.min(old.lo), b.max(old.hi()));
		}
		self.part = Part::new(a, b);
	}
	fn cell(&self, p: Vec3) -> usize {
		let c = (p.floor().as_ivec3() - self.part.lo + 1).clamp(IVec3::ONE, self.part.size()).as_uvec3();
		self.part.d.at(c.x as usize, c.y as usize, c.z as usize)
	}
	fn sort(&mut self) {
		let mut k: Vec<(u32, u32)> = self.l.par_iter().with_min_len(N).enumerate().map(|(i, d)| (self.cell(d.p) as u32, i as u32)).collect();
		k.par_sort_unstable();
		self.l = k.par_iter().with_min_len(N).map(|k| self.l[k.1 as usize]).collect();
	}
	/// First drop of each slab of slices.
	fn slabs(&self) -> Vec<usize> {
		let s = self.part.d.slice() * SLAB;
		let n = self.part.d.0[2].div_ceil(SLAB);
		(0..=n).map(|i| self.l.partition_point(|d| self.cell(d.p) < i * s)).collect()
	}
	/// Work on slabs apart, then add them up slice by slice, always in the same order. `chans` numbers per cell.
	fn splat(&self, slabs: &[usize], chans: usize, f: impl Fn(&Drop, &Dim, usize, &mut [f32]) + Sync) -> Vec<f32> {
		// drops may have left their slab by a cell, and reach one further
		const EDGE: usize = 2;
		let d = self.part.d;
		let slice = d.slice() * chans;
		let parts: Vec<Vec<f32>> = slabs
			.par_windows(2)
			.enumerate()
			.map(|(b, w)| {
				if w[0] == w[1] {
					return Vec::new();
				}
				let mut a = vec![0.0f32; slice * (SLAB + 2 * EDGE)];
				self.l[w[0]..w[1]].iter().for_each(|p| f(p, &d, b * SLAB, &mut a));
				a
			})
			.collect();
		let mut out = vec![0.0f32; slice * d.0[2]];
		out.par_chunks_mut(slice).enumerate().for_each(|(z, o)| {
			let b = z / SLAB;
			for b in b.saturating_sub(1)..=(b + 1).min(parts.len() - 1) {
				let at = (z + EDGE) as isize - (b * SLAB) as isize;
				if at >= 0 && (at as usize) < SLAB + 2 * EDGE && !parts[b].is_empty() {
					o.iter_mut().zip(&parts[b][at as usize * slice..][..slice]).for_each(|(o, a)| *o += a);
				}
			}
		});
		out
	}
	/// How many drops weigh on each centre, as a share of a full cell.
	fn mass(&self, slabs: &[usize]) -> Vec<f32> {
		let off = Vec3::new(0.5, 0.5, 2.5) - self.part.lo.as_vec3();
		let full = 1.0 / self.full();
		self.splat(slabs, 1, |p, d, z, a| {
			let q = p.p + off - Vec3::Z * z as f32;
			let b = q.floor();
			let f = q - b;
			let i = b.x as usize + d.0[0] * (b.y as usize + d.0[1] * b.z as usize);
			spill(a, i, d, f, full);
		})
	}
	/// Hand the motion to the faces: weights, and mean speeds.
	fn hand(&self, slabs: &[usize]) -> (Faces, Faces) {
		let lo = self.part.lo.as_vec3();
		let mut w: Faces = Default::default();
		let mut u: Faces = Default::default();
		for a in 0..3 {
			let off = Vec3::ONE - spot(Some(a)) - lo + Vec3::Z * 2.0;
			let t = self.splat(slabs, 2, |p, d, z, o| {
				let q = p.p + off - Vec3::Z * z as f32;
				let b = q.floor();
				let f = q - b;
				let i = (b.x as usize + d.0[0] * (b.y as usize + d.0[1] * b.z as usize)) * 2;
				let row = Vec3::new(p.c.x_axis[a], p.c.y_axis[a], p.c.z_axis[a]);
				let v0 = p.v[a] - row.dot(f);
				let (sy, sz) = (d.0[0] * 2, d.slice() * 2);
				let (x, y, z) = ([1.0 - f.x, f.x], [1.0 - f.y, f.y], [1.0 - f.z, f.z]);
				for k in 0..8usize {
					let (m, n, l) = (k & 1, k >> 1 & 1, k >> 2);
					let w = x[m] * y[n] * z[l];
					let v = v0 + row.x * m as f32 + row.y * n as f32 + row.z * l as f32;
					let i = i + m * 2 + n * sy + l * sz;
					o[i] += w;
					o[i + 1] += w * v;
				}
			});
			w[a] = t.par_chunks(2).with_min_len(N).map(|t| t[0]).collect();
			u[a] = t.par_chunks(2).with_min_len(N).map(|t| if t[0] > 1e-6 { t[1] / t[0] } else { 0.0 }).collect();
		}
		(w, u)
	}
	/// Share of the reach of each centre that is not in a wall.
	fn room(&mut self) {
		let key = (self.part, Arc::as_ptr(&self.solids.open) as usize);
		if self.room_of == key && !self.room.is_empty() {
			return;
		}
		let d = self.part.d;
		let wall = self.part.walls(&self.tank);
		let s = &self.solids;
		let st = d.steps();
		let free = d.fill(|x, y, z| {
			let c = [x, y, z];
			for a in 0..3 {
				if (c[a] == 0 && wall[a * 2]) || (c[a] + 1 == d.0[a] && wall[a * 2 + 1]) {
					return 0.0;
				}
			}
			if s.dist.is_empty() || (0..3).any(|a| c[a] + 1 == d.0[a]) {
				return 1.0;
			}
			let i = d.at(x, y, z);
			let q = [i, i + 1, i + st[1], i + st[1] + 1, i + st[2], i + st[2] + 1, i + st[2] + st[1], i + st[2] + st[1] + 1].map(|i| s.dist[i]);
			(q.iter().sum::<f32>() / 8.0 + 0.5).clamp(0.0, 1.0)
		});
		// a drop reaches the centres round it with the weights of a hat: one eighth, three quarters, one eighth of a full cell
		let mut a = free;
		for s in st {
			let b = a.clone();
			let n = b.len();
			a.par_iter_mut().with_min_len(8192).enumerate().for_each(|(i, o)| *o = b[i] * 0.75 + (b[i.saturating_sub(s)] + b[(i + s).min(n - 1)]) * 0.125);
		}
		self.room = Arc::new(a);
		self.room_of = key;
	}

	#[allow(clippy::too_many_arguments)]
	fn go(&mut self, s: &Set, k0: f32, k: f32, frame: f32, g: Vec3, fields: &Fields, w: &Weights) -> Result<()> {
		let dt = (k - k0) * frame;
		self.feed(k, false, dt, 1.0 / frame);
		if self.l.len() > 200_000_000 {
			bail!("more than 200 million drops: lower the resolution");
		}
		self.fit();
		self.solids.update(&self.col, &self.tank, &self.part, k, 1.0 / frame);
		self.room();
		self.sort();
		let slabs = self.slabs();
		let d = self.part.d;
		let st = d.steps();
		// ---- where is it?
		let mass = self.mass(&slabs);
		let room = self.room.clone();
		let full: Vec<f32> = mass.par_iter().zip(room.par_iter()).with_min_len(N).map(|(m, r)| m / r.max(0.1)).collect();
		let solids = self.solids.clone();
		let open = &solids.open;
		let wet = |c: [usize; 3], i: usize| full[i] > 0.5 && (0..3).all(|a| c[a] > 0 && c[a] + 1 < d.0[a]) && (0..3).any(|a| open[a][i] > 0.0 || open[a][i + st[a]] > 0.0);
		let phi: Vec<f32> = d.fill(|x, y, z| { let i = d.at(x, y, z); if wet([x, y, z], i) { (0.5 - full[i]).clamp(-0.5, -1e-3) } else { (0.5 - full[i]).clamp(1e-3, 0.5) } });
		// ---- ties: to the neighbour, or to the surface between here and there
		let ties = [0, 1, 2].map(|a| d.fill(|x, y, z| { let i = d.at(x, y, z); if [x, y, z][a] > 0 && phi[i] < 0.0 && phi[i - st[a]] < 0.0 { open[a][i] } else { 0.0 } }));
		let theta = |i: usize, j: usize| (phi[i] / (phi[i] - phi[j])).clamp(0.1, 1.0);
		let mut air = vec![0.0f32; d.len()];
		d.inner(&mut air, |x, y, z, o| {
			let i = d.at(x, y, z);
			if phi[i] >= 0.0 {
				return;
			}
			let mut all = 0.0;
			for a in 0..3 {
				for (j, f) in [(i - st[a], i), (i + st[a], i + st[a])] {
					all += open[a][f];
					if phi[j] >= 0.0 {
						*o += open[a][f] / theta(i, j);
					}
				}
			}
			*o += all * 1e-6;
		});
		let mut solver = Poisson::new(d, &ties, &air, 0.5);
		// way of a solution: how it differs across a face
		let slope = |p: &[f32], a: usize, i: usize| -> f32 {
			let j = i - st[a];
			match (phi[j] < 0.0, phi[i] < 0.0) {
				(true, true) => p[i] - p[j],
				(true, false) => -p[j] / theta(j, i),
				(false, true) => p[i] / theta(i, j),
				_ => 0.0,
			}
		};
		// ---- even out crowds
		if dt > 0.0 {
			let mut b = vec![0.0f32; d.len()];
			d.inner(&mut b, |x, y, z, o| {
				let i = d.at(x, y, z);
				if phi[i] < 0.0 && room[i] > 0.2 {
					let e = full[i] - 1.0;
					// thin places are filled only inside
					let deep = e > 0.0 || st.iter().all(|s| (phi[i - s] < 0.0 || room[i - s] < 0.6) && (phi[i + s] < 0.0 || room[i + s] < 0.6));
					*o = if deep { e.clamp(-0.3, 0.5) * 0.5 } else { 0.0 };
				}
			});
			let mut p = Vec::new();
			solver.solve(&b, &mut p, 6, 0.05);
			let shift = [0, 1, 2].map(|a| d.fill(|x, y, z| { let i = d.at(x, y, z); if [x, y, z][a] == 0 || open[a][i] == 0.0 { 0.0 } else { -slope(&p, a, i) } }));
			let off = Vec3::ONE - self.part.lo.as_vec3();
			self.l.par_iter_mut().with_min_len(N).for_each(|l| l.p += flow(&shift, &d, l.p + off).clamp_length_max(0.4));
			self.keep_out(1.0);
		}
		// ---- drops to faces
		let (weight, old) = self.hand(&slabs);
		let mut known = weight.map(|w| w.into_par_iter().with_min_len(N).map(|w| (w > 1e-6) as u8).collect::<Vec<u8>>());
		// ---- push
		let pose = self.tank.pose(k);
		let g = pose.r.conjugate() * g / self.tank.h;
		let pushes = Pushes::new(fields, w, &self.tank, &self.part, k, frame, |p| flow(&old, &d, p));
		let soft = 1.0 - (-dt * 1.0).exp();
		// speeds stand halfway between the places of the drops (leapfrog), so that a fall is exact however long the steps are
		let kick = (self.last + dt) * 0.5;
		self.last = dt;
		let mut u = [0, 1, 2].map(|a| {
			let mut v = old[a].clone();
			d.change(&mut v, |x, y, z, o| {
				*o += g[a] * kick;
				if let Some(p) = &pushes {
					let (acc, wind) = p.at(Vec3::new(x as f32, y as f32, z as f32) + spot(Some(a)));
					*o += acc[a] * kick;
					// wind takes hold of the surface only
					let i = d.at(x, y, z);
					if p.windy && phi[i].max(if [x, y, z][a] > 0 { phi[i - st[a]] } else { 0.0 }) > -0.45 {
						*o += (wind[a] - *o) * soft;
					}
				}
			});
			v
		});
		let thick = s.f("viscosity") / (self.tank.h * self.tank.h) * dt;
		if thick > 1e-4 {
			self.thicken(&mut u, &known, thick, &solids);
		}
		// ---- pressure
		let mut b = vec![0.0f32; d.len()];
		d.inner(&mut b, |x, y, z, o| {
			let i = d.at(x, y, z);
			if phi[i] < 0.0 {
				let mut div = 0.0;
				for a in 0..3 {
					let j = i + st[a];
					let (wl, wh) = (open[a][i], open[a][j]);
					div += wh * u[a][j] - wl * u[a][i];
					if !solids.speed.is_empty() {
						div += (1.0 - wh) * solids.wall(a, j) - (1.0 - wl) * solids.wall(a, i);
					}
				}
				*o = -div;
			}
		});
		let mut p = Vec::new();
		solver.solve(&b, &mut p, 40, 1e-4);
		for a in 0..3 {
			let (k, u) = (&mut known[a], &mut u[a]);
			d.change(u, |x, y, z, o| {
				let i = d.at(x, y, z);
				if [x, y, z][a] == 0 || open[a][i] == 0.0 {
					*o = solids.wall(a, i);
				} else {
					*o -= slope(&p, a, i);
				}
			});
			// walls give no speed to what is beside them
			d.change(k, |x, y, z, o| {
				if [x, y, z][a] == 0 || open[a][d.at(x, y, z)] == 0.0 {
					*o = 0;
				}
			});
			let n = s.f("cfl").ceil() as usize + 2;
			spread(&d, u, k, n);
			let part = self.part;
			let wall = part.walls(&self.tank);
			d.change(u, |x, y, z, o| {
				let c = [x, y, z][a];
				if (c <= 1 && wall[a * 2]) || (c + 1 == d.0[a] && wall[a * 2 + 1]) {
					*o = 0.0;
				}
			});
		}
		// ---- faces to drops, and on
		let off = Vec3::ONE - self.part.lo.as_vec3();
		let keep = s.f("splash").clamp(0.0, 1.0);
		let u = &u;
		let old = &old;
		self.l.par_iter_mut().with_min_len(N).for_each(|l| {
			let q = l.p + off;
			let (new, c) = both(u, &d, q);
			let was = flow(old, &d, q);
			l.v = new + (l.v - was) * keep;
			l.c = c * (1.0 - keep);
			// second order through the middle of the way
			let m = flow(u, &d, (q + new * (dt * 0.5)).clamp(Vec3::ZERO, d.vec()));
			l.p += if solids.dist.is_empty() { m * dt } else { solids.way(q, m * dt) };
		});
		self.u = u.clone();
		self.phi = phi;
		self.keep_out(k);
		// what flows out of an open side is gone
		let n = self.tank.n.as_vec3();
		if self.tank.wall.iter().any(|w| !w) {
			self.l.retain(|l| l.p.cmpge(Vec3::ZERO).all() && l.p.cmplt(n).all());
		}
		if s.f("foam") > 0.0 || !self.flecks.is_empty() {
			self.foam(s, dt, g);
		}
		Ok(())
	}
	/// Out of walls and closed sides.
	fn keep_out(&mut self, _k: f32) {
		let n = self.tank.n.as_vec3();
		let wall = self.tank.wall;
		let off = Vec3::ONE - self.part.lo.as_vec3();
		let s = &self.solids;
		const GAP: f32 = 0.03;
		self.l.par_iter_mut().with_min_len(N).for_each(|l| {
			if !s.dist.is_empty() {
				for _ in 0..2 {
					let q = l.p + off;
					let h = s.at(q);
					if h >= GAP || h <= -FAR {
						break;
					}
					let e = 0.25;
					let g = Vec3::new(s.at(q + Vec3::X * e) - s.at(q - Vec3::X * e), s.at(q + Vec3::Y * e) - s.at(q - Vec3::Y * e), s.at(q + Vec3::Z * e) - s.at(q - Vec3::Z * e));
					l.p += g.normalize_or_zero() * (GAP - h).min(1.0);
				}
			}
			for a in 0..3 {
				if wall[a * 2] {
					l.p[a] = l.p[a].max(GAP);
				}
				if wall[a * 2 + 1] {
					l.p[a] = l.p[a].min(n[a] - GAP);
				}
			}
			if !l.p.is_finite() || !l.v.is_finite() {
				(l.p, l.v, l.c) = (l.p.clamp(Vec3::ZERO, n - GAP), Vec3::ZERO, Mat3::ZERO);
			}
		});
	}
	/// Honey: speeds even out between neighbours, and stand still at walls. Solved as a whole, so that no step is too long.
	fn thicken(&self, u: &mut Faces, known: &[Vec<u8>; 3], k: f32, solids: &Solids) {
		let d = self.part.d;
		let st = d.steps();
		for a in 0..3 {
			let (kn, open) = (&known[a], &solids.open[a]);
			let solid = |i: usize| open[i] == 0.0;
			let free = |i: usize| kn[i] != 0 && !solid(i);
			// a wall beside the way is only half a cell off
			let round = |i: usize| (0..3).flat_map(move |b| [i - st[b], i + st[b]].map(|j| (j, if a == b { 1.0 } else { 2.0 })));
			let inside = |c: [usize; 3]| (0..3).all(|b| c[b] > 0 && c[b] + 1 < d.0[b]);
			let ties = [0, 1, 2].map(|b| d.fill(|x, y, z| { let i = d.at(x, y, z); if [x, y, z][b] < 2 || !inside([x, y, z]) { 0.0 } else if free(i) && free(i - st[b]) { k } else { 0.0 } }));
			let mut own = vec![0.0f32; d.len()];
			let mut rhs = vec![0.0f32; d.len()];
			let v = &u[a];
			d.inner(&mut own, |x, y, z, o| {
				let i = d.at(x, y, z);
				if free(i) {
					*o = 1.0 + round(i).filter(|j| solid(j.0)).map(|j| j.1).sum::<f32>() * k;
				}
			});
			d.inner(&mut rhs, |x, y, z, o| {
				let i = d.at(x, y, z);
				if free(i) {
					*o = v[i] + round(i).filter(|j| solid(j.0)).map(|j| solids.wall(a, j.0) * j.1).sum::<f32>() * k;
				}
			});
			let mut x = Vec::new();
			Poisson::new(d, &ties, &own, 1.0).solve(&rhs, &mut x, 30, 1e-4);
			u[a].par_iter_mut().with_min_len(N).enumerate().for_each(|(i, u)| if own[i] > 0.0 { *u = x[i] });
		}
	}
	/// Sources and drains.
	fn feed(&mut self, k: f32, first: bool, dt: f32, per: f32) {
		let list = self.feeds.list.clone();
		let part = if first { Part::new(IVec3::ZERO, self.tank.n) } else {
			// where sources are there may be no drop yet
			match self.feeds.reach(&self.tank, k, |s| s.on && !s.start_only) {
				Some((a, b)) => Part::new(a.min(self.part.lo), b.max(self.part.hi())),
				None => return,
			}
		};
		let f = self.fill;
		let n3 = f * f * f;
		for (i, s) in list.iter().enumerate() {
			if !s.on || (s.start_only && !first) || (s.kind == SourceKind::Drain && first) {
				continue;
			}
			let Some(c) = self.feeds.cover(i, &self.tank, &part, k, 1, 0.0, per) else { continue };
			if c.cells.is_empty() {
				continue;
			}
			let d = part.d;
			let number = |p: Vec3| { let c = p.floor().as_ivec3() - part.lo + 1; if c.cmplt(IVec3::ONE).any() || c.cmpgt(part.size()).any() { usize::MAX } else { d.at(c.x as usize, c.y as usize, c.z as usize) } };
			let mut at = vec![u32::MAX; d.len()];
			c.cells.iter().enumerate().for_each(|(j, c)| at[c.0 as usize] = j as u32);
			if s.kind == SourceKind::Drain {
				self.l.retain(|l| { let i = number(l.p); i == usize::MAX || at[i] == u32::MAX || c.cells[at[i] as usize].1 < 0.5 });
				self.flecks.retain(|l| { let i = number(l.p); i == usize::MAX || at[i] == u32::MAX || c.cells[at[i] as usize].1 < 0.5 });
				continue;
			}
			// which corners of the covered cells have a drop already
			let mut taken = vec![0u64; c.cells.len()];
			let mut count = vec![0usize; c.cells.len()];
			let given = s.velocity != Vec3::ZERO || s.normal_speed != 0.0;
			let rate = 1.0 - (-dt * 60.0).exp();
			for l in &mut self.l {
				let i = number(l.p);
				if i != usize::MAX && at[i] != u32::MAX {
					let j = at[i] as usize;
					let q = ((l.p - l.p.floor()) * f as f32).as_uvec3().min(glam::UVec3::splat(f as u32 - 1)).as_usizevec3();
					taken[j] |= 1 << (q.x + f * (q.y + f * q.z));
					count[j] += 1;
					if given || c.speed[j] != Vec3::ZERO {
						l.v = l.v.lerp(c.speed[j], rate * c.cells[j].1);
					}
				}
			}
			let Some(shape) = self.feeds.shapes.list.iter().find(|x| x.id == s.id) else { continue };
			let whole = Part { lo: IVec3::ONE, d: Dim([1; 3]) };
			let out = whole.outward(&self.tank, k);
			let turn = self.made;
			self.made = self.made.wrapping_add(1);
			let (solids, off) = (&self.solids, Vec3::ONE - self.part.lo.as_vec3());
			let inside_part = |p: Vec3| { let q = p + off; q.cmpge(Vec3::ONE).all() && q.cmplt(self.part.d.vec() - 1.0).all() };
			let new: Vec<Vec<Drop>> = c
				.cells
				.par_iter()
				.enumerate()
				.with_min_len(64)
				.map(|(j, (i, w))| {
					let q = d.cell(*i as usize);
					let base = (IVec3::new(q[0] as i32, q[1] as i32, q[2] as i32) - 1 + part.lo).as_vec3();
					let mut l = Vec::new();
					let room = (n3 as f32 * w).ceil() as usize;
					for m in 0..n3 {
						if count[j] + l.len() >= room {
							break;
						}
						if taken[j] >> m & 1 > 0 {
							continue;
						}
						let r = |x: u32| 0.5 + (rnd(turn, *i * 8 + x, m as u32) - 0.5) * 0.7;
						let p = base + (Vec3::new((m % f) as f32, (m / f % f) as f32, (m / f / f) as f32) + Vec3::new(r(0), r(1), r(2))) / f as f32;
						if *w < 0.999 {
							let h = shape.contact(out(p), k, self.tank.h * 2.0);
							if shape.closed() && h.is_some_and(|h| h.dist > 0.0) || !shape.closed() && h.is_none_or(|h| h.dist.abs() > self.tank.h * 0.75) {
								continue;
							}
						}
						if inside_part(p) && solids.at(p + off) < 0.0 {
							continue;
						}
						l.push(Drop { p, v: c.speed[j], c: Mat3::ZERO });
					}
					l
				})
				.collect();
			self.l.extend(new.into_iter().flatten());
		}
	}
	/// Spray, foam and bubbles come up where drops fly apart and where waves break (after Ihmsen et al. 2012).
	fn foam(&mut self, s: &Set, dt: f32, g: Vec3) {
		let (rate, life) = (s.f("foam"), s.f("foam_life").max(1e-3));
		let d = self.part.d;
		let off = Vec3::ONE - self.part.lo.as_vec3();
		let (u, phi) = (&self.u, &self.phi);
		let h = self.tank.h;
		let depth = |p: Vec3| tri(phi, &d, p + off - 0.5);
		if rate > 0.0 {
			let turn = self.made;
			self.made = self.made.wrapping_add(1);
			let new: Vec<Fleck> = self
				.l
				.par_iter()
				.with_min_len(N)
				.enumerate()
				.filter_map(|(i, l)| {
					let e = depth(l.p);
					if e < -0.45 {
						return None;
					}
					// how much it goes its own way, and how fast, in metres per second
					let own = (l.v - flow(u, &d, l.p + off)).length() * h;
					let speed = l.v.length() * h;
					let chance = rate * dt * 4.0 * ((own - 0.1) / 1.0).clamp(0.0, 2.0) * ((speed - 0.5) / 2.0).clamp(0.0, 1.0);
					let r = |k: u32| rnd(turn ^ 0x5bd1, i as u32, k);
					(r(0) < chance).then(|| Fleck { p: l.p + (Vec3::new(r(1), r(2), r(3)) - 0.5) * 0.6, v: l.v, life: life * (0.5 + r(4)), id: 0, kind: 0 })
				})
				.collect();
			for mut f in new {
				f.id = self.ids;
				self.ids = self.ids.wrapping_add(1);
				self.flecks.push(f);
			}
		}
		let n = self.tank.n.as_vec3();
		let solids = &self.solids;
		self.flecks.par_iter_mut().with_min_len(N).for_each(|f| {
			let e = depth(f.p);
			let q = f.p + off;
			let around = flow(u, &d, q);
			f.kind = if e > 0.3 { 0 } else if e > -0.4 { 1 } else { 2 };
			match f.kind {
				0 => f.v += g * dt,
				1 => {
					f.v = around;
					f.life -= dt;
				}
				_ => f.v += (around - f.v) * (1.0 - (-dt * 20.0).exp()) - g * (dt * 1.5),
			}
			f.p += f.v * dt;
			if solids.at(f.p + off) < 0.0 {
				f.p -= f.v * dt;
				f.v *= -0.1;
			}
			f.p = f.p.clamp(Vec3::splat(0.02), n - 0.02);
		});
		self.flecks.retain(|f| f.life > 0.0 && f.p.is_finite());
	}
	/// The surface as a mesh, in cells of the tank: vertices and quads.
	fn surface(&self, k: usize, radius: f32, smooth: usize) -> (Vec<Vec3>, Vec<[u32; 4]>) {
		if self.l.is_empty() {
			return Default::default();
		}
		let d = self.part.d;
		// cells far inside need no look at their drops
		let full = self.full();
		let mut count = vec![0u32; d.len()];
		self.l.iter().for_each(|l| count[self.cell(l.p)] += 1);
		let mut thin: Vec<u8> = {
			let wall = self.part.walls(&self.tank);
			let s = &self.solids;
			d.fill(|x, y, z| {
				let c = [x, y, z];
				if (0..3).any(|a| c[a] == 0 || c[a] + 1 == d.0[a]) {
					return (0..3).any(|a| (c[a] == 0 && !wall[a * 2]) || (c[a] + 1 == d.0[a] && !wall[a * 2 + 1])) as u8;
				}
				let i = d.at(x, y, z);
				((count[i] as f32) < full * 0.5 && (s.dist.is_empty() || s.dist[i] > -1.0)) as u8
			})
		};
		let wider = |v: &mut Vec<u8>| {
			for s in d.steps() {
				let old = v.clone();
				v.par_iter_mut().with_min_len(8192).enumerate().for_each(|(i, o)| *o = old[i] | old[i.saturating_sub(s)] | old[(i + s).min(old.len() - 1)]);
			}
		};
		wider(&mut thin);
		let mut reached = thin.clone();
		wider(&mut reached);
		// nodes of the fine grid: one cell beyond the part on all sides
		let kf = k as f32;
		let nd = Dim(d.0.map(|n| (n - 2) * k + 2 * k + 1));
		let base = self.part.lo.as_vec3() - 1.0;
		let reach = 1.0f32;
		// share of the kernel that a wall leaves
		let share = |s: f32| { let t = s.clamp(-1.0, 1.0); let q = t * t; 0.5 + 0.5 * t * (1.0 - q * (4.0 / 3.0 - q * (6.0 / 5.0 - q * (4.0 / 7.0 - q / 9.0)))) / 0.406_349_2 };
		let whole = full * std::f32::consts::PI * 64.0 / 315.0;
		let slab = 8usize.max(2 * k + 2);
		let slice = nd.slice();
		let zn = nd.0[2];
		let slabs: Vec<usize> = (0..=zn.div_ceil(slab)).collect();
		// drops by slices of cells
		let cs = d.slice();
		let first: Vec<usize> = { let mut order = vec![0usize; d.0[2] + 1]; self.l.iter().for_each(|l| order[self.cell(l.p) / cs + 1] += 1); for i in 0..d.0[2] { order[i + 1] += order[i]; } order };
		let mut by: Vec<u32> = vec![0; self.l.len()];
		{
			let mut next = first.clone();
			self.l.iter().enumerate().for_each(|(i, l)| { let z = self.cell(l.p) / cs; by[next[z]] = i as u32; next[z] += 1; });
		}
		let mut phi = vec![0.0f32; nd.len()];
		let walls = self.tank.wall;
		let size = self.tank.n.as_vec3();
		let off = Vec3::ONE - self.part.lo.as_vec3();
		let drop = radius * 0.65 / self.fill as f32;
		phi.par_chunks_mut(slice * slab).zip(&slabs).for_each(|(o, b)| {
			let z0 = b * slab;
			let nz = o.len() / slice;
			let mut near = vec![9.0f32; o.len()];
			// cells whose drops reach these nodes
			let (c0, c1) = ((z0 / k).saturating_sub(2), ((z0 + nz) / k + 2).min(d.0[2]));
			for i in &by[first[c0]..first[c1]] {
				let l = &self.l[*i as usize];
				if reached[self.cell(l.p)] == 0 {
					continue;
				}
				let q = (l.p - base) * kf;
				let r = reach * kf;
				let (a, b) = ((q - r).ceil().max(Vec3::ZERO), (q + r).floor().min(nd.vec() - 1.0));
				let (za, zb) = ((a.z as usize).max(z0), (b.z as isize).min((z0 + nz) as isize - 1));
				for z in za as isize..=zb {
					for y in a.y as usize..=b.y as usize {
						let j = slice * (z as usize - z0) + nd.0[0] * y;
						let e = (y as f32 - q.y).powi(2) + (z as f32 - q.z).powi(2);
						for x in a.x as usize..=b.x as usize {
							let t = (e + (x as f32 - q.x).powi(2)) / (r * r);
							if t < 1.0 {
								let m = 1.0 - t;
								o[j + x] += m * m * m;
								near[j + x] = near[j + x].min(t);
							}
						}
					}
				}
			}
			for (j, o) in o.iter_mut().enumerate() {
				let (x, y, z) = (j % nd.0[0], j / nd.0[0] % nd.0[1], j / slice + z0);
				let i = d.at((x / k).min(d.0[0] - 1), (y / k).min(d.0[1] - 1), (z / k).min(d.0[2] - 1));
				let p = Vec3::new(x as f32, y as f32, z as f32) / kf + base;
				// how far outside the walls of the tank
				let mut beyond = -9.0f32;
				let mut room = 1.0;
				for a in 0..3 {
					for (w, s) in [(walls[a * 2], p[a]), (walls[a * 2 + 1], size[a] - p[a])] {
						if w {
							beyond = beyond.max(-s);
							room *= share(s);
						}
					}
				}
				if !self.solids.dist.is_empty() {
					let s = self.solids.at(p + off);
					beyond = beyond.max(-s);
					room *= share(s);
				}
				let mut f = if thin[i] == 0 {
					-1.0
				} else {
					let full = *o / whole / room.max(0.08);
					let body = (0.5 - full) / 1.23;
					let alone = near[j].sqrt() * reach - drop + (full - 0.25).max(0.0) * 1.5;
					body.min(alone)
				};
				f = f.clamp(-1.0, 1.0);
				*o = f.max(beyond.clamp(-1.0, 1.0));
			}
		});
		for _ in 0..smooth {
			let old = phi.clone();
			let st = nd.steps();
			let walled = |p: Vec3| {
				let mut b = -9.0f32;
				for a in 0..3 {
					if walls[a * 2] { b = b.max(-p[a]); }
					if walls[a * 2 + 1] { b = b.max(p[a] - size[a]); }
				}
				if !self.solids.dist.is_empty() { b = b.max(-self.solids.at(p + off)); }
				b
			};
			nd.inner(&mut phi, |x, y, z, o| {
				if o.abs() > 0.95 {
					return;
				}
				let i = nd.at(x, y, z);
				let m = st.iter().map(|s| old[i - s] + old[i + s]).sum::<f32>() / 6.0;
				let p = Vec3::new(x as f32, y as f32, z as f32) / kf + base;
				*o = (old[i] * 0.5 + m * 0.5).max(walled(p).clamp(-1.0, 1.0));
			});
		}
		// closed at the edge of the grid
		nd.change(&mut phi, |x, y, z, o| if (0..3).any(|a| [x, y, z][a] == 0 || [x, y, z][a] + 1 == nd.0[a]) { *o = o.max(1e-3) });
		let (v, q) = crate::grid::net(&phi, &nd);
		(v.into_par_iter().with_min_len(N).map(|p| p / kf + base).collect(), q)
	}
}
/// Give a value to the eight places round it.
#[inline]
fn spill(a: &mut [f32], i: usize, d: &Dim, f: Vec3, v: f32) {
	let (sy, sz) = (d.0[0], d.slice());
	let g = Vec3::ONE - f;
	let (y0, y1, z0, z1) = (g.y * g.z * v, f.y * g.z * v, g.y * f.z * v, f.y * f.z * v);
	for (o, w) in [(0, y0), (sy, y1), (sz, z0), (sz + sy, z1)] {
		a[i + o] += w * g.x;
		a[i + o + 1] += w * f.x;
	}
}
/// Velocity at a place and how it changes along each axis.
#[inline]
fn both(u: &Faces, d: &Dim, q: Vec3) -> (Vec3, Mat3) {
	let mut v = Vec3::ZERO;
	let mut m = Mat3::ZERO;
	for a in 0..3 {
		let (i, f) = place(d, q - spot(Some(a)));
		let c = crate::grid::corners(&u[a], d, i);
		let l = |a: f32, b: f32, k: f32| a + (b - a) * k;
		let (x0, x1, x2, x3) = (l(c[0], c[1], f.x), l(c[2], c[3], f.x), l(c[4], c[5], f.x), l(c[6], c[7], f.x));
		let (y0, y1) = (l(x0, x1, f.y), l(x2, x3, f.y));
		v[a] = l(y0, y1, f.z);
		m.z_axis[a] = y1 - y0;
		m.y_axis[a] = l(x1 - x0, x3 - x2, f.z);
		m.x_axis[a] = l(l(c[1] - c[0], c[3] - c[2], f.y), l(c[5] - c[4], c[7] - c[6], f.y), f.z);
	}
	(v, m)
}

/// Mesh and points, in the space of the object; between two frames they go on with their speed.
pub fn show(c: &ModCtx, view: &View, mut g: Geometry) -> Result<Geometry> {
	let materials = g.mesh.take().map(|m| m.materials).unwrap_or_default();
	let Some(f) = &view.a else { return Ok(g) };
	let m = Mat4::from_cols_slice(&f.f("box")[..16]);
	// speeds are in metres per simulated second
	let sc = c.doc.active_scene();
	let speed = crate::engine::world_f(c.doc, "speed");
	let dt = view.k * speed / sc.fps.max(0.01) as f32;
	let cell = Mat3::from_mat4(m);
	let get = |n: &str, i: usize| { let h = f.h(n); Vec3::from_array([0, 1, 2].map(|k| f16::from_bits(h[i * 3 + k]).to_f32())) };
	// metres in the box to the space of the object: the cell matrix without the size of a cell
	let step = f.f("h").first().copied().unwrap_or(1.0);
	let turn = cell * (1.0 / step);
	let points = |p: &str, s: &str| -> (Vec<Vec3>, Vec<Vec3>) {
		let l = f.v(p);
		(0..l.len()).into_par_iter().with_min_len(N).map(|i| { let v = turn * get(s, i); (m.transform_point3(l[i]) + v * dt, v * speed) }).unzip()
	};
	if f.col("v").is_some() {
		let (p, v) = points("v", "s");
		let q = f.u("q");
		let mut mesh = quads(p, q);
		mesh.materials = materials.clone();
		mesh.set_attr(VELOCITY, Domain::Vertex, AttrData::Vec3(v.into()));
		g.mesh = Some(mesh);
	}
	let mut add = |p: Vec<Vec3>, v: Vec<Vec3>, r: Vec<f32>, extra: Vec<(&str, AttrData)>| {
		let mut m = Mesh { name: "Drops".into(), positions: p.into(), materials: materials.clone(), ..Default::default() };
		m.set_attr("radius", Domain::Vertex, AttrData::F32(r.into()));
		m.set_attr(VELOCITY, Domain::Vertex, AttrData::Vec3(v.into()));
		for (n, a) in extra {
			m.set_attr(n, Domain::Vertex, a);
		}
		m.attrs.remove(attr::NORMAL);
		g.points = Some(match g.points.take() {
			Some(o) => r3d_geom::flat::join(&[(&o, Mat4::IDENTITY), (&m, Mat4::IDENTITY)]),
			None => m,
		});
	};
	let one = cell.determinant().abs().cbrt();
	if f.col("p").is_some() {
		let (p, v) = points("p", "pv");
		let r = vec![one * 0.31 * 2.0 / c.f("fill").max(1.0); p.len()];
		add(p, v, r, Vec::new());
	}
	if f.col("fp").is_some() {
		let (p, v) = points("fp", "fv");
		let ids = f.u("fi");
		let r = ids.iter().map(|i| one * (0.06 + 0.1 * rnd(9, *i, 0).powi(2))).collect();
		add(p, v, r, vec![("kind", AttrData::I32(f.b("fk").iter().map(|k| *k as i32).collect::<Vec<_>>().into())), ("id", AttrData::I32(ids.iter().map(|k| *k as i32).collect::<Vec<_>>().into())), ("life", AttrData::F32(f.f("fl").to_vec().into()))]);
	}
	Ok(g)
}
fn quads(p: Vec<Vec3>, q: &[u32]) -> Mesh {
	Mesh::from_faces("Liquid", p, q.as_chunks::<4>().0)
}
