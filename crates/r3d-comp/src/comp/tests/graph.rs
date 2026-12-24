//! The machine itself: every node runs, nothing is made twice, one kernel or many give the same.
use super::*;
use r3d_core::defs::{self, DefKind};

/// Every node that may stand in a compositor tree.
fn kinds() -> Vec<String> {
	init();
	let mut l: Vec<String> = defs::list(DefKind::Node).iter().filter(|d| d.trees.contains(&TreeKind::Compositor)).map(|d| d.id.clone()).collect();
	l.sort();
	l
}

#[test]
fn every_node_works() {
	let Some(mut g) = G::new(96, 54) else { return };
	g.plate("Image", scenery(96.0, 54.0));
	g.numbers("Alpha", |_, _| 1.0);
	g.numbers("Depth", |x, y| 2.0 + x * 0.1 + y * 0.05);
	g.vectors("Vector", |x, y| [x * 0.1 - 4.0, y * 0.1, x * 0.1, 3.0]);
	let mut bad = Vec::new();
	let mut n = 0;
	for k in kinds() {
		if ["group", "group_input", "group_output", "frame", "reroute", "denoise"].contains(&k.as_str()) {
			continue;
		}
		let d = defs::def(DefKind::Node, &k).unwrap();
		// every choice of every setting once, everything else as it comes
		let mut looks: Vec<Vec<(String, String)>> = vec![Vec::new()];
		for p in &d.props {
			looks.extend(p.options.iter().skip(1).map(|o| vec![(p.name.clone(), o.0.clone())]));
		}
		for l in looks {
			for linked in [false, true] {
				g.t = NodeTree::new(TreeKind::Compositor);
				let id = g.node(&k, json!({}), json!({}));
				for (p, v) in &l {
					g.set(id, p, json!(v));
				}
				let s = r3d_nodes::graph::sockets(&g.doc, &g.t, g.t.node(id).unwrap());
				if linked {
					let r = g.layers();
					for i in &s.inputs {
						let from = match i.kind {
							SocketKind::Color => "Image",
							SocketKind::Vector => "Vector",
							SocketKind::Float if i.name.contains("Depth") || i.name == "Z" => "Depth",
							_ => continue,
						};
						g.link(r, from, id, &i.name);
					}
				}
				let Some(o) = s.outputs.first().map(|o| o.name.clone()) else { continue };
				n += 1;
				match g.try_see(id, &o) {
					Ok(v) => {
						// a division by 0 may be asked for, but only where nothing is plugged in
						if v.iter().flatten().any(|v| v.is_nan()) {
							bad.push(format!("{k} {l:?} linked {linked}: not a number"));
						}
					}
					Err(e) => bad.push(format!("{k} {l:?} linked {linked}: {}", format!("{e:#}").chars().take(700).collect::<String>())),
				}
			}
		}
	}
	assert!(bad.is_empty(), "{} of {n}\n{}", bad.len(), bad.join("\n"));
	assert!(n > 300, "{n}");
}

/// Render, tone, wide blur, glare, mix with the render, vignette.
fn long(g: &mut G) -> (u32, u32, u32) {
	let r = g.layers();
	let e = g.node("exposure", json!({}), json!({"Exposure": 0.5}));
	g.link(r, "Image", e, "Image");
	let b = g.node("blur", json!({}), json!({"X": 60.0, "Y": 60.0}));
	g.link(e, "Image", b, "Image");
	let l = g.node("glare", json!({"type": "bloom"}), json!({}));
	g.link(b, "Image", l, "Image");
	let m = g.node("mix", json!({"blend": "screen"}), json!({"Fac": 0.4}));
	g.link(l, "Image", m, "A");
	g.link(r, "Image", m, "B");
	let v = g.node("vignette", json!({}), json!({}));
	g.link(m, "Result", v, "Image");
	(b, m, v)
}
#[test]
fn nothing_is_made_twice() {
	let Some(mut g) = G::new(192, 108) else { return };
	g.plate("Image", scenery(192.0, 108.0));
	let (b, _, v) = long(&mut g);
	let first = g.see(v, "Image");
	let all = g.kernels;
	assert_eq!(g.see(v, "Image"), first);
	assert_eq!(g.kernels, 0, "nothing changed");
	g.put(v, "Amount", json!(0.8));
	let dark = g.see(v, "Image");
	assert!(apart(&dark, &first) > 0.05);
	assert_eq!(g.kernels, 1, "only the last kernel depends on it");
	g.put(b, "X", json!(30.0));
	g.see(v, "Image");
	assert!(g.kernels > 3 && g.kernels < all, "{} of {all}", g.kernels);
	// back to the beginning, from the shelf or not: the same to the last bit
	g.put(b, "X", json!(60.0));
	g.put(v, "Amount", json!(0.4));
	assert_eq!(g.see(v, "Image"), first);
	g.comp = Some(Comp::new(Gpu::shared().unwrap()));
	assert_eq!(g.see(v, "Image"), first);
	assert_eq!(g.kernels, all);
	// another render: everything again
	g.plate("Image", |_, _| [0.2, 0.2, 0.2, 1.0]);
	g.see(v, "Image");
	assert_eq!(g.kernels, all);
}
#[test]
fn one_kernel_or_many() {
	let Some(mut g) = G::new(160, 90) else { return };
	g.plate("Image", scenery(160.0, 90.0));
	let (.., v) = long(&mut g);
	let one = g.see(v, "Image");
	let c = Comp::new(Gpu::shared().unwrap());
	let ids: Vec<_> = g.t.nodes.iter().filter(|n| n.kind != "image_viewer").map(|n| (Vec::new(), n.id)).collect();
	let o = c.run(&g.t, &g.inputs(), &Want { nodes: ids.clone(), ..Default::default() }).unwrap();
	assert_eq!(o.nodes.len(), ids.len());
	let many = c.read(&o.nodes.iter().find(|n| n.0.1 == v).unwrap().1).unwrap();
	assert!(apart(&one, &many) < 1e-5, "{}", apart(&one, &many));
}
#[test]
fn finished_frames_keep_little() {
	let Some(mut g) = G::new(160, 90) else { return };
	g.plate("Image", scenery(160.0, 90.0));
	let (.., v) = long(&mut g);
	let one = g.see(v, "Image");
	let c = Comp::new(Gpu::shared().unwrap());
	let i = Inputs { keep: false, ..g.inputs() };
	let o = c.run(&g.t, &i, &Want { viewer: true, ..Default::default() }).unwrap();
	assert_eq!(c.read(&o.viewer.unwrap()).unwrap(), one);
	assert_eq!(c.kept(), 0);
}
#[test]
fn groups_mutes_and_switches() {
	let Some(mut g) = G::new(16, 16) else { return };
	g.plate("Image", |_, _| [0.5, 0.25, 0.125, 1.0]);
	// a group that multiplies its input by a number
	let mut inner = G::new(16, 16).unwrap();
	inner.t.interface = vec![
		r3d_core::IfaceSocket { name: "Pic".into(), kind: "color".into(), ..Default::default() },
		r3d_core::IfaceSocket { name: "Stops".into(), kind: "float".into(), default: Value::Float(1.0), ..Default::default() },
		r3d_core::IfaceSocket { name: "Pic".into(), kind: "color".into(), output: true, ..Default::default() },
	];
	let (a, e, b) = (inner.node("group_input", json!({}), json!({})), inner.node("exposure", json!({}), json!({})), inner.node("group_output", json!({}), json!({})));
	inner.link(a, "Pic", e, "Image");
	inner.link(a, "Stops", e, "Exposure");
	inner.link(e, "Image", b, "Pic");
	let id = g.doc.add(r3d_core::NodeGroup { name: "Brighter".into(), nodes: inner.t, ..Default::default() });
	let r = g.layers();
	let n = g.node("group", json!({}), json!({}));
	g.t.node_mut(n).unwrap().group = id;
	g.link(r, "Image", n, "Pic");
	near(g.see(n, "Pic")[0], [1.0, 0.5, 0.25, 1.0], 1e-6);
	g.put(n, "Stops", json!(-1.0));
	near(g.see(n, "Pic")[0], [0.25, 0.125, 0.0625, 1.0], 1e-6);
	g.t.node_mut(n).unwrap().mute = true;
	near(g.see(n, "Pic")[0], [0.5, 0.25, 0.125, 1.0], 1e-6);
	g.t.node_mut(n).unwrap().mute = false;
	// a switch takes one side and leaves the other alone
	let s = g.node("switch", json!({"data_type": "color"}), json!({"Switch": false}));
	let wide = g.on_render("blur", json!({}), json!({"X": 500.0, "Y": 500.0}), "Image");
	g.link(n, "Pic", s, "False");
	g.link(wide, "Image", s, "True");
	near(g.see(s, "Output")[5], [0.25, 0.125, 0.0625, 1.0], 1e-6);
	assert!(g.kernels <= 1, "{}", g.kernels);
	// reroutes, one after another
	let (p, q) = (g.node("reroute", json!({}), json!({})), g.node("reroute", json!({}), json!({})));
	g.link(s, "Output", p, "Input");
	g.link(p, "Output", q, "Input");
	near(g.see(q, "Output")[5], [0.25, 0.125, 0.0625, 1.0], 1e-6);
}
#[test]
fn circles_and_gaps_are_told() {
	let Some(mut g) = G::new(16, 16) else { return };
	g.plate("Image", |_, _| [0.5, 0.25, 0.125, 1.0]);
	let (a, b) = (g.node("exposure", json!({}), json!({})), g.node("blur", json!({}), json!({})));
	g.link(a, "Image", b, "Image");
	g.link(b, "Image", a, "Image");
	assert!(g.try_see(a, "Image").unwrap_err().to_string().contains("circle"));
	let r = g.layers();
	g.t.unlink(a, "Image");
	g.link(r, "Depth", a, "Exposure");
	g.see(a, "Image");
	assert!(g.notes.iter().any(|n| n.text.contains("Depth")), "{:?}", g.notes);
}
#[test]
fn time_moves() {
	let Some(mut g) = G::new(32, 32) else { return };
	g.plate("Image", |_, _| [0.5, 0.5, 0.5, 1.0]);
	let c = g.node("time_curve", json!({"start": 1, "end": 11}), json!({}));
	let e = g.on_render("exposure", json!({}), json!({}), "Image");
	g.link(c, "Fac", e, "Exposure");
	g.frame = 6.0;
	near(g.see(e, "Image")[0], [0.5 * 0.5f32.exp2(), 0.5 * 0.5f32.exp2(), 0.5 * 0.5f32.exp2(), 1.0], 2e-3);
	let n = g.on_render("film_grain", json!({}), json!({"Amount": 0.5}), "Image");
	let a = g.see(n, "Image");
	assert_eq!(g.see(n, "Image"), a);
	g.frame = 7.0;
	assert!(apart(&g.see(n, "Image"), &a) > 0.05);
	g.frame = 6.0;
	assert_eq!(g.see(n, "Image"), a);
}
/// The same graph on a small and on a large canvas gives the same picture.
#[test]
fn one_look_at_every_size() {
	let mut seen: Vec<Vec<(String, Vec<Px>)>> = Vec::new();
	for k in [1u32, 2, 4] {
		let Some(mut g) = G::new(240 * k, 136 * k) else { return };
		let (w, h) = (240.0 * k as f32, 136.0 * k as f32);
		// soft enough for the small one
		g.plate("Image", move |x, y| {
			let (u, v) = (x / w, y / h);
			let s = (-((u - 0.6).powi(2) + ((v - 0.4) * h / w).powi(2)) * 900.0).exp() * 8.0;
			[0.3 + 0.2 * (u * 12.0).sin() + s, 0.3 + 0.2 * (v * 9.0).cos() + s, 0.2 + s * 0.5, 1.0]
		});
		let (b, .., v) = long(&mut g);
		let glare = g.t.by_kind("glare").unwrap().id;
		let p = g.on_render("lens_distortion", json!({}), json!({"Distortion": 0.1, "Dispersion": 0.02}), "Image");
		let t = g.node("transform", json!({}), json!({"X": 100.0, "Y": 40.0, "Angle": 0.3, "Scale": 0.8}));
		g.link(v, "Image", t, "Image");
		let mut list = vec![(b, "Image"), (glare, "Glare"), (v, "Image"), (p, "Image"), (t, "Image")];
		for (kind, set, ins) in [("glare", json!({"type": "fog_glow"}), json!({})), ("glare", json!({"type": "streaks"}), json!({})), ("glare", json!({"type": "ghosts"}), json!({})), ("glare", json!({"type": "sun_beams"}), json!({})), ("bokeh_blur", json!({}), json!({"Radius": 60.0})), ("directional_blur", json!({}), json!({"Distance": 0.1, "Zoom": 0.1})), ("kuwahara", json!({}), json!({"Size": 40.0}))] {
			list.push((g.on_render(kind, set, ins, "Image"), "Image"));
		}
		let mut all = Vec::new();
		for (n, out) in list {
			let px = g.see(n, out);
			// means of k by k pixels
			let small: Vec<Px> = (0..136 * 240)
				.map(|i| {
					let (x, y) = (i % 240 * k, i / 240 * k);
					std::array::from_fn(|c| (0..k * k).map(|j| px[((y + j / k) * 240 * k + x + j % k) as usize][c]).sum::<f32>() / (k * k) as f32)
				})
				.collect();
			let m = g.t.node(n).unwrap();
			all.push((format!("{} {}", m.name, m.params.get("type").and_then(|t| t.as_str()).unwrap_or_default()), small));
		}
		seen.push(all);
	}
	let mut bad = String::new();
	for (k, s) in seen[1..].iter().enumerate() {
		for ((n, a), (_, b)) in s.iter().zip(&seen[0]) {
			let size = |v: &mut dyn Iterator<Item = Px>| v.map(|p| p[..3].iter().map(|v| (*v as f64).powi(2)).sum::<f64>()).sum::<f64>();
			let d = (size(&mut a.iter().zip(b).map(|(a, b)| std::array::from_fn(|i| a[i] - b[i]))) / size(&mut b.iter().copied())).sqrt();
			eprintln!("{n} at {} times the size: {:.4}", 2 << k, d);
			// where the calmest quarter lies is a yes or no question
			if d > if n.starts_with("kuwahara") { 0.06 } else { 0.035 } {
				bad += &format!("{n} at {} times the size: {:.4}\n", 2 << k, d);
			}
		}
	}
	assert!(bad.is_empty(), "{bad}");
}
