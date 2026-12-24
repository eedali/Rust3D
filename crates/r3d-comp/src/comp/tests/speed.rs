//! How long a graph takes at the size of a film. Run by hand: `cargo test --profile fast -p r3d-comp speed -- --ignored --nocapture`
use super::*;
use std::time::Instant;

/// Ten nodes with a large blur and a glare, at 1920 by 1080.
fn ten(g: &mut G) -> (u32, u32) {
	g.plate("Image", scenery(1920.0, 1080.0));
	let first = g.on_render("exposure", json!({}), json!({"Exposure": 0.2}), "Image");
	let mut at = (first, "Image");
	for (kind, set, ins, socket, out) in [
		("color_balance", json!({}), json!({"Gain Color": [1.05, 1.0, 0.95]}), "Image", "Image"),
		("rgb_curves", json!({}), json!({}), "Color", "Color"),
		("glare", json!({"type": "bloom"}), json!({"Size": 0.7}), "Image", "Image"),
		("hue_saturation", json!({}), json!({"Saturation": 1.1}), "Color", "Color"),
		("lens_distortion", json!({}), json!({"Distortion": 0.02, "Dispersion": 0.02}), "Image", "Image"),
		("vignette", json!({}), json!({}), "Image", "Image"),
		("film_grain", json!({}), json!({}), "Image", "Image"),
	] {
		let n = g.node(kind, set, ins);
		g.link(at.0, at.1, n, socket);
		at = (n, out);
	}
	let b = g.node("blur", json!({}), json!({"X": 200.0, "Y": 200.0}));
	g.link(first, "Image", b, "Image");
	let m = g.node("mix", json!({"blend": "screen"}), json!({"Fac": 0.2}));
	g.link(at.0, at.1, m, "A");
	g.link(b, "Image", m, "B");
	(first, m)
}
#[test]
#[ignore = "a measurement"]
fn speed() {
	let Some(mut g) = G::new(1920, 1080) else { return };
	g.precise = false;
	let (first, last) = ten(&mut g);
	let v = g.node("image_viewer", json!({}), json!({}));
	g.link(last, "Result", v, "Image");
	let gpu = Gpu::shared().unwrap();
	let c = g.comp.take().unwrap();
	let want = Want { viewer: true, ..Default::default() };
	let mut all = Vec::new();
	for (name, node, socket) in [("everything", first, "Exposure"), ("only the end", last, "Fac")] {
		let mut l: Vec<(f64, usize)> = (0..24)
			.map(|i| {
				g.put(node, socket, json!(0.2 + i as f32 * 0.01));
				gpu.wait(None).unwrap();
				let t = Instant::now();
				let o = c.run(&g.t, &g.inputs(), &want).unwrap();
				assert!(o.notes.is_empty(), "{:?}", o.notes);
				gpu.wait(None).unwrap();
				(t.elapsed().as_secs_f64() * 1e3, o.kernels)
			})
			.collect();
		let kernels = l[20].1;
		let slow = l[0].0;
		l.sort_by(|a, b| a.0.total_cmp(&b.0));
		eprintln!("{name}: {:.2} ms (median {:.2}), {kernels} kernels, first time {slow:.0} ms", l[0].0, l[12].0);
		all.push(l[0].0);
	}
	assert!(all[0] < 10.0 && all[1] < 3.0, "{all:?}");
}
/// What single nodes cost there.
#[test]
#[ignore = "a measurement"]
fn single_nodes() {
	let Some(mut g) = G::new(1920, 1080) else { return };
	g.precise = false;
	g.plate("Image", scenery(1920.0, 1080.0));
	g.numbers("Depth", |x, _| 2.0 + x * 0.01);
	g.vectors("Vector", |x, _| [-x * 0.02, 0.0, x * 0.02, 0.0]);
	let gpu = Gpu::shared().unwrap();
	for (kind, set, ins) in [
		("blur", json!({}), json!({"X": 20.0, "Y": 20.0})),
		("blur", json!({}), json!({"X": 300.0, "Y": 300.0})),
		("blur", json!({"type": "disc"}), json!({"X": 60.0, "Y": 60.0})),
		("bokeh_blur", json!({}), json!({"Radius": 60.0})),
		("defocus", json!({}), json!({})),
		("vector_blur", json!({}), json!({})),
		("directional_blur", json!({}), json!({"Distance": 0.1})),
		("bilateral_blur", json!({}), json!({"Size": 12.0})),
		("glare", json!({"type": "bloom"}), json!({})),
		("glare", json!({"type": "fog_glow"}), json!({})),
		("glare", json!({"type": "streaks"}), json!({})),
		("glare", json!({"type": "ghosts"}), json!({})),
		("glare", json!({"type": "sun_beams"}), json!({})),
		("kuwahara", json!({"type": "anisotropic"}), json!({"Size": 9.0})),
		("dilate_erode", json!({}), json!({})),
		("inpaint", json!({}), json!({})),
		("tonemap", json!({}), json!({})),
		("keying", json!({}), json!({})),
		("anti_aliasing", json!({}), json!({})),
		("lens_distortion", json!({}), json!({"Distortion": 0.05, "Dispersion": 0.05})),
	] {
		let name = format!("{kind} {} {}", set.get("type").and_then(Json::as_str).unwrap_or_default(), ins);
		let def = r3d_nodes::graph::def_of(kind).unwrap();
		let n = g.on_render(kind, set, ins, &def.inputs[0].name);
		let r = g.layers();
		for i in &def.inputs {
			if matches!(i.name.as_str(), "Depth" | "Speed") {
				g.link(r, if i.name == "Depth" { "Depth" } else { "Vector" }, n, &i.name);
			}
		}
		let v = match g.t.by_kind("image_viewer") {
			Some(v) => v.id,
			None => g.node("image_viewer", json!({}), json!({})),
		};
		g.link(n, &def.outputs[0].name, v, "Image");
		let c = g.comp.take().unwrap();
		let mut best = f64::MAX;
		for _ in 0..8 {
			let p = g.plates.get_mut("Image").unwrap();
			p.key = fresh();
			// what comes from outside is not what is measured
			c.run(&{ let mut t = g.t.clone(); t.link(r, "Image", v, "Image", false); t }, &g.inputs(), &Want { viewer: true, ..Default::default() }).unwrap();
			gpu.wait(None).unwrap();
			let t = Instant::now();
			c.run(&g.t, &g.inputs(), &Want { viewer: true, ..Default::default() }).unwrap();
			gpu.wait(None).unwrap();
			best = best.min(t.elapsed().as_secs_f64() * 1e3);
		}
		eprintln!("{best:7.2} ms  {name}");
		g.comp = Some(c);
		g.t.remove(n);
	}
}
