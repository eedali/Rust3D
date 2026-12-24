//! Work on curves.
use super::reshape::{fillet, retype, subdivide, trim};
use super::*;
use crate::spline::{ALIGNED, AUTO, BEZIER, CATMULL, Curves, FREE, NURBS, POLY, VECTOR};
use glam::{Mat3, Quat, Vec2, Vec3, Vec4};
use r3d_core::{AttrData, Domain, EarClip, Mesh, attr};
use r3d_nodes::field::{Col, Space};

type Row = ([u32; 2], [f32; 2]);

/// Replace the points of the picked curves by blends of their evaluated points; the others stay as they look.
fn respace(c: &Curves, pick: &dyn Fn(usize) -> bool, f: &(dyn Fn(usize, &mut Vec<Row>) + Sync)) -> Curves {
	use rayon::prelude::*;
	let e = c.evaluated();
	let picked: Vec<bool> = (0..c.curves()).map(pick).collect();
	if !picked.iter().any(|p| *p) {
		return c.clone();
	}
	let rows: Vec<Vec<Row>> = (0..c.curves())
		.into_par_iter()
		.with_min_len(64)
		.map(|i| {
			let mut l = Vec::new();
			if picked[i] {
				f(i, &mut l);
			} else {
				l.extend(e.range(i).map(|k| ([k as u32; 2], [1.0, 0.0])));
			}
			l
		})
		.collect();
	c.from_rows(rows.iter().map(|r| r.len() as u32).collect(), &rows.concat())
}
fn set_curve(c: &mut Curves, name: &str, kind: Kind, one: impl Fn(usize) -> Cell) {
	let n = c.curves();
	let v: Vec<Cell> = (0..n).map(one).collect();
	let col = match kind {
		Kind::Bool => Col::Bool(v.iter().map(|c| matches!(c, Cell::Bool(true))).collect()),
		_ => Col::Int(v.iter().map(|c| if let Cell::Int(i) = c { *i } else { 0 }).collect()),
	};
	c.curve.insert(name.into(), col);
}
/// Points at equal steps along curves: a number of them, or by distance.
fn spaced(c: &Curves, mode: &str, least: usize, pick: &dyn Fn(usize) -> bool, count: &dyn Fn(usize) -> i32, length: &dyn Fn(usize) -> f32) -> Result<Curves> {
	if mode == "evaluated" {
		return Ok(respace(c, pick, &|i, l| l.extend(c.evaluated().range(i).map(|k| ([k as u32; 2], [1.0, 0.0])))));
	}
	let e = c.evaluated();
	let n: Vec<usize> = (0..c.curves())
		.map(|i| {
			if !pick(i) {
				return 0;
			}
			if mode == "length" {
				let k = (e.total[i] as f64 / length(i).max(1e-6) as f64).floor();
				(k as usize + 1).max(if e.cyclic[i] { 1 } else { least })
			} else {
				count(i).max(1) as usize
			}
		})
		.collect();
	limit(n.iter().map(|x| *x as f64).sum(), 2e8, "points")?;
	Ok(respace(c, pick, &|i, l| {
		let k = n[i];
		let steps = if e.cyclic[i] { k } else { (k - 1).max(1) };
		l.extend((0..k).map(|j| e.locate(i, e.total[i] * j as f32 / steps as f32)));
	}))
}
fn spline_fields(r: &mut Run, n: &Node, g: &Geo, names: &[(&str, Kind)]) -> Result<Vec<Arr>> {
	let f: Vec<Field> = names.iter().map(|(s, k)| r.field(n, s, *k)).collect::<Result<_>>()?;
	Ok(evaluate(&g.at(On::Spline), &f.iter().collect::<Vec<_>>()))
}

/// Sweep profiles along curves.
fn sweep(c: &Curves, prof: Option<&Curves>, scale: &[f32], caps: bool) -> Mesh {
	let e = c.evaluated();
	let Some(prof) = prof else {
		// no profile: the bare line
		let mut edges = Vec::new();
		for i in 0..c.curves() {
			let r = e.range(i);
			for k in r.clone() {
				if k + 1 < r.end {
					edges.push([k as u32, k as u32 + 1]);
				} else if e.cyclic[i] && r.len() > 2 {
					edges.push([k as u32, r.start as u32]);
				}
			}
		}
		let mut m = Mesh { positions: e.positions.clone(), edges: edges.into(), materials: c.materials.clone(), ..Default::default() };
		for (k, a) in c.point.iter().filter(|a| keeps(a.0)) {
			if let Some(d) = data_of(&e.src.col(a)) {
				m.set_attr(k, Domain::Vertex, d);
			}
		}
		return m;
	};
	let pe = prof.evaluated();
	struct Pair {
		c: usize,
		p: usize,
		/// points along, points round, pieces along, pieces round
		nu: usize,
		np: usize,
		su: usize,
		sp: usize,
		caps: bool,
	}
	let mut pairs = Vec::new();
	for i in 0..c.curves() {
		for p in 0..prof.curves() {
			let (nu, np) = (e.range(i).len(), pe.range(p).len());
			if nu == 0 || np == 0 {
				continue;
			}
			let su = if e.cyclic[i] && nu > 2 { nu } else { nu - 1 };
			let sp = if pe.cyclic[p] && np > 2 { np } else { np - 1 };
			pairs.push(Pair { c: i, p, nu, np, su, sp, caps: caps && sp == np && su < nu && nu > 1 });
		}
	}
	let sizes = |f: &dyn Fn(&Pair) -> usize| -> Vec<u32> { pairs.iter().map(|p| f(p) as u32).collect() };
	let vn = sizes(&|p| p.nu * p.np);
	// the lines along first, then the rings
	let en = sizes(&|p| p.nu * p.sp + p.su * p.np);
	let fnn = sizes(&|p| p.su * p.sp + if p.caps { 2 } else { 0 });
	let cn = sizes(&|p| p.su * p.sp * 4 + if p.caps { 2 * p.np } else { 0 });
	let (vs, es, cs) = (offsets(vn.iter().copied()), offsets(en.iter().copied()), offsets(cn.iter().copied()));
	let mut m = Mesh { name: "Curve".into(), ..Default::default() };
	let flat = pe.positions.clone();
	m.positions = pieces(&vn, |i, o: &mut [Vec3]| {
		let p = &pairs[i];
		let (er, pr) = (e.range(p.c), pe.range(p.p));
		for u in 0..p.nu {
			let k = er.start + u;
			let (n, t, s) = (e.normals[k], e.tangents[k], scale[k]);
			let b = t.cross(n);
			for q in 0..p.np {
				let f = flat[pr.start + q];
				o[u * p.np + q] = e.positions[k] + (n * f.x + b * f.y + t * f.z) * s;
			}
		}
	})
	.into();
	m.edges = pieces(&en, |i, o: &mut [[u32; 2]]| {
		let (p, v) = (&pairs[i], vs[i]);
		let mut w = 0;
		for q in 0..p.np {
			for u in 0..p.su {
				o[w] = [v + (u * p.np + q) as u32, v + ((u + 1) % p.nu * p.np + q) as u32];
				w += 1;
			}
		}
		for u in 0..p.nu {
			for q in 0..p.sp {
				o[w] = [v + (u * p.np + q) as u32, v + (u * p.np + (q + 1) % p.np) as u32];
				w += 1;
			}
		}
	})
	.into();
	let mut off = vec![0u32];
	off.extend(pieces(&fnn, |i, o: &mut [u32]| {
		let (p, c) = (&pairs[i], cs[i]);
		let quads = p.su * p.sp;
		o.iter_mut().enumerate().for_each(|(f, o)| *o = c + if f < quads { (f as u32 + 1) * 4 } else { (quads * 4 + (f + 1 - quads) * p.np) as u32 });
	}));
	m.face_offsets = off.into();
	// per corner: which ring, which point
	let corner = |p: &Pair, k: usize| -> (usize, usize) {
		let quads = p.su * p.sp * 4;
		if k < quads {
			let (f, j) = (k / 4, k % 4);
			let (u, q) = (f / p.sp, f % p.sp);
			(u + (j >= 2) as usize, q + (j == 1 || j == 2) as usize)
		} else if k < quads + p.np {
			(0, p.np - 1 - (k - quads))
		} else {
			(p.nu - 1, k - quads - p.np)
		}
	};
	m.corner_verts = pieces(&cn, |i, o: &mut [u32]| {
		let (p, v) = (&pairs[i], vs[i]);
		o.iter_mut().enumerate().for_each(|(k, o)| {
			let (u, q) = corner(p, k);
			*o = v + (u % p.nu * p.np + q % p.np) as u32;
		});
	})
	.into();
	m.corner_edges = pieces(&cn, |i, o: &mut [u32]| {
		let (p, e) = (&pairs[i], es[i]);
		let quads = p.su * p.sp * 4;
		let ring = |u: usize, q: usize| (p.su * p.np + u % p.nu * p.sp + q) as u32;
		let along = |u: usize, q: usize| (q % p.np * p.su + u) as u32;
		o.iter_mut().enumerate().for_each(|(k, o)| {
			*o = e + if k < quads {
				let (f, j) = (k / 4, k % 4);
				let (u, q) = (f / p.sp, f % p.sp);
				match j {
					0 => ring(u, q),
					1 => along(u, q + 1),
					2 => ring(u + 1, q),
					_ => along(u, q),
				}
			} else if k < quads + p.np {
				// backwards: from point q to q - 1
				ring(0, (p.np - 1 - (k - quads) + p.np - 1) % p.np)
			} else {
				ring(p.nu - 1, k - quads - p.np)
			};
		});
	})
	.into();
	// a square UV grid: once round, and along by the same measure
	let uv = pieces(&cn, |i, o: &mut [Vec2]| {
		let p = &pairs[i];
		let (er, pr) = (e.range(p.c), pe.range(p.p));
		let round = pe.total[p.p].max(1e-9);
		let quads = p.su * p.sp * 4;
		o.iter_mut().enumerate().for_each(|(k, o)| {
			let (u, q) = corner(p, k);
			*o = if k < quads {
				let a = if q < p.np { pe.along[pr.start + q] } else { round } / round;
				let b = if u < p.nu { e.along[er.start + u] } else { e.total[p.c] } / (round * scale[er.start].abs().max(1e-6));
				Vec2::new(a, b)
			} else {
				flat[pr.start + q].truncate()
			};
		});
	});
	m.set_attr(attr::UV, Domain::Corner, AttrData::Vec2(uv.into()));
	// creases where the profile has corners, and round the caps
	let corner_at: Vec<bool> = (0..prof.curves())
		.flat_map(|p| {
			let r = pe.range(p);
			let n = r.len();
			let cyc = pe.cyclic[p];
			(0..n)
				.map(|i| {
					if n < 3 || (!cyc && (i == 0 || i + 1 == n)) {
						return false;
					}
					let q = |i: usize| flat[r.start + i % n];
					(q(i) - q(i + n - 1)).angle_between(q(i + 1) - q(i)) > 0.7
				})
				.collect::<Vec<_>>()
		})
		.collect();
	if corner_at.iter().any(|x| *x) || pairs.iter().any(|p| p.caps) {
		let sharp = pieces(&en, |i, o: &mut [u8]| {
			let p = &pairs[i];
			let (lines, rings) = (p.su * p.np, p.nu * p.sp);
			let pr = pe.range(p.p);
			o.iter_mut().enumerate().for_each(|(k, o)| *o = if k >= lines { p.caps && (k - lines < p.sp || k - lines >= rings - p.sp) } else { corner_at[pr.start + k / p.su] } as u8);
		});
		m.set_attr(attr::SHARP_EDGE, Domain::Edge, AttrData::Bool(sharp.into()));
	}
	// what the curve carries wins over what the profile carries
	for (k, a) in prof.point.iter().filter(|a| keeps(a.0) && !c.point.contains_key(a.0.as_str())) {
		let a = pe.src.col(a);
		let v = crate::same_col!(&a, b => pieces(&vn, |i, o| { let p = &pairs[i]; let pr = pe.range(p.p); o.iter_mut().enumerate().for_each(|(x, o)| *o = b[pr.start + x % p.np]) }));
		if let Some(d) = data_of(&v) {
			m.set_attr(k, Domain::Vertex, d);
		}
	}
	for (k, a) in c.point.iter().filter(|a| keeps(a.0)) {
		let a = e.src.col(a);
		let v = crate::same_col!(&a, b => pieces(&vn, |i, o| { let p = &pairs[i]; let er = e.range(p.c); o.iter_mut().enumerate().for_each(|(x, o)| *o = b[er.start + x / p.np]) }));
		if let Some(d) = data_of(&v) {
			m.set_attr(k, Domain::Vertex, d);
		}
	}
	for (k, a) in c.curve.iter().filter(|a| keeps(a.0) || *a.0 == attr::MATERIAL) {
		let v = crate::same_col!(a, b => pieces(&fnn, |i, o| o.fill(b[pairs[i].c])));
		if let Some(d) = data_of(&v) {
			m.set_attr(k, Domain::Face, d);
		}
	}
	m.materials = c.materials.clone();
	m
}
/// Attributes that mean something on other things than curves too.
pub(super) fn keeps(name: &str) -> bool {
	!name.starts_with("handle_") && !name.starts_with("nurbs_") && !matches!(name, "radius" | "tilt" | "cyclic" | "curve_type" | "resolution" | "normal_mode" | "custom_normal" | "material_index")
}

fn spot(p: Vec3) -> [i64; 2] {
	[(p.x as f64 * 1e5).round() as i64, (p.y as f64 * 1e5).round() as i64]
}
/// Outlines that cross each other as such that do not. None when there is nothing to do.
fn untangled(lines: &[&[Vec3]], wind: bool) -> Option<Vec<Vec<Vec3>>> {
	let bounds = |l: &[Vec3]| l.iter().fold((Vec2::MAX, Vec2::MIN), |b, p| (b.0.min(p.truncate()), b.1.max(p.truncate())));
	let b: Vec<_> = lines.iter().map(|l| bounds(l)).collect();
	let side = |a: Vec2, b: Vec2, p: Vec2| (b - a).perp_dot(p - a);
	let cross = |a: &[Vec3], b: &[Vec3]| {
		(0..a.len()).any(|i| {
			let (p, q) = (a[i].truncate(), a[(i + 1) % a.len()].truncate());
			(0..b.len()).any(|j| {
				let (s, t) = (b[j].truncate(), b[(j + 1) % b.len()].truncate());
				side(p, q, s) * side(p, q, t) <= 0.0 && side(s, t, p) * side(s, t, q) <= 0.0
			})
		})
	};
	let meet = (0..lines.len()).any(|i| {
		(0..i).any(|j| b[i].0.cmplt(b[j].1).all() && b[j].0.cmplt(b[i].1).all() && lines[i].len() * lines[j].len() < 1 << 22 && cross(lines[i], lines[j]))
	});
	if !meet {
		return None;
	}
	use clipper2_rust::{FillRule, PathsD, PointD};
	let p: PathsD = lines.iter().map(|l| l.iter().map(|q| PointD::new(q.x as f64, q.y as f64)).collect()).collect();
	let r = clipper2_rust::union_subjects_d(&p, if wind { FillRule::NonZero } else { FillRule::EvenOdd }, 6);
	Some(r.iter().map(|l| l.iter().map(|q| Vec3::new(q.x as f32, q.y as f32, 0.0)).collect()).collect())
}
/// Triangles of flat outlines, holes included, in their XY plane. Outlines by even-odd nesting or by the way they
/// run; a hole is joined to what is round it by a cut (Eberly, Triangulation by Ear Clipping).
pub fn fill_outlines(lines: &[&[Vec3]], ngons: bool, wind: bool) -> Vec<Vec<u32>> {
	let start: Vec<u32> = offsets(lines.iter().map(|l| l.len() as u32));
	let area = |l: &[Vec3]| (0..l.len()).map(|i| l[i].truncate().perp_dot(l[(i + 1) % l.len()].truncate())).sum::<f32>();
	let inside = |p: Vec2, l: &[Vec3]| {
		let mut c = false;
		for i in 0..l.len() {
			let (a, b) = (l[i].truncate(), l[(i + 1) % l.len()].truncate());
			if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
				c = !c;
			}
		}
		c
	};
	let ok: Vec<usize> = (0..lines.len()).filter(|i| lines[*i].len() > 2).collect();
	// the outlines round each one
	let parents: Vec<Vec<usize>> = ok.iter().map(|&i| ok.iter().copied().filter(|&j| j != i && inside(lines[i][0].truncate(), lines[j])).collect()).collect();
	// true: something begins inside, false: something ends, None: nothing changes at this line
	let turn = |i: usize| if area(lines[i]) > 0.0 { 1 } else { -1 };
	let role: Vec<Option<bool>> = ok
		.iter()
		.zip(&parents)
		.map(|(&i, p)| {
			if !wind {
				return Some(p.len() % 2 == 0);
			}
			let w: i32 = p.iter().map(|j| turn(*j)).sum();
			let now = w + turn(i);
			((w == 0) != (now == 0)).then_some(w == 0)
		})
		.collect();
	// lines that change nothing do not count
	let parents: Vec<Vec<usize>> = parents.iter().map(|p| p.iter().copied().filter(|j| role[ok.iter().position(|o| o == j).unwrap()].is_some()).collect()).collect();
	let mut out = Vec::new();
	let mut ear = EarClip::default();
	for (k, &i) in ok.iter().enumerate() {
		if role[k] != Some(true) {
			continue;
		}
		let ring = |i: usize, ccw: bool| -> Vec<u32> {
			let mut l: Vec<u32> = (0..lines[i].len() as u32).map(|x| start[i] + x).collect();
			if (area(lines[i]) > 0.0) != ccw {
				l.reverse();
			}
			l
		};
		let pos = |v: u32| {
			let c = start.partition_point(|s| *s <= v) - 1;
			lines[c][(v - start[c]) as usize]
		};
		let mut poly = ring(i, true);
		let mut holes: Vec<Vec<u32>> = ok.iter().enumerate().filter(|(q, _)| role[*q] == Some(false) && parents[*q].contains(&i) && parents[*q].len() == parents[k].len() + 1).map(|(_, h)| ring(*h, false)).collect();
		if ngons && holes.is_empty() {
			out.push(poly);
			continue;
		}
		// from the right to the left, so that every hole sees something already joined
		let right = |h: &Vec<u32>| h.iter().map(|v| pos(*v).x).fold(f32::MIN, f32::max);
		holes.sort_by(|a, b| right(b).total_cmp(&right(a)));
		for h in holes {
			let hi = (0..h.len()).max_by(|a, b| pos(h[*a]).x.total_cmp(&pos(h[*b]).x)).unwrap();
			let m = pos(h[hi]).truncate();
			// the edge straight to the right, then the best corner in the triangle up to it
			let mut best: Option<(f32, usize)> = None;
			for a in 0..poly.len() {
				let (p, q) = (pos(poly[a]).truncate(), pos(poly[(a + 1) % poly.len()]).truncate());
				if p.y <= m.y && q.y > m.y {
					let x = p.x + (m.y - p.y) / (q.y - p.y) * (q.x - p.x);
					if x >= m.x && best.is_none_or(|b| x < b.0) {
						best = Some((x, if p.x > q.x { a } else { (a + 1) % poly.len() }));
					}
				}
			}
			let mut at = best.map_or(0, |b| b.1);
			if let Some((x, _)) = best {
				let (c, hit) = (pos(poly[at]).truncate(), Vec2::new(x, m.y));
				let side = |a: Vec2, b: Vec2, p: Vec2| (b - a).perp_dot(p - a);
				let mut slope = (c.y - m.y).abs() / (c.x - m.x).max(1e-12);
				for a in 0..poly.len() {
					let p = pos(poly[a]).truncate();
					if p == c || p.x < m.x {
						continue;
					}
					let s = [side(m, hit, p), side(hit, c, p), side(c, m, p)];
					if (s.iter().all(|x| *x >= 0.0) || s.iter().all(|x| *x <= 0.0)) && (p.y - m.y).abs() / (p.x - m.x).max(1e-12) < slope {
						slope = (p.y - m.y).abs() / (p.x - m.x).max(1e-12);
						at = a;
					}
				}
			}
			let mut cut: Vec<u32> = poly[..=at].to_vec();
			cut.extend((0..=h.len()).map(|j| h[(hi + j) % h.len()]));
			cut.extend_from_slice(&poly[at..]);
			poly = cut;
		}
		let p: Vec<Vec3> = poly.iter().map(|v| pos(*v).with_z(0.0)).collect();
		ear.run(p.iter().copied(), |t| {
			let t = t.map(|i| poly[i as usize]);
			if t[0] != t[1] && t[1] != t[2] && t[2] != t[0] {
				out.push(t.to_vec());
			}
		});
	}
	out
}
/// Set an attribute of points or curves where it is selected.
fn assign(r: &mut Run, n: &Node, on: On, name: &str, socket: &str, kind: Kind) -> Result<()> {
	let (s, v) = (sel(r, n)?, r.field(n, socket, kind)?);
	let old = asks(kind, format!("old {name}"), {
		let name = name.to_string();
		move |at| at.stored(&name).map(|a| a.to(kind))
	});
	let f = Field::select(&s, &old, &v);
	let name = name.to_string();
	let out = r.def(&n.kind).unwrap().outputs[0].name.clone();
	let input = r.def(&n.kind).unwrap().inputs[0].name.clone();
	let g = each_curves(r, n, &input, |_, g, _| {
		let at = g.at(on);
		let v = evaluate(&at, &[&f]).pop().unwrap().col(at.len());
		Ok(g.store(on, &name, v))
	})?;
	put(r, n, &out, g);
	Ok(())
}
fn curves_io(d: Def) -> Def {
	d.outputs([geo_in("Curve")])
}
fn rotation(t: Vec3, n: Vec3) -> Quat {
	// z along the curve, x along the normal
	let x = (n - t * n.dot(t)).normalize_or(t.any_orthonormal_vector());
	Quat::from_mat3(&Mat3::from_cols(x, t.cross(x), t))
}

pub(super) fn init() {
	reg(
		curves_io(node("resample_curve", "Resample Curve", "curve").desc("New points at equal distances; the result is made of straight lines"))
			.props([PropDef::choice("mode", &["count", "length", "evaluated"]), PropDef::new("keep_last_segment", true).show_if("mode=length").desc("A curve shorter than the length keeps both its ends")])
			.inputs([geo_in("Curve"), selection(), S::int("Count", 10).min(1.0).show_if("mode=count"), S::float("Length", 0.1).min(1e-4).show_if("mode=length")]),
		|r, n| {
			let (mode, least) = (r.ps(n, "mode"), 1 + r.pb(n, "keep_last_segment") as usize);
			let g = each_curves(r, n, "Curve", |r, g, c| {
				let v = spline_fields(r, n, g, &[("Selection", Kind::Bool), ("Count", Kind::Int), ("Length", Kind::Float)])?;
				let (s, k, l) = (v[0].typed::<bool>(), v[1].typed::<i32>(), v[2].typed::<f32>());
				Ok(Geo { curves: Some(Arc::new(spaced(c, &mode, least, &|i| s.at(i), &|i| k.at(i), &|i| l.at(i))?)), ..g.clone() })
			})?;
			put(r, n, "Curve", g);
			Ok(())
		},
	);
	reg(
		node("curve_to_points", "Curve to Points", "curve")
			.props([PropDef::choice("mode", &["count", "length", "evaluated"])])
			.inputs([geo_in("Curve"), S::int("Count", 10).min(1.0).show_if("mode=count"), S::float("Length", 0.1).min(1e-4).show_if("mode=length")])
			.outputs([geo_in("Points"), S::plain("Tangent", K::Vector), S::plain("Normal", K::Vector), S::plain("Rotation", K::Rotation)]),
		|r, n| {
			let mode = r.ps(n, "mode");
			let names = ["tangent", "normal", "rotation"].map(|s| secret(r, n, s));
			let g = each_curves(r, n, "Curve", |r, g, c| {
				let v = spline_fields(r, n, g, &[("Count", Kind::Int), ("Length", Kind::Float)])?;
				let (k, l) = (v[0].typed::<i32>(), v[1].typed::<f32>());
				// directions come from the curve itself, not from the coarser one
				let e = c.evaluated();
				let fine = c.flattened().edit(|x| {
					x.point.insert(names[0].clone(), Col::Vec(e.tangents.clone()));
					x.point.insert(names[1].clone(), Col::Vec(e.normals.clone()));
				});
				let s = spaced(&fine, &mode, 1, &|_| true, &|i| k.at(i), &|i| l.at(i))?;
				let mut p = Points { positions: s.positions.clone(), materials: c.materials.clone(), ..Default::default() };
				let unit = |c: &Col| c.vecs().iter().map(|v| v.normalize_or(Vec3::Z)).collect::<Vec<_>>();
				for (k, a) in &s.point {
					p.attrs.insert(k.clone(), if names[..2].contains(k) { Col::Vec(unit(a).into()) } else { a.clone() });
				}
				for (k, a) in s.curve.iter().filter(|a| keeps(a.0)) {
					p.attrs.insert(k.clone(), s.to_points(a));
				}
				p.attrs.remove("tilt");
				let (t, m) = (p.attrs[&names[0]].vecs(), p.attrs[&names[1]].vecs());
				p.attrs.insert(names[2].clone(), Col::Rot(par(t.len(), |i| rotation(t[i], m[i])).into()));
				Ok(Geo { curves: None, points: Some(Arc::new(p)), ..g.clone() })
			})?;
			put(r, n, "Points", only(&g, |g| Geo { points: g.points.clone(), ..Default::default() }));
			for (o, k, a) in [("Tangent", Kind::Vec, 0), ("Normal", Kind::Vec, 1), ("Rotation", Kind::Rot, 2)] {
				r.out(n, o, attribute(k, &names[a]));
			}
			Ok(())
		},
	);
	reg(
		node("curve_to_mesh", "Curve to Mesh", "curve")
			.desc("Sweep a profile along curves; UVs run round and along")
			.props([PropDef::new("use_radius", true).desc("The radius of the points scales the profile, on top of Scale")])
			.inputs([geo_in("Curve"), geo_in("Profile Curve").desc("Lies in its XY plane; nothing gives bare edges"), S::float("Scale", 1.0), S::bool("Fill Caps", false)])
			.outputs([geo_in("Mesh")]),
		|r, n| {
			let p = geo(r, n, "Profile Curve")?;
			let p = realize_all(&p, &look(r.host)).curves;
			let (k, caps) = (r.field(n, "Scale", Kind::Float)?, r.one::<bool>(n, "Fill Caps")?);
			let k = if r.pb(n, "use_radius") { k.zip(&Field::named_or("radius", Cell::Float(1.0)), |a: f32, b: f32| a * b) } else { k };
			let g = each_curves(r, n, "Curve", |_, g, c| {
				let e = c.evaluated();
				if let Some(p) = &p {
					limit(e.positions.len() as f64 * p.evaluated().positions.len() as f64, 5e8, "vertices")?;
				}
				let k = Col::Float(vals::<f32>(&g.at(On::Point), &k));
				let Col::Float(k) = e.src.col(&k) else { unreachable!() };
				let m: Shape = sweep(c, p.as_deref(), &k, caps).into();
				let mut o = g.clone();
				o.curves = None;
				let old = o.mesh.take();
				o.mesh = (m.verts() > 0).then(|| Arc::new(m));
				Ok(match old {
					Some(m) => join(&[o, Geo { mesh: Some(m), ..Default::default() }]),
					None => o,
				})
			})?;
			put(r, n, "Mesh", g);
			Ok(())
		},
	);
	reg(
		curves_io(node("trim_curve", "Trim Curve", "curve").desc("Shorten curves at their ends"))
			.props([PropDef::choice("mode", &["factor", "length"])])
			.inputs([geo_in("Curve"), selection(), S::float("Start", 0.0).min(0.0), S::float("End", 1.0).min(0.0)]),
		|r, n| {
			let by_length = r.ps(n, "mode") == "length";
			let g = each_curves(r, n, "Curve", |r, g, c| {
				let v = spline_fields(r, n, g, &[("Selection", Kind::Bool), ("Start", Kind::Float), ("End", Kind::Float)])?;
				let (s, a, b) = (v[0].typed::<bool>(), v[1].typed::<f32>(), v[2].typed::<f32>());
				let e = c.evaluated();
				let o = trim(c, &|i| s.at(i), &|i| {
					let k = if by_length { 1.0 } else { e.total[i] };
					(a.at(i) * k, b.at(i) * k)
				});
				Ok(Geo { curves: Some(Arc::new(o)), ..g.clone() })
			})?;
			put(r, n, "Curve", g);
			Ok(())
		},
	);
	reg(
		node("fill_curve", "Fill Curve", "curve").desc("Faces inside flat curves; a curve inside another is a hole").props([PropDef::choice("mode", &["triangles", "ngons"]), PropDef::choice("rule", &["even_odd", "non_zero"]).desc("Whether every second outline is a hole, or those that run the other way")]).inputs([geo_in("Curve"), implied("Group ID", K::Int)]).outputs([geo_in("Mesh")]),
		|r, n| {
			let (ngons, wind) = (r.ps(n, "mode") == "ngons", r.ps(n, "rule") == "non_zero");
			let id = r.field(n, "Group ID", Kind::Int)?;
			let g = each_curves(r, n, "Curve", |_, g, c| {
				let id = vals::<i32>(&g.at(On::Spline), &id);
				let e = c.evaluated();
				let mut groups: std::collections::BTreeMap<i32, Vec<usize>> = Default::default();
				(0..c.curves()).for_each(|i| groups.entry(id[i]).or_default().push(i));
				let mut m = super::mesh_edit::Cut { verts: (0..e.positions.len() as u32).collect(), ..super::mesh_edit::Cut::new() };
				let mut more: Vec<Vec3> = Vec::new();
				for l in groups.values() {
					let lines: Vec<&[Vec3]> = l.iter().map(|i| &e.positions[e.range(*i)]).collect();
					let mut local: Vec<u32> = l.iter().flat_map(|i| e.range(*i).map(|k| k as u32)).collect();
					// outlines that cross are cut where they meet
					let made = untangled(&lines, wind);
					let faces = match &made {
						Some(p) => {
							let known: rustc_hash::FxHashMap<[i64; 2], u32> = local.iter().map(|k| (spot(e.positions[*k as usize]), *k)).collect();
							local = p.iter().flatten().map(|q| known.get(&spot(*q)).copied().unwrap_or_else(|| {
								more.push(*q);
								(e.positions.len() + more.len() - 1) as u32
							})).collect();
							fill_outlines(&p.iter().map(|l| &l[..]).collect::<Vec<_>>(), ngons, false)
						}
						None => fill_outlines(&lines, ngons, wind),
					};
					for f in faces {
						m.face(super::mesh_edit::NONE, f.iter().map(|v| (local[*v as usize], 0)));
					}
				}
				if !more.is_empty() {
					m.verts.extend((0..more.len()).map(|k| (e.positions.len() + k) as u32));
				}
				let all: Vec<Vec3> = e.positions.iter().copied().chain(more.iter().copied()).collect();
				let mut src = Mesh { positions: all.into(), materials: c.materials.clone(), ..Default::default() };
				for (k, a) in c.point.iter().filter(|a| keeps(a.0)) {
					let mut from = e.src.clone();
					more.iter().for_each(|_| from.push(&[]));
					if let Some(d) = data_of(&from.col(a)) {
						src.set_attr(k, Domain::Vertex, d);
					}
				}
				let o = m.finish(&src);
				let s: Shape = o.into();
				let mut used = vec![false; s.verts()];
				s.corner_verts.iter().for_each(|v| used[*v as usize] = true);
				let mut o = super::mesh_edit::filter(&s, &used, &vec![true; s.edges.len()], &vec![true; s.faces()]);
				r3d_geom::prim::shade(&mut o, false);
				Ok(Geo { curves: None, mesh: (o.faces() > 0).then(|| Arc::new(o.into())), ..g.clone() })
			})?;
			put(r, n, "Mesh", g);
			Ok(())
		},
	);
	reg(
		curves_io(node("fillet_curve", "Fillet Curve", "curve").desc("Round corners"))
			.props([PropDef::choice("mode", &["poly", "bezier"]).desc("bezier: one piece with handles per corner; for Bézier curves only")])
			.inputs([geo_in("Curve"), S::int("Count", 4).min(1.0).show_if("mode=poly").desc("Pieces per corner"), S::float("Radius", 0.25).min(0.0), S::bool("Limit Radius", true).desc("Never more than half of a side")]),
		|r, n| {
			let (k, rad, lim, bez) = (r.field(n, "Count", Kind::Int)?, r.field(n, "Radius", Kind::Float)?, r.one::<bool>(n, "Limit Radius")?, r.ps(n, "mode") == "bezier");
			let g = each_curves(r, n, "Curve", |_, g, c| {
				let at = g.at(On::Point);
				let (k, rad) = (vals::<i32>(&at, &k), vals::<f32>(&at, &rad));
				Ok(Geo { curves: Some(Arc::new(fillet(c, &rad, &k, lim, bez))), ..g.clone() })
			})?;
			put(r, n, "Curve", g);
			Ok(())
		},
	);
	reg(node("curve_length", "Curve Length", "curve").desc("All curves together").inputs([geo_in("Curve")]).outputs([S::float("Length", 0.0)]), |r, n| {
		let g = geo(r, n, "Curve")?;
		r.out(n, "Length", g.curves.as_ref().map_or(0.0, |c| c.evaluated().total.iter().sum::<f32>()));
		Ok(())
	});
	reg(curves_io(node("reverse_curve", "Reverse Curve", "curve")).inputs([geo_in("Curve"), selection()]), |r, n| {
		let s = sel(r, n)?;
		let g = each_curves(r, n, "Curve", |_, g, c| {
			let s = vals::<bool>(&g.at(On::Spline), &s);
			let map = pieces(&c.sizes(), |i, o: &mut [u32]| {
				let r = c.range(i);
				o.iter_mut().enumerate().for_each(|(k, o)| *o = if s[i] { r.end - 1 - k } else { r.start + k } as u32);
			});
			let mut o = c.edit(|x| {
				x.positions = r3d_nodes::field::gather(&c.positions, &map).into();
				x.point = gather_attrs(&c.point, &map);
			});
			// left and right change places
			for (a, b) in [("handle_left", "handle_right"), ("handle_type_left", "handle_type_right")] {
				if let (Some(x), Some(y)) = (o.point.get(a).cloned(), o.point.get(b).cloned()) {
					let own = o.owner();
					let pick = |p: &Col, q: &Col| match (p, q) {
						(Col::Vec(p), Col::Vec(q)) => Col::Vec(par(p.len(), |i| if s[own[i] as usize] { q[i] } else { p[i] }).into()),
						(Col::Int(p), Col::Int(q)) => Col::Int(par(p.len(), |i| if s[own[i] as usize] { q[i] } else { p[i] }).into()),
						_ => p.clone(),
					};
					o.point.insert(a.into(), pick(&x, &y));
					o.point.insert(b.into(), pick(&y, &x));
				}
			}
			Ok(Geo { curves: Some(Arc::new(o)), ..g.clone() })
		})?;
		put(r, n, "Curve", g);
		Ok(())
	});
	reg(curves_io(node("subdivide_curve", "Subdivide Curve", "curve").desc("More control points without changing the shape")).inputs([geo_in("Curve"), S::int("Cuts", 1).min(0.0)]), |r, n| {
		let k = r.field(n, "Cuts", Kind::Int)?;
		let g = each_curves(r, n, "Curve", |_, g, c| {
			let k = vals::<i32>(&g.at(On::Point), &k);
			limit(k.iter().map(|k| *k as f64 + 1.0).sum(), 2e8, "points")?;
			Ok(Geo { curves: Some(Arc::new(subdivide(c, &k))), ..g.clone() })
		})?;
		put(r, n, "Curve", g);
		Ok(())
	});

	// ---- settings
	reg(curves_io(node("set_curve_radius", "Set Curve Radius", "curve")).inputs([geo_in("Curve"), selection(), S::float("Radius", 0.005).min(0.0)]), |r, n| assign(r, n, On::Point, "radius", "Radius", Kind::Float));
	reg(curves_io(node("set_curve_tilt", "Set Curve Tilt", "curve")).inputs([geo_in("Curve"), selection(), S::float("Tilt", 0.0)]), |r, n| assign(r, n, On::Point, "tilt", "Tilt", Kind::Float));
	reg(node("set_spline_cyclic", "Set Spline Cyclic", "curve").inputs([geo_in("Geometry"), selection(), S::bool("Cyclic", false)]).outputs([geo_in("Geometry")]), |r, n| assign(r, n, On::Spline, "cyclic", "Cyclic", Kind::Bool));
	reg(node("set_spline_resolution", "Set Spline Resolution", "curve").inputs([geo_in("Geometry"), selection(), S::int("Resolution", 12).min(1.0)]).outputs([geo_in("Geometry")]), |r, n| assign(r, n, On::Spline, "resolution", "Resolution", Kind::Int));
	reg(
		curves_io(node("set_spline_type", "Set Spline Type", "curve")).props([PropDef::choice("spline_type", &["poly", "bezier", "nurbs", "catmull_rom"])]).inputs([geo_in("Curve"), selection()]),
		|r, n| {
			let to = match r.ps(n, "spline_type").as_str() {
				"bezier" => BEZIER,
				"nurbs" => NURBS,
				"catmull_rom" => CATMULL,
				_ => POLY,
			};
			let s = sel(r, n)?;
			let g = each_curves(r, n, "Curve", |_, g, c| {
				let s = vals::<bool>(&g.at(On::Spline), &s);
				Ok(Geo { curves: Some(Arc::new(retype(c, &|i| s[i], to))), ..g.clone() })
			})?;
			put(r, n, "Curve", g);
			Ok(())
		},
	);
	reg(
		curves_io(node("set_curve_normal", "Set Curve Normal", "curve").desc("How the frame turns along a curve"))
			.props([PropDef::choice("mode", &["minimum_twist", "z_up", "free"])])
			.inputs([geo_in("Curve"), selection(), S::vector("Normal", [0.0, 0.0, 1.0]).show_if("mode=free")]),
		|r, n| {
			let mode = ["minimum_twist", "z_up", "free"].iter().position(|m| *m == r.ps(n, "mode")).unwrap_or(0) as i32;
			let (s, v) = (sel(r, n)?, r.field(n, "Normal", Kind::Vec)?);
			let g = each_curves(r, n, "Curve", |_, g, c| {
				let s = vals::<bool>(&g.at(On::Spline), &s);
				let old = c.of_curve::<i32>("normal_mode");
				let mut o = c.edit(|o| set_curve(o, "normal_mode", Kind::Int, |i| Cell::Int(if s[i] { mode } else { old.at(i) })));
				if mode == 2 {
					o.point.insert("custom_normal".into(), Col::Vec(vals::<Vec3>(&g.at(On::Point), &v)));
				}
				Ok(Geo { curves: Some(Arc::new(o)), ..g.clone() })
			})?;
			put(r, n, "Curve", g);
			Ok(())
		},
	);
	reg(
		curves_io(node("set_handle_type", "Set Handle Type", "curve")).props([PropDef::choice("handle_type", &["auto", "vector", "aligned", "free"]), PropDef::choice("side", &["both", "left", "right", "none"])]).inputs([geo_in("Curve"), selection()]),
		|r, n| {
			let (t, side) = (handle(&r.ps(n, "handle_type")), r.ps(n, "side"));
			let s = sel(r, n)?;
			let g = each_curves(r, n, "Curve", |_, g, c| {
				let s = vals::<bool>(&g.at(On::Point), &s);
				let c = c.settle();
				let o = c.edit(|o| {
					for (k, me) in [("handle_type_left", "left"), ("handle_type_right", "right")] {
						if side == "both" || side == me {
							let old = c.of_point::<i32>(k);
							o.point.insert(k.into(), Col::Int(par(s.len(), |i| if s[i] { t } else { old.at(i) }).into()));
						}
					}
				});
				Ok(Geo { curves: Some(Arc::new(o.settle().edit(|_| {}))), ..g.clone() })
			})?;
			put(r, n, "Curve", g);
			Ok(())
		},
	);
	reg(
		curves_io(node("set_handle_positions", "Set Handle Positions", "curve")).props([PropDef::choice("side", &["left", "right"])]).inputs([geo_in("Curve"), selection(), implied("Position", K::Vector), vector("Offset")]),
		|r, n| {
			let left = r.ps(n, "side") == "left";
			let (name, kind) = if left { ("handle_left", "handle_type_left") } else { ("handle_right", "handle_type_right") };
			let s = sel(r, n)?;
			let p = r.field_or(n, "Position", || Field::named(Kind::Vec, name), Kind::Vec)?;
			let f = p.zip(&r.field(n, "Offset", Kind::Vec)?, |a: Vec3, b: Vec3| a + b);
			let g = each_curves(r, n, "Curve", |_, g, c| {
				let g = Geo { curves: Some(Arc::new(c.settle())), ..g.clone() };
				let c = g.curves.clone().unwrap();
				if !c.point.contains_key(name) {
					return Ok(g);
				}
				let at = g.at(On::Point);
				let (s, v) = (vals::<bool>(&at, &s), vals::<Vec3>(&at, &f));
				let old = c.point[name].vecs();
				let had = c.of_point::<i32>(kind);
				let o = c.edit(|o| {
					o.point.insert(name.into(), Col::Vec(par(s.len(), |i| if s[i] { v[i] } else { old[i] }).into()));
					// a handle set by hand is no longer worked out
					o.point.insert(kind.into(), Col::Int(par(s.len(), |i| if s[i] && had.at(i) >= VECTOR { if had.at(i) == AUTO { ALIGNED } else { FREE } } else { had.at(i) }).into()));
				});
				Ok(Geo { curves: Some(Arc::new(o.settle())), ..g })
			})?;
			put(r, n, "Curve", g);
			Ok(())
		},
	);

	// ---- reading
	reg(node("curve_tangent", "Curve Tangent", "curve read").outputs([S::plain("Tangent", K::Vector)]), |r, n| {
		r.out(n, "Tangent", Field::named(Kind::Vec, "tangent"));
		Ok(())
	});
	reg(node("curve_tilt", "Curve Tilt", "curve read").outputs([S::float("Tilt", 0.0)]), |r, n| {
		r.out(n, "Tilt", Field::named(Kind::Float, "tilt"));
		Ok(())
	});
	reg(node("spline_cyclic", "Is Spline Cyclic", "curve read").outputs([S::bool("Cyclic", false)]), |r, n| {
		r.out(n, "Cyclic", Field::named(Kind::Bool, "cyclic"));
		Ok(())
	});
	reg(node("spline_resolution", "Spline Resolution", "curve read").outputs([S::int("Resolution", 0)]), |r, n| {
		r.out(n, "Resolution", asks(Kind::Int, "resolution", |at| at.curves().and_then(|_| at.stored("resolution"))));
		Ok(())
	});
	reg(node("handle_positions", "Curve Handle Positions", "curve read").inputs([S::bool("Relative", false)]).outputs([S::plain("Left", K::Vector), S::plain("Right", K::Vector)]), |r, n| {
		let rel = r.field(n, "Relative", Kind::Bool)?;
		for (o, a) in [("Left", "handle_left"), ("Right", "handle_right")] {
			// other curves have no handles, whatever is stored for them
			let bezier = Field::named_or("curve_type", Cell::Int(POLY)).map(|k: i32| k == BEZIER);
			let f = Field::select(&bezier, &Vec3::ZERO.into(), &Field::named(Kind::Vec, a));
			let f = f.zip(&Field::select(&rel, &Vec3::ZERO.into(), &Field::position()), |a: Vec3, b: Vec3| a - b);
			r.out(n, o, asks(Kind::Vec, "", move |at| at.curves().and_then(|_| evaluate(at, &[&f]).pop())));
		}
		Ok(())
	});
	reg(node("handle_type_selection", "Handle Type Selection", "curve read").props([PropDef::choice("handle_type", &["auto", "vector", "aligned", "free"]), PropDef::choice("side", &["both", "left", "right", "none"])]).outputs([S::bool("Selection", false)]), |r, n| {
		let (t, side) = (handle(&r.ps(n, "handle_type")), r.ps(n, "side"));
		let f = |a: &str| Field::named_or(a, Cell::Int(-1)).zip(&Field::named_or("curve_type", Cell::Int(POLY)), move |k: i32, c: i32| k == t && c == BEZIER);
		let (a, b) = (f("handle_type_left"), f("handle_type_right"));
		r.out(n, "Selection", match side.as_str() {
			"left" => a,
			"right" => b,
			"none" => false.into(),
			_ => a.zip(&b, |a: bool, b: bool| a && b),
		});
		Ok(())
	});
	reg(node("spline_length", "Spline Length", "curve read").outputs([S::float("Length", 0.0), S::int("Point Count", 0)]), |r, n| {
		r.out(n, "Length", per_curve(Kind::Float, "spline length", |c| Col::Float(c.evaluated().total.clone().into())));
		r.out(n, "Point Count", per_curve(Kind::Int, "spline points", |c| Col::Int(c.sizes().iter().map(|s| *s as i32).collect())));
		Ok(())
	});
	reg(node("spline_parameter", "Spline Parameter", "curve read").desc("How far along its curve a point is").outputs([S::float("Factor", 0.0), S::float("Length", 0.0), S::int("Index", 0)]), |r, n| {
		let on_points = |kind: Kind, key: &str, point: fn(&Curves) -> Col, curve: fn(&Curves) -> Col| {
			asks(kind, key, move |at| at.curves().map(|c| Arr::Many(if at.on == On::Spline { curve(c) } else { point(c) })))
		};
		r.out(
			n,
			"Factor",
			on_points(
				Kind::Float,
				"spline factor",
				|c| {
					let ((l, t), own) = (c.point_lengths(), c.owner());
					Col::Float(par(l.len(), |i| if t[own[i] as usize] > 0.0 { l[i] / t[own[i] as usize] } else { 0.0 }).into())
				},
				|c| {
					let t: f32 = c.evaluated().total.iter().sum();
					let mut s = 0.0;
					Col::Float(c.evaluated().total.iter().map(|l| { s += l; if t > 0.0 { (s - l) / t } else { 0.0 } }).collect())
				},
			),
		);
		r.out(
			n,
			"Length",
			on_points(Kind::Float, "spline way", |c| Col::Float(c.point_lengths().0.into()), |c| {
				let mut s = 0.0;
				Col::Float(c.evaluated().total.iter().map(|l| { s += l; s - l }).collect())
			}),
		);
		r.out(n, "Index", on_points(Kind::Int, "spline index", |c| Col::Int(pieces(&c.sizes(), |_, o: &mut [i32]| o.iter_mut().enumerate().for_each(|(k, o)| *o = k as i32)).into()), |c| Col::Int((0..c.curves() as i32).collect())));
		Ok(())
	});
	reg(node("endpoint_selection", "Endpoint Selection", "curve read").inputs([S::int("Start Size", 1).min(0.0), S::int("End Size", 1).min(0.0)]).outputs([S::bool("Selection", false)]), |r, n| {
		let (a, b) = (r.field(n, "Start Size", Kind::Int)?, r.field(n, "End Size", Kind::Int)?);
		let f = asks(Kind::Bool, "", move |at| {
			let c = at.curves()?;
			let s = Geo { curves: at.geo.curves.clone(), ..Default::default() }.at(On::Spline);
			let v = evaluate(&s, &[&a, &b]);
			let (a, b) = (v[0].typed::<i32>(), v[1].typed::<i32>());
			let p = Col::Bool(pieces(&c.sizes(), |i, o: &mut [bool]| { let n = o.len() as i32; o.iter_mut().enumerate().for_each(|(k, o)| *o = (k as i32) < a.at(i) || k as i32 >= n - b.at(i)) }).into());
			Some(Arr::Many(if at.on == On::Spline { c.to_curves(&p) } else { p }))
		});
		r.out(n, "Selection", f);
		Ok(())
	});
	reg(node("curve_of_point", "Curve of Point", "curve read").inputs([implied("Point Index", K::Int)]).outputs([S::int("Curve Index", 0), S::int("Index in Curve", 0)]), |r, n| {
		let i = r.field_or(n, "Point Index", Field::index, Kind::Int)?;
		let j = i.clone();
		r.out(n, "Curve Index", asks(Kind::Int, "", move |at| {
			let c = at.curves()?;
			let (own, i) = (c.owner(), eval::<i32>(at, &i));
			Some(par(at.len(), |x| own.get(i.at(x) as usize).copied().unwrap_or(0) as i32).into())
		}));
		r.out(n, "Index in Curve", asks(Kind::Int, "", move |at| {
			let c = at.curves()?;
			let (own, i) = (c.owner(), eval::<i32>(at, &j));
			Some(par(at.len(), |x| own.get(i.at(x) as usize).map_or(0, |o| i.at(x) - c.offsets[*o as usize] as i32)).into())
		}));
		Ok(())
	});
	reg(node("offset_point_in_curve", "Offset Point in Curve", "curve read").inputs([implied("Point Index", K::Int), S::int("Offset", 0)]).outputs([S::bool("Is Valid Offset", false), S::int("Point Index", 0)]), |r, n| {
		let (i, o) = (r.field_or(n, "Point Index", Field::index, Kind::Int)?, r.field(n, "Offset", Kind::Int)?);
		// both answers in one: the number, or -1 - number when it is not in the curve; it stays among all points then
		let f = asks(Kind::Int, "", move |at| {
			let Some(c) = at.curves() else { return Some(Arr::from(-1i32)) };
			let (own, cyc) = (c.owner(), c.of_curve::<bool>("cyclic"));
			let v = evaluate(at, &[&i, &o]);
			let (i, o) = (v[0].typed::<i32>(), v[1].typed::<i32>());
			Some(
				par(at.len(), |x| {
					let Some(k) = own.get(i.at(x) as usize).map(|k| *k as usize) else { return -1 };
					let r = c.range(k);
					let j = i.at(x) - r.start as i32 + o.at(x);
					let n = r.len() as i32;
					if cyc.at(k) { r.start as i32 + j.rem_euclid(n) } else if j < 0 || j >= n { -1 - (r.start as i32 + j).clamp(0, own.len() as i32 - 1) } else { r.start as i32 + j }
				})
				.into(),
			)
		});
		r.out(n, "Is Valid Offset", f.map(|v: i32| v >= 0));
		r.out(n, "Point Index", f.map(|v: i32| if v < 0 { -1 - v } else { v }));
		Ok(())
	});
	reg(node("points_of_curve", "Points of Curve", "curve read").inputs([implied("Curve Index", K::Int), S::float("Weights", 0.0), S::int("Sort Index", 0)]).outputs([S::int("Point Index", 0), S::int("Total", 0)]), |r, n| {
		let (i, w, k) = (r.field_or(n, "Curve Index", Field::index, Kind::Int)?, r.field(n, "Weights", Kind::Float)?, r.field(n, "Sort Index", Kind::Int)?);
		let j = i.clone();
		r.out(n, "Total", asks(Kind::Int, "", move |at| {
			let c = at.curves()?;
			let i = eval::<i32>(at, &j);
			Some(par(at.len(), |x| if i.at(x) >= 0 && (i.at(x) as usize) < c.curves() { c.range(i.at(x) as usize).len() as i32 } else { 0 }).into())
		}));
		r.out(n, "Point Index", asks(Kind::Int, "", move |at| {
			let c = at.curves()?;
			let v = evaluate(at, &[&i, &k]);
			let (i, k) = (v[0].typed::<i32>(), v[1].typed::<i32>());
			let w = vals::<f32>(&at.geo.at(On::Point), &w);
			Some(
				par(at.len(), |x| {
					if i.at(x) < 0 || i.at(x) as usize >= c.curves() {
						return 0;
					}
					let mut l: Vec<usize> = c.range(i.at(x) as usize).collect();
					l.sort_by(|a, b| w[*a].total_cmp(&w[*b]));
					if l.is_empty() { 0 } else { l[k.at(x).rem_euclid(l.len() as i32) as usize] as i32 }
				})
				.into(),
			)
		}));
		Ok(())
	});
	reg(
		node("sample_curve", "Sample Curve", "curve")
			.desc("Place, direction and any value at a part of the length of a curve")
			.props([types(), PropDef::choice("mode", &["factor", "length"]), PropDef::new("all_curves", false).desc("Treat all curves as one long one")])
			.inputs([geo_in("Curves"), S::plain("Value", K::Any), S::float("Factor", 0.0).show_if("mode=factor"), S::float("Length", 0.0).show_if("mode=length"), S::int("Curve Index", 0).show_if("all_curves=false")])
			.outputs([S::plain("Value", K::Any), S::plain("Position", K::Vector), S::plain("Tangent", K::Vector), S::plain("Normal", K::Vector)]),
		|r, n| {
			let g = realize_all(&geo(r, n, "Curves")?, &look(r.host));
			let k = kind_of(r, n);
			let Some(c) = g.curves.clone().filter(|c| !c.evaluated().positions.is_empty()) else {
				if !g.is_empty() {
					r.warn(n, "there are no curves in this geometry");
				}
				for o in ["Position", "Tangent", "Normal"] {
					r.out(n, o, Vec3::ZERO);
				}
				r.out(n, "Value", Field::one(Cell::zero(k)));
				return Ok(());
			};
			let by_length = r.ps(n, "mode") == "length";
			let all = r.pb(n, "all_curves");
			let s = r.field(n, if by_length { "Length" } else { "Factor" }, Kind::Float)?;
			let i = if all { 0i32.into() } else { r.field(n, "Curve Index", Kind::Int)? };
			let starts: Vec<f32> = {
				let mut s = 0.0;
				std::iter::once(0.0).chain(c.evaluated().total.iter().map(|l| { s += l; s })).collect()
			};
			let q = c.clone();
			// two evaluated points and the way between them: numbers up to 2^24 fit a float
			let at = s.zip(&i, move |s: f32, i: i32| {
				let e = q.evaluated();
				let nc = q.curves();
				let (c, l) = if all {
					let l = (if by_length { s } else { s * starts[nc] }).clamp(0.0, starts[nc]);
					let c = (starts.partition_point(|x| *x <= l).max(1) - 1).min(nc - 1);
					(c, l - starts[c])
				} else {
					let c = i.clamp(0, nc as i32 - 1) as usize;
					(c, if by_length { s } else { s * e.total[c] })
				};
				let (k, w) = e.locate(c, l);
				Vec4::new(k[0] as f32, k[1] as f32, w[0], w[1])
			});
			fn mix<T: Blend>(b: r3d_core::Buf<T>, at: &Field) -> Field {
				at.map(move |v: Vec4| T::blend([(b[v.x as usize], v.z), (b[v.y as usize], v.w)].into_iter()))
			}
			let e = c.evaluated();
			r.out(n, "Position", mix(e.positions.clone(), &at));
			r.out(n, "Tangent", mix(e.tangents.clone(), &at).map(|v: Vec3| v.normalize_or(Vec3::Z)));
			r.out(n, "Normal", mix(e.normals.clone(), &at).map(|v: Vec3| v.normalize_or(Vec3::X)));
			if r.used(n, "Value") {
				let v = r.field(n, "Value", k)?;
				let p = g.at(On::Point);
				let v = evaluate(&p, &[&v]).pop().unwrap().col(p.len());
				let v = e.src.col(&v);
				r.out(n, "Value", crate::any_col!(&v, b => mix(b.clone(), &at)));
			}
			Ok(())
		},
	);
}
fn handle(s: &str) -> i32 {
	match s {
		"vector" => VECTOR,
		"aligned" => ALIGNED,
		"free" => FREE,
		_ => AUTO,
	}
}
/// Something every curve has, seen from curves or their points.
fn per_curve(kind: Kind, key: &str, f: fn(&Curves) -> Col) -> Field {
	asks(kind, key, move |at| {
		let c = at.curves()?;
		let v = f(c);
		Some(Arr::Many(if at.on == On::Spline { v } else { c.to_points(&v) }))
	})
}

#[cfg(test)]
mod tests {
	use super::*;

	fn area(p: &[Vec3], f: &[Vec<u32>]) -> f32 {
		f.iter().map(|t| r3d_core::newell(t.iter().map(|i| p[*i as usize])).z * 0.5).sum()
	}
	#[test]
	fn holes_are_left_open() {
		let sq = |s: f32, x: f32| vec![Vec3::new(x - s, -s, 0.0), Vec3::new(x + s, -s, 0.0), Vec3::new(x + s, s, 0.0), Vec3::new(x - s, s, 0.0)];
		// a square with two holes, one of them with an island, and one outline wound the other way
		let mut l = [sq(4.0, 0.0), sq(1.0, -2.0), sq(1.0, 2.0), sq(0.5, 2.0)];
		l[1].reverse();
		let p: Vec<Vec3> = l.concat();
		let f = fill_outlines(&l.iter().map(|l| l.as_slice()).collect::<Vec<_>>(), false, false);
		assert!((area(&p, &f) - (64.0 - 4.0 - 4.0 + 1.0)).abs() < 1e-4, "{}", area(&p, &f));
		assert!(f.iter().all(|t| area(&p, std::slice::from_ref(t)) >= -1e-6));
		let f = fill_outlines(&[&l[0]], true, false);
		assert_eq!((f.len(), f[0].len()), (1, 4));
		// by the way they run, only the one that runs backwards is a hole
		let f = fill_outlines(&l.iter().map(|l| l.as_slice()).collect::<Vec<_>>(), false, true);
		assert!((area(&p, &f) - 60.0).abs() < 1e-4, "{}", area(&p, &f));
		// two squares that overlap by a third
		let two = [sq(1.0, 0.0), sq(1.0, 1.0)];
		for (wind, want) in [(false, 4.0), (true, 6.0)] {
			let u = untangled(&[&two[0], &two[1]], wind).unwrap();
			let f = fill_outlines(&u.iter().map(|l| &l[..]).collect::<Vec<_>>(), false, false);
			assert!((area(&u.concat(), &f) - want).abs() < 1e-4, "{}", area(&u.concat(), &f));
		}
		assert!(untangled(&[&l[0], &l[1]], false).is_none());
	}
	#[test]
	fn a_swept_circle_is_a_closed_tube() {
		let ring = |n: usize, r: f32| Curves::line((0..n).map(|i| (Vec2::from_angle(std::f32::consts::TAU * i as f32 / n as f32) * r).extend(0.0)).collect(), true);
		let path = Curves::line(vec![Vec3::ZERO, Vec3::Z, Vec3::Z * 3.0], false);
		let m = sweep(&path, Some(&ring(64, 0.5)), &[1.0; 3], true);
		m.check().unwrap();
		assert_eq!((m.verts(), m.faces(), m.edges.len()), (192, 130, 320));
		let volume = |m: &Mesh| {
			let mut v = 0.0;
			m.triangulate(|_, t| {
				let [a, b, c] = t.map(|c| m.positions[m.corner_verts[c as usize] as usize]);
				v += a.dot(b.cross(c)) / 6.0;
			});
			v
		};
		assert!((volume(&m) - std::f32::consts::PI * 0.25 * 3.0).abs() < 0.01, "{}", volume(&m));
		let t = sweep(&ring(96, 2.0), Some(&ring(32, 0.5)), &[1.0; 96], true);
		t.check().unwrap();
		assert_eq!(t.faces(), 96 * 32);
		assert!((volume(&t) - 2.0 * std::f32::consts::PI.powi(2) * 2.0 * 0.25).abs() < 0.12, "{}", volume(&t));
	}
}
