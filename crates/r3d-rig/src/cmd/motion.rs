//! Motion that is worked out instead of keyed by hand: chains that trail behind, a walk to begin with.
use super::retarget::range;
use super::{armature, at_frame, need_armature};
use crate::bones::NONE;
use crate::constraint::arc;
use crate::keys::{self, Slot};
use crate::solve;
use anyhow::{Result, bail};
use glam::{Mat4, Quat, Vec3};
use r3d_anim::{Plan, edit};
use r3d_core::*;
use r3d_eval::{World, blend};
use rayon::prelude::*;
use serde_json::{Value as Json, json};
use std::f32::consts::TAU;

params! {
	Follow {
		/// Armature object. Default: the active one
		armature: String,
		/// Bones that trail behind, whole chains: `tail.*`. Default: the selected ones
		bones: Vec<String>,
		/// First frame. Default: that of the scene
		from: Option<f64>,
		/// Last frame. Default: that of the scene
		to: Option<f64>,
		/// Swings per second when let go: low for heavy and loose, high for light and stiff
		stiffness: f32 = 2.5,
		/// 0 swings on and on, 1 comes to rest without swinging
		damping: f32 = 0.35,
		/// How much looser the end of a chain is than its root, 0 to 1
		taper: f32 = 0.4,
		/// Pull downwards; 1 = on earth
		gravity: f32,
		/// How much the air holds back what moves through it, 0 to 1
		drag: f32 = 0.3,
		/// Most degrees a bone may turn away from where it would be
		limit: f32 = 70.0,
		/// Share of the effect that is kept
		influence: f32 = 1.0,
		/// Add to the keys these bones have. Off: they hang on their parents as at rest, so that running this again starts afresh
		own_motion: bool,
		/// The range is a loop: end the way it begins
		cyclic: bool,
	}
	Walk {
		/// Armature object made by rig.humanoid with controls. Default: the active one
		armature: String,
		/// Name of the new action
		name: String = "Walk".into(),
		/// Frames of one cycle, a step with each foot. Default: 1.1 seconds
		frames: Option<u32>,
		/// Metres per cycle. Default: 1.5 times the length of a leg
		stride: Option<f32>,
		/// Share of the cycle a foot is on the ground; below 0.5 it is a run
		contact: f32 = 0.6,
		/// Height the feet are lifted to, as a share of the leg
		lift: f32 = 0.12,
		/// Up and down of the hips; 1 = natural
		bounce: f32 = 1.0,
		/// Side to side of the hips; 1 = natural
		sway: f32 = 1.0,
		/// Degrees the arms swing to either side
		arm_swing: f32 = 28.0,
		/// Degrees the body leans forward
		lean: f32 = 3.0,
		/// Move the root through the scene; off = walk on the spot
		travel: bool,
	}
}

fn follow(s: &mut Session, a: Follow) -> Result<Json> {
	let (o, arm) = armature(s, &a.armature)?;
	let rig = super::rig(s, arm)?;
	let mut on = vec![false; rig.len()];
	super::pose::picked(s, o, &rig, &a.bones)?.into_iter().for_each(|i| on[i] = true);
	let sc = s.doc.active_scene();
	let fps = sc.fps;
	let list = range(a.from.unwrap_or(sc.frame_start as f64), a.to.unwrap_or(sc.frame_end as f64), 1.0)?;
	if list.len() < 2 {
		bail!("a chain needs at least two frames to trail behind");
	}
	if a.stiffness <= 0.0 {
		bail!("stiffness has to be above 0");
	}
	let bones: Vec<usize> = rig.order.iter().map(|i| *i as usize).filter(|i| on[*i]).collect();
	// place in the chain and how far down it goes from there
	let mut deep = vec![0usize; rig.len()];
	let mut below = vec![0usize; rig.len()];
	for &i in &bones {
		let p = rig.parent[i];
		if p != NONE && on[p as usize] {
			deep[i] = deep[p as usize] + 1;
		}
	}
	for &i in bones.iter().rev() {
		let p = rig.parent[i];
		if p != NONE && on[p as usize] {
			below[p as usize] = below[p as usize].max(below[i] + 1);
		}
	}
	let plan = Plan::new(&s.doc);
	let doc = &s.doc;
	// what the chains hang on, and their own channels, at every frame
	let ups: Vec<usize> = bones.iter().map(|i| rig.parent[*i]).filter(|p| *p != NONE && !on[*p as usize]).map(|p| p as usize).collect();
	let seen: Vec<(Mat4, Vec<Mat4>, Vec<Mat4>)> = list
		.par_iter()
		.map(|t| {
			let d = at_frame(&plan, doc, *t);
			let w = World::new(&d);
			let p = &w.poses[&o].bones;
			let x = d.objects.get(o).unwrap();
			let own = |i: &usize| if a.own_motion { x.pose.get(&rig.names[*i]).map(|p| p.matrix()).unwrap_or_default() } else { Mat4::IDENTITY };
			(w.matrix(o), ups.iter().map(|i| p[*i]).collect(), bones.iter().map(own).collect())
		})
		.collect();
	let omega = |i: usize| {
		let t = deep[i] as f32 / (deep[i] + below[i]).max(1) as f32;
		TAU * a.stiffness * (1.0 - a.taper.clamp(0.0, 0.95) * t)
	};
	let steps = ((TAU * a.stiffness / fps as f32 / 0.3).ceil() as usize).clamp(4, 64);
	let dt = 1.0 / (fps as f32 * steps as f32);
	let down = Vec3::NEG_Z * 9.81 * a.gravity;
	let n = list.len();
	let mut pose = vec![Mat4::IDENTITY; rig.len()];
	let mut tip = vec![Vec3::ZERO; rig.len()];
	let mut speed = vec![Vec3::ZERO; rig.len()];
	let mut aim = vec![Vec3::ZERO; rig.len()];
	let mut rows = vec![vec![Mat4::IDENTITY; n]; bones.len()];
	// a loop is walked through until it does not remember how it began
	for round in 0..if a.cyclic { 4 } else { 1 } {
		for f in 0..n {
			for k in 0..if f == 0 { 1 } else { steps } {
				let (x, y) = (&seen[f.max(1) - 1], &seen[f]);
				let t = (k + 1) as f32 / steps as f32;
				let world = if f == 0 { y.0 } else { blend(x.0, y.0, t) };
				let back = world.inverse();
				for (u, i) in ups.iter().enumerate() {
					pose[*i] = if f == 0 { y.1[u] } else { blend(x.1[u], y.1[u], t) };
				}
				for (b, &i) in bones.iter().enumerate() {
					let own = if f == 0 { y.2[b] } else { blend(x.2[b], y.2[b], t) };
					let m = solve::forward(&rig, &pose, i, None) * own;
					let len = Vec3::Y * rig.length[i];
					let (head, goal) = (m.w_axis.truncate(), m.transform_point3(len));
					let to = world.transform_point3(goal);
					let at = world.transform_point3(head);
					if f == 0 {
						if round == 0 {
							(tip[i], speed[i]) = (to, Vec3::ZERO);
						}
						aim[i] = to;
					} else {
						let w = omega(i);
						let going = (to - aim[i]) / dt;
						aim[i] = to;
						let pull = (to - tip[i]) * w * w + (going * (1.0 - a.drag.clamp(0.0, 1.0)) - speed[i]) * 2.0 * a.damping.max(0.0) * w + down;
						let was = tip[i];
						let free = was + (speed[i] + pull * dt) * dt;
						// the bone keeps its length and does not turn too far
						let line = to - at;
						let mut dir = (free - at).normalize_or(line.normalize_or(Vec3::Y));
						let most = a.limit.to_radians();
						let angle = dir.angle_between(line);
						if angle > most {
							dir = Quat::IDENTITY.slerp(arc(line.normalize_or(Vec3::Y), dir, dir.any_orthonormal_vector()), most / angle) * line.normalize_or(Vec3::Y);
						}
						tip[i] = at + dir * line.length();
						speed[i] = (tip[i] - was) / dt;
					}
					let there = back.transform_point3(tip[i]);
					let y = (goal - head).normalize_or(Vec3::Y);
					let q = arc(y, (there - head).normalize_or(y), m.x_axis.truncate().normalize_or(Vec3::X));
					let turned = Mat4::from_translation(head) * Mat4::from_quat(Quat::IDENTITY.slerp(q, a.influence.clamp(0.0, 1.0))) * Mat4::from_translation(-head) * m;
					pose[i] = turned;
					if k + 1 == steps || f == 0 {
						rows[b][f] = solve::inverse(&rig, &pose, i, turned);
					}
				}
			}
		}
		// back to the beginning, wherever that is in the scene
		let jump = seen[0].0 * seen[n - 1].0.inverse();
		for &i in &bones {
			(tip[i], speed[i]) = (jump.transform_point3(tip[i]), jump.transform_vector3(speed[i]));
		}
	}
	if a.cyclic {
		rows.iter_mut().for_each(|r| r[n - 1] = r[0]);
	}
	let mut count = 0;
	for (r, i) in rows.iter().zip(&bones) {
		count += keys::lay_bone(&mut s.doc, o, &rig.names[*i], &list, r, "rot", Interp::Linear)?;
	}
	keys::refresh(&mut s.doc, [o.into()]);
	Ok(json!({ "bones": bones.len(), "frames": n, "keys": count }))
}

fn walk(s: &mut Session, a: Walk) -> Result<Json> {
	let (o, arm) = armature(s, &a.armature)?;
	let rig = super::rig(s, arm)?;
	let x = s.doc.objects.get(o).unwrap();
	let find = |n: &str| rig.bone(n);
	let needed = ["root", "hips", "chest", "foot_ctrl.L", "foot_ctrl.R", "thigh.L", "foot.L", "upper_arm.L", "upper_arm.R", "forearm.L", "forearm.R"];
	if let Some(n) = needed.iter().find(|n| find(n).is_none()).copied().or((!x.props.contains_key("foot_roll.L")).then_some("the property foot_roll.L")) {
		bail!("'{}' has no {n}; a walk needs a rig made by rig.humanoid with its controls", x.name);
	}
	let at = |n: &str| rig.rest[find(n).unwrap()].w_axis.truncate();
	let leg = at("thigh.L").distance(at("foot.L"));
	let st = a.contact.clamp(0.2, 0.8);
	let stride = a.stride.unwrap_or(1.5 * leg);
	// what a foot does on the ground has to be within reach of the leg
	let reach = stride * st;
	if !(0.0..=1.5 * leg).contains(&reach) {
		bail!("a stride of {stride:.2} m is too long for legs of {leg:.2} m; the longest is {:.2} m", 1.5 * leg / st);
	}
	let sc = s.doc.active_scene();
	let count = a.frames.unwrap_or((sc.fps * 1.1).round() as u32).clamp(8, 1000);
	let start = sc.frame_start as f64;
	let speed = stride / (count as f64 / sc.fps) as f32;
	let list: Vec<f64> = (0..=count).map(|i| start + i as f64).collect();
	let phase: Vec<f32> = (0..=count).map(|i| i as f32 / count as f32).collect();
	let wave = |p: f32, at: f32| (TAU * (p - at)).cos();
	let ease = |t: f32| {
		let t = t.clamp(0.0, 1.0);
		t * t * (3.0 - 2.0 * t)
	};
	// place of the ankle against rest, and roll in degrees, by the phase of the foot: 0 = the heel comes down in front
	let foot = |p: f32| {
		let p = p.rem_euclid(1.0);
		if p <= st {
			let t = p / st;
			let roll = if t < 0.15 { -20.0 * (1.0 - ease(t / 0.15)) } else { 45.0 * ease((t - 0.55) / 0.45).powf(1.5) };
			(Vec3::Y * reach * (t - 0.5), roll)
		} else {
			// leave and meet the ground at its own speed
			let u = (p - st) / (1.0 - st);
			let v = stride * (1.0 - st);
			let (u2, u3) = (u * u, u * u * u);
			let y = (2.0 * u3 - 3.0 * u2 + 1.0) * 0.5 * reach + (u3 - 2.0 * u2 + u) * v - (3.0 * u2 - 2.0 * u3) * 0.5 * reach + (u3 - u2) * v;
			let up = a.lift * leg * (std::f32::consts::PI * u).sin().powf(1.2);
			(Vec3::new(0.0, y, up), if u < 0.6 { 45.0 * (1.0 - ease(u / 0.6)) } else { -20.0 * ease((u - 0.6) / 0.4) })
		}
	};
	let plumb = at("thigh.L").z - at("foot.L").z;
	let drop = plumb - ((0.975 * leg).powi(2) - (0.5 * reach).powi(2)).max(0.0).sqrt() + 0.01 * leg;
	let rise = 0.7 * drop.max(0.02 * leg) * a.bounce;
	let act = s.doc.actions.add(Action { name: a.name.clone(), ..Default::default() });
	let of = DataRef::from(o);
	let v = s.doc.anim_mut(of).unwrap();
	(v.action, v.tweak) = (act, None);
	let mut set: Vec<(Slot, f64)> = Vec::new();
	for (n, v) in [("leg_ik.L", 1.0), ("leg_ik.R", 1.0), ("arm_ik.L", 0.0), ("arm_ik.R", 0.0)] {
		if s.doc.objects.get(o).unwrap().props.contains_key(n) {
			set.push((Slot { of, path: format!("props/{n}") }, v));
		}
	}
	keys::write(&mut s.doc, &set);
	let mut bones: Vec<(&str, Vec<Mat4>, &str)> = Vec::new();
	let deg = |x: f32, y: f32, z: f32| Mat4::from_mat3(euler_mat(Vec3::new(x, y, z) * std::f32::consts::PI / 180.0, RotationMode::Xyz));
	// the body: low when a foot comes down, high over the standing leg, always over the foot that carries
	let mid = st * 0.5;
	let hips = find("hips").unwrap();
	bones.push(("hips", phase.iter().map(|p| {
		let up = -drop + rise * 0.5 * (1.0 - (2.0 * TAU * (p - 0.04)).cos());
		let turn = deg(a.lean, 0.0, -7.0 * wave(*p, 0.0)) * deg(0.0, 3.0 * a.sway * wave(*p, mid), 0.0);
		let h = rig.rest[hips].w_axis;
		let to = Vec3::new(0.018 * leg * a.sway * wave(*p, mid), 0.0, up);
		let mut m = turn * rig.rest[hips];
		m.w_axis = h + to.extend(0.0);
		solve::inverse(&rig, &rig.rest, hips, m)
	}).collect(), "loc rot"));
	// shoulders turn against the hips; the bone's own axis points up
	bones.push(("chest", phase.iter().map(|p| deg(0.0, 15.0 * wave(*p, 0.0), 0.0)).collect(), "rot"));
	for (side, off, sx) in [("L", 0.0, 1.0f32), ("R", 0.5, -1.0)] {
		let names = [format!("foot_ctrl.{side}"), format!("upper_arm.{side}"), format!("forearm.{side}")];
		let i = names.each_ref().map(|n| find(n).unwrap());
		let steps: Vec<(Vec3, f32)> = phase.iter().map(|p| foot(p + off)).collect();
		let of_foot: Vec<Mat4> = steps.iter().map(|(p, _)| solve::inverse(&rig, &rig.rest, i[0], Mat4::from_translation(*p) * rig.rest[i[0]])).collect();
		keys::lay_bone(&mut s.doc, o, &names[0], &list, &of_foot, "loc rot", Interp::Linear)?;
		keys::lay(&mut s.doc, &Slot { of, path: format!("props/foot_roll.{side}") }, &list, &steps.iter().map(|s| s.1 as f64).collect::<Vec<_>>(), Interp::Linear)?;
		// arms hang down and swing against the leg of their side
		let rest = rig.rest[i[1]];
		let hang = arc(rest.y_axis.truncate(), Vec3::new(0.16 * sx, 0.0, -1.0).normalize(), Vec3::Y);
		let arm: Vec<Mat4> = phase
			.iter()
			.map(|p| {
				let q = Quat::from_rotation_x((a.arm_swing * wave(*p + off, 0.04) - 4.0).to_radians()) * hang;
				let mut m = Mat4::from_quat(q) * rest;
				m.w_axis = rest.w_axis;
				solve::inverse(&rig, &rig.rest, i[1], m)
			})
			.collect();
		keys::lay_bone(&mut s.doc, o, &names[1], &list, &arm, "rot", Interp::Linear)?;
		let bend: Vec<Mat4> = phase.iter().map(|p| deg(20.0 + 0.4 * a.arm_swing * (1.0 - wave(*p + off, 0.1)), 0.0, 0.0)).collect();
		keys::lay_bone(&mut s.doc, o, &names[2], &list, &bend, "rot", Interp::Linear)?;
	}
	for (n, m, set) in bones {
		keys::lay_bone(&mut s.doc, o, n, &list, &m, set, Interp::Linear)?;
	}
	let mut n = 0;
	for c in &mut s.doc.actions.get_mut(act).unwrap().curves {
		let all: Vec<usize> = (0..c.keys.len()).collect();
		// the feet to a tenth of a millimetre, angles to a tenth of a degree
		edit::decimate(c, &all, if c.path.starts_with("props/") { 0.1 } else { 1e-4 * leg as f64 });
		edit::make_cyclic(c, false);
		n += c.keys.len();
	}
	if a.travel {
		let r = find("root").unwrap();
		let to = |k: f32| solve::inverse(&rig, &rig.rest, r, Mat4::from_translation(Vec3::NEG_Y * stride * k) * rig.rest[r]);
		keys::lay_bone(&mut s.doc, o, "root", &[start, start + count as f64], &[to(0.0), to(1.0)], "loc", Interp::Linear)?;
		for c in s.doc.actions.get_mut(act).unwrap().curves.iter_mut().filter(|c| c.path.starts_with("pose/root/")) {
			edit::make_cyclic(c, true);
		}
	}
	keys::refresh(&mut s.doc, [of]);
	let f = s.doc.active_scene().frame;
	s.go_to_frame(f);
	Ok(json!({ "action": s.doc.actions.get(act).unwrap().name, "frames": count, "stride": stride, "speed": speed, "keys": n }))
}

pub fn register(r: &mut Registry) {
	r.add::<Follow, _, _>("rig.follow_through", "Follow Through", "Let tails, hair, ears or ropes trail behind the motion of what they hang on, and record it as keys.", follow).menu("Pose/Animation").poll(need_armature);
	r.add::<Walk, _, _>("rig.walk_cycle", "Walk Cycle", "Give a rig made by rig.humanoid a looping walk as a new action, on the spot or through the scene.", walk).menu("Pose/Animation").poll(need_armature);
}
