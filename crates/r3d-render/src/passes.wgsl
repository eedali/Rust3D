// What lies under every pixel, without its light: place, thing, open sky, haze, and how much of the pixel belongs to whom.
@group(3) @binding(0) var<storage, read_write> aux: array<u32>; // AUX words per pixel
fn aux_add(i: u32, v: f32) { aux[i] = bitcast<u32>(bitcast<f32>(aux[i]) + v); }

// Add to a list of (name, share), eight long.
fn owner(at: u32, id: u32, w: f32) {
	for (var i = at; i < at + 16u; i += 2u) {
		if (aux[i + 1u] == 0u) { aux[i] = id; aux[i + 1u] = bitcast<u32>(w); return; }
		if (aux[i] == id) { aux_add(i + 1u, w); return; }
	}
}
fn mist_at(d: f32) -> f32 {
	let t = clamp((d - g.mist.x) * g.mist.y, 0., 1.);
	if (g.mist.z < .5) { return t * t; } if (g.mist.z < 1.5) { return t; } return sqrt(t);
}
#if AOV
// What the material of a place gives out under a number.
fn aov(s: ptr<function, Sh>, id: u32) -> vec3f {
	let mt = heap[(*s).mesh + 4u]; var i = insts[(*s).inst].mats; if (mt != 0u) { i += heap[mt + (*s).tri] * 2u; } return aov_of(s, heap[i], heap[i + 1u], id).xyz;
}
fn aov_of(s: ptr<function, Sh>, k: u32, m: u32, id: u32) -> vec4f {
	switch (k) {
//AOVS
		default: { return vec4f(0.); }
	}
}
#endif
// Along the ray of the lens to everything that can be seen on it.
fn look(o: u32, middle: bool) {
	var w = 1.; var haze = 0.; var first = true;
	for (var n = 0u; n <= THROUGH && w > .002; n++) {
#if RAYS
		p.through = n; let h = seek(); if (h.t < 0.) { break; }
#else
		let h = trace(p.o, p.d, p.near, FAR, KIND_CAMERA); if (h.t < 0.) { break; }
#endif
		var s = surface_at(h, p.d, KIND_CAMERA); var a = 1.;
#if ALPHA || EMIT
		let l = material(&s); a = clamp(l.alpha, 0., 1.); if (any(l.thru < vec3f(1.))) { a = 1. - (1. - a) * clamp((l.thru.x + l.thru.y + l.thru.z) / 3., 0., 1.); } // a glowing thing hides what is behind it as well
#endif
		let mt = heap[s.mesh + 4u]; var mi = insts[s.inst].mats; if (mt != 0u) { mi += heap[mt + s.tri] * 2u; }
		let mat = heap[heap[mi + 1u] - 1u] + 1u;
		if (middle) {
			if (a >= .5) {
				aux[o] = bitcast<u32>(s.P.x); aux[o + 1u] = bitcast<u32>(s.P.y); aux[o + 2u] = bitcast<u32>(s.P.z);
				aux[o + 3u] = insts[s.inst].object + 1u; aux[o + 4u] = mat; aux[o + 5u] = bitcast<u32>(s.uv.x); aux[o + 6u] = bitcast<u32>(s.uv.y);
#if MOVES
				aux[o + MOVES] = s.inst + 1u; aux[o + MOVES + 1u] = s.tri; aux[o + MOVES + 2u] = bitcast<u32>(s.bary.x); aux[o + MOVES + 3u] = bitcast<u32>(s.bary.y);
#endif
				return;
			}
		} else if (a > 0.) {
#if CRYPTO
			owner(o + CRYPTO, insts[s.inst].object + 1u, w * a); owner(o + CRYPTO + 16u, mat, w * a);
#endif
#if AOV
//AOV_LOOKS
#endif
			haze += w * a * mist_at(distance(s.P, cams[cur].pos));
			if (first) {
				first = false; let N = s.N; let x = any_tangent(N); let l = cosine(rnd()); let d = x * l.x + cross(N, x) * l.y + N * l.z;
				if (dot(d, s.Ng) > 0. && !blocked(s.P + s.Ng * offset(s.P), d, g.eps * .05, g.mist.w)) { aux_add(o + 8u, 1.); }
			}
		}
		w *= 1. - a; p.o = s.P + p.d * offset(s.P); p.near = g.eps * .05;
	}
	if (!middle) { aux_add(o + 7u, haze + w); }
}
@compute @workgroup_size(8, 8)
fn under(@builtin(global_invocation_id) id: vec3u) {
	if (any(id.xy >= g.size)) { return; }
	let at = id.xy + g.origin; let px = vec2u(at.x, g.res.y - 1u - at.y); let o = (id.y * g.size.x + id.x) * AUX;
	for (var k = 0u; k < BATCH; k++) {
		begin(k, px); look(o, false);
		if (cams[k].index == g.middle) { aim(px, vec2f(0.), vec2f(0.)); look(o, true); }
	}
}
