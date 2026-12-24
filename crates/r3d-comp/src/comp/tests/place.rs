//! Where pixels go.
use super::*;

fn numbered(g: &mut G) {
	g.plate("Image", |x, y| [x.floor() / 100.0, y.floor() / 100.0, 0.5, 1.0]);
}
#[test]
fn whole_steps_are_exact() {
	let Some(mut g) = G::new(64, 64) else { return };
	numbered(&mut g);
	let r = g.layers();
	let src = g.see(r, "Image");
	// 1920 of the user are 64 here: 30 units a pixel; y points up
	let t = g.on_render("translate", json!({}), json!({"X": 150.0, "Y": 90.0}), "Image");
	let v = g.see(t, "Image");
	near(g.at(&v, 15, 7), g.at(&src, 10, 10), 1e-6);
	near(g.at(&v, 3, 30), [0.0; 4], 1e-6);
	g.set(t, "edges", json!("extend"));
	let v = g.see(t, "Image");
	near(g.at(&v, 3, 30), g.at(&src, 0, 33), 1e-6);
	g.set(t, "edges", json!("repeat"));
	let v = g.see(t, "Image");
	near(g.at(&v, 3, 30), g.at(&src, 62, 33), 1e-6);
	// a quarter turn against the clock
	let t = g.on_render("rotate", json!({}), json!({"Angle": std::f64::consts::FRAC_PI_2}), "Image");
	let v = g.see(t, "Image");
	near(g.at(&v, 10, 53), g.at(&src, 10, 10), 1e-4);
	near(g.at(&v, 20, 40), g.at(&src, 23, 20), 1e-4);
	let t = g.on_render("flip", json!({}), json!({}), "Image");
	let v = g.see(t, "Image");
	near(g.at(&v, 10, 20), g.at(&src, 53, 20), 1e-6);
	let t = g.on_render("scale", json!({"interpolation": "nearest"}), json!({"X": 2.0, "Y": 2.0}), "Image");
	let v = g.see(t, "Image");
	near(g.at(&v, 0, 0), g.at(&src, 16, 16), 1e-6);
	near(g.at(&v, 63, 63), g.at(&src, 47, 47), 1e-6);
}
/// Forth and back again is looked at once: not a bit softer.
#[test]
fn chains_stay_sharp() {
	let Some(mut g) = G::new(96, 54) else { return };
	g.plate("Image", |x, y| if (x as i32 + y as i32) % 2 == 0 { [1.0; 4] } else { [0.0, 0.0, 0.0, 1.0] });
	let r = g.layers();
	let src = g.see(r, "Image");
	let mut last = (r, "Image");
	for (a, s) in [(0.3, 1.7), (-0.9, 0.4), (0.6, 1.0 / 1.7 / 0.4)] {
		let t = g.node("transform", json!({}), json!({"Angle": a, "Scale": s}));
		g.link(last.0, last.1, t, "Image");
		last = (t, "Image");
	}
	let v = g.see(last.0, "Image");
	for (x, y) in [(40, 20), (41, 20), (55, 33), (20, 30)] {
		near(g.at(&v, x, y), g.at(&src, x, y), 2e-3);
	}
}
#[test]
fn making_smaller_does_not_flicker() {
	let Some(mut g) = G::new(256, 256) else { return };
	g.plate("Image", |x, _| if (x as i32) % 2 == 0 { [1.0; 4] } else { [0.0, 0.0, 0.0, 1.0] });
	let t = g.on_render("scale", json!({}), json!({"X": 0.21, "Y": 0.21}), "Image");
	let v = g.see(t, "Image");
	for x in 110..146 {
		near(g.at(&v, x, 128), [0.5, 0.5, 0.5, 1.0], 0.12);
	}
}
#[test]
fn crop_and_corners() {
	let Some(mut g) = G::new(192, 108) else { return };
	numbered(&mut g);
	let r = g.layers();
	let src = g.see(r, "Image");
	let c = g.on_render("crop", json!({}), json!({"X": 480.0, "Y": 270.0, "Width": 960.0, "Height": 540.0}), "Image");
	let v = g.see(c, "Image");
	near(g.at(&v, 60, 50), g.at(&src, 60, 50), 1e-6);
	near(g.at(&v, 30, 50), [0.0; 4], 1e-6);
	near(g.at(&v, 60, 90), [0.0; 4], 1e-6);
	// onto its own corners it stays where it is
	let p = g.on_render("corner_pin", json!({}), json!({}), "Image");
	let v = g.see(p, "Image");
	assert!(apart(&v, &src) < 2e-3, "{}", apart(&v, &src));
	// the left half
	g.put(p, "Upper Right", json!([0.5, 1.0, 0.0]));
	g.put(p, "Lower Right", json!([0.5, 0.0, 0.0]));
	let (v, m) = (g.see(p, "Image"), g.see(p, "Plane"));
	near(g.at(&v, 48, 54), g.at(&src, 96, 54), 0.012);
	assert!(g.at(&m, 40, 50)[0] > 0.99 && g.at(&m, 120, 50)[0] < 0.01);
	// a trapezoid: straight lines stay straight, by the projection worked out here
	g.put(p, "Upper Left", json!([0.25, 1.0, 0.0]));
	g.put(p, "Upper Right", json!([0.75, 1.0, 0.0]));
	g.put(p, "Lower Left", json!([0.0, 0.0, 0.0]));
	g.put(p, "Lower Right", json!([1.0, 0.0, 0.0]));
	let v = g.see(p, "Image");
	// the middle of the picture lies where the diagonals cross: at a third of the way down from... 2/3 of the height
	let y = (1.0f32 - 2.0 / 3.0) * 108.0;
	near(g.at(&v, 95, y as u32), g.at(&src, 95, 53), 0.02);
}
#[test]
fn pushed_and_looked_up() {
	let Some(mut g) = G::new(96, 96) else { return };
	numbered(&mut g);
	let r = g.layers();
	let src = g.see(r, "Image");
	let d = g.on_render("displace", json!({}), json!({"Displacement": [200.0, -100.0, 0.0]}), "Image");
	let v = g.see(d, "Image");
	near(g.at(&v, 50, 50), g.at(&src, 40, 45), 1e-4);
	g.vectors("UV", |x, y| [x / 96.0, 1.0 - y / 96.0, 1.0, 0.0]);
	let u = g.on_render("map_uv", json!({}), json!({}), "Image");
	g.link(r, "UV", u, "UV");
	let v = g.see(u, "Image");
	near(g.at(&v, 50, 50), g.at(&src, 50, 50), 1e-3);
}
/// Places in the source that the reference shows at pixels of a row through the middle, measured from its pictures.
#[test]
fn lenses_bend_like_others() {
	let Some(mut g) = G::new(480, 270) else { return };
	g.plate("Image", |x, _| [x / 480.0, x / 480.0, x / 480.0, 1.0]);
	let l = g.on_render("lens_distortion", json!({}), json!({}), "Image");
	let r = g.layers();
	let src = g.see(r, "Image");
	assert!(apart(&g.see(l, "Image"), &src) < 2e-3);
	let xs = [280u32, 320, 400, 440, 470];
	for (k, want) in [(0.1, [276.91, 313.87, 391.74, 434.21, 468.55]), (0.3, [271.31, 303.21, 375.22, 420.36, 463.39]), (-0.2, [290.18, 337.32, 418.44, 451.64, 473.55])] {
		g.put(l, "Distortion", json!(k));
		let v = g.see(l, "Image");
		for (x, w) in xs.iter().zip(want) {
			assert!((g.at(&v, *x, 135)[0] * 480.0 - w).abs() < 0.3, "{k} at {x}: {} instead of {w}", g.at(&v, *x, 135)[0] * 480.0);
		}
	}
	// off the middle row
	g.put(l, "Distortion", json!(0.3));
	let v = g.see(l, "Image");
	assert!((g.at(&v, 340, 270 - 1 - 30)[0] * 480.0 - 332.54).abs() < 0.3 && g.at(&v, 340, 2)[3] == 0.0);
	g.put(l, "Distortion", json!(0.0));
	g.put(l, "Dispersion", json!(0.2));
	let v = g.see(l, "Image");
	for (x, w) in [(400u32, [394.96, 393.02, 390.9]), (440, [435.16, 431.17, 427.13]), (470, [466.05, 459.96, 453.77])] {
		let c = g.at(&v, x, 135);
		assert!((0..3).all(|i| (c[i] * 480.0 - w[i]).abs() < 0.5), "{x}: {:?} instead of {w:?}", c.map(|v| v * 480.0));
	}
	// scaled until no edge shows
	g.put(l, "Dispersion", json!(0.0));
	g.put(l, "Distortion", json!(0.3));
	g.set(l, "fit", json!(true));
	assert!(g.see(l, "Image").iter().all(|p| p[3] > 0.99));
}
/// A canvas larger than what the camera sees, as in the viewport: the picture lies in its frame.
#[test]
fn frames_inside_the_canvas() {
	let Some(mut g) = G::new(200, 150) else { return };
	g.rect = Some([40.0, 30.0, 120.0, 90.0]);
	let b = g.node("box_mask", json!({}), json!({"X": 0.5, "Y": 0.5, "Width": 1.0, "Height": 0.75}));
	let v = g.see(b, "Mask");
	assert!(g.at(&v, 45, 35)[0] > 0.99 && g.at(&v, 155, 115)[0] > 0.99);
	assert!(g.at(&v, 35, 35)[0] < 0.01 && g.at(&v, 100, 25)[0] < 0.01);
	// an image fits the frame too
	let id = g.doc.add(r3d_core::Image { name: "Card".into(), width: 4, height: 3, pixels: Pixels4::card(), ..Default::default() });
	let n = g.node("image", json!({"color_space": "linear"}), json!({}));
	g.t.node_mut(n).unwrap().params.insert("image".into(), Value::Ref(id.into()));
	let v = g.see(n, "Image");
	assert!(g.at(&v, 50, 40)[3] > 0.99 && g.at(&v, 30, 40)[3] < 0.01, "{:?}", g.at(&v, 50, 40));
	near(g.at(&v, 42, 32), [1.0, 0.0, 0.0, 1.0], 0.01);
	near(g.at(&v, 157, 117), [0.0, 0.0, 1.0, 1.0], 0.01);
}
struct Pixels4;
impl Pixels4 {
	/// red in the upper left corner, blue in the lower right one
	fn card() -> r3d_core::Pixels {
		let mut v = vec![0.0f32; 48];
		for i in 0..12 {
			v[i * 4 + 3] = 1.0;
		}
		v[0] = 1.0;
		v[11 * 4 + 2] = 1.0;
		r3d_core::Pixels::F32(v.into())
	}
}
