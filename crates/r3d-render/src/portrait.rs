//! Small pictures of things, for the asset library: a ball in a studio for a material, the thing itself for an object,
//! a mirror ball and the horizon for a world.
use crate::studio::{Picture, Studio, developed, format_of, save_rgb};
use crate::{Job, live, view};
use anyhow::{Context, Result, bail};
use glam::Vec3;
use r3d_core::assets::{self, Asset, Place};
use r3d_core::{Camera, DataKind, DataRef, Document, FileFormat, Id, Lens, Material, Mesh, NodeGroup, Object, Registry, Session, TreeKind, commands::look_at};
use r3d_nodes::graph;
use r3d_eval::{EvalScene, Options};
use r3d_geom::prim;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;
use std::path::Path;

/// Width of the pictures beside the files of the asset library.
pub const SIZE: u32 = 192;

/// A floor that becomes a wall behind the thing without an edge. Runs along X.
fn sweep(r: f32, at: Vec3) -> Mesh {
	let (front, bend, high, wide) = (-14.0, 5.0, 26.0, 30.0);
	let mut line = vec![(front, 0.0), (bend, 0.0)];
	line.extend((1..=20).map(|i| (i as f32 / 20.0 * std::f32::consts::FRAC_PI_2).sin_cos()).map(|(s, c)| (bend + 5.0 * s, 5.0 * (1.0 - c))));
	line.push((bend + 5.0, high));
	let p = line.iter().flat_map(|l| [-wide, wide].map(|x| at + Vec3::new(x, l.0, l.1) * r)).collect();
	let f: Vec<[u32; 4]> = (0..line.len() as u32 - 1).map(|i| [i * 2, i * 2 + 1, i * 2 + 3, i * 2 + 2]).collect();
	Mesh::from_faces("Floor", p, &f)
}
fn coat(d: &mut Document, color: Vec3, metallic: f32, roughness: f32) -> Id<Material> {
	let mut m = Material { name: "Portrait".into(), viewport_color: color.extend(1.0), viewport_metallic: metallic, viewport_roughness: roughness, ..Default::default() };
	let spec = json!({"nodes": {"Surface": ["bsdf_principled", {"Base Color": [color.x, color.y, color.z, 1.0], "Metallic": metallic, "Roughness": roughness}], "Material Output": ["output_material", {"Surface": "@Surface"}]}});
	graph::build(d, &mut m.nodes, &spec, graph::BuildOptions { clear: true, layout: false }).expect("a plain surface");
	d.add(m)
}
fn stand(d: &mut Document, mut m: Mesh, mat: Id<Material>, at: Vec3) -> Id<Object> {
	m.materials = vec![mat];
	let m = d.add(m);
	d.spawn(Object { location: at, ..Object::new("Portrait", Some(m.into())) }, None)
}
fn ball(r: f32) -> Mesh {
	let mut m = prim::uv_sphere(r, 96, 48);
	prim::shade(&mut m, true);
	m
}
/// A long lens that looks at a box from the front left and has all of it in the picture.
fn lens(b: (Vec3, Vec3), azimuth: f32, height: f32) -> Lens {
	let c = Camera { lens: 85.0, clip_start: 1e-4, ..Default::default() };
	let mid = (b.0 + b.1) * 0.5;
	let (sa, ca) = azimuth.to_radians().sin_cos();
	let (sh, ch) = height.to_radians().sin_cos();
	let dir = Vec3::new(sa * ch, -ca * ch, sh);
	let m = look_at(mid + dir, mid);
	let tan = c.lens_at(m, 1.0, None).tan;
	let far = (0..8).fold(1e-4f32, |far, i| {
		let p = Vec3::new([b.0.x, b.1.x][i & 1], [b.0.y, b.1.y][i >> 1 & 1], [b.0.z, b.1.z][i >> 2]) - mid;
		let (x, y, z) = (p.dot(m.x_axis.truncate()), p.dot(m.y_axis.truncate()), p.dot(m.z_axis.truncate()));
		far.max(x.abs().max(y.abs()) * 1.12 / tan + z)
	});
	let mut l = c.lens_at(look_at(mid + dir * far, mid), 1.0, None);
	(l.near, l.far) = (far * 1e-3, far * 100.0);
	l
}
/// `near`: a round thing does not reach the corners of its box; so much of the box has to be seen.
fn in_studio(d: &mut Document, b: (Vec3, Vec3), near: f32, azimuth: f32, height: f32) -> (Document, Lens) {
	let mid = (b.0 + b.1) * 0.5;
	let r = ((b.1 - b.0).length() * 0.5).max(1e-4);
	let m = coat(d, Vec3::splat(0.2), 0.0, 0.6);
	stand(d, sweep(r, mid.with_z(b.0.z - r * 1e-3)), m, Vec3::ZERO);
	let mut d = live::preview(d, mid, r, 0.0);
	d.active_scene_mut().grade.exposure = 0.45;
	(d, lens((mid.lerp(b.0, near), mid.lerp(b.1, near)), azimuth, height))
}
/// The scene that shows a thing, and where it is seen from.
fn set(d: &Document, root: DataRef, look: &dyn Fn(&Document) -> EvalScene) -> Result<(Document, Lens)> {
	let mut d = d.clone();
	// nothing but the thing itself
	let clear = |d: &mut Document| {
		let l: Vec<_> = d.objects.iter().map(|o| o.0).collect();
		l.into_iter().for_each(|o| {
			if let Some(o) = d.objects.get_mut(o) {
				(o.hide_render, o.hide_viewport) = (true, true);
			}
		});
	};
	match root.kind {
		DataKind::Material => {
			clear(&mut d);
			stand(&mut d, ball(0.5), root.id().unwrap(), Vec3::Z * 0.5);
			Ok(in_studio(&mut d, (Vec3::new(-0.5, -0.5, 0.0), Vec3::new(0.5, 0.5, 1.0)), 0.74, -18.0, 14.0))
		}
		DataKind::World => {
			clear(&mut d);
			let m = coat(&mut d, Vec3::splat(0.95), 1.0, 0.0);
			stand(&mut d, ball(0.5), m, Vec3::ZERO);
			d.active_scene_mut().world = root.id().unwrap();
			let c = Camera { lens: 24.0, clip_start: 1e-3, ..Default::default() };
			Ok((d, c.lens_at(look_at(Vec3::new(0.0, -2.0, 0.12), Vec3::new(0.0, 0.0, 0.12)), 1.0, None)))
		}
		DataKind::Object | DataKind::Collection => {
			let s = look(&d);
			let b = view::nav::bounds(&s, None).context("there is nothing to be seen")?;
			if (b.1 - b.0).length() < 1e-6 {
				bail!("there is nothing to be seen");
			}
			Ok(in_studio(&mut d, b, 0.92, -32.0, 22.0))
		}
		k => bail!("a {k:?} has no picture of its own"),
	}
}
/// A picture of one thing of a project.
pub fn portrait(s: &mut Session, d: &Document, root: DataRef, size: u32, samples: u32) -> Result<Picture> {
	let time = d.active_scene().frame;
	let st = s.ext::<Studio>();
	let gpu = st.gpu()?;
	let t = st.portraits()?;
	let eval = t.eval.clone();
	let (doc, lens) = set(d, root, &|d| eval.scene(d, &Options { time, render: false, aspect: 1.0, camera: Id::NONE }))?;
	let job = Job { width: size, height: size, samples, lens: Some(lens), ..Job::of(&doc, time) };
	developed(t, &gpu, &doc, job, true)
}
/// What a group of geometry nodes does to something simple, as an object in a project of its own.
fn shown(s: &Session, d: &Document, g: Id<NodeGroup>) -> Result<(Document, DataRef)> {
	let x = d.node_groups.get(g).context("no such group")?;
	if x.nodes.kind != TreeKind::Geometry {
		bail!("only groups of geometry nodes have a picture");
	}
	let name = x.name.clone();
	let mut t = Session::new(s.reg.clone());
	t.doc = d.clone();
	let o = host(&mut t.doc, "mesh", "");
	t.run("nodes.add", json!({ "group": name, "objects": [t.doc.objects.get(o).unwrap().name] }))?;
	Ok((t.doc.clone(), o.into()))
}
/// Something for nodes and modifiers to work on.
fn host(d: &mut Document, needs: &str, category: &str) -> Id<Object> {
	let m = coat(d, Vec3::new(0.62, 0.6, 0.56), 0.0, 0.5);
	let mesh = match (needs, category) {
		("mesh", "scatter") => prim::grid(3.0, 24, 24),
		_ => {
			let mut m = prim::ico_sphere(1.0, 3);
			prim::shade(&mut m, true);
			m
		}
	};
	stand(d, mesh, m, Vec3::ZERO)
}
/// An asset in a project of its own.
fn alone(s: &Session, a: &Asset) -> Result<(Document, DataRef)> {
	let mut t = Session::new(s.reg.clone());
	if let Some(f) = &a.file {
		if a.item.is_empty() {
			t.doc = r3d_core::file::load(f)?;
			return Ok((t.doc.clone(), t.doc.active_scene().collection.into()));
		}
		let (r, _) = r3d_core::library::take(&mut t.doc, &f.to_string_lossy(), &a.item, false)?;
		return r3d_core::library::extract(&t.doc, r);
	}
	let mut on = Vec::new();
	if a.kind == "node_group" && a.tags.iter().any(|t| t == "mesh") {
		let o = host(&mut t.doc, "mesh", &a.category);
		on.push(t.doc.objects.get(o).unwrap().name.clone());
	}
	let before: Vec<Id<Material>> = t.doc.materials.ids();
	assets::add(&mut t, &Place { asset: a.id.clone(), objects: on, ..Default::default() })?;
	let root: DataRef = match a.kind.as_str() {
		"material" => t.doc.materials.ids().into_iter().find(|m| !before.contains(m)).context("no material came of it")?.into(),
		_ => t.doc.active_scene().collection.into(),
	};
	Ok((t.doc.clone(), root))
}
fn paint(s: &mut Session, d: &Document, root: DataRef, to: &Path) -> Result<()> {
	let (d, root) = match root.id::<NodeGroup>() {
		Some(g) => shown(s, d, g)?,
		None => (d.clone(), root),
	};
	let p = portrait(s, &d, root, SIZE, 128)?;
	save_rgb(to, p.width, p.height, &p.rgb, FileFormat::Png)
}

#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Show {
	/// Its id from asset.list
	asset: String,
	/// File for the picture (png or jpg). Empty: the picture the library shows, for an asset of the user
	path: String,
	/// Width in pixels (192)
	size: Option<u32>,
	/// Rays per pixel (128)
	samples: Option<u32>,
}
pub fn register(r: &mut Registry) {
	assets::register_painter(paint);
	r.add::<Show, _, _>("asset.picture", "Picture of an Asset", "Render a small picture of an asset: a material on a ball, an object in a studio. Without a file it becomes the picture the library shows.", |s, a| {
		let x = assets::find(&a.asset)?;
		let to = match (&x.file, a.path.is_empty()) {
			(_, false) => s.abs_path(&a.path),
			(Some(f), true) => f.with_extension("png"),
			_ => bail!("this one comes with the program and has its picture; give a path"),
		};
		let (d, root) = alone(s, &x)?;
		let (d, root) = match root.id::<NodeGroup>() {
			Some(g) => shown(s, &d, g)?,
			None => (d, root),
		};
		let p = portrait(s, &d, root, a.size.unwrap_or(SIZE).clamp(16, 4096), a.samples.unwrap_or(128).clamp(1, 65536))?;
		save_rgb(&to, p.width, p.height, &p.rgb, format_of(&to.to_string_lossy(), FileFormat::Png))?;
		Ok(json!({ "path": to.display().to_string(), "width": p.width, "height": p.height }))
	})
	.no_undo();
}
