//! Masks and keys.
use super::*;

#[test]
fn masks_grow_by_what_was_asked() {
	let Some(mut g) = G::new(192, 192) else { return };
	// ten units of the user are one pixel
	g.numbers("Depth", |x, y| ((40.0 - (x - 96.0).hypot(y - 96.0)) + 0.5).clamp(0.0, 1.0));
	let r = g.layers();
	let n = g.node("dilate_erode", json!({}), json!({}));
	g.link(r, "Depth", n, "Mask");
	let area = |v: &[Px]| (total(v)[0] / std::f64::consts::PI).sqrt();
	for d in [100.0f64, -100.0, 250.0, -305.0] {
		g.put(n, "Size", json!(d));
		for t in ["distance", "feather"] {
			g.set(n, "type", json!(t));
			let v = area(&g.see(n, "Mask"));
			// a soft edge reaches as far as was asked, falls like the square of the curve, and starts with the first pixel outside
			let want = 40.0 + if t == "distance" { d / 10.0 } else { d / 10.0 * 0.371 - 0.5 * d.signum() };
			assert!((v - want).abs() < if t == "distance" { 0.35 } else { 0.8 }, "{t} {d}: {v} for {want}");
		}
	}
	g.set(n, "type", json!("step"));
	g.put(n, "Size", json!(70.0));
	g.numbers("Depth", |x, y| ((x - 96.5).abs() < 0.1 && (y - 96.5).abs() < 0.1) as u32 as f32);
	let v = g.see(n, "Mask");
	assert_eq!(total(&v)[0], 225.0);
	assert!(g.at(&v, 103, 89)[0] == 1.0 && g.at(&v, 104, 96)[0] == 0.0);
	g.numbers("Depth", |x, y| ((x - 96.5).abs() < 20.1 && (y - 96.5).abs() < 20.1) as u32 as f32);
	g.put(n, "Size", json!(-130.0));
	assert_eq!(total(&g.see(n, "Mask"))[0], 15.0 * 15.0);
}
#[test]
fn between_two_edges() {
	let Some(mut g) = G::new(192, 64) else { return };
	g.numbers("Depth", |x, _| (x < 50.0) as u32 as f32);
	g.numbers("Mist", |x, _| (x < 130.0) as u32 as f32);
	let r = g.layers();
	let n = g.node("double_edge_mask", json!({}), json!({}));
	g.link(r, "Depth", n, "Inner Mask");
	g.link(r, "Mist", n, "Outer Mask");
	let v = g.see(n, "Mask");
	assert!(g.at(&v, 20, 30)[0] > 0.99 && g.at(&v, 150, 30)[0] < 0.01);
	near(g.at(&v, 89, 30), [0.5, 0.5, 0.5, 1.0], 0.02);
	near(g.at(&v, 70, 30), [0.75, 0.75, 0.75, 1.0], 0.02);
}
#[test]
fn holes_are_filled() {
	let Some(mut g) = G::new(128, 128) else { return };
	let hole = |x: f32, y: f32| (x - 64.0).hypot(y - 64.0) < 20.0;
	g.plate("Image", move |x, y| if hole(x, y) { [0.0; 4] } else { [x / 128.0, 0.5, 0.2, 1.0] });
	let n = g.on_render("inpaint", json!({}), json!({"Size": 900.0}), "Image");
	let v = g.see(n, "Image");
	for (x, y) in [(64, 64), (50, 60), (75, 70)] {
		near(g.at(&v, x, y), [x as f32 / 128.0, 0.5, 0.2, 1.0], 0.07);
	}
	near(g.at(&v, 10, 10), [10.5 / 128.0, 0.5, 0.2, 1.0], 1e-5);
	g.put(n, "Size", json!(75.0));
	let v = g.see(n, "Image");
	near(g.at(&v, 64, 64), [0.0; 4], 1e-3);
	assert!(g.at(&v, 64, 47)[3] > 0.9);
}
/// Green behind, skin and grey in front, a soft edge between.
fn screen(x: f32, _: f32) -> Px {
	let (key, front) = ([0.06, 0.62, 0.12], if x < 32.0 { [0.7, 0.45, 0.35] } else { [0.4, 0.4, 0.4] });
	let a = ((x - 8.0) / 4.0).clamp(0.0, 1.0) * ((56.0 - x) / 4.0).clamp(0.0, 1.0);
	let c: [f32; 3] = std::array::from_fn(|i| front[i] * a + key[i] * (1.0 - a));
	[c[0], c[1], c[2], 1.0]
}
#[test]
fn keys_cut_the_screen() {
	let Some(mut g) = G::new(64, 32) else { return };
	g.plate("Image", screen);
	g.plate("Noisy Image", |_, _| [0.06, 0.62, 0.12, 1.0]);
	let k = json!([0.06, 0.62, 0.12]);
	let r = g.layers();
	for (kind, params, inputs) in [
		("chroma_matte", json!({}), json!({"Key Color": k})),
		("color_matte", json!({}), json!({"Key Color": k})),
		("distance_matte", json!({}), json!({"Key Color": k})),
		("distance_matte", json!({"space": "ycc"}), json!({"Key Color": k})),
		("diff_matte", json!({}), json!({})),
		("channel_matte", json!({}), json!({"Low": 0.5, "High": 0.9})),
		("keying", json!({}), json!({"Key Color": k})),
	] {
		let first = if kind == "diff_matte" { "Image 1" } else { "Image" };
		let n = g.on_render(kind, params, inputs, first);
		if kind == "diff_matte" {
			g.link(r, "Noisy Image", n, "Image 2");
		}
		let (m, i) = (g.see(n, "Matte"), g.see(n, "Image"));
		for x in [2, 61] {
			assert!(g.at(&m, x, 10)[0] < 0.02 && g.at(&i, x, 10)[3] < 0.02, "{kind} {x}: {:?}", g.at(&m, x, 10));
		}
		for x in [20, 40] {
			assert!(g.at(&m, x, 10)[0] > 0.95, "{kind} {x}: {:?}", g.at(&m, x, 10));
			near(g.at(&i, x, 10), screen(x as f32 + 0.5, 0.0), 0.06);
		}
	}
	// the whole key also finds soft edges and takes the green off them
	let n = g.t.by_kind("keying").unwrap().id;
	let (m, i) = (g.see(n, "Matte"), g.see(n, "Image"));
	near(g.at(&m, 9, 5), [0.375, 0.375, 0.375, 1.0], 0.12);
	let p = g.at(&i, 9, 5);
	assert!(p[1] <= p[0].max(p[2]) + 0.02, "{p:?}");
	let l = g.on_render("luma_matte", json!({}), json!({"Low": 0.2, "High": 0.6}), "Image");
	g.plate("Image", |x, _| [x / 64.0, x / 64.0, x / 64.0, 1.0]);
	let m = g.see(l, "Matte");
	near(g.at(&m, 25, 5), [0.4960937; 4].map(|v| v), 0.6);
	assert!((g.at(&m, 25, 5)[0] - (25.5 / 64.0 - 0.2) / 0.4).abs() < 1e-5);
	let s = g.on_render("color_spill", json!({}), json!({}), "Image");
	g.plate("Image", |_, _| [0.2, 0.9, 0.4, 1.0]);
	near(g.see(s, "Image")[0], [0.2, 0.3, 0.4, 1.0], 1e-6);
}
#[test]
fn things_by_name() {
	let Some(mut g) = G::new(32, 16) else { return };
	g.plate("Image", |_, _| [1.0, 1.0, 1.0, 1.0]);
	let id = |n: &str| f32::from_bits(r3d_render::passes::hash(n));
	let (cube, ball) = (id("Cube"), id("Ball"));
	g.vectors("CryptoObject00", move |x, _| if x < 16.0 { [cube, 0.75, ball, 0.25] } else { [ball, 1.0, 0.0, 0.0] });
	let n = g.on_render("cryptomatte", json!({"names": "Cube"}), json!({}), "Image");
	let v = g.see(n, "Matte");
	near(g.at(&v, 3, 3), [0.75, 0.75, 0.75, 1.0], 1e-6);
	near(g.at(&v, 20, 3), [0.0, 0.0, 0.0, 1.0], 1e-6);
	near(g.see(n, "Image")[3], [0.75; 4], 1e-6);
	g.set(n, "names", json!("Cube, Ball"));
	let v = g.see(n, "Matte");
	near(g.at(&v, 3, 3), [1.0; 4], 1e-6);
	near(g.at(&v, 20, 3), [1.0; 4], 1e-6);
}
#[test]
fn shapes() {
	let Some(mut g) = G::new(192, 108) else { return };
	let b = g.node("box_mask", json!({}), json!({"Width": 0.5, "Height": 0.25, "X": 0.5, "Y": 0.5}));
	let v = total(&g.see(b, "Mask"))[0];
	assert!((v - 96.0 * 48.0).abs() < 60.0, "{v}");
	let e = g.node("ellipse_mask", json!({}), json!({"Width": 0.5, "Height": 0.25, "X": 0.5, "Y": 0.5}));
	let v = total(&g.see(e, "Mask"))[0];
	assert!((v - std::f64::consts::PI * 48.0 * 24.0).abs() < 60.0, "{v}");
	let m = g.node("mask", json!({"shapes": [[[0.25, 0.25], [0.75, 0.25], [0.5, 0.75]]]}), json!({}));
	let v = g.see(m, "Mask");
	let t = total(&v)[0];
	assert!((t - 96.0 * 54.0 / 2.0).abs() < 40.0, "{t}");
	assert!(g.at(&v, 96, 60)[0] > 0.99 && g.at(&v, 60, 40)[0] < 0.01);
	// soft edges are as wide as was asked and leave the area alone
	g.put(b, "Softness", json!(100.0));
	let v = total(&g.see(b, "Mask"))[0];
	assert!((v - 96.0 * 48.0).abs() < 200.0, "{v}");
	// as wide as the frame between the middles of its outermost pixels, which lie on the edge and so are out
	let e = g.node("ellipse_mask", json!({"crisp": true}), json!({"Width": 1.0, "Height": 0.4, "X": 0.5, "Y": 0.5}));
	let v = g.see(e, "Mask");
	assert!(v.iter().all(|p| p[0] == 0.0 || p[0] == 1.0));
	let row = |y: u32| (0..192).filter(|x| g.at(&v, *x, y)[0] == 1.0).collect::<Vec<_>>();
	assert_eq!((row(53).first(), row(53).last(), row(53).len()), (Some(&1), Some(&190), 190));
}
