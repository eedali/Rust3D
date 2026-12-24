#if WORLD
fn world_at(d: vec3f, kind: u32) -> vec3f {
//WORLD
}
#endif
#if LIGHT_NODES
fn light_program(i: u32, s: ptr<function, Sh>, m: u32) -> vec3f {
	switch (i) {
//LIGHTS
		default: { return vec3f(1.); }
	}
}
const LAMP_WORDS = 18u; // per lamp: program + 1, parameters, then what compile_light says
// What the nodes of light `i` do to its light: seen from `o` along `d`, `t` away; `ask` = 1 from a surface that asks for it.
fn gel(i: u32, l: Light, o: vec3f, d: vec3f, t: f32, ask: u32) -> vec3f {
	let e = g.light_nodes + i * LAMP_WORDS; if (heap[e] == 0u) { return vec3f(1.); }
	var s: Sh; s.mesh = e + 2u; s.tri = ask; s.size = 1.; s.t = t; s.I = d; s.o2w = mat3x3f(mp3(e + 2u), mp3(e + 5u), mp3(e + 8u));
	s.P = l.pos; s.N = -d; s.uv = vec2f(.5); let a = s.o2w[0]; let b = s.o2w[1]; let c = s.o2w[2]; let back = transpose(mat3x3f(cross(b, c), cross(c, a), cross(a, b))) * (1. / dot(a, cross(b, c)));
	switch (l.kind) {
		case LIGHT_SUN: { s.P = -d; s.t = 3.4e38; }
		case LIGHT_CARD, LIGHT_RECT, LIGHT_DISK: { s.P = o + d * t; s.N = l.n; let q = s.P - l.pos; s.uv = vec2f(dot(q, l.u), dot(q, l.v)) * .5 + .5; }
		default: {
			if (l.radius > 0.) { s.P = o + d * t; if ((l.flags & 4u) == 0u) { s.N = normalize(s.P - l.pos); } }
			if (l.kind == LIGHT_SPOT) { let q = back * -d; s.uv = .5 - q.xy / q.z * mp(e + 11u); } // a picture just fills the cone
			else { let q = normalize(back * s.N); s.uv = vec2f(fract(-atan2(-q.x, -q.y) / (2. * PI)), 1. - acos(clamp(q.z, -1., 1.)) / PI); }
		}
	}
	s.bary = s.uv; s.Ng = s.N; s.Po = back * (s.P - l.pos);
	return light_program(heap[e] - 1u, &s, heap[e + 1u]);
}
#endif

#if MEDIA
// ---- light in fog, smoke and fire
fn hg(c: f32, k: f32) -> f32 { let q = 1. + k * k - 2. * k * c; return (1. - k * k) / (4. * PI * q * sqrt(q)); }
fn hg_pick(d: vec3f, k: f32, u: vec2f) -> vec4f { // new direction and its density
	var c = 1. - 2. * u.x; if (abs(k) > 1e-3) { let q = (1. - k * k) / (1. + k - 2. * k * u.x); c = (1. + k * k - q * q) / (2. * k); }
	let s = sqrt(max(1. - c * c, 0.)); let x = any_tangent(d);
	return vec4f(x * (s * cos(2. * PI * u.y)) + cross(d, x) * (s * sin(2. * PI * u.y)) + d * c, hg(c, k));
}
#if PHASE
// Other ways to scatter (Vol.ph), with x = 1 - cosine kept apart, as it is tiny for light that goes on nearly straight.
fn hg_x(x: f32, k: f32) -> f32 { let q = (1. - k) * (1. - k) + 2. * k * x; return (1. - k * k) / (4. * PI * q * sqrt(q)); }
fn draine(x: f32, k: f32, a: f32) -> f32 { let c = 1. - x; return hg_x(x, k) * (1. + a * c * c) / (1. + a * (1. + 2. * k * k) / 3.); } // Draine 2003
// Fournier and Forand (1999): k and v from forand_fit; smooth where the two halves of its fraction meet.
fn forand(x: f32, k: f32, v: f32) -> f32 {
	let s = max(x * .5, 1e-9); let d = k * s; let e = 1. - d; let dv = pow(d, v); let kv = pow(k, v); let c = 1. - x; var f: f32;
	if (abs(e) < .02) { f = v * (v - 1.) * (.5 - (v - 2.) / 6. * e) + k / d * v * (v + 1.) * (-.5 + (v - 1.) / 6. * e); } else { f = (v * e - (1. - dv) + (d * (1. - dv) - v * e) / s) / (e * e); }
	return max(f / (4. * PI * dv) + (1. - kv) / (16. * PI * (k - 1.) * kv) * (3. * c * c - 1.), 0.);
}
fn forand_sum(s: f32, k: f32, v: f32) -> f32 { // share of the light within a cone, s = sin² of half its angle
	let d = k * s; let e = 1. - d; let dv = pow(d, v); let kv = pow(k, v); let c = 1. - 2. * s; var f: f32;
	if (abs(e) < .02) { f = (v + 1.) * (1. - v * .5 * e) - s * v * (1. - (v - 1.) * .5 * e); } else { f = (1. - dv * d - (1. - dv) * s) / e; }
	return f / dv + (1. - kv) / (8. * (k - 1.) * kv) * c * 4. * s * (1. - s);
}
fn phase_at(m: Vol, x: f32) -> f32 {
	switch (m.ph) {
		case 1u: { let c = 1. - x; return .059683104 * (1. + c * c); }
		case 2u: { return draine(x, m.pa.x, m.pa.y); }
		case 3u: { return forand(x, m.pa.x, m.pa.y); }
		case 4u: { return mix(hg_x(x, m.pa.x), draine(x, m.pa.y, m.pa.z), m.pa.w); }
		default: { return hg_x(x, m.g); }
	}
}
fn hg_draw(u: f32, k: f32) -> f32 { let q = (1. - k * k) / (1. + k - 2. * k * u); return (1. - k) * u / (1. + k - 2. * k * u) * (q + 1. - k); }
fn draine_draw(k: f32, a: f32) -> f32 { // Henyey-Greenstein, thinned out to the sides
	var x = 0.; for (var i = 0; i < 32; i++) { let u = rnd(); x = hg_draw(u.x, k); let c = 1. - x; if (u.y * (1. + a) <= 1. + a * c * c) { break; } } return x;
}
fn phase_pick(m: Vol, d: vec3f, u: vec2f) -> vec4f { // new direction and its density
	var x: f32;
	switch (m.ph) {
		case 1u: { let q = 4. * u.x - 2.; let A = sign(q + 1e-20) * pow(abs(q) + sqrt(q * q + 1.), 1. / 3.); x = 1. - (A - 1. / A); }
		case 2u: { x = draine_draw(m.pa.x, m.pa.y); }
		case 3u: { var lo = -18.; var hi = 0.; for (var i = 0; i < 22; i++) { let q = (lo + hi) * .5; if (forand_sum(exp(q), m.pa.x, m.pa.y) < u.x) { lo = q; } else { hi = q; } } x = 2. * exp((lo + hi) * .5); }
		case 4u: { if (u.x < m.pa.w) { x = draine_draw(m.pa.y, m.pa.z); } else { x = hg_draw((u.x - m.pa.w) / max(1. - m.pa.w, 1e-6), m.pa.x); } }
		default: { x = hg_draw(u.x, m.g); }
	}
	x = clamp(x, 0., 2.); let s = sqrt(x * (2. - x)); let t = any_tangent(d); return vec4f(t * (s * cos(2. * PI * u.y)) + cross(d, t) * (s * sin(2. * PI * u.y)) + d * (1. - x), phase_at(m, x));
}
#endif
#if VOLUMES
// Volumes the path is in. A block in the heap: program, parameters, step, even, number of grids, then (name, grid) each.
struct Inside { inst: u32, block: u32, inv: mat4x3f }
var<private> vs: array<Inside, 4>;
var<private> vn: u32;
var<private> vb: u32; // block of the volume that is being asked
fn affine_inverse(m: mat4x3f) -> mat4x3f {
	let a = cross(m[1], m[2]); let b = cross(m[2], m[0]); let c = cross(m[0], m[1]); let k = 1. / dot(a, m[0]);
	let i = transpose(mat3x3f(a * k, b * k, c * k)); return mat4x3f(i[0], i[1], i[2], -(i * m[3]));
}
// Walk through the shell of a volume.
fn cross_over(inst: u32, m: mat4x3f, out: bool) {
	let block = heap[insts[inst].mesh + 11u]; if (block == 0u) { return; }
	for (var i = 0u; i < vn; i++) { if (vs[i].inst == inst) { if (out) { vn--; vs[i] = vs[vn]; } return; } }
	if (!out && vn < 4u) { vs[vn] = Inside(inst, block, affine_inverse(m * m4(insts[inst].local))); vn++; }
}
fn cell(at: u32, n: vec3i, c: u32, i: vec3i) -> vec3f {
	if (any(i < vec3i(0)) || any(i >= n)) { return vec3f(0.); }
	let k = at + u32(i.x + n.x * (i.y + n.y * i.z)) * c; if (c == 3u) { return mp3(k); } return vec3f(hf(k));
}
// A grid of the volume at a place; w = 0 when there is none of that name.
fn vol_grid(s: ptr<function, Sh>, name: u32) -> vec4f {
	for (var k = 0u; k < heap[vb + 4u]; k++) {
		if (heap[vb + 5u + k * 2u] != name) { continue; }
		let q = heap[vb + 6u + k * 2u]; let n = vec3i(i32(heap[q]), i32(heap[q + 1u]), i32(heap[q + 2u])); let c = heap[q + 3u]; let P = vec4f((*s).Po, 1.);
		let x = vec3f(dot(vec4f(mp3(q + 4u), hf(q + 7u)), P), dot(vec4f(mp3(q + 8u), hf(q + 11u)), P), dot(vec4f(mp3(q + 12u), hf(q + 15u)), P)) - .5;
		let i = vec3i(floor(x)); let f = x - floor(x); let at = q + 16u; let e = vec2i(1, 0);
		let a = mix(mix(cell(at, n, c, i), cell(at, n, c, i + e.xyy), f.x), mix(cell(at, n, c, i + e.yxy), cell(at, n, c, i + e.xxy), f.x), f.y);
		let b = mix(mix(cell(at, n, c, i + e.yyx), cell(at, n, c, i + e.xyx), f.x), mix(cell(at, n, c, i + e.yxx), cell(at, n, c, i + e.xxx), f.x), f.y);
		return vec4f(mix(a, b, f.z), 1.);
	}
	return vec4f(0.);
}
#if FLOW
// Where the smoke now at this place is in the middle of the shutter: back along its speed, and once more with the speed there.
fn upstream(s: ptr<function, Sh>) -> vec3f {
	let P = (*s).Po; var by = 0.; for (var k = 0u; k < heap[vb + 4u]; k++) { if (heap[vb + 5u + k * 2u] == 3181743217u) { by = hf(vb + 8u + k * 2u); break; } }
	if (by == 0.) { return P; }
	let t = by * (hf(g.vol_start - 2u) + hf(g.vol_start - 1u) * f32(cams[cur].index));
	(*s).Po = P - vol_grid(s, 3181743217u).xyz * t; return P - vol_grid(s, 3181743217u).xyz * t;
}
#endif
fn volume_at(block: u32, inst: u32, inv: mat4x3f, P: vec3f, d: vec3f) -> Vol {
	vb = block; let m = heap[block + 1u]; var sh: Sh; let s = &sh;
	sh.P = P; sh.Po = inv * vec4f(P, 1.); sh.I = d; sh.N = -d; sh.Ng = -d; sh.kind = KIND_VOLUME; sh.inst = inst; sh.mesh = insts[inst].mesh; sh.size = length(inv[0]); sh.o2w = transpose(mat3x3f(inv[0], inv[1], inv[2]) * (1. / sh.size));
#if FLOW
	sh.Po = upstream(s);
#endif
	switch (heap[block]) {
//VOLUMES
		default: { return vol_new(); }
	}
}
#else
#if PHASE
struct Vol { absorb: vec3f, scatter: vec3f, emit: vec3f, g: f32, ph: u32, pa: vec4f }
#else
struct Vol { absorb: vec3f, scatter: vec3f, emit: vec3f, g: f32 }
#endif
#endif
fn medium(P: vec3f, d: vec3f) -> Vol {
	var v: Vol;
#if FOG
	if (!p.inside) { v.scatter = g.fog; v.g = g.fog_g; }
#endif
#if VOLUMES
	if (g.vol_world != 0u && !p.inside) { v = vol_add(v, volume_at(g.vol_world, 0u, mat4x3f(1., 0., 0., 0., 1., 0., 0., 0., 1., 0., 0., 0.), P, d)); }
	for (var i = 0u; i < vn; i++) { v = vol_add(v, volume_at(vs[i].block, vs[i].inst, vs[i].inv, P, d)); }
#endif
	return v;
}
// How many pieces a stretch is cut into: one when nothing changes along it, none when there is nothing.
fn pieces(far: f32) -> f32 {
	var step = FAR; var some = false;
#if FOG
	some = !p.inside;
#endif
#if VOLUMES
	if (g.vol_world != 0u && !p.inside) { some = true; if (heap[g.vol_world + 3u] == 0u) { step = hf(g.vol_world + 2u); } }
	for (var i = 0u; i < vn; i++) { some = true; let b = vs[i].block; if (heap[b + 3u] == 0u) { step = min(step, hf(b + 2u)); } }
#endif
	return select(0., clamp(ceil(far / step), 1., 512.), some);
}
fn swell(x: vec3f) -> vec3f { return select((1. - exp(-x)) / x, 1. - x * .5, abs(x) < vec3f(1e-3)); }
// Share of light that gets through.
fn dim(o: vec3f, d: vec3f, far: f32) -> vec3f {
	let end = min(far, g.vol_far); let n = pieces(end); if (n == 0.) { return vec3f(1.); }
	let dt = end / n; let j = rnd1(); var sum = vec3f(0.);
	for (var k = 0.; k < n; k += 1.) { let m = medium(o + d * ((k + j) * dt), d); sum += m.absorb + m.scatter; if (min(sum.x, min(sum.y, sum.z)) * dt > 14.) { return vec3f(0.); } }
	return exp(-sum * dt);
}
// Follow the path up to `far`: glow and absorption are added up, scattering stops it at a random place, by one colour,
// weighed by all three. Returns where it stopped (or `far`); `hit` tells that it was scattered there.
struct Travel { t: f32, hit: bool, W: vec3f, m: Vol }
fn travel(far: f32) -> Travel {
	var r: Travel; r.t = far; r.W = vec3f(1.);
	let end = min(far, g.vol_far); let n = pieces(end); let all = p.T.x + p.T.y + p.T.z; if (n == 0. || all <= 0.) { return r; }
	let pc = p.T / all; let u = rnd(); let j = rnd1(); var c = 0u; if (u.x > pc.x) { c = 1u; if (u.x > pc.x + pc.y) { c = 2u; } }
	var left = -log(max(1. - u.y, 1e-9)); var tr = vec3f(1.); var ts = vec3f(1.); let dt = end / n;
	for (var k = 0.; k < n; k += 1.) {
		let m = medium(p.o + p.d * ((k + j) * dt), p.d); let ss = m.scatter; let st = ss + m.absorb; var dx = dt;
		let hit = ss[c] * dt >= left; if (hit) { dx = left / ss[c]; } else { left -= ss[c] * dt; }
		let P = max(dot(pc, ts), 1e-20);
#if GROUPS
		source = WORLD_GROUP;
#if VOLUMES
		if (vn > 0u) { source = insts[vs[vn - 1u].inst].flags >> 8u; }
#endif
#endif
		if (max3(m.emit) > 0.) { give(p.T * limit(m.emit * (tr / P) * swell((st - dot(pc, ss)) * dx) * dx), 0u); }
		tr *= exp(-st * dx); ts *= exp(-ss * dx);
		if (hit) { r.t = k * dt + dx; r.hit = true; r.m = m; r.W = tr * ss / max(dot(pc, ss * ts), 1e-20); return r; }
		if (max3(tr) < 1e-6) { r.W = vec3f(0.); return r; }
	}
	r.W = tr / max(dot(pc, ts), 1e-20); return r;
}
#endif
