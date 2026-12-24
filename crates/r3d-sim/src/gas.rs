//! Smoke and fire on a grid that covers only the part of the box where there is some.
//!
//! One step: everything is carried along by the flow (Stam 1999, second order after Selle et al. 2008), sources feed it,
//! fuel burns, warm gas is lifted, swirls that the grid would lose are kept alive (Fedkiw et al. 2001), and the pressure
//! takes out all that flows in or out (`Poisson`; walls that cut cells as in Batty et al. 2007). The pressure comes last, so
//! what is shown has no sources but those that are meant.
//!
//! Fine detail (`detail`) is carried on a finer grid by the same flow plus swirls of noise, as strong as what the coarse
//! grid has at its limit (after Kim et al. 2008, with noise that changes in time instead of coordinates that travel).
use crate::collide::Colliders;
use crate::engine::{Set, Solver, Step, View};
use crate::fluid::{Feeds, Part, Pushes, Solids, Source, SourceKind, Steps, Tank};
use crate::forces::{Fields, Weights};
use crate::frame::{Col, Frame};
use crate::grid::{Dim, Faces, Poisson, corners, flow, place, spot, spread, tri};
use anyhow::Result;
use glam::{IVec3, Mat4, UVec3, Vec3};
use half::f16;
use half::slice::HalfFloatSliceExt;
use r3d_core::{Grid, Volume};
use r3d_geom::modifier::{Geometry, ModCtx};
use rayon::prelude::*;
use std::sync::{Arc, LazyLock};

/// What is carried along beside the flow itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Q {
	Density,
	Heat,
	Fuel,
	Flame,
}
#[derive(Clone)]
struct Gas {
	tank: Tank,
	part: Part,
	u: Faces,
	/// density, heat, fuel, flame; the last two are empty until something burns
	q: [Vec<f32>; 4],
	/// the same on the fine grid, without fuel
	fine: Option<Fine>,
	col: Colliders,
	feeds: Feeds,
	solids: Solids,
	blocked: Blocked,
	first: bool,
	velocity: bool,
}
#[derive(Clone)]
struct Fine {
	k: usize,
	part: Part,
	q: [Vec<f32>; 4],
	blocked: Blocked,
}
impl Fine {
	fn part(k: usize, p: &Part) -> Part {
		Part::new(p.lo * k as i32, p.hi() * k as i32)
	}
}

pub fn make(step: &Step) -> Result<Box<dyn Solver>> {
	let s = step.set();
	let tank = Tank::new(step, &s)?;
	let part = Part::new(IVec3::ZERO, IVec3::ONE);
	let n = part.d.len();
	let zero = || vec![0.0f32; n];
	let mut g = Gas { tank, part, u: [zero(), zero(), zero()], q: [zero(), zero(), Vec::new(), Vec::new()], fine: None, col: Colliders::default(), feeds: Feeds::default(), solids: Solids::default(), blocked: Blocked::default(), first: true, velocity: s.b("keep_velocity") };
	let k = s.i("detail").clamp(1, 6) as usize;
	if k > 1 {
		let part = Fine::part(k, &g.part);
		g.fine = Some(Fine { k, part, q: [vec![0.0; part.d.len()], vec![0.0; part.d.len()], Vec::new(), Vec::new()], blocked: Blocked::default() });
	}
	g.col.update(step, step.object(), &s);
	g.feeds.update(step, false);
	g.size(&s, 1.0);
	g.solids.update(&g.col, &g.tank, &g.part, 1.0, 0.0);
	// what is there from the start
	g.feed(&s, 1.0, 0.0, 0.0, 0.0);
	g.first = false;
	Ok(Box::new(g))
}

impl Solver for Gas {
	fn step(&mut self, step: &Step) -> Result<()> {
		let s = step.set();
		self.tank.follow(step);
		self.col.update(step, step.object(), &s);
		self.feeds.update(step, false);
		self.solids.stale();
		self.velocity = s.b("keep_velocity");
		let fields = Fields::gather(step, &s);
		let w = Weights::of(&s);
		let g = step.gravity() * w.gravity;
		let mut steps = Steps::new(&s, step.dt);
		while let Some((a, b)) = steps.next(&self.u, 0.0) {
			self.go(&s, a, b, step.dt, g, &fields, &w);
		}
		Ok(())
	}
	fn show(&self) -> Frame {
		let t = &self.tank;
		let mut f = Frame::default().with("box", Col::F(t.out().to_cols_array().to_vec()));
		let limit = 1e-4;
		let (k, part, q) = match &self.fine {
			Some(f) => (f.k, &f.part, &f.q),
			None => (1, &self.part, &self.q),
		};
		let list: Vec<&[f32]> = [Q::Density, Q::Heat, Q::Flame].into_iter().map(|i| q[i as usize].as_slice()).filter(|q| !q.is_empty()).collect();
		let at = tiles(part, &list, limit);
		f = f.with("tiles", Col::V(at.iter().map(|t| t.as_vec3()).collect())).with("fine", Col::U(vec![k as u32]));
		for (n, q) in ["density", "heat", "flame"].iter().zip(&list) {
			f = f.with(n, Col::H(pack(part, &at, q)));
		}
		if self.velocity {
			let d = self.part.d;
			let at = if self.fine.is_some() { tiles(&self.part, &[self.q[0].as_slice(), self.q[1].as_slice()], limit) } else { at };
			let s = d.steps();
			let mut all = Vec::new();
			for a in 0..3 {
				let u = &self.u[a];
				let c: Vec<f32> = d.fill(|x, y, z| { let i = d.at(x, y, z); u[i] + if [x, y, z][a] + 1 < d.0[a] { u[i + s[a]] } else { u[i] } }).into_par_iter().map(|v| v * 0.5 * t.h).collect();
				all.extend(pack(&self.part, &at, &c));
			}
			f = f.with("vtiles", Col::V(at.iter().map(|t| t.as_vec3()).collect())).with("velocity", Col::H(all));
		}
		f
	}
	fn copy(&self) -> Box<dyn Solver> {
		Box::new(self.clone())
	}
	fn bytes(&self) -> usize {
		let n = self.part.d.len() * 4;
		let f = self.fine.as_ref().map_or(0, |f| f.q.iter().map(|q| q.len() * 4).sum::<usize>());
		n * 3 + self.q.iter().map(|q| q.len() * 4).sum::<usize>() + f + self.solids.dist.len() * 4 + self.solids.speed.len() * 12 + self.solids.open.iter().map(|o| o.len() * 4).sum::<usize>()
	}
}

const TILE: usize = 8;
/// Blocks of 8³ cells that have something in them, by their number in the tank.
fn tiles(p: &Part, q: &[&[f32]], limit: f32) -> Vec<IVec3> {
	let (a, b) = (p.lo.div_euclid(IVec3::splat(TILE as i32)), (p.hi() - 1).div_euclid(IVec3::splat(TILE as i32)));
	let mut l = Vec::new();
	for z in a.z..=b.z {
		for y in a.y..=b.y {
			for x in a.x..=b.x {
				l.push(IVec3::new(x, y, z));
			}
		}
	}
	let has: Vec<bool> = l.par_iter().with_min_len(8).map(|t| rows(p, *t).any(|(_, i, n)| q.iter().any(|q| q[i..i + n].iter().any(|v| v.abs() > limit)))).collect();
	l.into_iter().zip(has).filter(|x| x.1).map(|x| x.0).collect()
}
/// Rows of a tile that lie in a part: place in the tile, place in the part, length.
fn rows(p: &Part, t: IVec3) -> impl Iterator<Item = (usize, usize, usize)> + use<> {
	let (lo, d, size) = (p.lo, p.d, p.size());
	let n = TILE as i32;
	(0..n * n).filter_map(move |i| {
		let (y, z) = (i % n, i / n);
		let c = t * n + IVec3::new(0, y, z) - lo;
		let (a, b) = (c.x.max(0), (c.x + n).min(size.x));
		(c.y >= 0 && c.z >= 0 && c.y < size.y && c.z < size.z && a < b).then(|| (((a - c.x) + n * i) as usize, d.at(a as usize + 1, c.y as usize + 1, c.z as usize + 1), (b - a) as usize))
	})
}
fn pack(p: &Part, at: &[IVec3], q: &[f32]) -> Vec<u16> {
	const N: usize = TILE * TILE * TILE;
	let mut out = vec![0u16; at.len() * N];
	out.par_chunks_mut(N).with_min_len(8).zip(at).for_each(|(o, t)| {
		let mut b = [0.0f32; N];
		rows(p, *t).for_each(|(k, i, n)| b[k..k + n].copy_from_slice(&q[i..i + n]));
		let mut h = [f16::ZERO; N];
		h.convert_from_f32_slice(&b);
		o.iter_mut().zip(h).for_each(|(o, h)| *o = h.to_bits());
	});
	out
}

/// Cells that are all wall.
#[derive(Clone, Default)]
struct Blocked {
	of: (Part, usize),
	is: Vec<bool>,
	list: Vec<u32>,
}
impl Blocked {
	fn update(&mut self, s: &Solids, part: &Part, f: impl Fn(usize, usize, usize) -> bool + Sync) {
		let key = (*part, Arc::as_ptr(&s.dist) as usize);
		if s.dist.is_empty() {
			*self = Blocked::default();
		} else if self.of != key {
			self.of = key;
			self.is = part.d.fill(f);
			self.list = self.is.par_chunks(1 << 14).enumerate().flat_map_iter(|(k, c)| c.iter().enumerate().filter(|b| *b.1).map(move |b| (k << 14 | b.0) as u32)).collect();
		}
	}
	/// What is beside a wall is looked up between cells, so the first layer of the wall gets the mean of the free cells round it.
	fn lend(&self, d: &Dim, q: &mut [f32]) {
		let s = d.steps();
		let v: Vec<f32> = self
			.list
			.par_iter()
			.with_min_len(4096)
			.map(|i| {
				let i = *i as usize;
				let (mut t, mut n) = (0.0, 0u32);
				for s in s {
					for j in [i.wrapping_sub(s), i + s] {
						if j < q.len() && !self.is[j] {
							t += q[j];
							n += 1;
						}
					}
				}
				t / n.max(1) as f32
			})
			.collect();
		self.list.iter().zip(v).for_each(|(i, v)| q[*i as usize] = v);
	}
	fn clear(&self, q: &mut [f32]) {
		self.list.iter().for_each(|i| q[*i as usize] = 0.0);
	}
}

impl Gas {
	/// Cover all that is there and all that may be reached in one step; change only when it is worth it.
	fn size(&mut self, s: &Set, k: f32) {
		let limit = s.f("limit").max(1e-6);
		let (d, lo) = (self.part.d, self.part.lo);
		let n = d.slice();
		let q: Vec<&Vec<f32>> = self.q.iter().filter(|q| !q.is_empty()).collect();
		let found: Vec<Option<(IVec3, IVec3)>> = (1..d.0[2] - 1)
			.into_par_iter()
			.map(|z| {
				let mut b: Option<(IVec3, IVec3)> = None;
				for y in 1..d.0[1] - 1 {
					let r = d.at(1, y, z)..d.at(d.0[0] - 1, y, z);
					debug_assert!(r.end <= n * d.0[2]);
					let hit = |i: usize| q.iter().any(|q| q[i].abs() > limit);
					if let Some(first) = r.clone().find(|i| hit(*i)) {
						let last = r.clone().rev().find(|i| hit(*i)).unwrap();
						let (x0, x1) = ((first - r.start) as i32, (last - r.start) as i32 + 1);
						let (y, z) = (y as i32 - 1, z as i32 - 1);
						let (a, c) = (IVec3::new(x0, y, z), IVec3::new(x1, y + 1, z + 1));
						b = Some(b.map_or((a, c), |b| (b.0.min(a), b.1.max(c))));
					}
				}
				b
			})
			.collect();
		let join = |a: Option<(IVec3, IVec3)>, b: Option<(IVec3, IVec3)>| match (a, b) {
			(Some(a), Some(b)) => Some((a.0.min(b.0), a.1.max(b.1))),
			(a, b) => a.or(b),
		};
		let mut b = found.into_iter().fold(None, join).map(|b| (b.0 + lo, b.1 + lo));
		let first = self.first;
		b = join(b, self.feeds.reach(&self.tank, k, |s| s.on && s.kind == SourceKind::Gas && (!s.start_only || first)));
		let Some((a, b)) = b else { return };
		let margin = s.f("cfl").ceil() as i32 + 2;
		let snap = 8;
		let a = ((a - margin).div_euclid(IVec3::splat(snap)) * snap).max(IVec3::ZERO);
		let b = (((b + margin + snap - 1).div_euclid(IVec3::splat(snap))) * snap).min(self.tank.n);
		let volume = |p: IVec3| p.as_vec3().element_product();
		let fits = a.cmpge(self.part.lo).all() && b.cmple(self.part.hi()).all();
		if fits && volume(b - a) > 0.6 * volume(self.part.size()) {
			return;
		}
		let new = if fits || first { Part::new(a, b) } else { Part::new(a.min(self.part.lo), b.max(self.part.hi())) };
		let old = self.part;
		for u in &mut self.u {
			*u = new.take(&old, u);
		}
		for q in self.q.iter_mut().filter(|q| !q.is_empty()) {
			*q = new.take(&old, q);
		}
		if let Some(f) = &mut self.fine {
			let p = Fine::part(f.k, &new);
			for q in f.q.iter_mut().filter(|q| !q.is_empty()) {
				*q = p.take(&f.part, q);
			}
			f.part = p;
		}
		self.part = new;
	}

	#[allow(clippy::too_many_arguments)]
	fn go(&mut self, s: &Set, k0: f32, k: f32, frame: f32, g: Vec3, fields: &Fields, w: &Weights) {
		let dt = (k - k0) * frame;
		self.size(s, k);
		self.solids.update(&self.col, &self.tank, &self.part, k, 1.0 / frame);
		// ---- carry
		let d = self.part.d;
		let (u, solids) = (&self.u, &self.solids);
		let walls = !solids.dist.is_empty();
		let way = |p: Vec3, b: Vec3| if walls { solids.way(p, b) } else { b };
		let back: Vec<Vec3> = d.fill(|x, y, z| {
			let p = Vec3::new(x as f32, y as f32, z as f32) + 0.5;
			let v = flow(u, &d, p);
			way(p, flow(u, &d, p - v * (dt * 0.5)) * -dt)
		});
		let fore: Vec<Vec3> = d.fill(|x, y, z| {
			let p = Vec3::new(x as f32, y as f32, z as f32) + 0.5;
			way(p, flow(u, &d, p - back[d.at(x, y, z)] * 0.5) * dt)
		});
		if let Some(f) = &mut self.fine {
			f.carry(&self.part, u, dt, s.f("detail_strength"), fields.time + k * frame, solids);
		}
		let st = d.steps();
		self.blocked.update(solids, &self.part, |x, y, z| {
			let i = d.at(x, y, z);
			(0..3).all(|a| solids.open[a][i] == 0.0 && (i + st[a] >= d.len() || solids.open[a][i + st[a]] == 0.0)) && solids.at(Vec3::new(x as f32, y as f32, z as f32) + 0.5) < 0.0
		});
		self.q.iter_mut().filter(|q| !q.is_empty()).for_each(|q| self.blocked.lend(&d, q));
		let u = [0, 1, 2].map(|a| carry(&d, &self.u[a], &back, &fore, Some(a), false));
		for q in self.q.iter_mut().filter(|q| !q.is_empty()) {
			*q = carry(&d, q, &back, &fore, None, true);
		}
		self.u = u;
		drop((back, fore));
		// ---- feed and burn
		self.feed(s, k, dt, fields.time + k * frame, 1.0 / frame);
		let mut grow = self.burn(s, dt);
		// walls hold no smoke
		self.q.iter_mut().filter(|q| !q.is_empty()).for_each(|q| self.blocked.clear(q));
		if !grow.is_empty() {
			self.blocked.clear(&mut grow);
		}
		if let Some(f) = &mut self.fine {
			f.q.iter_mut().filter(|q| !q.is_empty()).for_each(|q| f.blocked.clear(q));
		}
		// ---- push
		self.push(s, k, dt, frame, g, fields, w);
		self.press(&grow, dt);
	}

	fn feed(&mut self, s: &Set, k: f32, dt: f32, time: f32, per: f32) {
		let burns = self.feeds.list.iter().any(|f| f.fuel > 0.0 && f.on);
		if burns && self.q[Q::Fuel as usize].is_empty() {
			let n = self.part.d.len();
			(self.q[2], self.q[3]) = (vec![0.0; n], vec![0.0; n]);
			if let Some(f) = &mut self.fine {
				f.q[Q::Flame as usize] = vec![0.0; f.part.d.len()];
				f.q[Q::Fuel as usize] = vec![0.0; f.part.d.len()];
			}
		}
		let _ = s;
		let st = self.part.d.steps();
		let list = self.feeds.list.clone();
		for (i, f) in list.iter().enumerate() {
			if !f.on || (f.start_only && !self.first) {
				continue;
			}
			let Some(c) = self.feeds.cover(i, &self.tank, &self.part, k, 1, time, per) else { continue };
			put(&mut self.q, f, &c.cells);
			if f.kind == SourceKind::Gas {
				let given = f.velocity != Vec3::ZERO || f.normal_speed != 0.0;
				for ((i, w), v) in c.cells.iter().zip(&c.speed) {
					let i = *i as usize;
					if *v == Vec3::ZERO && !given {
						continue;
					}
					// the gas takes on the speed of what feeds it, sooner where all of the cell is covered
					let w = if self.first { 1.0 } else { w * (1.0 - (-dt * 30.0).exp()) };
					for a in 0..3 {
						for i in [i, i + st[a]] {
							let u = &mut self.u[a][i];
							*u += (v[a] - *u) * w;
						}
					}
				}
			}
			if let Some(fine) = &mut self.fine
				&& let Some(c) = self.feeds.cover(i, &self.tank, &fine.part, k, fine.k, time, per)
			{
				put(&mut fine.q, f, &c.cells);
			}
		}
	}
	/// Fuel turns into flames, heat and smoke. Gives how fast each cell grows.
	fn burn(&mut self, s: &Set, dt: f32) -> Vec<f32> {
		let (dissolve, cooling) = (s.f("dissolve"), s.f("cooling"));
		let set = Burn { fade: if dissolve > 0.0 { (-dt / dissolve).exp() } else { 1.0 }, cool: (-dt * cooling).exp(), rate: s.f("burn_rate"), life: s.f("flame_life").max(1e-3), smoke: s.f("flame_smoke"), heat: s.f("flame_heat"), grow: s.f("expansion"), dt };
		if let Some(f) = &mut self.fine {
			set.run(&mut f.q, &mut Vec::new());
		}
		let mut grow = if self.q[2].is_empty() || set.grow == 0.0 { Vec::new() } else { vec![0.0; self.part.d.len()] };
		set.run(&mut self.q, &mut grow);
		grow
	}
	#[allow(clippy::too_many_arguments)]
	fn push(&mut self, s: &Set, k: f32, dt: f32, frame: f32, g: Vec3, fields: &Fields, w: &Weights) {
		let d = self.part.d;
		let st = d.steps();
		let up = self.tank.pose(k).r.conjugate() * -g / self.tank.h;
		let (rise, heat) = (s.f("rise"), s.f("heat_rise"));
		let (vort, fire) = (s.f("vorticity"), if self.q[3].is_empty() { 0.0 } else { s.f("flame_vorticity") });
		let u = &self.u;
		// swirls: how fast it turns, and which way that gets stronger
		let mut force: Vec<Vec3> = Vec::new();
		if vort > 0.0 || fire > 0.0 {
			let mid = |a: usize, i: usize| (u[a][i] + u[a][i + st[a]]) * 0.5;
			let mut turn = vec![Vec3::ZERO; d.len()];
			let edge = |c: [usize; 3], m: usize| (0..3).any(|a| c[a] < m || c[a] + m >= d.0[a]);
			d.inner(&mut turn, |x, y, z, o| {
				if !edge([x, y, z], 2) {
					let i = d.at(x, y, z);
					let g = |a: usize, b: usize| (mid(a, i + st[b]) - mid(a, i - st[b])) * 0.5;
					*o = Vec3::new(g(2, 1) - g(1, 2), g(0, 2) - g(2, 0), g(1, 0) - g(0, 1));
				}
			});
			let size: Vec<f32> = turn.par_iter().with_min_len(4096).map(|t| t.length()).collect();
			let flame = &self.q[3];
			force = vec![Vec3::ZERO; d.len()];
			d.inner(&mut force, |x, y, z, o| {
				if !edge([x, y, z], 3) {
					let i = d.at(x, y, z);
					let n = Vec3::new(size[i + 1] - size[i - 1], size[i + st[1]] - size[i - st[1]], size[i + st[2]] - size[i - st[2]]);
					let k = vort + if fire > 0.0 { fire * flame[i].min(1.0) } else { 0.0 };
					*o = n.normalize_or_zero().cross(turn[i]) * (k * 8.0);
				}
			});
		}
		let pushes = Pushes::new(fields, w, &self.tank, &self.part, k, frame, |p| flow(u, &d, p));
		let (dens, hot) = (&self.q[0], &self.q[1]);
		let soft = 1.0 - (-dt * 4.0).exp();
		let new = [0, 1, 2].map(|a| {
			let mut v = u[a].clone();
			d.inner(&mut v, |x, y, z, o| {
				let i = d.at(x, y, z);
				let j = i - st[a];
				let mut f = up[a] * ((dens[i] + dens[j]) * 0.5 * rise + (hot[i] + hot[j]) * 0.5 * heat);
				if !force.is_empty() {
					f += (force[i][a] + force[j][a]) * 0.5;
				}
				let mut n = *o + f * dt;
				if let Some(p) = &pushes {
					let (acc, air) = p.at(Vec3::new(x as f32, y as f32, z as f32) + spot(Some(a)));
					n += acc[a] * dt;
					if p.windy {
						n += (air[a] - n) * soft;
					}
				}
				*o = n;
			});
			v
		});
		self.u = new;
	}
	/// Take out what flows together or apart.
	fn press(&mut self, grow: &[f32], dt: f32) {
		let d = self.part.d;
		let st = d.steps();
		let w = self.solids.open.clone();
		let last = d.0.map(|n| n - 1);
		// the border is air without pressure
		let border = |c: [usize; 3]| (0..3).any(|a| c[a] == 0 || c[a] == last[a]);
		let ties = [0, 1, 2].map(|a| {
			d.fill(|x, y, z| {
				let c = [x, y, z];
				if c[a] == 1 || border(c) { 0.0 } else { w[a][d.at(x, y, z)] }
			})
		});
		let mut open = vec![0.0f32; d.len()];
		d.inner(&mut open, |x, y, z, o| {
			let (i, c) = (d.at(x, y, z), [x, y, z]);
			let mut all = 0.0;
			for a in 0..3 {
				let (lo, hi) = (w[a][i], w[a][i + st[a]]);
				all += lo + hi;
				if c[a] == 1 {
					*o += lo;
				}
				if c[a] + 1 == last[a] {
					*o += hi;
				}
			}
			// holds pockets without a way out
			*o += all * 1e-6;
		});
		let solids = &self.solids;
		let mut b = vec![0.0f32; d.len()];
		{
			let u = &self.u;
			d.inner(&mut b, |x, y, z, o| {
				let i = d.at(x, y, z);
				let mut div = 0.0;
				for a in 0..3 {
					let j = i + st[a];
					let (wl, wh) = (w[a][i], w[a][j]);
					div += wh * u[a][j] - wl * u[a][i];
					if !solids.speed.is_empty() {
						div += (1.0 - wh) * solids.wall(a, j) - (1.0 - wl) * solids.wall(a, i);
					}
				}
				*o = -div + if grow.is_empty() { 0.0 } else { grow[i] / dt.max(1e-9) };
			});
		}
		let mut p = Vec::new();
		Poisson::new(d, &ties, &open, 0.5).solve(&b, &mut p, 30, 1e-3);
		for a in 0..3 {
			let w = &w[a];
			let p = &p;
			let ui = &mut self.u[a];
			d.change(ui, |x, y, z, o| {
				let i = d.at(x, y, z);
				if [x, y, z][a] == 0 {
					*o = 0.0;
				} else if w[i] > 0.0 {
					*o -= p[i] - p[i - st[a]];
				} else {
					*o = solids.wall(a, i);
				}
			});
		}
		if !self.solids.dist.is_empty() {
			// smoke beside a wall must not be held by the wall
			for a in 0..3 {
				let mut known: Vec<u8> = w[a].par_iter().with_min_len(8192).map(|w| (*w > 0.0) as u8).collect();
				if self.solids.speed.is_empty() {
					spread(&d, &mut self.u[a], &mut known, 3);
				}
			}
		}
		// the flow goes on beyond the open sides
		for a in 0..3 {
			let u = &mut self.u[a];
			let old = u.clone();
			let wall = self.part.walls(&self.tank);
			d.change(u, |x, y, z, o| {
				let mut c = [x, y, z];
				let mut out = false;
				for b in 0..3 {
					let lo = 1;
					let hi = if b == a { last[b] } else { last[b] - 1 };
					if c[b] < lo || c[b] > hi {
						let side = b * 2 + (c[b] > hi) as usize;
						if b == a && wall[side] {
							*o = 0.0;
							return;
						}
						c[b] = c[b].clamp(lo, hi);
						out = true;
					}
				}
				if out {
					*o = old[d.at(c[0], c[1], c[2])];
				}
			});
		}
	}
	/// Largest flow out of a cell that should have none, in cells per second. For tests.
	#[cfg(test)]
	fn sources(&self) -> (f32, f32) {
		let d = self.part.d;
		let st = d.steps();
		let w = &self.solids.open;
		let mut div = vec![0.0f32; d.len()];
		d.inner(&mut div, |x, y, z, o| {
			let i = d.at(x, y, z);
			*o = (0..3).map(|a| w[a][i + st[a]] * self.u[a][i + st[a]] - w[a][i] * self.u[a][i]).sum::<f32>();
		});
		(crate::grid::most(&div), self.u.iter().map(|u| crate::grid::most(u)).fold(0.0, f32::max))
	}
}
/// Raise cells to what a source gives, or empty them.
fn put(q: &mut [Vec<f32>; 4], f: &Source, cells: &[(u32, f32)]) {
	for (i, w) in cells {
		let i = *i as usize;
		if f.kind == SourceKind::Drain {
			q.iter_mut().filter(|q| !q.is_empty()).for_each(|q| q[i] *= 1.0 - w);
			continue;
		}
		for (n, v) in [(Q::Density, f.density), (Q::Heat, f.heat), (Q::Fuel, f.fuel)] {
			let q = &mut q[n as usize];
			if v != 0.0 && !q.is_empty() {
				let v = v * w;
				if v.abs() > q[i].abs() {
					q[i] = v;
				}
			}
		}
	}
}
struct Burn {
	fade: f32,
	cool: f32,
	rate: f32,
	life: f32,
	smoke: f32,
	heat: f32,
	grow: f32,
	dt: f32,
}
impl Burn {
	fn run(&self, q: &mut [Vec<f32>; 4], grow: &mut [f32]) {
		let [dens, heat, fuel, flame] = q;
		const N: usize = 1 << 14;
		if fuel.is_empty() {
			dens.par_chunks_mut(N).zip(heat.par_chunks_mut(N)).for_each(|(d, h)| d.iter_mut().zip(h).for_each(|(d, h)| { *d *= self.fade; *h *= self.cool; }));
			return;
		}
		let one = |d: &mut f32, h: &mut f32, f: &mut f32, l: &mut f32| {
			let burnt = f.min(self.rate * self.dt).max(0.0);
			*f -= burnt;
			// a flame is as bright as there is fuel to burn, and dies away when that is gone
			let full = if self.rate > 0.0 { (*f + burnt).min(self.rate * 0.1) / (self.rate * 0.1).max(1e-9) } else { 0.0 };
			*l = (*l * (-self.dt / self.life).exp()).max(full.min(1.0));
			if *l < 0.003 {
				*l = 0.0;
			}
			*d = (*d + burnt * self.smoke) * self.fade;
			*h = (*h * self.cool).max(self.heat * *l);
			burnt * self.grow
		};
		let quad = dens.par_chunks_mut(N).zip(heat.par_chunks_mut(N)).zip(fuel.par_chunks_mut(N).zip(flame.par_chunks_mut(N)));
		if grow.is_empty() {
			quad.for_each(|((d, h), (f, l))| d.iter_mut().zip(h).zip(f.iter_mut().zip(l)).for_each(|((d, h), (f, l))| { one(d, h, f, l); }));
		} else {
			quad.zip(grow.par_chunks_mut(N)).for_each(|(((d, h), (f, l)), g)| d.iter_mut().zip(h).zip(f.iter_mut().zip(l)).zip(g).for_each(|(((d, h), (f, l)), g)| *g = one(d, h, f, l)));
		}
	}
}

/// Carry values along paths that are known in the middle of the cells: there and back again shows the error of one trip,
/// half of which is taken off, but never beyond the values it came from (Selle et al. 2008).
fn carry(d: &Dim, q: &[f32], back: &[Vec3], fore: &[Vec3], axis: Option<usize>, positive: bool) -> Vec<f32> {
	let s = axis.map(|a| d.steps()[a]);
	let first = |c: [usize; 3]| axis.is_some_and(|a| c[a] == 0);
	let path = |l: &[Vec3], i: usize| match s {
		Some(s) => (l[i] + l[i - s]) * 0.5,
		None => l[i],
	};
	// nothing far and wide: nothing to do. Worth it, most of a box is empty
	let row = d.0[0];
	let still: Vec<bool> = if axis.is_some() { Vec::new() } else { q.par_chunks(row).with_min_len(256).map(|r| r.iter().all(|v| *v == 0.0)).collect() };
	let reach = back.par_iter().with_min_len(8192).map(|b| b.abs().max_element()).reduce(|| 0.0, f32::max).ceil() as usize + 1;
	let quiet: Vec<bool> = if still.is_empty() {
		Vec::new()
	} else {
		(0..still.len())
			.into_par_iter()
			.with_min_len(256)
			.map(|r| {
				let (y, z) = (r % d.0[1], r / d.0[1]);
				(z.saturating_sub(reach)..(z + reach + 1).min(d.0[2])).all(|z| (y.saturating_sub(reach)..(y + reach + 1).min(d.0[1])).all(|y| still[y + z * d.0[1]]))
			})
			.collect()
	};
	let skip = |y: usize, z: usize| !quiet.is_empty() && quiet[y + z * d.0[1]];
	let mut there = vec![0.0f32; d.len()];
	d.change(&mut there, |x, y, z, o| {
		if !first([x, y, z]) && !skip(y, z) {
			let i = d.at(x, y, z);
			*o = tri(q, d, Vec3::new(x as f32, y as f32, z as f32) + path(back, i));
		}
	});
	let mut out = there.clone();
	d.inner(&mut out, |x, y, z, o| {
		if first([x, y, z]) || skip(y, z) {
			return;
		}
		let i = d.at(x, y, z);
		let p = Vec3::new(x as f32, y as f32, z as f32);
		let again = tri(&there, d, p + path(fore, i));
		let (j, _) = place(d, p + path(back, i));
		let c = corners(q, d, j);
		let (lo, hi) = c.iter().fold((f32::MAX, f32::MIN), |m, x| (m.0.min(*x), m.1.max(*x)));
		*o = (*o + (q[i] - again) * 0.5).clamp(lo, hi);
		if positive && *o < 1e-7 && *o > -1e-7 {
			*o = 0.0;
		}
	});
	out
}

/// Swirls without sources that repeat after 64 cells, about eight cells large; 1 is their usual speed.
static NOISE: LazyLock<Vec<Vec3>> = LazyLock::new(|| {
	const N: usize = 64;
	// smooth noise on a net of 16³ points
	let net = |x: usize, y: usize, z: usize, k: u32| crate::rnd(77, ((x & 15) | (y & 15) << 4 | (z & 15) << 8) as u32, k) * 2.0 - 1.0;
	let weight = |f: f32| [(1.0 - f).powi(3) / 6.0, (4.0 - 6.0 * f * f + 3.0 * f * f * f) / 6.0, (1.0 + 3.0 * f + 3.0 * f * f - 3.0 * f * f * f) / 6.0, f * f * f / 6.0];
	// and its slopes
	let slope = |f: f32| [-(1.0 - f).powi(2) / 2.0, (3.0 * f * f - 4.0 * f) / 2.0, (1.0 + 2.0 * f - 3.0 * f * f) / 2.0, f * f / 2.0];
	let at = |i: usize| -> Vec3 {
		let c = [i % N, i / N % N, i / N / N];
		let b = c.map(|c| c / 4);
		let f = c.map(|c| (c % 4) as f32 / 4.0);
		let (w, s) = (f.map(weight), f.map(slope));
		// slopes of three noises
		let mut g = [Vec3::ZERO; 3];
		for z in 0..4 {
			for y in 0..4 {
				for x in 0..4 {
					let d = Vec3::new(s[0][x] * w[1][y] * w[2][z], w[0][x] * s[1][y] * w[2][z], w[0][x] * w[1][y] * s[2][z]);
					for (k, g) in g.iter_mut().enumerate() {
						*g += d * net(b[0] + x + 15, b[1] + y + 15, b[2] + z + 15, k as u32);
					}
				}
			}
		}
		Vec3::new(g[2].y - g[1].z, g[0].z - g[2].x, g[1].x - g[0].y)
	};
	// not with rayon: a worker that waits here for a part of the table may be handed a task that waits for the table
	let v: Vec<Vec3> = std::thread::scope(|s| {
		let l: Vec<_> = (0..N / 4).map(|k| s.spawn(move || (k * 4 * N * N..(k + 1) * 4 * N * N).map(at).collect::<Vec<_>>())).collect();
		l.into_iter().flat_map(|t| t.join().unwrap()).collect()
	});
	let mean = (v.iter().map(|v| v.length_squared() as f64).sum::<f64>() / v.len() as f64).sqrt() as f32;
	v.into_iter().map(|v| v / mean).collect()
});
fn swirl(p: Vec3) -> Vec3 {
	let b = p.floor();
	let f = p - b;
	let i = b.as_ivec3() & 63;
	let g = |x: i32, y: i32, z: i32| NOISE[(((i.x + x) & 63) | ((i.y + y) & 63) << 6 | ((i.z + z) & 63) << 12) as usize];
	let l = |y: i32, z: i32| g(0, y, z).lerp(g(1, y, z), f.x);
	l(0, 0).lerp(l(1, 0), f.y).lerp(l(0, 1).lerp(l(1, 1), f.y), f.z)
}
impl Fine {
	fn carry(&mut self, coarse: &Part, u: &Faces, dt: f32, strength: f32, time: f32, solids: &Solids) {
		let (d, k) = (coarse.d, self.k as f32);
		let st = d.steps();
		// how much of the motion is as small as the cells: the difference to the mean of the neighbours
		let mut small = vec![0.0f32; d.len()];
		d.inner(&mut small, |x, y, z, o| {
			let i = d.at(x, y, z);
			let v = |i: usize| Vec3::new(u[0][i] + u[0][(i + st[0]).min(u[0].len() - 1)], u[1][i] + u[1][(i + st[1]).min(u[0].len() - 1)], u[2][i] + u[2][(i + st[2]).min(u[0].len() - 1)]) * 0.5;
			let m = (v(i - st[0]) + v(i + st[0]) + v(i - st[1]) + v(i + st[1]) + v(i - st[2]) + v(i + st[2])) / 6.0;
			*o = v(i).distance(m);
		});
		let fd = self.part.d;
		// one array for the way; the way there is worked out again for each quantity, it is cheaper than keeping it
		let t = Vec3::new(time * 3.1, time * -2.3, time * 4.7);
		let way: Vec<Vec3> = fd.fill(|x, y, z| {
			let c = (Vec3::new(x as f32, y as f32, z as f32) - 0.5) / k + 1.0;
			let v = flow(u, &d, c);
			let v = flow(u, &d, c - v * (dt * 0.5));
			let e = tri(&small, &d, c - 0.5) * strength * 2.0;
			let mut v = v * k;
			if e > 0.0 {
				let p = Vec3::new(x as f32, y as f32, z as f32) + (self.part.lo - 1).as_vec3();
				v += (swirl(p + t) + swirl(p * 2.03 - t * 1.7) * 0.6) * (e * k);
			}
			if solids.dist.is_empty() { v * -dt } else { solids.way(c, v * (-dt / k)) * k }
		});
		let own = Vec3::splat(0.5 / k);
		self.blocked.update(solids, &self.part, |x, y, z| solids.at((Vec3::new(x as f32, y as f32, z as f32) - 1.0) / k + 1.0 + own) < 0.0);
		self.q.iter_mut().filter(|q| !q.is_empty()).for_each(|q| self.blocked.lend(&fd, q));
		let fore: Vec<Vec3> = way.par_iter().with_min_len(4096).map(|w| -*w).collect();
		for q in self.q.iter_mut().filter(|q| !q.is_empty()) {
			*q = carry(&fd, q, &way, &fore, None, true);
		}
	}
}

/// Dense grids of what is there, in the space of the object.
pub fn show(c: &ModCtx, view: &View, mut g: Geometry) -> Result<Geometry> {
	let materials = g.mesh.take().map(|m| m.materials).unwrap_or_default();
	let Some(a) = &view.a else { return Ok(g) };
	// the speeds are metres per second, the grids are in the space of the mesh
	let size = (c.world)(c.object).determinant().abs().cbrt().max(1e-6);
	let mut v = Volume { name: "Fluid".into(), materials, velocity_unit: r3d_core::VelocityUnit::Second, velocity_scale: 1.0 / size, ..Default::default() };
	let b = view.b.as_ref().filter(|_| view.k > 0.0);
	let out = |f: &Frame| Mat4::from_cols_slice(&f.f("box")[..16]);
	let fine = |f: &Frame| f.u("fine").first().copied().unwrap_or(1).max(1);
	let (cool, hot) = (c.f("ignition"), c.f("hottest"));
	for (name, col, tiles, chans, k) in [("density", "density", "tiles", 1, fine(a)), ("heat", "heat", "tiles", 1, fine(a)), ("flame", "flame", "tiles", 1, fine(a)), ("velocity", "velocity", "vtiles", 3, 1)] {
		let list: Vec<(&Frame, f32)> = [Some((&**a, if b.is_some() { 1.0 - view.k } else { 1.0 })), b.filter(|b| fine(b) == fine(a)).map(|b| (&**b, view.k))].into_iter().flatten().filter(|f| !f.0.h(col).is_empty()).collect();
		let Some((lo, dims, data)) = dense(&list, col, tiles, chans) else { continue };
		let m = out(a) * Mat4::from_scale(Vec3::splat(1.0 / k as f32)) * Mat4::from_translation(lo.as_vec3());
		if name == "flame" {
			let t = data.par_iter().with_min_len(8192).map(|f: &f32| if *f > 0.004 { cool + (hot - cool) * f.clamp(0.0, 1.0) } else { 0.0 }).collect::<Vec<_>>();
			v.grids.insert("temperature".into(), Grid { dims, channels: 1, data: t.into(), transform: m });
		}
		v.grids.insert(name.into(), Grid { dims, channels: chans as u32, data: data.into(), transform: m });
	}
	g.volume = Some(v);
	Ok(g)
}
fn dense(list: &[(&Frame, f32)], col: &str, tiles: &str, chans: usize) -> Option<(IVec3, UVec3, Vec<f32>)> {
	const N: usize = TILE * TILE * TILE;
	let t: Vec<Vec<IVec3>> = list.iter().map(|f| f.0.v(tiles).iter().map(|t| t.as_ivec3()).collect()).collect();
	let (lo, hi) = t.iter().flatten().fold((IVec3::MAX, IVec3::MIN), |m, t| (m.0.min(*t), m.1.max(*t + 1)));
	if lo.cmpge(hi).any() {
		return None;
	}
	let n = (hi - lo) * TILE as i32;
	let dims = n.as_uvec3();
	let row = n.x as usize;
	let slab = row * n.y as usize * TILE * chans;
	let mut out = vec![0.0f32; row * n.y as usize * n.z as usize * chans];
	// tiles go up with z: each layer of tiles is one piece of the result
	out.par_chunks_mut(slab).enumerate().for_each(|(z, o)| {
		for (f, t) in list.iter().zip(&t) {
			let h = f.0.h(col);
			let from = t.partition_point(|t| t.z < lo.z + z as i32);
			for (i, t) in t.iter().enumerate().skip(from).take_while(|t| t.1.z == lo.z + z as i32) {
				let q = (*t - lo) * TILE as i32;
				for c in 0..chans {
					let s = &h[(i + c * (h.len() / N / chans)) * N..][..N];
					for (j, s) in s.iter().enumerate() {
						let (x, y, z) = (q.x as usize + j % TILE, q.y as usize + j / TILE % TILE, j / TILE / TILE);
						o[(x + row * (y + n.y as usize * z)) * chans + c] += f16::from_bits(*s).to_f32() * f.1;
					}
				}
			}
		}
	});
	Some((lo * TILE as i32, dims, out))
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::collide::Pose;
	use r3d_core::PropMap;
	use r3d_core::defs::{self, DefKind};
	fn tank(n: IVec3, wall: [bool; 6]) -> Tank {
		let pose = Pose { t: Vec3::ZERO, r: glam::Quat::IDENTITY };
		Tank { lo: Vec3::ZERO, h: 1.0 / n.max_element() as f32, n, wall, from: pose, to: pose, back: glam::Mat3::IDENTITY }
	}
	#[test]
	fn nothing_flows_in_or_out_and_smoke_is_not_lost() {
		crate::init();
		let params = PropMap::default();
		let set = Set { def: defs::def(DefKind::Modifier, "fluid").unwrap(), params: &params };
		for wall in [[true; 6], [false; 6]] {
			let part = Part::new(IVec3::ZERO, IVec3::new(40, 32, 48));
			let d = part.d;
			let ball = d.fill(|x, y, z| (6.0 - Vec3::new(x as f32, y as f32, z as f32).distance(Vec3::new(20.0, 16.0, 14.0))).clamp(0.0, 1.0));
			let zero = || vec![0.0f32; d.len()];
			let mut g = Gas { tank: tank(part.size(), wall), part, u: [zero(), zero(), zero()], q: [ball.clone(), ball, Vec::new(), Vec::new()], fine: None, col: Colliders::default(), feeds: Feeds::default(), solids: Solids::default(), blocked: Blocked::default(), first: false, velocity: true };
			let all = |g: &Gas| g.q[0].iter().map(|v| *v as f64).sum::<f64>();
			let a = all(&g);
			let w = Weights::of(&set);
			for i in 0..20 {
				g.go(&set, i as f32 / 20.0, (i + 1) as f32 / 20.0, 0.5, Vec3::Z * -9.81, &Fields::default(), &w);
				let (div, v) = g.sources();
				assert!(div < v * 2e-3, "step {i}: {div} of {v}");
			}
			assert!((all(&g) / a - 1.0).abs() < 0.1, "{} of the smoke", all(&g) / a);
			let up = g.q[0].iter().enumerate().map(|(i, v)| *v as f64 * d.cell(i)[2] as f64).sum::<f64>() / all(&g);
			assert!(up > 18.0, "it rises: {up}");
		}
	}
	#[test]
	fn noise_has_no_sources() {
		let v = |x: usize, y: usize, z: usize| NOISE[(x & 63) | (y & 63) << 6 | (z & 63) << 12];
		let (mut div, mut all) = (0.0, 0.0);
		for i in 0..4000usize {
			let (x, y, z) = (i * 7 % 64, i * 13 % 64, i * 29 % 64);
			let (a, b, c) = (v(x + 1, y, z).x - v(x + 63, y, z).x, v(x, y + 1, z).y - v(x, y + 63, z).y, v(x, y, z + 1).z - v(x, y, z + 63).z);
			div += (a + b + c).abs();
			all += a.abs() + b.abs() + c.abs();
		}
		assert!(div < all * 0.06, "{div} of {all}");
	}
	#[test]
	fn tiles_give_back_what_went_in() {
		let part = Part::new(IVec3::new(-3, 2, 5), IVec3::new(20, 17, 30));
		let q = part.d.fill(|x, y, z| if x > 12 && x < 24 && y > 0 && z > 3 && y < 16 && z < 26 { (x + y * 2 + z * 3) as f32 / 64.0 } else { 0.0 });
		let at = tiles(&part, &[&q], 1e-4);
		let f = Frame::default().with("tiles", Col::V(at.iter().map(|t| t.as_vec3()).collect())).with("density", Col::H(pack(&part, &at, &q)));
		let (lo, n, data) = dense(&[(&f, 1.0)], "density", "tiles", 1).unwrap();
		for z in 0..part.size().z {
			for y in 0..part.size().y {
				for x in 0..part.size().x {
					let c = IVec3::new(x, y, z) + part.lo - lo;
					let want = q[part.d.at(x as usize + 1, y as usize + 1, z as usize + 1)];
					let got = if c.cmpge(IVec3::ZERO).all() && c.cmplt(n.as_ivec3()).all() { data[(c.x + n.x as i32 * (c.y + n.y as i32 * c.z)) as usize] } else { 0.0 };
					assert_eq!(got, want);
				}
			}
		}
	}
}
