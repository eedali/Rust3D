// A few samples per pixel, a moving view, and still a quiet picture: light found in earlier pictures is looked up where
// each surface was then, added to the new samples, and what noise is left is smoothed along surfaces.
// After "Spatiotemporal Variance-Guided Filtering" (Schied et al. 2017) and "Temporal Reprojection Anti-Aliasing" (Karis 2014).
struct Eye { pos: vec3f, tan: f32, x: vec3f, kind: u32, y: vec3f, pad: u32, z: vec3f, ratio: f32, shift: vec2f, res: vec2u }
struct U {
	now: Eye, old: Eye,
	k: f32,        // 1 / samples in the film
	samples: f32,
	cap: f32,      // most samples the past may count for
	loose: f32,    // how far the past may lie outside of what is seen now, in standard deviations; 0 = anywhere
	first: u32,    // there is no past
	moved: u32,    // things moved: `moves` counts
	step: u32,
	last: u32,
}
// what is known about a pixel from one picture to the next
struct Px { light: vec3f, n: f32, pos: vec3f, id: f32, normal: vec3f, m2: f32, albedo: vec3f, cover: f32 }
@group(0) @binding(0) var<uniform> u: U;
@group(0) @binding(1) var<storage, read> film: array<vec4f>;
@group(0) @binding(2) var<storage, read> past: array<Px>;
@group(0) @binding(3) var<storage, read_write> next: array<Px>;
@group(0) @binding(4) var<storage, read> source: array<vec2u>;       // light and its noise as half floats
@group(0) @binding(5) var<storage, read_write> into: array<vec2u>;
@group(0) @binding(6) var<storage, read> moves: array<mat3x4f>;
@group(0) @binding(7) var<storage, read> shown: array<vec4f>;        // the finished picture before
@group(0) @binding(8) var<storage, read_write> slim: array<vec2u>;   // distance, direction and roughness of the surface
@group(0) @binding(9) var<storage, read_write> picture: array<vec4f>;

fn lum(c: vec3f) -> f32 { return dot(c, vec3f(.2126, .7152, .0722)); }
fn cell(p: vec2i, res: vec2u) -> u32 { return u32(p.y) * res.x + u32(p.x); }
fn part(id: f32) -> u32 { return u32(id); }
fn rough(id: f32) -> f32 { return fract(id) / .9; }
fn half4(v: vec4f) -> vec2u { let c = clamp(v, vec4f(0.), vec4f(6e4)); return vec2u(pack2x16float(c.xy), pack2x16float(c.zw)); }
fn full4(v: vec2u) -> vec4f { return vec4f(unpack2x16float(v.x), unpack2x16float(v.y)); }
fn pack_dir(n: vec3f, r: f32) -> u32 {
	var q = n.xy / (abs(n.x) + abs(n.y) + abs(n.z)); if (n.z < 0.) { q = (1. - abs(q.yx)) * select(vec2f(-1.), vec2f(1.), q >= vec2f(0.)); }
	let i = vec2u(clamp(q * .5 + .5, vec2f(0.), vec2f(1.)) * 4095. + .5); return i.x | i.y << 12u | u32(clamp(r, 0., 1.) * 255. + .5) << 24u;
}
fn dir_of(v: u32) -> vec3f {
	let q = vec2f(vec2u(v, v >> 12u) & vec2u(4095u)) / 4095. * 2. - 1.; var n = vec3f(q, 1. - abs(q.x) - abs(q.y));
	let t = max(-n.z, 0.); n = vec3f(n.xy - select(vec2f(-t), vec2f(t), n.xy >= vec2f(0.)), n.z); return normalize(n);
}
// colour of the surface: what is left is light, which changes slowly
fn bare(a: vec3f) -> vec3f { return max(a, vec3f(.02)); }

// where a point of the world is in the picture, in pixels from its top left; z = distance, 0 = behind the eye
fn place(e: Eye, P: vec3f) -> vec3f {
	let v = P - e.pos; let d = dot(v, e.z); var q = vec2f(dot(v, e.x), dot(v, e.y));
	if (e.kind == 0u) { if (d <= 0.) { return vec3f(0.); } q /= d; }
	let r = vec2f(e.res); let s = (q / e.tan - e.shift * 2.) / vec2f(1., r.y / r.x);
	return vec3f((s.x + 1.) * .5 * r.x, r.y - (s.y + 1.) * .5 * r.y, max(d, 1e-6));
}
// the way through the middle of a pixel: a point at distance d is at a + b * d
struct Way { a: vec3f, b: vec3f }
fn way(px: vec2i) -> Way {
	let e = u.now; let r = vec2f(e.res); let s = vec2f((f32(px.x) + .5) / r.x * 2. - 1., (r.y - f32(px.y) - .5) / r.y * 2. - 1.);
	let q = (s * vec2f(1., r.y / r.x) + e.shift * 2.) * e.tan; let v = e.x * q.x + e.y * q.y;
	if (e.kind == 0u) { return Way(e.pos, e.z + v); }
	return Way(e.pos + v, e.z);
}

@compute @workgroup_size(8, 8)
fn begin(@builtin(global_invocation_id) at: vec3u) {
	let res = u.now.res; if (any(at.xy >= res)) { return; }
	let i = at.y * res.x + at.x; let g = film[res.x * res.y * 3u + i];
	if (g.w == 0.) { slim[i] = vec2u(0u); into[i] = half4(vec4f(film[i * 3u].xyz * u.k, 0.)); return; }
	let c = film[i * 3u].xyz * u.k / bare(film[i * 3u + 1u].xyz * u.k);
	let sum = film[i * 3u + 2u].xyz; let N = sum / max(length(sum), 1e-6);
	// the ray went through some place in the pixel; the surface is wanted in its middle
	let w = way(vec2i(at.xy)); let d0 = dot(g.xyz - u.now.pos, u.now.z); let k = dot(w.b, N); var d = d0;
	if (abs(k) > .02) { d = clamp(dot(g.xyz - w.a, N) / k, d0 * .9, d0 * 1.1); }
	slim[i] = vec2u(bitcast<u32>(max(d, 1e-9)), pack_dir(N, rough(g.w))); into[i] = half4(vec4f(c, 0.));
}

@compute @workgroup_size(8, 8)
fn blend(@builtin(global_invocation_id) at: vec3u) {
	let res = u.now.res; if (any(at.xy >= res)) { return; }
	let i = at.y * res.x + at.x; let px = vec2i(at.xy); let me = slim[i];
	var o: Px; o.id = film[res.x * res.y * 3u + i].w; o.cover = film[i * 3u].w * u.k; o.n = u.samples;
	if (me.x == 0u) { // nothing there: the sky has no noise
		o.light = full4(source[i]).xyz; o.albedo = vec3f(1.); next[i] = o; into[i] = source[i]; return;
	}
	let way = way(px); o.pos = way.a + way.b * bitcast<f32>(me.x); o.normal = dir_of(me.y); o.albedo = film[i * 3u + 1u].xyz * u.k;
	// ---- what the surroundings say
	var c = full4(source[i]).xyz; var mean = vec3f(0.); var sq = vec3f(0.); var w = 0.; var top = 0.;
	for (var y = -3; y <= 3; y++) { for (var x = -3 + ((y + 3) & 1); x <= 3; x += 2) {
		let q = px + vec2i(x, y); if (any(q < vec2i(0)) || any(q >= vec2i(res))) { continue; }
		let j = cell(q, res); let f = slim[j]; if (f.x == 0u || dot(dir_of(f.y), o.normal) < .8) { continue; }
		let v = full4(source[j]).xyz; if (x != 0 || y != 0) { top = max(top, lum(v)); }
		mean += v; sq += v * v; w += 1.;
	} }
	mean /= max(w, 1.); let sd = sqrt(max(sq / max(w, 1.) - mean * mean, vec3f(0.)));
	// a single glowing pixel would be dragged along for many pictures
	if (w > 6.) { let l = lum(c); let most = mix(top, lum(mean) + 3. * lum(sd), .5); if (l > most) { c *= most / l; } }
	o.light = c; let l = lum(c); o.m2 = l * l;
	// ---- the past
	if (u.first == 0u) {
		var P = o.pos; var N = o.normal;
		if (u.moved != 0u) { let m = moves[part(o.id) - 1u]; P = vec4f(P, 1.) * m; N = normalize(vec4f(N, 0.) * m); }
		let was = place(u.old, P); let d = was.xy - .5; let base = floor(d); let f = d - base;
		var sum = Px(); var ws = 0.; let tol = was.z * .01;
		if (was.z > 0. || u.old.kind != 0u) {
			for (var k = 0u; k < 4u; k++) {
				let q = vec2i(base) + vec2i(vec2u(k & 1u, k >> 1u)); if (any(q < vec2i(0)) || any(q >= vec2i(u.old.res))) { continue; }
				let j = cell(q, u.old.res); let id = past[j].id; let v = past[j].pos - P; let n = past[j].normal;
				if (id == 0. || part(id) != part(o.id) && u.moved == 0u && length(v) > tol) { continue; }
				if (abs(dot(v, N)) > tol + .25 * length(v) || dot(n, N) < .75) { continue; }
				let h = past[j]; let b = select(1. - f.x, f.x, (k & 1u) != 0u) * select(1. - f.y, f.y, k > 1u);
				sum.light += h.light * b; sum.n += h.n * b; sum.m2 += h.m2 * b; sum.albedo += h.albedo * b; sum.cover += h.cover * b; ws += b;
			}
		}
		if (ws > .01) {
			let r = rough(o.id); var old = sum.light / ws; var n = sum.n / ws;
			// mirrors show things that move in their own way: trust the past less, and keep it near what is seen now
			let sharp = 1. - smoothstep(.3, .6, r);
			var k = u.loose; if (sharp > 0.) { let s = mix(6., 1., sharp); k = select(min(k, s), s, k == 0.); }
			if (k > 0. && w > 6.) {
				let e = sd * k + mean * .05; let c0 = clamp(old, mean - e, mean + e);
				// the further off it was, the less it counts
				let far = lum(abs(c0 - old)) / max(lum(e), 1e-6); n /= 1. + 2. * far; old = c0;
			}
			n = min(n, exp2(mix(log2(u.cap), 1.3, sharp))); let a = u.samples / (n + u.samples);
			o.light = mix(old, o.light, a); o.m2 = mix(sum.m2 / ws, o.m2, a); o.n = n + u.samples;
			// patterns settle as well
			let t = max(a, .08); o.albedo = mix(sum.albedo / ws, o.albedo, t); o.cover = mix(sum.cover / ws, o.cover, t);
		}
	}
	// ---- noise that is left: from the past where it is long enough, else from the surroundings
	let m = lum(o.light); var v = max(o.m2 - m * m, 0.); let s = lum(sd);
	v = mix(s * s, v, smoothstep(3., 10., o.n / max(u.samples, 1.)));
	next[i] = o; into[i] = half4(vec4f(o.light, sqrt(v * u.samples / o.n)));
}

// One round over neighbours `step` pixels apart. The fourth number is the noise as a standard deviation.
@compute @workgroup_size(8, 8)
fn smoothed(@builtin(global_invocation_id) at: vec3u) {
	let res = u.now.res; if (any(at.xy >= res)) { return; }
	let i = at.y * res.x + at.x; let px = vec2i(at.xy); let me = slim[i]; let c = full4(source[i]);
	if (me.x == 0u) { into[i] = half4(vec4f(c.xyz, select(0., next[i].cover, u.last != 0u))); return; }
	// a calmer estimate of the noise than one pixel gives
	var va = c.w * 2.; var vw = 2.;
	for (var k = 0u; k < 4u; k++) {
		let q = px + select(vec2i(0, i32(k) * 2 - 5), vec2i(i32(k) * 2 - 1, 0), k < 2u); if (any(q < vec2i(0)) || any(q >= vec2i(res))) { continue; }
		va += unpack2x16float(source[cell(q, res)].y).y; vw += 1.;
	}
	let l = lum(c.xyz); let sl = 3. * va / vw + 1e-4 + l * .002;
	let N = dir_of(me.y); let d = bitcast<f32>(me.x); let mine = way(px); let P = mine.a + mine.b * d;
	let sharp = 1. - smoothstep(.12, .45, f32(me.y >> 24u) / 255.); let pn = mix(48., 256., sharp);
	let foot = select(d, 1., u.now.kind != 0u) * u.now.tan * 2. / f32(res.x); let near = 1. / (foot * f32(u.step) * 1.5 + 1e-9);
	var sum = c.xyz; var w = 1.; var noise = c.w * c.w; let wide = select(1, 2, u.step == 1u);
	for (var y = -wide; y <= wide; y++) { for (var x = -wide; x <= wide; x++) {
		if (x == 0 && y == 0) { continue; }
		let q = px + vec2i(x, y) * i32(u.step); if (any(q < vec2i(0)) || any(q >= vec2i(res))) { continue; }
		let j = cell(q, res); let g = slim[j]; if (g.x == 0u) { continue; }
		let t = way(q); let plane = abs(dot(t.a + t.b * bitcast<f32>(g.x) - P, N)) * near; let o = full4(source[j]);
		let kr = array<f32, 3>(1., .6667, .1667);
		let b = kr[abs(x)] * kr[abs(y)] * pow(max(dot(dir_of(g.y), N), 0.), pn) * exp(-plane - abs(lum(o.xyz) - l) / sl);
		sum += o.xyz * b; noise += o.w * o.w * b * b; w += b;
	} }
	let r = sum / w;
	if (u.last != 0u) { into[i] = half4(vec4f(r * bare(next[i].albedo), next[i].cover)); } else { into[i] = half4(vec4f(r, sqrt(noise) / w)); }
}

// Edges: what the picture before showed there, as far as it is possible beside what is seen now.
@compute @workgroup_size(8, 8)
fn settle(@builtin(global_invocation_id) at: vec3u) {
	let res = u.now.res; if (any(at.xy >= res)) { return; }
	let i = at.y * res.x + at.x; let px = vec2i(at.xy); let c = full4(source[i]);
	picture[i] = c; if (u.first != 0u) { return; }
	// the nearest surface round about leads the way, so that edges move with what is in front
	var best = 1e30; var g = i; var m = vec4f(0.); var q2 = vec4f(0.); var w = 0.;
	for (var y = -1; y <= 1; y++) { for (var x = -1; x <= 1; x++) {
		let q = px + vec2i(x, y); if (any(q < vec2i(0)) || any(q >= vec2i(res))) { continue; }
		let j = cell(q, res); let v = full4(source[j]); let t = vec4f(v.xyz / (1. + lum(v.xyz)), v.w); m += t; q2 += t * t; w += 1.;
		if (slim[j].x != 0u) { let d = bitcast<f32>(slim[j].x); if (d < best) { best = d; g = j; } }
	} }
	if (best == 1e30) { return; }
	m /= w; let sd = sqrt(max(q2 / w - m * m, vec4f(0.)));
	let p = next[g].pos; var P = p; if (u.moved != 0u) { P = vec4f(P, 1.) * moves[part(next[g].id) - 1u]; }
	let was = place(u.old, P).xy - place(u.now, p).xy + vec2f(px); let old = u.old.res;
	if (any(was < vec2f(0.)) || any(was > vec2f(old) - 1.)) { return; }
	let b = floor(was); let f = was - b; let hi = vec2i(old) - 1; let b0 = vec2i(b);
	var h = mix(mix(shown[cell(b0, old)], shown[cell(min(b0 + vec2i(1, 0), hi), old)], f.x), mix(shown[cell(min(b0 + vec2i(0, 1), hi), old)], shown[cell(min(b0 + 1, hi), old)], f.x), f.y);
	h = vec4f(h.xyz / (1. + lum(h.xyz)), h.w); h = clamp(h, m - sd * 1.25, m + sd * 1.25);
	let a = max(.1, u.samples / (u.samples + 9.)); let o = mix(h, vec4f(c.xyz / (1. + lum(c.xyz)), c.w), a);
	picture[i] = vec4f(o.xyz / max(1. - lum(o.xyz), 1e-4), o.w);
}
