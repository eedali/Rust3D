//! Bakes that run beside the window: worked out on a copy of the document, put into the real one when they are done.
use super::{Bake, Made, put_in, work};
use anyhow::{Context, Result, anyhow, bail};
use parking_lot::Mutex;
use r3d_core::*;
use r3d_eval::Evaluator;
use r3d_render::{RenderJob, Studio};
use serde_json::{Value as Json, json};
use std::sync::Arc;

struct Waiting {
	job: Arc<RenderJob>,
	what: Bake,
	made: Arc<Mutex<Option<Made>>>,
}
/// Kept in the session.
#[derive(Default)]
pub struct Bakes {
	list: Vec<Waiting>,
	/// somebody looks at a window that must not stand still, and puts finished bakes in
	pub window: bool,
}
impl Bakes {
	/// The number of a bake that waits to be put in.
	pub fn done(&self) -> Option<u32> {
		self.list.iter().find(|w| w.job.progress.lock().finished).map(|w| w.job.id)
	}
}

pub fn start(s: &mut Session, a: Bake) -> Result<Json> {
	// mistakes in the parameters are told at once
	let first = if a.objects.is_empty() { s.active()? } else { s.object(&a.objects[0])? };
	let name = format!("{} {}", a.what.label(), s.doc.objects.get(first).map_or("", |o| &o.name));
	let mut own = Session::new(s.reg.clone());
	(own.doc, own.path) = (s.doc.clone(), s.path.clone());
	let made = Arc::new(Mutex::new(None));
	let (out, b) = (made.clone(), a.clone());
	let st = s.ext::<Studio>();
	let gpu = st.gpu()?;
	let job = st.work(&name, move |j| {
		own.set_ext(Studio::with(gpu, Arc::new(Evaluator::new())));
		let m = work(&mut own, &b, &|p| {
			j.tell(p);
			!j.stopped()
		})?;
		*out.lock() = Some(m);
		Ok(())
	})?;
	let r = json!({ "job": job.id, "note": "at work; render.status tells how far it is, bake.finish puts the result into the scene" });
	s.ext::<Bakes>().list.push(Waiting { job, what: a, made });
	Ok(r)
}

params! {
	pub struct Finish {
		/// Number of the bake. Default: the oldest one
		job: Option<u32>,
	}
}
fn finish(s: &mut Session, a: Finish) -> Result<Json> {
	let l = &mut s.ext::<Bakes>().list;
	let i = match a.job {
		Some(j) => l.iter().position(|w| w.job.id == j).with_context(|| format!("there is no bake {j} to wait for"))?,
		None if l.is_empty() => bail!("nothing is being baked"),
		None => 0,
	};
	let w = l.remove(i);
	while !w.job.progress.lock().finished {
		std::thread::sleep(std::time::Duration::from_millis(10));
	}
	if let Some(e) = w.job.progress.lock().error.clone() {
		bail!("{e}");
	}
	let m = w.made.lock().take().ok_or_else(|| anyhow!("the bake left nothing"))?;
	if s.doc.find::<Object>(&m.low).is_none() {
		bail!("'{}', which was baked, is not in the scene any more", m.low);
	}
	put_in(s, &w.what, m)
}
pub fn register(r: &mut Registry) {
	r.add::<Finish, _, _>("bake.finish", "Finish Bake", "Wait for a bake that runs in the background and put its images into the scene.", finish);
}
