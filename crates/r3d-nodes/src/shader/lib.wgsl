// Library for generated materials. Every piece starts with `//@ name: pieces it needs`; only used pieces reach the kernel.
//@ mixh:
fn mixh(v: u32) -> u32 { var x = v; x ^= x >> 16u; x *= 0x7feb352du; x ^= x >> 15u; x *= 0x846ca68bu; x ^= x >> 16u; return x; }
//@ h11: mixh
fn h11(x: f32) -> f32 { let u = mixh(u32(i32(floor(x)) + 70000)); return f32(u >> 8u) / 16777216.; }
//@ h23: mixh
fn h23(p: vec2f, k: u32) -> vec3f {
	let a = mixh((u32(i32(floor(p.x)) + 30000) * 73856093u) ^ (u32(i32(floor(p.y)) + 30000) * 19349663u) ^ (k * 83492791u));
	let b = mixh(a + 0x9e3779b9u); let c = mixh(b + 0x7f4a7c15u);
	return vec3f(f32(a >> 8u), f32(b >> 8u), f32(c >> 8u)) / 16777216.;
}
//@ n1: h11
fn n1(x: f32) -> f32 { let i = floor(x); var f = x - i; f = f * f * (3. - 2. * f); return mix(h11(i), h11(i + 1.), f) - .5; }
//@ n2: h23
fn n2(p: vec2f) -> f32 {
	let i = floor(p); var f = p - i; f = f * f * (3. - 2. * f);
	return mix(mix(h23(i, 7u).x, h23(i + vec2f(1., 0.), 7u).x, f.x), mix(h23(i + vec2f(0., 1.), 7u).x, h23(i + 1., 7u).x, f.x), f.y) - .5;
}
//@ fbm2: n2
fn fbm2(p: vec2f) -> f32 { return n2(p) * .55 + n2(p * 2.03 + 11.) * .28 + n2(p * 4.1 + 5.) * .17; }

//@ pattern:
// Finishes live in their own space: the frame of the lathe, not of the finished part.
fn pat_pos(s: ptr<function, Sh>) -> vec3f { return insts[(*s).inst].tex * vec4f((*s).Po, 1.); }
fn pat_mat(s: ptr<function, Sh>) -> mat3x3f { let t = insts[(*s).inst].tex; return mat3x3f(normalize(t[0]), normalize(t[1]), normalize(t[2])); }
fn pat_dir(s: ptr<function, Sh>, v: vec3f) -> vec3f { return (*s).o2w * (v * pat_mat(s)); } // pattern to world
fn pat_inv(s: ptr<function, Sh>, v: vec3f) -> vec3f { return pat_mat(s) * (v * (*s).o2w); } // world to pattern
//@ finish: pattern
struct Finish { N: vec3f, T: vec3f }
//@ grain_circular: finish n1
fn grain_circular(s: ptr<function, Sh>, N: vec3f, f1: f32, f2: f32, w1: f32, wob: f32, wobf: f32, k: f32, flank: bool, f3: f32, f4: f32) -> Finish {
	let p = pat_pos(s); let r = length(p.xy); let er = vec3f(p.xy / max(r, 1e-5), 0.);
	var o: Finish; o.T = pat_dir(s, vec3f(-er.y, er.x, 0.));
	if (flank && abs(pat_inv(s, (*s).Ng).z) <= .7) {
		o.N = normalize(N + pat_dir(s, vec3f(0., 0., 1.)) * ((n1(p.z * f3) * w1 + n1(p.z * f4) * (1. - w1)) * k));
	} else {
		var x = r * f1; if (wob != 0.) { x += wob * n1(atan2(p.y, p.x) * wobf); }
		o.N = normalize(N + pat_dir(s, er) * ((n1(x) * w1 + n1(r * f2) * (1. - w1)) * k));
	}
	return o;
}
//@ grain_straight: finish n2
fn grain_straight(s: ptr<function, Sh>, N: vec3f, dir: f32, f1: f32, l1: f32, f2: f32, l2: f32, w1: f32, k: f32) -> Finish {
	let p = pat_pos(s); let c = cos(dir); let n = sin(dir); let u = p.x * c + p.y * n; let v = p.x * n - p.y * c;
	var o: Finish; o.T = pat_dir(s, vec3f(c, n, 0.));
	o.N = normalize(N + pat_dir(s, vec3f(n, -c, 0.)) * ((n2(vec2f(v * f1, u * l1)) * w1 + n2(vec2f(v * f2, u * l2)) * (1. - w1)) * k));
	return o;
}
//@ sunray: finish n1
fn sunray(s: ptr<function, Sh>, N: vec3f, f1: f32, f2: f32, w1: f32, k: f32) -> Finish {
	let p = pat_pos(s); let er = vec3f(p.xy / max(length(p.xy), 1e-5), 0.); let a = atan2(p.y, p.x);
	var o: Finish; o.T = pat_dir(s, er);
	o.N = normalize(N + pat_dir(s, vec3f(-er.y, er.x, 0.)) * ((n1(a * f1) * w1 + n1(a * f2 + 3.) * (1. - w1)) * k));
	return o;
}
//@ perlage: finish n1 h23
fn perlage(s: ptr<function, Sh>, N: vec3f, S: f32, ROW: f32, R: f32, jit: f32, f1: f32, f2: f32, w1: f32, k: f32, dish: f32, tilt: f32) -> Finish {
	let p = pat_pos(s); var c = vec2f(0.); var best = -1.; var hh = vec3f(.5); let j0 = floor(p.y / ROW);
	for (var j = -1; j <= 1; j++) {
		let row = j0 + f32(j); let off = (row - 2. * floor(row * .5)) * .5 * S; let i0 = floor((p.x - off) / S);
		for (var i = -1; i <= 1; i++) {
			let id = vec2f(i0 + f32(i), row); let h = h23(id, 21u);
			let q = vec2f((id.x + .5) * S + off, (row + .5) * ROW) + (h.xy - .5) * jit;
			// each spot is laid over the one before, row by row
			let score = select(0., 1. + f32(j) * .3 + f32(i) * .1, distance(p.xy, q) < R);
			if (score > best) { best = score; c = q; hh = h; }
		}
	}
	let q = p.xy - c; let d = length(q); let e = q / max(d, 1e-5);
	var o: Finish; o.T = pat_dir(s, vec3f(-e.y, e.x, 0.));
	let g = n1(d * f1 + hh.x * 900.) * w1 + n1(d * f2 + hh.y * 500.) * (1. - w1);
	o.N = normalize(N + pat_dir(s, vec3f(e * (g * k + dish * smoothstep(R * .6, R, d)) + (hh.yz - .5) * tilt, 0.)));
	return o;
}
//@ geneva: finish n1
fn geneva(s: ptr<function, Sh>, N: vec3f, dir: f32, W: f32, R: f32, f1: f32, f2: f32, w1: f32, k: f32, dish: f32) -> Finish {
	let p = pat_pos(s); let along = vec2f(cos(dir), sin(dir)); let across = vec2f(-along.y, along.x);
	let v = dot(p.xy, across); let u = dot(p.xy, along); let n = floor(v / W); let x = (v / W - n - .5) * 2.;
	// every stripe is one pass of the wheel: arcs of fine scratches on a shallow dished band
	let dx = sqrt(max(0., R * R - x * x * W * W)); let g2 = normalize(vec2f(x * W * .5, R));
	var o: Finish; o.T = pat_dir(s, vec3f(normalize(across * g2.y + along * g2.x), 0.));
	let g = n1((u - dx) * f1 + n * 37.) * w1 + n1((u - dx) * f2 + n * 11.) * (1. - w1);
	o.N = normalize(N + pat_dir(s, vec3f(across * (-x) * dish + along * g * k, 0.)));
	return o;
}
//@ gloss_drift: pattern fbm2
fn gloss_drift(s: ptr<function, Sh>, amount: f32, scale: f32) -> f32 { let p = pat_pos(s); return 1. + amount * fbm2(p.xy * scale + p.z); }

//@ edges:
// Sharp edges near a triangle, found once per mesh. Machined corners are never perfectly sharp; a polished chamfer is wider.
struct Edge { N: vec3f, near: f32, w: f32 }
fn hv3(i: u32) -> vec3f { return vec3f(bitcast<f32>(heap[i]), bitcast<f32>(heap[i + 1u]), bitcast<f32>(heap[i + 2u])); }
fn edge_round(s: ptr<function, Sh>, radius: f32) -> Edge {
	var o: Edge; o.N = (*s).N; o.w = 0.; o.near = 1e3;
	let tab = heap[(*s).mesh + 6u]; if (tab == 0u) { return o; }
	let at = heap[tab + 1u + (*s).tri]; let end = heap[tab + 2u + (*s).tri]; let list = heap[tab];
	let ng = normalize((*s).Ng * (*s).o2w); let n = normalize((*s).N * (*s).o2w); let p = (*s).Po;
	var best = n;
	for (var i = at; i < end; i++) {
		let e = heap[list + i]; let a = hv3(e); let ab = hv3(e + 3u);
		let gap = distance(p, a + clamp(dot(p - a, ab) * bitcast<f32>(heap[e + 9u]), 0., 1.) * ab); let w = 1. - gap / radius;
		if (w > o.w) { o.w = w; best = normalize(mix(select(ng, best, dot(best, ng) > .98), normalize(ng + hv3(e + 6u)), w)); }
	}
	if (o.w > 0.) { o.N = normalize((*s).o2w * best); }
	return o;
}
fn edge_chamfer(s: ptr<function, Sh>, width: f32) -> Edge {
	var o: Edge; o.N = (*s).Ng; o.w = 0.; o.near = 1e3;
	let tab = heap[(*s).mesh + 6u]; if (tab == 0u) { return o; }
	let at = heap[tab + 1u + (*s).tri]; let end = heap[tab + 2u + (*s).tri]; let list = heap[tab];
	let ng = normalize((*s).Ng * (*s).o2w); let p = (*s).Po; var slope = ng;
	for (var i = at; i < end; i++) {
		let e = heap[list + i]; let a = hv3(e); let ab = hv3(e + 3u);
		let gap = distance(p, a + clamp(dot(p - a, ab) * bitcast<f32>(heap[e + 9u]), 0., 1.) * ab);
		if (gap < o.near) { o.near = gap; let no = hv3(e + 6u); let c = dot(ng, no); slope = select(normalize(ng + no), no, c > .55 && c < .95); }
	}
	if (o.near < width) { o.w = smoothstep(width, width * .9, o.near); o.N = normalize((*s).o2w * slope); }
	return o;
}
//@ edge_finish:
struct Polish { N: vec3f, T: vec3f, r: vec2f }
fn edge_finish(N: vec3f, T: vec3f, r: vec2f, eN: vec3f, w: f32, er: f32, ramp: f32, axis: vec3f) -> Polish {
	var o: Polish; o.N = N; o.T = T; o.r = r;
	if (w > 0.) {
		var k = w; if (ramp > 0.) { k = smoothstep(0., ramp, w); } else { o.T = axis; }
		o.N = normalize(mix(N, eN, k)); o.r = mix(r, vec2f(er), w);
	}
	return o;
}

//@ attr:
// Any mesh attribute by table slot: 0 = missing, else heap[slot] = offset | kind.
fn attr4(s: ptr<function, Sh>, name: u32) -> vec4f {
	var at = heap[(*s).mesh + 7u]; if (at == 0u) { return vec4f(0., 0., 0., 1.); }
	let n = heap[at]; at++;
	for (var i = 0u; i < n; i++) { if (heap[at + i * 2u] == name) {
		let o = heap[at + i * 2u + 1u] + (*s).tri * 12u; let b = (*s).bary; let w = vec3f(1. - b.x - b.y, b.x, b.y);
		return w.x * hv4(o) + w.y * hv4(o + 4u) + w.z * hv4(o + 8u);
	} }
	return vec4f(0., 0., 0., 1.);
}
fn hv4(i: u32) -> vec4f { return vec4f(bitcast<f32>(heap[i]), bitcast<f32>(heap[i + 1u]), bitcast<f32>(heap[i + 2u]), bitcast<f32>(heap[i + 3u])); }

//@ own_attr: attr
// What the object itself carries, or whatever placed it: nothing, and no cover, when it has none of that name.
fn own_attr(s: ptr<function, Sh>, name: u32) -> vec4f {
	let at = heap[(*s).mesh + 5u]; if (at == 0u) { return vec4f(0.); }
	for (var i = 0u; i < heap[at]; i++) { if (heap[at + 1u + i * 5u] == name) { return hv4(at + 2u + i * 5u); } }
	return vec4f(0.);
}
//@ fresnel:
fn fresnel(cosi: f32, eta: f32) -> f32 {
	let c = abs(cosi); let g2 = eta * eta - 1. + c * c; if (g2 <= 0.) { return 1.; }
	let g = sqrt(g2); let a = (g - c) / (g + c); let b = (c * (g + c) - 1.) / (c * (g - c) + 1.); return .5 * a * a * (1. + b * b);
}
//@ checker:
fn checker(p: vec3f) -> bool { let q = vec3i(floor(p + 1e-5)); return ((q.x ^ q.y ^ q.z) & 1) == 0; }
//@ srgb:
fn srgb_in(c: vec3f) -> vec3f { return select(pow((c + .055) / 1.055, vec3f(2.4)), c / 12.92, c <= vec3f(.04045)); }
//@ tangent:
fn uv_tangent(s: ptr<function, Sh>) -> vec3f { return uv_frame(s).xyz; }
// w: -1 where the UV island is mirrored, so that cross(N, xyz) * w points the way V grows
fn uv_frame(s: ptr<function, Sh>) -> vec4f {
	let h = (*s).mesh; let io = heap[h] + (*s).tri * 3u; let po = heap[h + 1u] + slice_of(h) * heap[h + 8u]; let uo = heap[h + 3u];
	if (uo == 0u) { return vec4f(cross((*s).N, vec3f(0., 0., 1.)), 1.); }
	let a = pos_at(po, heap[io]); let e1 = pos_at(po, heap[io + 1u]) - a; let e2 = pos_at(po, heap[io + 2u]) - a; let u = uo + (*s).tri * 6u;
	let t0 = vec2f(bitcast<f32>(heap[u]), bitcast<f32>(heap[u + 1u])); let d1 = vec2f(bitcast<f32>(heap[u + 2u]), bitcast<f32>(heap[u + 3u])) - t0; let d2 = vec2f(bitcast<f32>(heap[u + 4u]), bitcast<f32>(heap[u + 5u])) - t0;
	let det = d1.x * d2.y - d1.y * d2.x; if (abs(det) < 1e-20) { return vec4f(cross((*s).N, vec3f(0., 0., 1.)), 1.); }
	let t = normalize((*s).o2w * ((e1 * d2.y - e2 * d1.y) / det)); let v = (*s).o2w * ((e2 * d1.x - e1 * d2.x) / det);
	return vec4f(t, select(1., -1., dot(cross((*s).N, t), v) < 0.));
}
//@ hsv:
fn rgb_hsv(c: vec3f) -> vec3f {
	let mx = max(c.r, max(c.g, c.b)); let mn = min(c.r, min(c.g, c.b)); let d = mx - mn; var h = 0.;
	if (d > 0.) { if (mx == c.r) { h = (c.g - c.b) / d; } else if (mx == c.g) { h = 2. + (c.b - c.r) / d; } else { h = 4. + (c.r - c.g) / d; } h = fract(h / 6.); }
	return vec3f(h, select(0., d / mx, mx > 0.), mx);
}
fn hsv_rgb(c: vec3f) -> vec3f { return c.z * mix(vec3f(1.), clamp(abs(fract(c.xxx + vec3f(0., 2. / 3., 1. / 3.)) * 6. - 3.) - 1., vec3f(0.), vec3f(1.)), c.y); }
