//! Filters against formulas, and against sums over all pixels written out.
use super::*;

/// The error function (Abramowitz and Stegun 7.1.26 would do; this is the series with more digits).
fn erf(x: f64) -> f64 {
	if x.abs() > 4.0 {
		return x.signum();
	}
	let (mut t, mut s, mut n) = (x, x, 0.0);
	while t.abs() > 1e-15 {
		n += 1.0;
		t *= -x * x / n;
		s += t / (2.0 * n + 1.0);
	}
	s * 2.0 / std::f64::consts::PI.sqrt()
}
/// Blur of a step is the error function, at every width, whichever way it is worked out.
#[test]
fn gauss_of_an_edge() {
	let Some(mut g) = G::new(1920, 16) else { return };
	g.plate("Image", |x, _| if x < 960.0 { [0.0, 0.0, 0.0, 1.0] } else { [1.0, 2.0, 0.5, 1.0] });
	for kind in ["gauss", "fast_gauss"] {
		let b = g.on_render("blur", json!({"type": kind, "edges": "extend"}), json!({}), "Image");
		for size in [1.5, 4.0, 12.0, 47.0, 160.0, 600.0] {
			g.put(b, "X", json!(size));
			g.put(b, "Y", json!(size));
			let v = g.see(b, "Image");
			// the size is where the filter ends: three deviations
			let s = size / 3.0;
			let mut worst = 0.0f64;
			for x in 0..1920u32 {
				let want = 0.5 + 0.5 * erf((x as f64 + 0.5 - 960.0) / (s * std::f64::consts::SQRT_2));
				worst = worst.max((g.at(&v, x, 8)[0] as f64 - want).abs());
			}
			// a pixel is not a point: narrow filters differ from the formula by their steps
			let limit = if s < 0.7 { 0.12 } else if s < 3.0 { 0.03 } else { 0.012 };
			assert!(worst < limit, "{kind} {size}: {worst}");
			near(g.at(&v, 1919, 3), [1.0, 2.0, 0.5, 1.0], 2e-3);
		}
	}
}
/// No filter makes light or loses it.
#[test]
fn blurs_keep_the_light() {
	let Some(mut g) = G::new(200, 200) else { return };
	g.plate("Image", |x, y| if (x - 100.0).abs() < 3.0 && (y - 90.0).abs() < 2.0 { [4.0, 2.0, 1.0, 1.0] } else { [0.0; 4] });
	g.plate("Bokeh", |x, y| if (x - 100.0).hypot(y - 100.0) < 90.0 { [1.0, 0.8, 0.6, 1.0] } else { [0.0; 4] });
	let r = g.layers();
	let was = total(&g.see(r, "Image"));
	let check = |g: &mut G, n: u32, what: &str| {
		let v = total(&g.see(n, "Image"));
		for i in 0..4 {
			assert!((v[i] - was[i]).abs() < 0.004 * was[i], "{what}: {v:?} was {was:?}");
		}
	};
	for t in ["gauss", "flat", "tent", "quad", "cubic", "catrom", "mitch", "fast_gauss", "disc"] {
		for size in [30.0, 200.0, 400.0] {
			let b = g.on_render("blur", json!({"type": t, "edges": "transparent"}), json!({"X": size, "Y": size * 0.7}), "Image");
			check(&mut g, b, &format!("{t} {size}"));
		}
	}
	let s = g.node("bokeh_image", json!({}), json!({"Flaps": 5}));
	for size in [40.0, 330.0] {
		let b = g.on_render("bokeh_blur", json!({"edges": "transparent"}), json!({"Radius": size}), "Image");
		check(&mut g, b, "bokeh");
		g.link(s, "Image", b, "Bokeh");
		let v = total(&g.see(b, "Image"));
		assert!((v[3] - was[3]).abs() < 0.01 * was[3], "{v:?}");
	}
}
/// Wide filters are worked out on a smaller picture; the last pixels go on beyond the edge all the same, not the mean of
/// those beside them.
#[test]
fn wide_blurs_at_the_edge() {
	let Some(mut g) = G::new(301, 24) else { return };
	let line = |x: i32| match x.clamp(0, 300) { 0 => 1.0f32, 300 => 0.6, x if (140..150).contains(&x) => 0.5, _ => 0.1 };
	g.plate("Image", |x, _| [line(x as i32), 0.0, 0.0, 1.0]);
	for (t, r) in [("gauss", 40.0f32), ("gauss", 90.0), ("gauss", 200.0), ("fast_gauss", 60.0), ("fast_gauss", 180.0), ("flat", 140.0)] {
		let b = g.on_render("blur", json!({"type": t, "edges": "extend", "relative": false}), json!({"X": r, "Y": 0.0}), "Image");
		let v = g.see(b, "Image");
		for x in [0, 1, 7, 40, 150, 296, 300] {
			let (mut s, mut all) = (0.0, 0.0);
			for i in -800..=800i32 {
				let k = i as f32 / r;
				let w = match t { "flat" => (k.abs() <= 1.0) as i32 as f32, "gauss" if k.abs() > 1.0 => 0.0, _ => (-4.5 * k * k).exp() };
				(s, all) = (s + line(x + i) * w, all + w);
			}
			let got = g.at(&v, x as u32, 12)[0];
			assert!((got - s / all).abs() < 0.004, "{t} {r} at {x}: {got} for {}", s / all);
		}
	}
}
/// A wide filter goes through the Fourier transform: compare with every pixel added up.
#[test]
fn folding_is_the_sum() {
	let Some(mut g) = G::new(150, 110) else { return };
	g.plate("Image", scenery(150.0, 110.0));
	let r = g.layers();
	let src = g.see(r, "Image");
	let s = g.node("bokeh_image", json!({}), json!({"Flaps": 5, "Angle": 0.4, "Catadioptric Size": 0.3}));
	let b = g.on_render("bokeh_blur", json!({"edges": "extend"}), json!({}), "Image");
	g.link(s, "Image", b, "Bokeh");
	for size in [60.0, 380.0] {
		g.put(b, "Radius", json!(size));
		// what a single light becomes is the filter itself
		g.plate("Image", |x, y| if (x - 75.5).abs() < 0.1 && (y - 55.5).abs() < 0.1 { [1.0; 4] } else { [0.0; 4] });
		let k = g.see(b, "Image");
		g.plate("Image", scenery(150.0, 110.0));
		let v = g.see(b, "Image");
		for (x, y) in [(70, 50), (10, 10), (140, 100), (75, 109)] {
			let mut want = [0.0f64; 4];
			for j in -54i32..55 {
				for i in -74i32..75 {
					let w = k[((55 + j) * 150 + 75 + i) as usize];
					let p = src[((y - j).clamp(0, 109) * 150 + (x - i).clamp(0, 149)) as usize];
					for c in 0..4 {
						want[c] += w[c] as f64 * p[c] as f64;
					}
				}
			}
			near(g.at(&v, x as u32, y as u32), want.map(|v| v as f32), 2e-3);
		}
	}
}
#[test]
fn same_size_everywhere_or_by_a_picture() {
	let Some(mut g) = G::new(240, 135) else { return };
	g.plate("Image", scenery(240.0, 135.0));
	g.numbers("Depth", |_, _| 90.0);
	let r = g.layers();
	for t in ["gauss", "disc"] {
		let b = g.on_render("blur", json!({"type": t}), json!({"X": 90.0, "Y": 90.0}), "Image");
		let one = g.see(b, "Image");
		g.link(r, "Depth", b, "X");
		g.link(r, "Depth", b, "Y");
		let many = g.see(b, "Image");
		let d: f64 = one.iter().zip(&many).map(|(a, b)| (0..3).map(|i| (a[i] - b[i]).powi(2) as f64).sum::<f64>()).sum::<f64>() / one.len() as f64;
		assert!(d.sqrt() < 0.05, "{t}: {}", d.sqrt());
	}
}
#[test]
fn bilateral_keeps_edges() {
	let Some(mut g) = G::new(120, 60) else { return };
	// two halves with a little noise
	g.plate("Image", |x, y| {
		let n = ((x * 12.9898 + y * 78.233).sin() * 43758.547).fract() * 0.05;
		let v = if x < 60.0 { 0.2 } else { 0.8 } + n;
		[v, v, v, 1.0]
	});
	let b = g.on_render("bilateral_blur", json!({}), json!({"Size": 80.0, "Threshold": 0.2}), "Image");
	let r = g.layers();
	g.link(r, "Image", b, "Determinator");
	let v = g.see(b, "Image");
	let row: Vec<f32> = (0..120).map(|x| g.at(&v, x, 30)[0]).collect();
	assert!((row[59] - row[58]).abs() < 0.02 && row[60] - row[59] > 0.55, "{:?}", &row[56..64]);
	let rough = |r: &[f32]| r.windows(2).map(|w| (w[1] - w[0]).abs()).sum::<f32>();
	assert!(rough(&row[10..50]) < 0.25, "{}", rough(&row[10..50]));
}
#[test]
fn defocus_by_depth() {
	let Some(mut g) = G::new(320, 180) else { return };
	// fine stripes: near ones in focus, far ones not
	g.plate("Image", |x, _| if (x / 4.0).floor() % 2.0 < 1.0 { [1.0, 1.0, 1.0, 1.0] } else { [0.0, 0.0, 0.0, 1.0] });
	g.numbers("Depth", |_, y| if y < 90.0 { 40.0 } else { 4.0 });
	let cam = g.doc.active_scene().camera;
	let c = g.doc.objects.get(cam).unwrap().data_id::<r3d_core::Camera>().unwrap();
	let c = g.doc.cameras.get_mut(c).unwrap();
	(c.dof.enabled, c.dof.distance, c.dof.fstop) = (true, 4.0, 0.4);
	let b = g.on_render("defocus", json!({}), json!({}), "Image");
	let r = g.layers();
	g.link(r, "Depth", b, "Depth");
	let v = g.see(b, "Image");
	let swing = |y: u32| {
		let l: Vec<f32> = (100..220).map(|x| g.at(&v, x, y)[0]).collect();
		l.iter().copied().fold(0.0, f32::max) - l.iter().copied().fold(1.0, f32::min)
	};
	assert!(swing(150) > 0.95, "in focus: {}", swing(150));
	assert!(swing(30) < 0.5, "far away: {}", swing(30));
	let m: f32 = (100..220).map(|x| g.at(&v, x, 30)[0]).sum::<f32>() / 120.0;
	assert!((m - 0.5).abs() < 0.02, "{m}");
}
#[test]
fn moving_things_smear() {
	let Some(mut g) = G::new(200, 100) else { return };
	let ball = |x: f32, y: f32| (x - 100.0).abs() < 10.0 && (y - 50.0).abs() < 10.0;
	g.plate("Image", move |x, y| if ball(x, y) { [1.0, 1.0, 1.0, 1.0] } else { [0.0, 0.0, 0.0, 1.0] });
	g.vectors("Vector", move |x, y| if ball(x, y) { [-40.0, 0.0, -40.0, 0.0] } else { [0.0; 4] });
	g.numbers("Depth", move |x, y| if ball(x, y) { 1.0 } else { 10.0 });
	let r = g.layers();
	let b = g.on_render("vector_blur", json!({}), json!({"Shutter": 0.5}), "Image");
	g.link(r, "Vector", b, "Speed");
	g.link(r, "Depth", b, "Depth");
	let v = g.see(b, "Image");
	// 20 pixels long: 10 to each side; the box of 20 becomes a trapezoid from 80 to 120
	assert!(g.at(&v, 83, 50)[0] > 0.02 && g.at(&v, 117, 50)[0] > 0.02, "{} {}", g.at(&v, 83, 50)[0], g.at(&v, 117, 50)[0]);
	assert!(g.at(&v, 70, 50)[0] < 0.01 && g.at(&v, 100, 35)[0] < 0.01);
	assert!((g.at(&v, 100, 50)[0] - 1.0).abs() < 0.1);
	assert!((g.at(&v, 90, 50)[0] - 0.5).abs() < 0.2, "{}", g.at(&v, 90, 50)[0]);
}
#[test]
fn glare_starts_at_the_threshold() {
	let Some(mut g) = G::new(256, 144) else { return };
	for t in ["bloom", "fog_glow", "streaks", "simple_star", "ghosts", "sun_beams"] {
		g.plate("Image", |_, _| [0.7, 0.7, 0.7, 1.0]);
		let n = g.on_render("glare", json!({"type": t}), json!({"Smoothness": 0.0}), "Image");
		let v = g.see(n, "Image");
		assert!(v.iter().all(|p| (p[0] - 0.7).abs() < 1e-3), "{t}: nothing is bright enough");
		g.plate("Image", |x, y| if (x - 70.0).hypot(y - 60.0) < 3.0 { [40.0, 30.0, 20.0, 1.0] } else { [0.1, 0.1, 0.1, 1.0] });
		let (v, h) = (g.see(n, "Image"), g.see(n, "Highlights"));
		let more = total(&v)[0] - 256.0 * 144.0 * 0.1;
		assert!(more > 100.0, "{t}: {more}");
		near(g.at(&h, 70, 60), [39.0, 29.0, 19.0, 1.0], 1.6);
		near(g.at(&h, 200, 100), [0.0; 4], 1.0);
		g.put(n, "Strength", json!(0.0));
		let src = g.layers();
		let s = g.see(src, "Image");
		assert!(apart(&g.see(n, "Image"), &s) < 1e-3, "{t}");
	}
}
/// The light of a bloom fades evenly to all sides.
#[test]
fn bloom_is_round() {
	let Some(mut g) = G::new(257, 257) else { return };
	g.plate("Image", |x, y| if (x - 128.5).abs() < 0.6 && (y - 128.5).abs() < 0.6 { [900.0, 900.0, 900.0, 1.0] } else { [0.0, 0.0, 0.0, 1.0] });
	for t in ["bloom", "fog_glow"] {
		let n = g.on_render("glare", json!({"type": t}), json!({}), "Image");
		let v = g.see(n, "Glare");
		let mut last = f32::MAX;
		for r in [4u32, 10, 20, 40, 58] {
			let d = (r as f32 * std::f32::consts::FRAC_1_SQRT_2).round() as u32;
			let l = [g.at(&v, 128 + r, 128)[0], g.at(&v, 128 - r, 128)[0], g.at(&v, 128, 128 + r)[0], g.at(&v, 128, 128 - r)[0], g.at(&v, 128 + d, 128 + d)[0], g.at(&v, 128 - d, 128 + d)[0]];
			let (a, b) = (l.iter().copied().fold(0.0, f32::max), l.iter().copied().fold(f32::MAX, f32::min));
			assert!(a < b * 1.35 + 1e-4, "{t} {r}: {l:?}");
			assert!(a < last, "{t} {r}: {l:?} after {last}");
			last = b;
		}
		assert!(last > 0.0);
	}
}
#[test]
fn kuwahara_leaves_flats_and_edges() {
	let Some(mut g) = G::new(100, 60) else { return };
	g.plate("Image", |x, _| if x < 50.0 { [0.2, 0.3, 0.4, 1.0] } else { [0.9, 0.1, 0.6, 1.0] });
	for t in ["classic", "anisotropic"] {
		let n = g.on_render("kuwahara", json!({"type": t}), json!({"Size": 90.0}), "Image");
		let v = g.see(n, "Image");
		near(g.at(&v, 46, 30), [0.2, 0.3, 0.4, 1.0], 0.03);
		near(g.at(&v, 53, 30), [0.9, 0.1, 0.6, 1.0], 0.03);
	}
}
#[test]
fn single_pixels_go() {
	let Some(mut g) = G::new(64, 64) else { return };
	let dot = |x: f32, y: f32| (x as i32) % 16 == 8 && (y as i32) % 16 == 8;
	g.plate("Image", move |x, y| if dot(x, y) { [5.0, 5.0, 5.0, 1.0] } else { [0.3, 0.3, 0.3, 1.0] });
	let n = g.on_render("despeckle", json!({}), json!({}), "Image");
	assert!(g.see(n, "Image").iter().all(|p| (p[0] - 0.3).abs() < 1e-3));
}

/// The noise of samples goes, the picture under it stays. Where the library is not installed the node says so.
#[test]
fn noise_goes() {
	let Some(mut g) = G::new(192, 128) else { return };
	let clean = |x: f32, y: f32| -> Px { [0.2 + 0.5 * x / 192.0, if (x / 48.0) as i32 % 2 == 0 { 0.6 } else { 0.15 }, 0.3 + 0.2 * (y * 0.05).sin(), 1.0] };
	let noise = |x: f32, y: f32, k: f32| ((x * 12.9898 + y * 78.233 + k * 37.7).sin() * 43758.547).rem_euclid(1.0) * 2.0;
	g.plate("Image", move |x, y| {
		let c = clean(x, y);
		[c[0] * noise(x, y, 0.0), c[1] * noise(x, y, 1.0), c[2] * noise(x, y, 2.0), 1.0]
	});
	let off = |v: &[Px]| -> f32 { v.iter().enumerate().map(|(i, p)| { let c = clean((i % 192) as f32 + 0.5, (i / 192) as f32 + 0.5); (0..3).map(|k| (p[k] - c[k]).powi(2)).sum::<f32>() }).sum::<f32>() / v.len() as f32 };
	let r = g.layers();
	let before = off(&g.see(r, "Image"));
	let n = g.on_render("denoise", json!({}), json!({}), "Image");
	match g.try_see(n, "Image") {
		Ok(v) => assert!(off(&v) < before * 0.1, "{before} {}", off(&v)),
		Err(e) => assert!(r3d_render::denoise::Denoiser::new().is_err(), "{e:#}"),
	}
}
