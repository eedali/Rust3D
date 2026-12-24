//! Quick pictures of the view.
mod common;
use common::*;
use serde_json::json;

/// Two colours beside each other: red on the left, blue on the right.
fn halves(w: usize, h: usize) -> Image {
	let px: Vec<u8> = (0..w * h).flat_map(|i| if i % w < w / 2 { [200, 20, 20, 255] } else { [20, 20, 200, 255] }).collect();
	Image { name: "Film".into(), width: w as i32, height: h as i32, pixels: Pixels::U8(px.into()), ..Default::default() }
}
#[test]
fn a_camera_shows_its_picture_behind_the_scene() {
	let mut r = Registry::default();
	r3d_core::commands::register(&mut r);
	r3d_render::register(&mut r);
	let mut s = Session::new(Arc::new(r));
	s.doc = Document::new();
	let m = material(&mut s.doc, "bsdf_diffuse", &[]);
	place(&mut s.doc, prim::uv_sphere(1.0, 32, 16), m, Mat4::IDENTITY);
	camera(&mut s.doc, Vec3::new(0.0, -10.0, 0.0), Vec3::ZERO, 50.0);
	// wider than the render: there is room above and below it
	let film = s.doc.add(halves(200, 50));
	let c = s.doc.cameras.iter().next().unwrap().0;
	{
		let c = s.doc.cameras.get_mut(c).unwrap();
		(c.background_image, c.background_alpha) = (film, 1.0);
	}
	(s.doc.active_scene_mut().render.width, s.doc.active_scene_mut().render.height) = (200, 100);
	let look = |s: &mut Session, view: &str| {
		let r = s.run("view.picture", json!({ "view": view, "width": 200, "height": 100, "overlays": false })).unwrap();
		::image::open(r["path"].as_str().unwrap()).unwrap().to_rgb8()
	};
	let near = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(a, b)| a.abs_diff(b) < 6);
	let p = look(&mut s, "camera");
	assert!(near(p.get_pixel(10, 50).0, [200, 20, 20]), "{:?}", p.get_pixel(10, 50));
	assert!(near(p.get_pixel(190, 50).0, [20, 20, 200]), "{:?}", p.get_pixel(190, 50));
	// the ball stands before it, and there is nothing of it above
	let (ball, sky) = (p.get_pixel(97, 50).0, p.get_pixel(10, 10).0);
	assert!(ball[1] > 60 && sky.iter().all(|c| *c < 60), "{ball:?} {sky:?}");
	s.doc.cameras.get_mut(c).unwrap().background_front = true;
	let p = look(&mut s, "camera");
	assert!(near(p.get_pixel(97, 50).0, [200, 20, 20]), "{:?}", p.get_pixel(97, 50));
	// from anywhere else there is no film
	let p = look(&mut s, "front");
	assert!(p.get_pixel(5, 50).0[0] < 100);
}
