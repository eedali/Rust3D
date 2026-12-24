//! Things placed many times.
use super::*;
use glam::{Mat4, Quat, Vec3};
use r3d_nodes::field::{Col, Space};

/// Change the matrix of instances from (number, matrix, picked).
fn change(r: &mut Run, n: &Node, fields: &[&Field], f: impl Fn(&[Arr], &Instances, &(dyn Fn(usize) -> bool + Sync)) -> Vec<Mat4>) -> Result<()> {
	let g = geo(r, n, "Instances")?;
	let Some(at) = g.place(Dom::Instance) else {
		if !g.is_empty() {
			r.warn(n, "there are no instances here; Geometry to Instance makes one");
		}
		put(r, n, "Instances", g);
		return Ok(());
	};
	let s = sel(r, n)?;
	let mut l = vec![&s];
	l.extend(fields);
	let v = evaluate(&at, &l);
	let s = v[0].typed::<bool>();
	let i = at.instances().unwrap();
	let m = f(&v[1..], i, &|k| s.at(k));
	put(r, n, "Instances", g.store(On::Instance, "transform", Col::Mat(m.into())));
	Ok(())
}

pub(super) fn init() {
	reg(
		node("instance_on_points", "Instance on Points", "instances")
			.desc("Put a geometry on every point: vertices, curve points, loose points or instances")
			.inputs([
				geo_in("Points"),
				selection(),
				geo_in("Instance"),
				S::bool("Pick Instance", false).desc("Take one of the instances that arrive instead of all of them together"),
				implied("Instance Index", K::Int).desc("Which one to pick; goes round when it is past the end"),
				turn("Rotation"),
				S::vector("Scale", [1.0; 3]),
			])
			.outputs([geo_in("Instances")]),
		|r, n| {
			let (g, what) = (geo(r, n, "Points")?, geo(r, n, "Instance")?);
			let pick = r.one::<bool>(n, "Pick Instance")?;
			let idx = r.field_or(n, "Instance Index", || Field::named(Kind::Int, "id"), Kind::Int)?;
			let (s, q, k) = (sel(r, n)?, r.field(n, "Rotation", Kind::Rot)?, r.field(n, "Scale", Kind::Vec)?);
			let (list, local): (Vec<Source>, Vec<Mat4>) = match &what.inst {
				Some(i) if pick => (i.index.iter().map(|k| i.what[*k as usize].clone()).collect(), i.matrix.to_vec()),
				_ if what.is_empty() => (Vec::new(), Vec::new()),
				// a single instance that is not moved needs no wrapping
				Some(i) if i.len() == 1 && what.mesh.is_none() && what.curves.is_none() && what.points.is_none() && what.volume.is_none() => (vec![i.what[i.index[0] as usize].clone()], vec![i.matrix[0]]),
				_ => (vec![Source::Geo(Arc::new(what.clone()))], vec![Mat4::IDENTITY]),
			};
			let mut parts = Vec::new();
			let mut out = g.clone();
			for at in g.places(Dom::Point).into_iter().chain(g.places(Dom::Instance)) {
				match at.on {
					On::Mesh(_) => out.mesh = None,
					On::Cloud => out.points = None,
					On::Instance => out.inst = None,
					_ => out.curves = None,
				}
				if list.is_empty() || at.is_empty() {
					continue;
				}
				let v = evaluate(&at, &[&s, &q, &k, &idx]);
				let (s, q, k, idx) = (v[0].typed::<bool>(), v[1].typed::<Quat>(), v[2].typed::<Vec3>(), v[3].typed::<i32>());
				let p = at.positions();
				let one = list.len() == 1;
				let which = |i: usize| if one { 0 } else { idx.at(i).rem_euclid(list.len() as i32) as usize };
				let all = s.is_one(true);
				let map: Vec<u32> = if all { Vec::new() } else { (0..at.len() as u32).filter(|i| s.at(*i as usize)).collect() };
				let len = if all { at.len() } else { map.len() };
				let src = |i: usize| if all { i } else { map[i] as usize };
				let plain = one && local[0] == Mat4::IDENTITY;
				let turned = !q.is_one(Quat::IDENTITY);
				let matrix = par(len, |i| {
					let i = src(i);
					let m = if turned { Mat4::from_scale_rotation_translation(k.at(i), q.at(i), p[i]) } else { Mat4::from_scale(k.at(i)).with_place(p[i]) };
					if plain { m } else { m * local[which(i)] }
				});
				let index = if one { vec![0u32; len] } else { par(len, |i| which(src(i)) as u32) };
				let take = |c: &Col| if all { c.clone() } else { c.gather(&map) };
				let mut attrs = Attrs::new();
				match at.on {
					On::Mesh(_) => {
						let m = g.mesh.as_ref().unwrap();
						for (k, a) in m.attrs.iter().filter(|a| !a.0.starts_with('.') && *a.0 != r3d_core::attr::NORMAL && a.1.domain != r3d_core::Domain::Corner) {
							attrs.insert(k.clone(), take(&adapt(m, &col_of(&a.data), a.domain, r3d_core::Domain::Vertex)));
						}
					}
					On::Cloud => g.points.as_ref().unwrap().attrs.iter().for_each(|(k, c)| {
						attrs.insert(k.clone(), take(c));
					}),
					On::Instance => g.inst.as_ref().unwrap().attrs.iter().for_each(|(k, c)| {
						attrs.insert(k.clone(), take(c));
					}),
					_ => {
						let c = g.curves.as_ref().unwrap();
						c.point.iter().filter(|a| !a.0.starts_with("handle_")).for_each(|(k, x)| {
							attrs.insert(k.clone(), take(x));
						});
						c.curve.iter().filter(|a| a.0.starts_with('@')).for_each(|(k, x)| {
							attrs.insert(k.clone(), take(&c.to_points(x)));
						});
					}
				}
				attrs.retain(|k, _| !matches!(k.as_str(), "radius" | "tilt" | "material_index" | "sharp_face" | "sharp_edge"));
				parts.push(Geo::from(Instances { what: list.clone(), index: index.into(), matrix: matrix.into(), attrs }));
			}
			out.volume = None;
			let mut g = join(&parts);
			g.name = out.name;
			put(r, n, "Instances", g);
			Ok(())
		},
	);
	reg(
		node("realize_instances", "Realize Instances", "instances")
			.desc("Make real geometry of instances, so that every copy can be changed on its own")
			.inputs([geo_in("Geometry"), selection(), S::bool("Realize All", true), S::int("Depth", 0).min(0.0).desc("How many levels when not all")])
			.outputs([geo_in("Geometry")]),
		|r, n| {
			let g = geo(r, n, "Geometry")?;
			let Some(at) = g.place(Dom::Instance) else {
				put(r, n, "Geometry", g);
				return Ok(());
			};
			let v = evaluate(&at, &[&sel(r, n)?, &r.field(n, "Realize All", Kind::Bool)?, &r.field(n, "Depth", Kind::Int)?]);
			let (s, all, d) = (v[0].typed::<bool>(), v[1].typed::<bool>(), v[2].typed::<i32>());
			let l = look(r.host);
			let size: f64 = {
				let i = at.instances().unwrap();
				let c: Vec<f64> = i.what.iter().map(|w| if let Source::Geo(g) = w { g.element_counts()[3] as f64 } else { 0.0 }).collect();
				i.index.iter().map(|k| c[*k as usize]).sum()
			};
			limit(size, 2e9, "corners")?;
			put(r, n, "Geometry", realize(&g, &|i| if !s.at(i) { 0 } else if all.at(i) { 64 } else { d.at(i).max(0) as u32 }, &l));
			Ok(())
		},
	);
	reg(
		node("translate_instances", "Translate Instances", "instances").inputs([geo_in("Instances"), selection(), vector("Translation"), S::bool("Local Space", true)]).outputs([geo_in("Instances")]),
		|r, n| {
			let (t, l) = (r.field(n, "Translation", Kind::Vec)?, r.field(n, "Local Space", Kind::Bool)?);
			change(r, n, &[&t, &l], |v, i, s| {
				let (t, l) = (v[0].typed::<Vec3>(), v[1].typed::<bool>());
				par(i.len(), |k| {
					let m = i.matrix[k];
					if !s(k) {
						return m;
					}
					let d = if l.at(k) { m.transform_vector3(t.at(k)) } else { t.at(k) };
					m.with_place(m.w_axis.truncate() + d)
				})
			})
		},
	);
	reg(
		node("rotate_instances", "Rotate Instances", "instances").inputs([geo_in("Instances"), selection(), turn("Rotation"), vector("Pivot Point"), S::bool("Local Space", true)]).outputs([geo_in("Instances")]),
		|r, n| {
			let f = [r.field(n, "Rotation", Kind::Rot)?, r.field(n, "Pivot Point", Kind::Vec)?, r.field(n, "Local Space", Kind::Bool)?];
			change(r, n, &f.each_ref(), |v, i, s| {
				let (q, p, l) = (v[0].typed::<Quat>(), v[1].typed::<Vec3>(), v[2].typed::<bool>());
				par(i.len(), |k| {
					let m = i.matrix[k];
					if !s(k) {
						return m;
					}
					if l.at(k) {
						m * Mat4::from_translation(p.at(k)) * Mat4::from_quat(q.at(k)) * Mat4::from_translation(-p.at(k))
					} else {
						// about a point of the world round the instance's own place
						let c = m.w_axis.truncate() + p.at(k);
						Mat4::from_translation(c) * Mat4::from_quat(q.at(k)) * Mat4::from_translation(-c) * m
					}
				})
			})
		},
	);
	reg(
		node("scale_instances", "Scale Instances", "instances").inputs([geo_in("Instances"), selection(), S::vector("Scale", [1.0; 3]), vector("Center"), S::bool("Local Space", true)]).outputs([geo_in("Instances")]),
		|r, n| {
			let f = [r.field(n, "Scale", Kind::Vec)?, r.field(n, "Center", Kind::Vec)?, r.field(n, "Local Space", Kind::Bool)?];
			change(r, n, &f.each_ref(), |v, i, s| {
				let (q, p, l) = (v[0].typed::<Vec3>(), v[1].typed::<Vec3>(), v[2].typed::<bool>());
				par(i.len(), |k| {
					let m = i.matrix[k];
					if !s(k) {
						return m;
					}
					let c = if l.at(k) { p.at(k) } else { m.w_axis.truncate() + p.at(k) };
					let t = Mat4::from_translation(c) * Mat4::from_scale(q.at(k)) * Mat4::from_translation(-c);
					if l.at(k) { m * t } else { t * m }
				})
			})
		},
	);
	reg(node("set_instance_transform", "Set Instance Transform", "instances").inputs([geo_in("Instances"), selection(), S::plain("Transform", K::Matrix)]).outputs([geo_in("Instances")]), |r, n| {
		let t = r.field_or(n, "Transform", || Field::named(Kind::Mat, "transform"), Kind::Mat)?;
		change(r, n, &[&t], |v, i, s| {
			let t = v[0].typed::<Mat4>();
			par(i.len(), |k| if s(k) { t.at(k) } else { i.matrix[k] })
		})
	});
	reg(
		node("instances_to_points", "Instances to Points", "instances").inputs([geo_in("Instances"), selection(), implied("Position", K::Vector), S::float("Radius", 0.05).min(0.0)]).outputs([geo_in("Points")]),
		|r, n| {
			let g = geo(r, n, "Instances")?;
			let Some(at) = g.place(Dom::Instance) else {
				put(r, n, "Points", Geo::default());
				return Ok(());
			};
			let s = sel(r, n)?;
			let (p, k) = (r.field_or(n, "Position", Field::position, Kind::Vec)?, r.field(n, "Radius", Kind::Float)?);
			let (p, k) = (vals::<Vec3>(&at, &p), vals::<f32>(&at, &k));
			let mut o = Points { positions: p, attrs: at.instances().unwrap().attrs.clone(), ..Default::default() };
			o.attrs.insert("radius".into(), Col::Float(k));
			let l = r3d_nodes::field::picked(&at, &s);
			put(r, n, "Points", if l.len() == o.len() { o } else { o.gather(&l) });
			Ok(())
		},
	);
	reg(node("input_instance_transform", "Instance Transform", "instances").outputs([S::plain("Transform", K::Matrix)]), |r, n| {
		r.out(n, "Transform", Field::named_or("transform", Cell::Mat(Mat4::ZERO)));
		Ok(())
	});
	reg(node("input_instance_rotation", "Instance Rotation", "instances").outputs([S::plain("Rotation", K::Rotation)]), |r, n| {
		r.out(n, "Rotation", Field::named(Kind::Rot, "rotation"));
		Ok(())
	});
	reg(node("input_instance_scale", "Instance Scale", "instances").outputs([S::plain("Scale", K::Vector)]), |r, n| {
		r.out(n, "Scale", Field::named(Kind::Vec, "scale"));
		Ok(())
	});
	reg(node("input_instance_reference", "Instance Reference", "instances").desc("Which of the things an instance shows").outputs([S::int("Reference Index", 0)]), |r, n| {
		r.out(n, "Reference Index", asks(Kind::Int, "reference", |at| at.instances().map(|i| Arr::from(i.index.iter().map(|k| *k as i32).collect::<Vec<_>>()))));
		Ok(())
	});
}
trait WithPlace {
	fn with_place(self, p: Vec3) -> Self;
}
impl WithPlace for Mat4 {
	#[inline(always)]
	fn with_place(mut self, p: Vec3) -> Mat4 {
		self.w_axis = p.extend(1.0);
		self
	}
}
