//! Things that bend: particles in the world, held together by `pbd`, pushed by air and pressure, stopped by colliders and
//! by themselves. Cloth is a sheet of them, a soft body a lattice whose surface is carried along.
use crate::cells::Cells;
use crate::collide::Colliders;
use crate::engine::Step;
use crate::forces::{Fields, Push, Weights};
use crate::pbd::{self, Arch, Bend, Colors, Dist, Near, Tet};
use anyhow::{Result, bail};
use glam::Vec3;
use rayon::prelude::*;
use std::sync::Arc;

/// Pieces of work that are not worth another thread.
const PART: usize = 512;
/// How much neighbours get in each other's way within one pass; measured on a strip that sags.
const EAGER: f32 = 1.5;

/// What never changes: shared by all states of a simulation.
#[derive(Default)]
pub struct Build {
	pub edges: Colors<Dist>,
	pub shear: Colors<Dist>,
	pub bends: Colors<Bend>,
	/// bending over 2, 4, 8 ... edges
	pub arches: Vec<Colors<Arch>>,
	/// for the hinges and each level of arches: how much a typical one gives, and how easily its points move
	pub ease: Vec<(f32, f32)>,
	/// from the longest to the shortest
	pub links: Vec<Colors<Dist>>,
	pub tets: Colors<Tet>,
	pub tris: Vec<[u32; 3]>,
	/// triangles round each point of the surface
	pub round: Near<u32>,
	/// surface points that are not particles: between which four, and how near to each
	pub tied: Option<Tied>,
	pub rest: Vec<Vec3>,
	/// inverse masses
	pub im: Vec<f32>,
	/// 1 goes where the input goes, 0 is free
	pub hold: Vec<f32>,
	pub volume: f32,
	/// distance at which it touches itself
	pub own: f32,
}
pub struct Tied {
	pub at: Vec<([u32; 4], [f32; 4])>,
	pub back: Near<(u32, f32)>,
}
impl Tied {
	pub fn new(at: Vec<([u32; 4], [f32; 4])>, nodes: usize) -> Tied {
		let l: Vec<(u32, (u32, f32))> = at.iter().enumerate().flat_map(|(s, (n, b))| (0..4).map(move |k| (n[k], (s as u32, b[k])))).filter(|x| x.1.1 > 0.0).collect();
		Tied { back: Near::new(nodes, &l), at }
	}
	pub fn points(&self, x: &[Vec3]) -> Vec<Vec3> {
		self.at.par_iter().with_min_len(PART).map(|(n, b)| (0..4).map(|k| x[n[k] as usize] * b[k]).sum()).collect()
	}
	/// Share something that acts on the surface among the particles.
	fn spread(&self, f: &[Vec3]) -> Vec<Vec3> {
		(0..self.back.at.len() - 1).into_par_iter().with_min_len(PART).map(|n| self.back.of(n).iter().map(|(s, b)| f[*s as usize] * *b).sum()).collect()
	}
}
/// Settings that may change from frame to frame.
#[derive(Clone, Debug)]
pub struct Cfg {
	pub substeps: usize,
	/// one over newtons per metre
	pub stretch: f32,
	pub squeeze: f32,
	pub shear: f32,
	pub bend: f32,
	/// Lamé's numbers, for solids
	pub mu: f32,
	pub lambda: f32,
	pub damping: f32,
	pub bend_damping: f32,
	pub slow: f32,
	pub pinned: bool,
	/// how fast partly held particles go back, per second
	pub pull: f32,
	pub pressure: f32,
	/// share of the volume at the start; 0 = as it comes
	pub inflate: f32,
	pub sew: f32,
	pub air: f32,
	pub friction: f32,
	pub gap: f32,
	pub own: bool,
	pub own_friction: f32,
	pub weights: Weights,
}
#[derive(Clone)]
pub struct Body {
	pub build: Arc<Build>,
	pub x: Vec<Vec3>,
	pub v: Vec<Vec3>,
	pub to: Vec<Vec3>,
	pub seams: Colors<Dist>,
	/// how far a surface point may go before it can touch anything
	free: Vec<f32>,
	pub col: Colliders,
}

impl Body {
	pub fn new(build: Build, x: Vec<Vec3>, seams: Colors<Dist>) -> Body {
		let n = build.tied.as_ref().map_or(x.len(), |t| t.at.len());
		Body { v: vec![Vec3::ZERO; x.len()], to: x.clone(), x, seams, free: vec![0.0; n], col: Colliders::default(), build: Arc::new(build) }
	}
	pub fn bytes(&self) -> usize {
		self.x.len() * 36 + self.free.len() * 4 + self.seams.bytes()
	}
	pub fn surface(&self) -> Vec<Vec3> {
		self.build.tied.as_ref().map_or_else(|| self.x.clone(), |t| t.points(&self.x))
	}
	/// What each point stands for: its share of the area, towards the outside; also what the volume gains when it moves.
	fn areas(&self, p: &[Vec3]) -> Vec<Vec3> {
		let b = &self.build;
		(0..p.len())
			.into_par_iter()
			.with_min_len(PART)
			.map(|i| {
				b.round
					.of(i)
					.iter()
					.map(|t| {
						let [a, b, c] = b.tris[*t as usize].map(|v| p[v as usize]);
						(b - a).cross(c - a)
					})
					.sum::<Vec3>() / 6.0
			})
			.collect()
	}
	/// One frame; `to` is where the input is at its end.
	pub fn frame(&mut self, step: &Step, c: &Cfg, fields: &Fields, to: Option<Vec<Vec3>>) -> Result<()> {
		let b = self.build.clone();
		let n = c.substeps.max(1);
		let h = step.dt / n as f32;
		let from = match to {
			Some(t) => std::mem::replace(&mut self.to, t),
			None => self.to.clone(),
		};
		if h <= 0.0 {
			return Ok(());
		}
		let held = |i: usize| c.pinned && b.hold[i] >= 0.999;
		let w: Vec<f32> = b.im.iter().enumerate().map(|(i, w)| if held(i) { 0.0 } else { *w }).collect();
		let part: Vec<u32> = if c.pinned { (0..self.x.len() as u32).filter(|i| b.hold[*i as usize] > 0.0 && !held(*i as usize)).collect() } else { Vec::new() };
		let g = step.gravity() * c.weights.gravity;
		let calm = (-c.slow * h).exp();
		let every = n.div_ceil(5);
		let mut push: Vec<Push> = Vec::new();
		let mut old = self.x.clone();
		// one pass brings only a share of the stiffness of what is stiff for its weight; the next level does the rest
		let mut left = 1.0f32;
		let bend: Vec<f32> = b
			.ease
			.iter()
			.map(|(give, w)| {
				let r = left;
				let a = give * c.bend / r.max(1e-6) / (h * h);
				left *= 1.0 - a / (a + EAGER * w);
				if r > 0.02 { c.bend / r } else { 0.0 }
			})
			.collect();
		let mut own = Own::default();
		let travel = self.col.travel() / n as f32;
		for k in 0..n {
			let (k0, k1) = (k as f32 / n as f32, (k + 1) as f32 / n as f32);
			// ---- forces
			let skin = b.tied.as_ref().map(|t| (t.points(&self.x), t.points(&self.v)));
			let (sx, sv) = skin.as_ref().map_or((&self.x, &self.v), |s| (&s.0, &s.1));
			if !fields.is_empty() && k % every == 0 {
				push = sx.par_iter().zip(sv.par_iter()).with_min_len(64).map(|(p, v)| fields.at(*p, *v, k as f32 * h, &c.weights)).collect();
			}
			let area = self.areas(sx);
			let none = Push::default();
			let force: Vec<Vec3> = (0..sx.len())
				.into_par_iter()
				.with_min_len(PART)
				.map(|i| {
					let p = push.get(i).unwrap_or(&none);
					let a = area[i];
					let size = a.length();
					let mut f = a * c.pressure;
					if size > 1e-12 && c.air > 0.0 {
						let rel = p.air - sv[i];
						let l = rel.length();
						// air of 1.2 kg/m³ that is stopped by the surface, and a little that drags along it
						f += (a / size * rel.dot(a) + rel * (size * 0.03)) * (0.6 * c.air * l);
					}
					f
				})
				.collect();
			let force = b.tied.as_ref().map_or_else(|| force.clone(), |t| t.spread(&force));
			let more: Option<Vec<Vec3>> = if push.is_empty() { None } else { Some(b.tied.as_ref().map_or_else(|| push.iter().map(|p| p.acc).collect(), |t| { let a: Vec<Vec3> = push.iter().map(|p| p.acc).collect(); t.spread(&a) })) };
			let share: Option<Vec<f32>> = more.as_ref().and(b.tied.as_ref()).map(|t| (0..self.x.len()).map(|n| t.back.of(n).iter().map(|x| x.1).sum::<f32>().max(1.0)).collect());
			std::mem::swap(&mut old, &mut self.x);
			let v = &self.v;
			self.x.par_iter_mut().with_min_len(PART).enumerate().for_each(|(i, x)| {
				if w[i] == 0.0 {
					// what the input does not move stays, to the last bit
					*x = if held(i) { from[i].lerp(self.to[i], k1) } else { old[i] };
					return;
				}
				let mut a = force[i] * w[i];
				// air never makes anything faster than itself within one step
				let most = (v[i].length() + push.get(i).map_or(0.0, |p| p.air.length())) / h + c.pressure.abs() * 1e3 + 100.0;
				if a.length_squared() > most * most {
					a = a.normalize() * most;
				}
				if let Some(m) = &more {
					a += m[i] / share.as_ref().map_or(1.0, |s| s[i]);
				}
				*x = old[i] + (v[i] * calm + (a + g) * h) * h;
			});
			// ---- what holds it together
			for l in &b.links {
				pbd::dist(l, &mut self.x, &old, &w, h, 0.0, c.stretch, 1.0);
			}
			if !self.seams.is_empty() {
				if c.sew > 0.0 {
					self.seams.items.iter_mut().for_each(|s| s.rest = (s.rest - c.sew * h).max(0.0));
				}
				pbd::dist(&self.seams, &mut self.x, &old, &w, h, 0.0, 1.0, 1.0);
			}
			for (l, s) in b.arches.iter().zip(bend.iter().skip(1)).rev().filter(|x| *x.1 > 0.0) {
				pbd::arch(l, &mut self.x, &w, h, *s);
			}
			pbd::bend(&b.bends, &mut self.x, &old, &w, h, c.bend_damping, c.bend);
			pbd::dist(&b.shear, &mut self.x, &old, &w, h, c.damping, c.shear, c.squeeze);
			pbd::dist(&b.edges, &mut self.x, &old, &w, h, c.damping, c.stretch, c.squeeze);
			if !b.tets.is_empty() {
				pbd::tets(&b.tets, &mut self.x, &old, &w, h, c.mu, c.lambda, c.damping);
			}
			for i in &part {
				let i = *i as usize;
				let s = b.hold[i];
				let k = (h * c.pull).powi(2) * s / (1.0 - s);
				self.x[i] = (self.x[i] + from[i].lerp(self.to[i], k1) * k) / (1.0 + k);
			}
			if c.inflate > 0.0 {
				self.keep_volume(c.inflate, &w);
			}
			if c.own && b.tied.is_none() {
				own.solve(&mut self.x, &old, &w, &b, &self.seams, c.own_friction);
			}
			if !self.col.is_empty() {
				self.touch(&mut old, &w, c, k0, k1, n as f32, travel);
			}
			let x = &self.x;
			self.v.par_iter_mut().with_min_len(PART).enumerate().for_each(|(i, v)| *v = (x[i] - old[i]) / h);
		}
		if self.x.par_iter().any(|p| !p.is_finite() || p.abs().max_element() > 1e7) {
			bail!("it flew apart: use more substeps, less stiffness or slower motion");
		}
		Ok(())
	}
	fn keep_volume(&mut self, share: f32, w: &[f32]) {
		let b = self.build.clone();
		let s = self.surface();
		let mid = s[0];
		let v = pbd::sum(b.tris.len(), |t| {
			let [a, b, c] = b.tris[t].map(|v| s[v as usize] - mid);
			a.dot(b.cross(c)) as f64 / 6.0
		}) as f32;
		let g = self.areas(&s);
		let g = b.tied.as_ref().map_or_else(|| g.clone(), |t| t.spread(&g));
		let sum = pbd::sum(g.len(), |i| (w[i] * g[i].length_squared()) as f64) as f32;
		if sum < 1e-20 {
			return;
		}
		let k = (b.volume * share - v) / sum;
		self.x.par_iter_mut().with_min_len(PART).enumerate().for_each(|(i, x)| *x += g[i] * (k * w[i]));
	}
	/// Keep out of the colliders, and rub against them.
	#[allow(clippy::too_many_arguments)]
	fn touch(&mut self, old: &mut [Vec3], w: &[f32], c: &Cfg, k0: f32, k1: f32, n: f32, travel: f32) {
		let col = &self.col;
		let most = col.thickest() + c.gap;
		// where a point goes, and what of that must not become speed because it was too near before
		let push = |p: Vec3, was: Vec3, free: &mut f32| -> Option<(Vec3, Vec3)> {
			let way = p.distance(was) + travel;
			*free -= way;
			if *free > most {
				return None;
			}
			let reach = most + way * 4.0 + most * 0.5;
			let (mut p, start) = (p, p);
			let (mut quiet, mut near) = (Vec3::ZERO, reach);
			col.each(start, was, k0, k1, reach, |h| {
				let room = col.list[h.which].thickness + c.gap;
				// a neighbour may have pushed it already
				let d = h.dist + (p - start).dot(h.normal);
				near = near.min(d);
				if d >= room {
					return;
				}
				let deep = room - d;
				p += h.normal * deep;
				let go = (p - was) - h.moved / n;
				let before = (room - (d - (go.dot(h.normal) - deep))).clamp(0.0, deep);
				quiet += h.normal * before;
				let side = go - h.normal * go.dot(h.normal);
				let l = side.length();
				let mu = (col.list[h.which].friction * c.friction).sqrt();
				if l > 1e-9 {
					p -= side * (mu * (deep - before) / l).min(1.0);
				}
			});
			*free = near;
			(p != start).then_some((p - start, quiet))
		};
		let free = &mut self.free;
		match &self.build.tied {
			None => self.x.par_iter_mut().zip(old.par_iter_mut()).zip(free.par_iter_mut()).zip(w.par_iter()).with_min_len(64).for_each(|(((x, o), f), w)| {
				if *w > 0.0
					&& let Some((d, q)) = push(*x, *o, f)
				{
					*x += d;
					*o += q;
				}
			}),
			Some(t) => {
				let (p, q) = (t.points(&self.x), t.points(old));
				let l: Vec<Option<(Vec3, Vec3)>> = p.par_iter().zip(q.par_iter()).zip(free.par_iter_mut()).with_min_len(64).map(|((p, q), f)| push(*p, *q, f)).collect();
				if l.iter().all(|x| x.is_none()) {
					return;
				}
				// how strongly the four react
				let k: Vec<f32> = t.at.par_iter().with_min_len(PART).map(|(n, b)| 1.0 / (0..4).map(|k| b[k] * b[k] * w[n[k] as usize]).sum::<f32>().max(1e-12)).collect();
				let (x, back) = (&mut self.x, &t.back);
				x.par_iter_mut().zip(old.par_iter_mut()).enumerate().with_min_len(PART).for_each(|(i, (x, o))| {
					let (mut d, mut q, mut sum) = (Vec3::ZERO, Vec3::ZERO, 0.0f32);
					for (s, b) in back.of(i) {
						if let Some((a, c)) = l[*s as usize] {
							let f = b * w[i] * k[*s as usize];
							d += a * (f * b);
							q += c * (f * b);
							sum += b;
						}
					}
					if sum > 0.0 {
						*x += d / sum;
						*o += q / sum;
					}
				});
			}
		}
	}
}

/// Contact with itself: the points keep a distance, or the one they had at rest when that was smaller.
#[derive(Default)]
struct Own {
	near: Near<u32>,
	at: Vec<Vec3>,
}
impl Own {
	fn solve(&mut self, x: &mut [Vec3], old: &[Vec3], w: &[f32], b: &Build, seams: &Colors<Dist>, friction: f32) {
		let d = b.own;
		let slack = d * 0.5;
		let stale = self.at.is_empty() || x.par_iter().zip(self.at.par_iter()).with_min_len(4096).map(|(a, b)| a.distance_squared(*b)).reduce(|| 0.0, f32::max) > slack * slack * 0.25;
		if stale {
			let cells = Cells::new(x, d + slack);
			let l: Vec<Vec<u32>> = x
				.par_iter()
				.enumerate()
				.with_min_len(64)
				.map(|(i, p)| {
					let mut l = Vec::new();
					cells.each(*p, d + slack, |j, _, _| {
						// neighbours in the cloth never come nearer than they are made
						if j as usize != i && b.rest[i].distance_squared(b.rest[j as usize]) > d * d * 0.3 {
							l.push(j);
						}
					});
					l.sort_unstable();
					l
				})
				.collect();
			let mut at = vec![0u32; x.len() + 1];
			l.iter().enumerate().for_each(|(i, l)| at[i + 1] = at[i] + l.len() as u32);
			self.near = Near { at, l: l.concat() };
			if !seams.is_empty() {
				// sewn together: they shall touch
				let mut s: Vec<(u32, u32)> = seams.items.iter().flat_map(|s| [(s.v[0], s.v[1]), (s.v[1], s.v[0])]).collect();
				s.sort_unstable();
				let l: Vec<(u32, u32)> = (0..x.len()).flat_map(|i| self.near.of(i).iter().map(move |j| (i as u32, *j)).collect::<Vec<_>>()).filter(|p| s.binary_search(p).is_err()).collect();
				self.near = Near::new(x.len(), &l);
			}
			self.at = x.to_vec();
		}
		if self.near.l.is_empty() {
			return;
		}
		let p: &[Vec3] = x;
		let move_by: Vec<Vec3> = (0..p.len())
			.into_par_iter()
			.with_min_len(256)
			.map(|i| {
				if w[i] == 0.0 {
					return Vec3::ZERO;
				}
				let (mut s, mut n) = (Vec3::ZERO, 0.0f32);
				for j in self.near.of(i) {
					let j = *j as usize;
					let r = p[i] - p[j];
					let l2 = r.length_squared();
					let want = d.min(b.rest[i].distance(b.rest[j]));
					if l2 >= want * want {
						continue;
					}
					let l = l2.sqrt();
					let dir = if l > 1e-9 { r / l } else { Vec3::Z };
					let share = w[i] / (w[i] + w[j]);
					let deep = want - l;
					s += dir * (deep * share);
					let go = (p[i] - old[i]) - (p[j] - old[j]);
					let side = go - dir * go.dot(dir);
					let sl = side.length();
					if sl > 1e-9 {
						s -= side * ((friction * deep / sl).min(1.0) * share);
					}
					n += 1.0;
				}
				if n > 0.0 { s / (0.5 + 0.5 * n) } else { s }
			})
			.collect();
		x.par_iter_mut().zip(move_by.par_iter()).with_min_len(1024).for_each(|(x, d)| *x += *d);
	}
}
