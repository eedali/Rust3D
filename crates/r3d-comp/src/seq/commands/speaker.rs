//! Sounds in the 3D scene.
use super::out::folder;
use super::*;
use r3d_core::commands::add_object;
use r3d_core::{Id, Mode, Object, Sound};
use r3d_core::glam::Vec3;

#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct AddSpeaker {
	/// Sound file, or a film with sound; //name is next to the project
	path: String,
	/// Name of the object; default: that of the file
	name: String,
	/// Place in the scene
	location: [f32; 3],
	/// Euler angles in degrees; it speaks along its -Z axis when it has a cone
	rotation: [f32; 3],
	/// Frames at which the sound begins; default: the present frame
	starts: Vec<f32>,
	/// Again and again
	cyclic: bool,
	/// Loudness
	volume: Option<f32>,
	/// Up to this distance it is as loud as it gets, then it gets quieter
	distance: Option<f32>,
	/// Name of the object it belongs to and moves with
	parent: String,
}

pub fn register(r: &mut Registry) {
	r.add::<AddSpeaker, _, _>("object.add_speaker", "Speaker", "Put a sound into the 3D scene. It is heard from the place of the camera: louder when it is near, left or right, higher when it comes nearer. Its settings are under sounds/<name>.", |s, a| {
		let mut d = Sound { cyclic: a.cyclic, starts: if a.starts.is_empty() { vec![now(s) as f32] } else { a.starts.clone() }, path: a.path.clone(), ..Default::default() };
		if !a.path.is_empty() {
			let p = place(folder(s).as_deref(), &a.path);
			let t = sound::track(&p)?;
			d.sample_rate = t.rate as i32;
			d.channels = 2;
			d.name = p.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
		}
		if !a.name.is_empty() || d.name.is_empty() {
			d.name = if a.name.is_empty() { "Speaker".into() } else { a.name.clone() };
		}
		d.volume = a.volume.unwrap_or(d.volume).max(0.0);
		d.distance = a.distance.unwrap_or(d.distance).max(0.0);
		let parent = if a.parent.is_empty() { Id::NONE } else { s.doc.objects.find(&a.parent).ok_or_else(|| anyhow!("no object '{}'", a.parent))? };
		let name = d.name.clone();
		let id = s.doc.add(d);
		let o = Object { location: a.location.into(), rotation_euler: Vec3::from(a.rotation).map(f32::to_radians), parent, ..Object::new(&name, Some(id.into())) };
		s.mode = Mode::Object;
		add_object(s, o)
	})
	.menu("Add");
}
