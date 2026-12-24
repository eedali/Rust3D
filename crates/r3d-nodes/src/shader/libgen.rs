//! Library pieces that exist once per number of dimensions: fractal noises and Voronoi cells.

/// WGSL type of a point with `d` coordinates.
pub fn ty(d: usize) -> &'static str {
	["f32", "vec2f", "vec3f", "vec4f"][d - 1]
}

pub fn generate() -> String {
	let mut s = String::from("\n");
	for d in 1..=4 {
		let (t, n) = (ty(d), format!("perlin{d}"));
		let head = |name: &str, args: &str| format!("//@ {name}{d}: {n}\nfn {name}{d}(q: {t}, detail: f32, roughness: f32, lac: f32{args}) -> f32 {{\n\tlet n = clamp(detail, 0., 15.); let last = i32(n); let t = n - floor(n); let rough = max(roughness, 0.);");
		let sum = format!(" var f = 1.; var a = 1.; var sum = 0.; var tot = 0.;\n\tfor (var i = 0; i <= last; i++) {{ sum += a * {n}(q * f); tot += a; a *= rough; f *= lac; }}\n");
		// what a detail with a fraction adds comes in at the end, weaker
		s += &format!("{}{sum}\tlet v = .5 * sum / tot + .5; if (t == 0.) {{ return v; }} return mix(v, .5 * (sum + a * {n}(q * f)) / (tot + a) + .5, t);\n}}\n", head("fbmn", ""));
		s += &format!("{}{sum}\tif (t == 0.) {{ return sum; }} return sum + t * a * {n}(q * f);\n}}\n", head("fbm_raw", ""));
		// the classic terrain functions of Musgrave (Ebert et al., Texturing and Modeling)
		s += &format!("{} var p = q; var a = 1.; var v = 1.;\n\tfor (var i = 0; i <= last; i++) {{ v *= a * {n}(p) + 1.; a *= rough; p *= lac; }}\n\tif (t == 0.) {{ return v; }} return v * (t * a * {n}(p) + 1.);\n}}\n", head("multifractal", ""));
		s += &format!("{} var p = q * lac; var a = rough; var v = offset + {n}(q);\n\tfor (var i = 1; i <= last; i++) {{ v += ({n}(p) + offset) * a * v; a *= rough; p *= lac; }}\n\tif (t == 0.) {{ return v; }} return v + t * (({n}(p) + offset) * a * v);\n}}\n", head("hetero", ", offset: f32"));
		s += &format!("{} var p = q; var a = 1.; var v = 0.; var w = 1.;\n\tfor (var i = 0; i <= last && w > .001; i++) {{ w = min(w, 1.); let g = ({n}(p) + offset) * a; a *= rough; p *= lac; v += w * g; w *= gain * g; }}\n\tif (t == 0. || w <= .001) {{ return v; }} return v + min(w, 1.) * t * (({n}(p) + offset) * a);\n}}\n", head("hybrid", ", offset: f32, gain: f32"));
		s += &format!("{} var p = q * lac; var r = offset - abs({n}(q)); var g = r * r; var v = g; var a = rough;\n\tfor (var i = 1; i <= last; i++) {{ let w = clamp(g * gain, 0., 1.); r = offset - abs({n}(p)); g = r * r * w; v += g * a; a *= rough; p *= lac; }}\n\treturn v;\n}}\n", head("ridged", ", offset: f32, gain: f32"));
		s += &voronoi(d);
	}
	s
}

fn voronoi(d: usize) -> String {
	let axes = ["x", "y", "z", "w"];
	let mask = (0..4).map(|i| if i < d { "1." } else { "0." }).collect::<Vec<_>>().join(", ");
	let cell = (0..4).map(|i| if i < d { axes[i] } else { "0" }).collect::<Vec<_>>().join(", ");
	let each = |r: i32, body: &str| {
		let open: String = (0..d).rev().map(|i| format!("for (var {0} = -{r}; {0} <= {r}; {0}++) {{ ", axes[i])).collect();
		format!("\t{open}\n\t\tlet k = vec4i({cell}); {body}\n\t{}\n", "} ".repeat(d))
	};
	let point = |at: &str| format!("vec4f({at}) + cell{d}(c + {at}) * r");
	let sig = "(p: vec4f, r: f32, m: u32, e: f32, soft: f32) -> Voro";
	let start = "let b = floor(p); let f = p - b; let c = vec4i(b); var o: Voro; o.d = 1e9;";
	let mut s = String::new();
	s += &format!(
		"//@ voro_f1_{d}: voro{d}\nfn voro_f1_{d}{sig} {{\n\t{start} var near = vec4i(0);\n{}\to.p += b; o.c = tint{d}(c + near); return o;\n}}\n",
		each(1, &format!("let q = {}; let l = voro_len(q - f, m, e); if (l < o.d) {{ o.d = l; o.p = q; near = k; }}", point("k")))
	);
	s += &format!(
		"//@ voro_f2_{d}: voro{d}\nfn voro_f2_{d}{sig} {{\n\t{start} var near = vec4i(0); var d1 = 1e9; var p1 = vec4f(0.); var n1 = vec4i(0);\n{}\to.p += b; o.c = tint{d}(c + near); return o;\n}}\n",
		each(1, &format!("let q = {}; let l = voro_len(q - f, m, e); if (l < d1) {{ o.d = d1; o.p = p1; near = n1; d1 = l; p1 = q; n1 = k; }} else if (l < o.d) {{ o.d = l; o.p = q; near = k; }}", point("k")))
	);
	s += &format!(
		"//@ voro_smooth_{d}: voro_f1_{d}\nfn voro_smooth_{d}{sig} {{\n\tif (soft <= 0.) {{ return voro_f1_{d}(p, r, m, e, soft); }}\n\t{start} var h0 = -1.;\n{}\to.p += b; return o;\n}}\n",
		each(
			2,
			&format!("let q = {}; let l = voro_len(q - f, m, e); var h = 1.; if (h0 < 0.) {{ h0 = 1.; o.d = l; }} else {{ h = smoothstep(0., 1., .5 + .5 * (o.d - l) / soft); }} let gx = soft * h * (1. - h);\n\t\to.d = mix(o.d, l, h) - gx; let gy = gx / (1. + 3. * soft); o.c = mix(o.c, tint{d}(c + k), h) - gy; o.p = mix(o.p, q, h) - gy * vec4f({mask});", point("k"))
		)
	);
	// From the middle outwards: the border is at least half of what the box of a cell is farther away than the first
	// point, which spares most of the 5^d cells.
	let open: String = (0..d).rev().map(|i| format!("for (var i{0} = 0; i{0} < 5; i{0}++) {{ let {0} = voro_mid(i{0}); ", axes[i])).collect();
	let wide = format!(
		"\t{open}\n\t\tlet j = near + vec4i({cell}); let g0 = vec4f(j) - f; if ((length(max(max(g0, -g0 - 1.), vec4f(0.)) * vec4f({mask})) - far) * .5 > o.d) {{ continue; }}\n\t\tlet q = {} - f; let g = q - v; if (dot(g, g) > 1e-4) {{ o.d = min(o.d, dot((v + q) * .5, normalize(g))); }}\n\t{}\n",
		point("j"),
		"} ".repeat(d)
	);
	s += &format!(
		"//@ voro_edge_{d}: voro{d}\nfn voro_edge_{d}{sig} {{\n\t{start} var near = vec4i(0); var v = vec4f(0.);\n{}\to.d = 1e9; let far = length(v);\n{}\treturn o;\n}}\n",
		each(1, &format!("let q = {} - f; let l = dot(q, q); if (l < o.d) {{ o.d = l; v = q; near = k; }}", point("k"))),
		wide
	);
	s += &format!(
		"//@ voro_radius_{d}: voro_f1_{d}\nfn voro_radius_{d}{sig} {{\n\tlet a = voro_f1_{d}(p, r, 0u, e, 0.); {} var o: Voro; o.d = 1e9;\n{}\to.d *= .5; return o;\n}}\n",
		"let b = floor(a.p); let f = a.p - b; let c = vec4i(b);",
		each(1, &format!("let q = {}; let l = distance(q, f); if (any(k != vec4i(0)) && l < o.d) {{ o.d = l; }}", point("k")))
	);
	for kind in ["f1", "f2", "smooth"] {
		s += &format!(
			"//@ voro_{kind}_{d}_octaves: voro_{kind}_{d}\nfn voro_{kind}_{d}_octaves(p: vec4f, detail: f32, rough: f32, lac: f32, r: f32, m: u32, e: f32, soft: f32, unit: bool) -> Voro {{\n\tvar o = voro_{kind}_{d}(p, r, m, e, soft); let n = clamp(detail, 0., 15.); var a = rough; var k = lac; var tot = 1.;\n\tfor (var i = 1; i <= i32(ceil(n)); i++) {{ let w = a * min(1., n - f32(i) + 1.); let v = voro_{kind}_{d}(p * k, r, m, e, soft); o.d += w * v.d; tot += w; o.c += w * v.c; o.p = mix(o.p, v.p / k, w); a *= rough; k *= lac; }}\n\tif (unit) {{ o.d /= tot; o.c /= tot; }} return o;\n}}\n"
		);
	}
	// the last number is what the distance is divided by to bring it to 0..1
	s += &format!(
		"//@ voro_edge_{d}_octaves: voro_edge_{d}\nfn voro_edge_{d}_octaves(p: vec4f, detail: f32, rough: f32, lac: f32, r: f32, m: u32, e: f32, soft: f32, unit: bool) -> Voro {{\n\tvar o = voro_edge_{d}(p, r, m, e, soft); let n = clamp(detail, 0., 15.); var a = rough; var k = lac; var span = .5 + .5 * r;\n\tfor (var i = 1; i <= i32(ceil(n)); i++) {{ let w = min(a, 1.) * min(1., n - f32(i) + 1.); let v = voro_edge_{d}(p * k, r, m, e, soft); o.d = mix(o.d, min(o.d, v.d / k), w); span = mix(span, (.5 + .5 * r) / k, w); a *= rough; k *= lac; }}\n\tif (unit) {{ o.d /= span; }} return o;\n}}\n"
	);
	s
}
