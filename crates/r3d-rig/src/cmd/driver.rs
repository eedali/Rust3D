//! Drivers: properties that follow others.
use crate::keys::{self, Slot};
use anyhow::{Result, anyhow, bail};
use r3d_anim::plan::check_driver;
use r3d_core::*;
use serde_json::json;

params! {
	/// Something a driver reads.
	VarArg {
		/// Name in the expression
		name: String = "var".into(),
		/// property | distance | rotation_difference | transform. Default: property
		kind: String,
		/// Property path for `property` (`objects/Rig/pose/ctrl/location/0`); object or bone for the others (`objects/Cube`, `Rig/pose/arm.L`). `self/...` is the datablock that is driven
		path: String,
		/// Second object or bone of distance and rotation_difference
		other: String,
		/// What `transform` reads: loc_x loc_y loc_z rot_x rot_y rot_z scale_x scale_y scale_z scale_avg twist_x swing_x ...
		channel: String,
		/// Space of `transform`: world | transform (own channels) | local (constraints counted)
		space: String,
	}
	Add {
		/// Property to drive: `objects/Cube/location/0`, `meshes/Face/shape_keys/smile/value`. A whole vector gets one driver per component
		path: String,
		/// Expression over the variables, `frame` and `time` (seconds): `sin(a) * 2`, `clamp(a / 90, 0, 1)`, `1 if a > 0 else 0`. Empty = the first variable
		expression: String,
		/// What it reads
		vars: Vec<VarArg>,
		/// Short for one property variable called `var`
		from: String,
	}
	Remove {
		/// Driven properties by path; vectors and `*` are fine
		paths: Vec<String>,
	}
	Set {
		/// Driven property
		path: String,
		/// New expression
		expression: Option<String>,
		/// Variables to add, or to replace when the name is known
		vars: Vec<VarArg>,
		/// Variables to take away, by name
		remove: Vec<String>,
		/// Switch it off
		mute: Option<bool>,
	}
	Copy {
		/// Driven property
		path: String,
		/// Properties that get the same driver
		to: Vec<String>,
	}
}
fn var(v: &VarArg) -> DriverVar {
	DriverVar { name: v.name.clone(), path: v.path.clone(), kind: if v.kind.is_empty() { "property".into() } else { v.kind.clone() }, other: v.other.clone(), channel: v.channel.clone(), space: v.space.clone() }
}
fn put(s: &mut Session, list: &[Slot], d: &Driver) -> Result<()> {
	keys::ensure_pose(&mut s.doc, list);
	for x in list {
		let d = Driver { path: x.path.clone(), ..d.clone() };
		check_driver(&s.doc, x.of, &d).map_err(|e| anyhow!("{e}"))?;
		let a = s.doc.anim_mut(x.of).unwrap();
		match a.drivers.iter_mut().find(|o| o.path == x.path) {
			Some(o) => *o = d,
			None => a.drivers.push(d),
		}
	}
	Ok(())
}
fn settle(s: &mut Session) {
	let f = s.doc.active_scene().frame;
	s.go_to_frame(f);
}
pub fn register(r: &mut Registry) {
	r.add::<Add, _, _>("driver.add", "Add Driver", "Let a property follow others by an expression.", |s, a| {
		let l = keys::slots(&s.doc, &a.path)?;
		let mut vars: Vec<DriverVar> = a.vars.iter().map(var).collect();
		if !a.from.is_empty() {
			vars.insert(0, DriverVar { name: "var".into(), path: a.from.clone(), kind: "property".into(), ..Default::default() });
		}
		if let Some(v) = vars.iter().enumerate().find(|(i, v)| vars[..*i].iter().any(|w| w.name == v.name)) {
			bail!("two variables are called '{}'", v.1.name);
		}
		if a.expression.trim().is_empty() && vars.is_empty() {
			bail!("give an expression, or `from` with the path of a property to follow");
		}
		put(s, &l, &Driver { expression: a.expression, vars, ..Default::default() })?;
		settle(s);
		Ok(json!({ "drivers": l.iter().map(|x| keys::full(&s.doc, x.of, &x.path)).collect::<Vec<_>>() }))
	})
	.menu("Animation/Driver");
	r.add::<Remove, _, _>("driver.remove", "Remove Drivers", "Remove drivers; the properties keep their present values.", |s, a| {
		let mut n = 0;
		for p in &a.paths {
			for x in keys::slots(&s.doc, p)? {
				let l = &mut s.doc.anim_mut(x.of).unwrap().drivers;
				let k = l.len();
				l.retain(|d| d.path != x.path);
				n += k - l.len();
			}
		}
		if n == 0 {
			bail!("there is no driver on {}", a.paths.join(", "));
		}
		Ok(json!({ "drivers": n }))
	})
	.menu("Animation/Driver");
	r.add::<Set, _, _>("driver.set", "Change Driver", "Change the expression or the variables of a driver.", |s, a| {
		let l = keys::slots(&s.doc, &a.path)?;
		for x in &l {
			let mut d = s.doc.anim(x.of).unwrap().drivers.iter().find(|d| d.path == x.path).cloned().ok_or_else(|| anyhow!("there is no driver on {}", keys::full(&s.doc, x.of, &x.path)))?;
			if let Some(e) = &a.expression {
				d.expression = e.clone();
			}
			d.vars.retain(|v| !a.remove.contains(&v.name));
			for v in a.vars.iter().map(var) {
				match d.vars.iter_mut().find(|o| o.name == v.name) {
					Some(o) => *o = v,
					None => d.vars.push(v),
				}
			}
			d.mute = a.mute.unwrap_or(d.mute);
			put(s, std::slice::from_ref(x), &d)?;
		}
		settle(s);
		Ok(json!({ "drivers": l.len() }))
	})
	.menu("Animation/Driver");
	r.add::<Copy, _, _>("driver.copy", "Copy Driver", "Give other properties the same driver.", |s, a| {
		let from = keys::slots(&s.doc, &a.path)?;
		let d = s.doc.anim(from[0].of).unwrap().drivers.iter().find(|d| d.path == from[0].path).cloned().ok_or_else(|| anyhow!("there is no driver on {}", a.path))?;
		let mut n = 0;
		for p in &a.to {
			let l = keys::slots(&s.doc, p)?;
			put(s, &l, &d)?;
			n += l.len();
		}
		settle(s);
		Ok(json!({ "drivers": n }))
	})
	.menu("Animation/Driver");
	r.add::<NoParams, _, _>("driver.list", "List Drivers", "All drivers, with a sentence about each one that does not work.", |s, _| {
		let d = &s.doc;
		let circles = r3d_anim::Plan::new(d).errors;
		let mut out = Vec::new();
		for r in d.animated() {
			for x in &d.anim(r).unwrap().drivers {
				let e = check_driver(d, r, x).err().or_else(|| circles.iter().find(|c| c.of == r && c.path == x.path).map(|c| c.message.clone()));
				out.push(json!({ "path": keys::full(d, r, &x.path), "expression": x.expression, "vars": x.vars.iter().map(|v| json!({ "name": v.name, "kind": v.kind, "path": v.path, "other": v.other, "channel": v.channel, "space": v.space })).collect::<Vec<_>>(), "mute": x.mute, "error": e }));
			}
		}
		Ok(json!(out))
	})
	.no_undo();
}
