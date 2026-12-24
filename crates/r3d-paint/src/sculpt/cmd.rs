//! Commands of sculpt mode.
use super::brush::Stroke;
use crate::live::Live;
use anyhow::{Result, bail};
use glam::Vec3;
use r3d_core::{Registry, Session};
use serde_json::{Value as Json, json};

pub fn stroke(s: &mut Session, a: Stroke) -> Result<Json> {
	if a.way.points.is_empty() {
		bail!("a stroke needs `points`");
	}
	let mut l = Live::sculpt(s, &a)?;
	for (i, p) in a.way.points.iter().enumerate() {
		l.feed(Vec3::from(*p), a.way.pressure.get(i).or(a.way.pressure.last()).copied().unwrap_or(1.0));
	}
	let r = l.radius();
	match l.finish(s) {
		0 => bail!("the stroke does not touch the mesh"),
		n => Ok(json!({ "dabs": n, "radius": r })),
	}
}

pub fn register(r: &mut Registry) {
	r.add::<Stroke, _, _>("sculpt.stroke", "Sculpt Stroke", "Draw a sculpting brush along points. For grab, elastic_grab, snake_hook, thumb, rotate, pose, boundary and cloth the first point takes hold of the surface and the others say where it goes.", stroke).poll(super::on_mesh);
	super::ops::register(r);
}
