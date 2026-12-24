//! Colours against closed formulas.
use super::*;
use r3d_render::color;

fn one(g: &mut G, c: Px) {
	g.plate("Image", move |_, _| c);
}
fn srgb(v: f32) -> f32 {
	if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}
fn linear(v: f32) -> f32 {
	if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}
#[test]
fn over_and_its_kin() {
	let Some(mut g) = G::new(8, 8) else { return };
	let (b, a) = ([0.3, 0.2, 0.1, 0.6], [0.4, 0.1, 0.2, 0.5]);
	g.plate("Image", move |_, _| b);
	g.plate("Noisy Image", move |_, _| a);
	let r = g.layers();
	let n = g.on_render("alpha_over", json!({}), json!({}), "Background");
	g.link(r, "Noisy Image", n, "Foreground");
	let mix = |k: f32, m: f32| -> Px { std::array::from_fn(|i| a[i] * k + b[i] * m) };
	// Porter and Duff 1984
	near(g.see(n, "Image")[9], mix(1.0, 0.5), 1e-6);
	g.set(n, "type", json!("disjoint"));
	near(g.see(n, "Image")[9], mix(1.0, 0.5 / 0.6), 1e-6);
	g.set(n, "type", json!("conjoint"));
	near(g.see(n, "Image")[9], mix(1.0, 1.0 - 0.5 / 0.6), 1e-6);
	g.set(n, "type", json!("over"));
	g.put(n, "Fac", json!(0.5));
	near(g.see(n, "Image")[9], mix(0.5, 0.75), 1e-6);
	// a mix takes the cover of both, everything else that of the first
	let m = g.on_render("mix", json!({}), json!({"Fac": 0.25}), "A");
	g.link(r, "Noisy Image", m, "B");
	near(g.see(m, "Result")[0], mix(0.25, 0.75), 1e-6);
	g.set(m, "blend", json!("multiply"));
	near(g.see(m, "Result")[0], [0.3 * (0.75 + 0.25 * 0.4), 0.2 * (0.75 + 0.25 * 0.1), 0.1 * (0.75 + 0.25 * 0.2), 0.6], 1e-6);
	let h = g.on_render("hue_saturation", json!({}), json!({"Saturation": 0.0}), "Color");
	near(g.see(h, "Color")[0], [0.3, 0.3, 0.3, 0.6], 1e-6);
	let p = g.on_render("premul_key", json!({"type": "premul_to_straight"}), json!({}), "Image");
	near(g.see(p, "Image")[0], [0.5, 1.0 / 3.0, 1.0 / 6.0, 0.6], 1e-6);
	let s = g.on_render("set_alpha", json!({}), json!({"Alpha": 0.5}), "Image");
	near(g.see(s, "Image")[0], [0.15, 0.1, 0.05, 0.3], 1e-6);
	g.set(s, "mode", json!("replace"));
	near(g.see(s, "Image")[0], [0.3, 0.2, 0.1, 0.5], 1e-6);
}
#[test]
fn nearer_wins() {
	let Some(mut g) = G::new(64, 32) else { return };
	one(&mut g, [1.0, 0.0, 0.0, 1.0]);
	g.plate("Noisy Image", |_, _| [0.0, 0.0, 1.0, 1.0]);
	g.numbers("Depth", |x, _| x);
	let r = g.layers();
	let n = g.on_render("z_combine", json!({}), json!({"Depth B": 32.0}), "A");
	g.link(r, "Noisy Image", n, "B");
	g.link(r, "Depth", n, "Depth A");
	let v = g.see(n, "Image");
	near(g.at(&v, 5, 5), [1.0, 0.0, 0.0, 1.0], 1e-6);
	near(g.at(&v, 60, 5), [0.0, 0.0, 1.0, 1.0], 1e-6);
	let d = g.see(n, "Depth");
	near(g.at(&d, 60, 5), [32.0, 32.0, 32.0, 1.0], 1e-5);
	near(g.at(&d, 5, 5), [5.5, 5.5, 5.5, 1.0], 1e-5);
}
#[test]
fn balance() {
	let Some(mut g) = G::new(8, 8) else { return };
	one(&mut g, [0.18, 0.5, 2.0, 1.0]);
	// ASC CDL: (x * slope + offset) ^ power
	let n = g.on_render("color_balance", json!({"method": "offset_power_slope"}), json!({"Offset": 0.05, "Power": 1.2, "Slope": 0.9, "Slope Color": [1.0, 1.1, 1.0], "Offset Color": [0.0, 0.0, 0.1]}), "Image");
	near(g.see(n, "Image")[0], [(0.18f32 * 0.9 + 0.05).powf(1.2), (0.5f32 * 0.99 + 0.05).powf(1.2), (2.0f32 * 0.9 + 0.15).powf(1.2), 1.0], 1e-5);
	// lift moves black and keeps white, gain the other way round
	g.set(n, "method", json!("lift_gamma_gain"));
	near(g.see(n, "Image")[0], [0.18, 0.5, 2.0, 1.0], 1e-4);
	one(&mut g, [0.0, 1.0, 0.18, 1.0]);
	g.put(n, "Lift", json!(1.2));
	let v = g.see(n, "Image")[0];
	near(v, [linear(0.2), 1.0, linear((srgb(0.18) - 1.0) * 0.8 + 1.0), 1.0], 1e-4);
	g.put(n, "Lift", json!(1.0));
	g.put(n, "Gain", json!(1.5));
	near(g.see(n, "Image")[0], [0.0, linear(1.5), linear(srgb(0.18) * 1.5), 1.0], 1e-3);
	g.put(n, "Gain", json!(1.0));
	g.put(n, "Gamma", json!(2.0));
	near(g.see(n, "Image")[0], [0.0, 1.0, linear(srgb(0.18).sqrt()), 1.0], 1e-4);
	// the white of a lamp of 3200 K becomes white
	let lamp = {
		let p = r3d_render::color::to_xyz(color::Gamut::Rec709.primaries()).inverse();
		// chromaticity of a black body at 3200 K: x .4234, y .3990
		let xyz = glam::DVec3::new(0.4234 / 0.3990, 1.0, (1.0 - 0.4234 - 0.3990) / 0.3990);
		p * xyz
	};
	one(&mut g, [lamp.x as f32, lamp.y as f32, lamp.z as f32, 1.0]);
	g.set(n, "method", json!("white_point"));
	g.put(n, "Input Temperature", json!(3200.0));
	g.put(n, "Input Tint", json!(0.0));
	g.put(n, "Output Temperature", json!(6500.0));
	let v = g.see(n, "Image")[0];
	assert!((v[0] / v[1] - 1.0).abs() < 0.05 && (v[2] / v[1] - 1.0).abs() < 0.08, "{v:?}");
}
#[test]
fn apart_and_together() {
	let Some(mut g) = G::new(32, 32) else { return };
	g.plate("Image", |x, y| [x / 32.0, y / 32.0, ((x + y) * 0.3).sin() * 0.4 + 0.5, 0.25 + x / 64.0]);
	let r = g.layers();
	let src = g.see(r, "Image");
	for m in ["rgb", "hsv", "hsl", "ycc", "yuv"] {
		let a = g.on_render("separate_rgba", json!({"mode": m}), json!({}), "Image");
		let b = g.node("combine_rgba", json!({"mode": m}), json!({}));
		for s in ["Red", "Green", "Blue", "Alpha"] {
			g.link(a, s, b, s);
		}
		let v = g.see(b, "Image");
		assert!(apart(&v, &src) < 2e-4, "{m}: {}", apart(&v, &src));
	}
	one(&mut g, [0.2, 0.6, 0.4, 1.0]);
	let a = g.on_render("separate_rgba", json!({"mode": "hsv"}), json!({}), "Image");
	near(g.see(a, "Red")[0], [5.0 / 12.0, 5.0 / 12.0, 5.0 / 12.0, 1.0], 1e-6);
	near(g.see(a, "Green")[0], [2.0 / 3.0, 2.0 / 3.0, 2.0 / 3.0, 1.0], 1e-6);
}
#[test]
fn spaces_there_and_back() {
	let Some(mut g) = G::new(32, 8) else { return };
	g.plate("Image", |x, y| [x / 24.0 + 0.01, y / 8.0 + 0.01, 0.3, 1.0]);
	let r = g.layers();
	let src = g.see(r, "Image");
	for s in color::SPACES {
		let a = g.on_render("convert_color_space", json!({"from": "linear", "to": s.id}), json!({}), "Image");
		let b = g.node("convert_color_space", json!({"from": s.id, "to": "linear"}), json!({}));
		g.link(a, "Image", b, "Image");
		let v = g.see(a, "Image");
		let p = src[3 * 32 + 20];
		let w = s.numbers(glam::Vec3::new(p[0], p[1], p[2]));
		near(v[3 * 32 + 20], [w.x, w.y, w.z, 1.0], 2e-4 * w.abs().max_element().max(1.0));
		// screens end at one and at their own colours: look only at what they can hold
		let v = g.see(b, "Image");
		let (p, q) = (src[2 * 32 + 9], v[2 * 32 + 9]);
		if (0..3).any(|i| (p[i] - q[i]).abs() > 2e-3) {
			panic!("{}: {p:?} {q:?}", s.id);
		}
	}
}
#[test]
fn tables() {
	let Some(mut g) = G::new(64, 16) else { return };
	g.plate("Image", |x, y| [x / 64.0, y / 16.0, 0.4, 1.0]);
	let r = g.layers();
	let src = g.see(r, "Image");
	let dir = std::env::temp_dir().join(format!("r3d-comp-lut-{}", std::process::id()));
	std::fs::create_dir_all(&dir).unwrap();
	g.root = Some(dir.clone());
	// a table that turns the numbers of the screen round: 1 - x
	let mut t = String::from("LUT_3D_SIZE 9\n");
	for i in 0..729 {
		t += &format!("{} {} {}\n", 1.0 - (i % 9) as f32 / 8.0, 1.0 - (i / 9 % 9) as f32 / 8.0, 1.0 - (i / 81) as f32 / 8.0);
	}
	std::fs::write(dir.join("a.cube"), t).unwrap();
	std::fs::write(dir.join("b.cube"), "LUT_1D_SIZE 3\n0 0 0\n0.25 0.5 0.5\n1 1 1\n").unwrap();
	let n = g.on_render("lut", json!({"file": "//a.cube"}), json!({}), "Image");
	let v = g.see(n, "Image");
	for i in [70usize, 300, 900] {
		near(v[i], [linear(1.0 - srgb(src[i][0])), linear(1.0 - srgb(src[i][1])), linear(1.0 - srgb(src[i][2])), 1.0], 2e-3);
	}
	g.put(n, "Fac", json!(0.5));
	let h = g.see(n, "Image");
	near(h[300], std::array::from_fn(|i| (v[300][i] + src[300][i]) * 0.5), 1e-3);
	let n = g.on_render("lut", json!({"file": "//b.cube", "from": "linear", "to": "linear"}), json!({}), "Image");
	let v = g.see(n, "Image");
	let bend = |x: f32| if x < 0.5 { x * 0.5 } else { 0.25 + (x - 0.5) * 1.5 };
	near(v[45], [bend(src[45][0]), src[45][1], src[45][2], 1.0], 1e-3);
	let _ = std::fs::remove_dir_all(dir);
}
#[test]
fn views_inside_the_graph() {
	let Some(mut g) = G::new(64, 8) else { return };
	g.plate("Image", |x, y| [(x / 8.0 - 5.0).exp2(), (y / 2.0 - 3.0).exp2(), 0.18, 1.0]);
	let r = g.layers();
	let src = g.see(r, "Image");
	let mut views = 0;
	let d = r3d_core::defs::def(r3d_core::defs::DefKind::Node, "view_transform").unwrap();
	for (v, _) in &d.prop("view").unwrap().options {
		let n = g.on_render("view_transform", json!({"view": v}), json!({}), "Image");
		let p = g.see(n, "Image");
		let mut grade = r3d_core::Grade { grain: 0.0, ..Default::default() };
		r3d_core::reflect::Reflect::assign(&mut grade.view, &Value::Str(v.clone())).unwrap();
		(grade.vignette, grade.tone, grade.dither) = (0.0, 0.0, false);
		let light: Vec<f32> = src.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
		let w = r3d_render::film::develop(&light, 64, 8, &grade, 1).rgb;
		for i in [100usize, 200, 300, 450] {
			near(p[i], [w[i * 3], w[i * 3 + 1], w[i * 3 + 2], 1.0], 0.012);
		}
		views += 1;
	}
	assert!(views >= 7, "{views}");
}
#[test]
fn numbers_of_the_whole_picture() {
	let Some(mut g) = G::new(101, 67) else { return };
	g.numbers("Depth", |x, y| x + 3.0 * y);
	g.plate("Image", |x, _| if x < 50.5 { [0.1, 0.2, 0.3, 1.0] } else { [0.5, 0.6, 0.7, 1.0] });
	let r = g.layers();
	let n = g.node("normalize", json!({}), json!({}));
	g.link(r, "Depth", n, "Value");
	let v = g.see(n, "Value");
	near(g.at(&v, 0, 0), [0.0, 0.0, 0.0, 1.0], 1e-6);
	near(g.at(&v, 100, 66), [1.0; 4], 1e-6);
	near(g.at(&v, 50, 33), [0.5, 0.5, 0.5, 1.0], 1e-5);
	let l = g.on_render("levels", json!({"channel": "red"}), json!({}), "Image");
	let k = 50.0 / 101.0;
	let m = 0.1 * k + 0.5 * (1.0 - k);
	near(g.see(l, "Mean")[0], [m, m, m, 1.0], 1e-5);
	let d = (k * (0.1f32 - m).powi(2) + (1.0 - k) * (0.5f32 - m).powi(2)).sqrt();
	near(g.see(l, "Standard Deviation")[0], [d, d, d, 1.0], 1e-4);
	// Reinhard 2002: L = key / mean * l, L / (1 + L)
	one(&mut g, [0.4, 0.4, 0.4, 1.0]);
	let t = g.on_render("tonemap", json!({"type": "photographic"}), json!({"Key": 0.36}), "Image");
	let w = 0.36 / 1.36;
	near(g.see(t, "Image")[0], [w, w, w, 1.0], 2e-3);
}
#[test]
fn curves_by_hue() {
	let Some(mut g) = G::new(8, 8) else { return };
	one(&mut g, [0.8, 0.2, 0.2, 1.0]);
	let n = g.on_render("hue_correct", json!({}), json!({}), "Image");
	near(g.see(n, "Image")[0], [0.8, 0.2, 0.2, 1.0], 2e-3);
	g.set(n, "saturation", json!([[0.0, 0.0], [0.2, 0.5], [0.8, 0.5], [1.0, 0.0]]));
	near(g.see(n, "Image")[0], [0.8, 0.8, 0.8, 1.0], 2e-3);
	one(&mut g, [0.2, 0.8, 0.8, 1.0]);
	near(g.see(n, "Image")[0], [0.2, 0.8, 0.8, 1.0], 5e-3);
	// the curve goes on round red: a little before it as much as a little after it
	g.set(n, "saturation", json!([[0.0, 0.5, 2], [0.15, 0.9, 2], [0.5, 0.5, 2], [0.85, 0.9, 2]]));
	let mut on = |c: [f32; 4]| {
		one(&mut g, c);
		let v = g.see(n, "Image")[0];
		v.iter().take(3).cloned().fold(1.0, f32::min)
	};
	let (a, b) = (on([0.8, 0.45, 0.4, 1.0]), on([0.8, 0.4, 0.45, 1.0]));
	assert!((a - b).abs() < 2e-3 && a < 0.395, "{a} {b}");
}
