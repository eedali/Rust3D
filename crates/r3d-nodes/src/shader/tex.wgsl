// Procedural textures and colour maths. crates/r3d-nodes/src/tex holds the same functions for the processor: change both.
//@ hash4i: mixh
fn hash4i(p: vec4i) -> vec4f {
	let q = bitcast<vec4u>(p) * vec4u(73856093u, 19349663u, 83492791u, 39916801u);
	let a = mixh(q.x ^ q.y ^ q.z ^ q.w); let b = mixh(a + 0x9e3779b9u); let c = mixh(b + 0x7f4a7c15u); let d = mixh(c + 0x94d049bbu);
	return vec4f(vec4u(a, b, c, d) >> vec4u(8u)) / 16777216.;
}
//@ jenkins:
// Random numbers for places, chosen so that textures have their spots where the reference has them (see tex/hash.rs).
// Bob Jenkins' lookup3 (public domain) for one to four words; the forms with a v work on four at a time.
fn jrot(x: u32, k: u32) -> u32 { return (x << k) | (x >> (32u - k)); }
fn jend(a0: u32, b0: u32, c0: u32) -> u32 {
	var a = a0; var b = b0; var c = (c0 ^ b) - jrot(b, 14u); a = (a ^ c) - jrot(c, 11u); b = (b ^ a) - jrot(a, 25u); c = (c ^ b) - jrot(b, 16u);
	a = (a ^ c) - jrot(c, 4u); b = (b ^ a) - jrot(a, 14u); return (c ^ b) - jrot(b, 24u);
}
fn jrotv(x: vec4u, k: u32) -> vec4u { return (x << vec4u(k)) | (x >> vec4u(32u - k)); }
fn jendv(a0: vec4u, b0: vec4u, c0: vec4u) -> vec4u {
	var a = a0; var b = b0; var c = (c0 ^ b) - jrotv(b, 14u); a = (a ^ c) - jrotv(c, 11u); b = (b ^ a) - jrotv(a, 25u); c = (c ^ b) - jrotv(b, 16u);
	a = (a ^ c) - jrotv(c, 4u); b = (b ^ a) - jrotv(a, 14u); return (c ^ b) - jrotv(b, 24u);
}
struct Jv { a: vec4u, b: vec4u, c: vec4u }
fn jmixv(a0: vec4u, b0: vec4u, c0: vec4u) -> Jv {
	var a = a0; var b = b0; var c = c0; a = (a - c) ^ jrotv(c, 4u); c += b; b = (b - a) ^ jrotv(a, 6u); a += c; c = (c - b) ^ jrotv(b, 8u); b += a;
	a = (a - c) ^ jrotv(c, 16u); c += b; b = (b - a) ^ jrotv(a, 19u); a += c; c = (c - b) ^ jrotv(b, 4u); b += a; return Jv(a, b, c);
}
fn white1(x: f32) -> f32 { return f32(jend(bitcast<u32>(x) + 0xdeadbf00u, 0xdeadbf00u, 0xdeadbf00u)) * 2.3283064e-10; }
fn white2(p: vec2f) -> f32 { let k = bitcast<vec2u>(p) + 0xdeadbf04u; return f32(jend(k.x, k.y, 0xdeadbf04u)) * 2.3283064e-10; }
fn white3(p: vec3f) -> f32 { let k = bitcast<vec3u>(p) + 0xdeadbf08u; return f32(jend(k.x, k.y, k.z)) * 2.3283064e-10; }
fn white4v(x: vec4f, y: vec4f, z: vec4f, w: vec4f) -> vec4f { // four hashes of four numbers each
	let s = 0xdeadbf0cu; let m = jmixv(bitcast<vec4u>(x) + s, bitcast<vec4u>(y) + s, bitcast<vec4u>(z) + s); return vec4f(jendv(m.a + bitcast<vec4u>(w), m.b, m.c)) * 2.3283064e-10;
}
//@ white: jenkins
// Value and colour of white noise: the value is the first number.
fn white_1(x: f32) -> vec3f { return vec3f(white1(x), white2(vec2f(x, 1.)), white2(vec2f(x, 2.))); }
fn white_2(p: vec2f) -> vec3f { return vec3f(white2(p), white3(vec3f(p, 1.)), white3(vec3f(p, 2.))); }
fn white_3(p: vec3f) -> vec3f { return vec3f(white3(p), white4v(vec4f(p.x), vec4f(p.y), vec4f(p.z), vec4f(1., 2., 0., 0.)).xy); }
fn white_4(p: vec4f) -> vec3f { return white4v(p.xzwx, p.yxzx, p.zwyx, p.wyxx).xyz; }
//@ perlin1: jenkins
// Gradient noise with the gradients of Open Shading Language (BSD-3-Clause, see NOTICE), about -1 to 1. Far out it repeats before the numbers get too coarse.
fn perlin1(p: f32) -> f32 {
	let q = p % 100000. + select(0., .5, abs(p) >= 1e6); let i = floor(q); let f = q - i; let u = f * f * f * (f * (f * 6. - 15.) + 10.); let k = bitcast<u32>(i32(i)) + 0xdeadbf00u;
	let h = vec2u(jend(k, 0xdeadbf00u, 0xdeadbf00u), jend(k + 1u, 0xdeadbf00u, 0xdeadbf00u)); let g = 1. + vec2f(h & vec2u(7u)); let v = select(g, -g, (h & vec2u(8u)) != vec2u(0u)) * vec2f(f, f - 1.);
	return mix(v.x, v.y, u) * .25;
}
//@ perlin2: jenkins
fn perlin2(p: vec2f) -> f32 {
	let q = p % 100000. + select(vec2f(0.), vec2f(.5), abs(p) >= vec2f(1e6)); let i = floor(q); let f = q - i; let u = f * f * f * (f * (f * 6. - 15.) + 10.); let c = bitcast<vec2u>(vec2i(i)) + 0xdeadbf04u;
	let h = jendv(vec4u(c.x, c.x + 1u, c.x, c.x + 1u), vec4u(c.y, c.y, c.y + 1u, c.y + 1u), vec4u(0xdeadbf04u)); let x = vec4f(f.x, f.x - 1., f.x, f.x - 1.); let y = vec4f(f.y, f.y, f.y - 1., f.y - 1.);
	let near = (h & vec4u(4u)) == vec4u(0u); let v = flipv(select(y, x, near), h) + flipv(2. * select(x, y, near), h >> vec4u(1u));
	let w = mix(v.xz, v.yw, u.x); return mix(w.x, w.y, u.y) * .6616;
}
fn flipv(x: vec4f, h: vec4u) -> vec4f { return bitcast<vec4f>(bitcast<vec4u>(x) ^ (h << vec4u(31u))); } // the lowest bit turns the sign
//@ perlin3: perlin2
fn grad3v(h: vec4u, x: vec4f, y: vec4f, z: vec4f) -> vec4f {
	let v = select(select(z, x, (h & vec4u(13u)) == vec4u(12u)), y, (h & vec4u(12u)) == vec4u(0u)); return flipv(select(y, x, (h & vec4u(8u)) == vec4u(0u)), h) + flipv(v, h >> vec4u(1u));
}
fn perlin3(p: vec3f) -> f32 {
	let q = p % 100000. + select(vec3f(0.), vec3f(.5), abs(p) >= vec3f(1e6)); let i = floor(q); let f = q - i; let u = f * f * f * (f * (f * 6. - 15.) + 10.); let c = bitcast<vec3u>(vec3i(i)) + 0xdeadbf08u;
	let a = vec4u(c.x, c.x + 1u, c.x, c.x + 1u); let b = vec4u(c.y, c.y, c.y + 1u, c.y + 1u); let x = vec4f(f.x, f.x - 1., f.x, f.x - 1.); let y = vec4f(f.y, f.y, f.y - 1., f.y - 1.);
	let v = mix(grad3v(jendv(a, b, vec4u(c.z)), x, y, vec4f(f.z)), grad3v(jendv(a, b, vec4u(c.z + 1u)), x, y, vec4f(f.z - 1.)), u.z);
	let w = mix(v.xz, v.yw, u.x); return mix(w.x, w.y, u.y) * .982;
}
//@ perlin4: perlin2
fn grad4v(h: vec4u, x: vec4f, y: vec4f, z: vec4f, w: vec4f) -> vec4f {
	let e = h & vec4u(31u); return flipv(select(y, x, e < vec4u(24u)), h) + flipv(select(z, y, e < vec4u(16u)), h >> vec4u(1u)) + flipv(select(w, z, e < vec4u(8u)), h >> vec4u(2u));
}
fn perlin4(p: vec4f) -> f32 {
	let q = p % 100000. + select(vec4f(0.), vec4f(.5), abs(p) >= vec4f(1e6)); let i = floor(q); let f = q - i; let u = f * f * f * (f * (f * 6. - 15.) + 10.); let c = bitcast<vec4u>(vec4i(i));
	let a = vec4u(c.x, c.x + 1u, c.x, c.x + 1u) + 0xdeadbf0cu; let b = vec4u(c.y, c.y, c.y + 1u, c.y + 1u) + 0xdeadbf0cu; let x = vec4f(f.x, f.x - 1., f.x, f.x - 1.); let y = vec4f(f.y, f.y, f.y - 1., f.y - 1.);
	var z = array(vec4f(0.), vec4f(0.));
	for (var k = 0u; k < 2u; k++) {
		let m = jmixv(a, b, vec4u(c.z + k + 0xdeadbf0cu)); let g = f.z - f32(k);
		z[k] = mix(grad4v(jendv(m.a + c.w, m.b, m.c), x, y, vec4f(g), vec4f(f.w)), grad4v(jendv(m.a + c.w + 1u, m.b, m.c), x, y, vec4f(g), vec4f(f.w - 1.)), u.w);
	}
	let v = mix(z[0], z[1], u.z); let w = mix(v.xz, v.yw, u.x); return mix(w.x, w.y, u.y) * .8344;
}

//@ pcg:
// Jarzynski and Olano, Hash Functions for GPU Rendering (JCGT 9(3), 2020), with a shift that keeps the sign.
fn pcg_fold(v: vec4u) -> vec4u { return v ^ bitcast<vec4u>(bitcast<vec4i>(v) >> vec4u(16u)); }
fn pcg_unit(v: vec4u) -> vec4f { return vec4f(v & vec4u(0x7fffffffu)) * 4.656613e-10; }
fn pcg2(p: vec2i) -> vec4f {
	var v = bitcast<vec2u>(p) * 1664525u + 1013904223u; v.x += v.y * 1664525u; v.y += v.x * 1664525u; v = pcg_fold(vec4u(v, 0u, 0u)).xy; v.x += v.y * 1664525u; v.y += v.x * 1664525u; return pcg_unit(vec4u(v, 0u, 0u));
}
fn pcg3(p: vec3i) -> vec4f {
	var v = bitcast<vec3u>(p) * 1664525u + 1013904223u; v.x += v.y * v.z; v.y += v.z * v.x; v.z += v.x * v.y; v = pcg_fold(vec4u(v, 0u)).xyz; v.x += v.y * v.z; v.y += v.z * v.x; v.z += v.x * v.y; return pcg_unit(vec4u(v, 0u));
}
fn pcg4(p: vec4i) -> vec4f {
	var v = bitcast<vec4u>(p) * 1664525u + 1013904223u; v.x += v.y * v.w; v.y += v.z * v.x; v.z += v.x * v.y; v.w += v.y * v.z; v = pcg_fold(v); v.x += v.y * v.w; v.y += v.z * v.x; v.z += v.x * v.y; v.w += v.y * v.z; return pcg_unit(v);
}
//@ voro:
struct Voro { d: f32, c: vec3f, p: vec4f }
fn voro_len(v: vec4f, metric: u32, e: f32) -> f32 {
	let a = abs(v);
	switch (metric) {
		case 1u: { return a.x + a.y + a.z + a.w; }
		case 2u: { return max(max(a.x, a.y), max(a.z, a.w)); }
		case 3u: { let q = pow(a, vec4f(e)); return pow(q.x + q.y + q.z + q.w, 1. / e); }
		default: { return length(v); }
	}
}
fn voro_mid(i: i32) -> i32 { return select(-(i + 1) / 2, i / 2, (i & 1) == 0); } // 0, -1, 1, -2, 2
//@ voro1: voro white
// Place of the point of a cell, 0 to 1 on every axis, and its colour.
fn cell1(c: vec4i) -> vec4f { return vec4f(white1(f32(c.x)), 0., 0., 0.); }
fn tint1(c: vec4i) -> vec3f { return white_1(f32(c.x)); }
//@ voro2: voro pcg
fn cell2(c: vec4i) -> vec4f { return pcg2(c.xy); }
fn tint2(c: vec4i) -> vec3f { return pcg3(vec3i(c.xy, 0)).xyz; }
//@ voro3: voro pcg
fn cell3(c: vec4i) -> vec4f { return pcg3(c.xyz); }
fn tint3(c: vec4i) -> vec3f { return pcg3(c.xyz).xyz; }
//@ voro4: voro pcg
fn cell4(c: vec4i) -> vec4f { return pcg4(c); }
fn tint4(c: vec4i) -> vec3f { return pcg4(c).xyz; }

//@ wave:
fn wave_shape(n: f32, profile: u32) -> f32 {
	if (profile == 0u) { return .5 + .5 * sin(n - 1.5707963); }
	let t = n / 6.2831853; let f = t - floor(t);
	return select(2. * abs(f - floor(f + .5)), f, profile == 1u);
}
//@ magic:
// Sines one after the other, as many as the depth.
fn magic(v: vec3f, depth: i32, d: f32) -> vec3f {
	if (d == 0.) { return vec3f(.5); } let p = v * 5.; var c = vec3f(sin(p.x + p.y + p.z), cos(p.y - p.x - p.z), -cos(p.z - p.x - p.y)); if (depth > 0) { c *= d; }
	if (depth > 0) { c.y = -cos(c.x - c.y + c.z) * d; } if (depth > 1) { c.x = cos(c.x - c.y - c.z) * d; } if (depth > 2) { c.z = -sin(c.x + c.y + c.z) * d; } if (depth > 3) { c.x = -cos(c.x - c.y + c.z) * d; }
	if (depth > 4) { c.y = sin(c.x - c.y - c.z) * d; } if (depth > 5) { c.y = -cos(c.x - c.y - c.z) * d; } if (depth > 6) { c.x = cos(c.x + c.y + c.z) * d; } if (depth > 7) { c.z = sin(c.x + c.y - c.z) * d; }
	if (depth > 8) { c.x = -cos(c.x + c.y - c.z) * d; } if (depth > 9) { c.y = -sin(c.x - c.y + c.z) * d; }
	return .5 - c / (2. * d);
}
//@ gradient:
fn gradient(p: vec3f, kind: u32) -> f32 {
	switch (kind) {
		case 1u: { let r = clamp(p.x, 0., 1.); return r * r; }
		case 2u: { let r = clamp(p.x, 0., 1.); return r * r * (3. - 2. * r); }
		case 3u: { return clamp((p.x + p.y) * .5, 0., 1.); }
		case 4u: { return max(1. - length(p), 0.); }
		case 5u: { let r = max(1. - length(p), 0.); return r * r; }
		case 6u: { return atan2(p.y, p.x) / 6.2831853 + .5; }
		default: { return clamp(p.x, 0., 1.); }
	}
}
//@ brick:
struct Brick { tint: f32, mortar: f32 }
fn brick_rnd(v: i32) -> f32 { let a = (bitcast<u32>(v) + 1013u) & 0x7fffffffu; let n = (a >> 13u) ^ a; return f32((n * (n * n * 60493u + 19990303u) + 1376312589u) & 0x7fffffffu) * 4.656613e-10; }
fn brick(p: vec3f, offset: f32, every: i32, squash: f32, squash_every: i32, mortar: f32, smooth_: f32, bias: f32, width: f32, height: f32) -> Brick {
	let row = i32(floor(p.y / height)); var w = width; var off = 0.;
	if (every > 0 && squash_every > 0) {
		if (((row % squash_every) + squash_every) % squash_every == 0) { w *= squash; }
		if (((row % every) + every) % every == 0) { off = w * offset; }
	}
	let col = i32(floor((p.x + off) / w)); let x = p.x + off - w * f32(col); let y = p.y - height * f32(row);
	var o: Brick; o.tint = clamp(brick_rnd((row << 16u) + (col & 0xffff)) + bias, 0., 1.);
	let near = min(min(x, y), min(w - x, height - y));
	if (near >= mortar) { o.mortar = 0.; } else if (smooth_ <= 0.) { o.mortar = 1.; } else { let t = clamp((1. - near / mortar) / smooth_, 0., 1.); o.mortar = t * t * (3. - 2. * t); }
	return o;
}
//@ gabor: jenkins
// Sparse convolution of Gabor kernels, eight per cell, summed as phasors (Lagae et al. 2009; Tavernier et al. 2019): strength and phase come out apart.
fn gabor_wave(d: f32, r2: f32, freq: f32, side: f32) -> vec2f { // the window ends softly at one cell, so nothing pops at the borders
	let ph = 6.2831853 * max(freq, .001) * d; return vec2f(cos(ph), sin(ph)) * (exp(-3.1415927 * r2) * (.5 + .5 * cos(3.1415927 * r2)) * select(1., -1., side < .5));
}
fn gabor2(p: vec2f, freq: f32, iso: f32, angle: f32) -> vec2f {
	let c = floor(p); var s = vec2f(0.);
	for (var j = -1; j <= 1; j++) { for (var i = -1; i <= 1; i++) {
		let q = c + vec2f(f32(i), f32(j));
		for (var n = 0; n < 8; n++) {
			let k = f32(n) * 3.; let d = p - (q + vec2f(white3(vec3f(q, k + 1.)), white3(vec3f(k + 1., q)))); let r2 = dot(d, d); if (r2 >= 1.) { continue; }
			let a = angle + (white3(vec3f(q, k)) - .5) * 3.1415927 * iso; s += gabor_wave(d.x * cos(a) + d.y * sin(a), r2, freq, white3(vec3f(q, k + 2.)));
		}
	} }
	return s / 6.;
}
fn gabor3(p: vec3f, freq: f32, iso: f32, dir: vec3f) -> vec2f {
	let c = floor(p); var s = vec2f(0.); let l = length(dir); let v = select(vec3f(0., 0., 1.), dir / l, l > 0.); let up = acos(clamp(v.z, -1., 1.)); var round_ = 0.; if (any(v.xy != vec2f(0.))) { round_ = atan2(v.y, v.x); }
	for (var h = -1; h <= 1; h++) { for (var j = -1; j <= 1; j++) { for (var i = -1; i <= 1; i++) {
		let q = c + vec3f(f32(i), f32(j), f32(h));
		for (var n = 0; n < 8; n++) {
			let k = f32(n) * 3.; let e = k + 1.; let x = white4v(vec4f(q.xz, e, q.x), vec4f(q.yxz, q.y), vec4f(q.z, e, q.yz), vec4f(e, q.yx, k + 2.)); let d = p - (q + x.xyz); let r2 = dot(d, d); if (r2 >= 1.) { continue; }
			let t = white4v(q.xzxx, q.yxxx, vec4f(q.z, k, 0., 0.), vec4f(k, q.y, 0., 0.)); let a = up + t.x * 3.1415927 * iso; let b = round_ + t.y * 3.1415927 * iso;
			s += gabor_wave(dot(d, vec3f(sin(a) * cos(b), sin(a) * sin(b), cos(a))), r2, freq, x.w);
		}
	} } }
	return s / 5.0453785;
}

//@ sky:
// Clear daylight after Preetham, Shirley and Smits (1999), with the sun as a disk. k = 3 rows of 5 coefficients, zenith, sun, light of the sun.
fn perez(k: u32, th: f32, g: f32) -> f32 { let a = mp(k); let b = mp(k + 1u); let c = mp(k + 2u); let d = mp(k + 3u); let e = mp(k + 4u); let q = cos(g); return (1. + a * exp(b / max(cos(th), .01))) * (1. + c * exp(d * g) + e * q * q); }
fn sky_light(v: vec3f, k: u32) -> vec3f {
	let d = v / max(length(v), 1e-9); let s = mp3(k + 21u); let up = acos(clamp(d.z, -1., 1.)); let th = min(up, 1.5607963); let g = acos(clamp(dot(vec3f(d.xy / max(length(d.xy), 1e-9) * sin(th), cos(th)), s), -1., 1.));
	let y = max(mp(k + 15u) * perez(k, th, g) * mp(k + 18u), 0.); let cx = mp(k + 16u) * perez(k + 5u, th, g) * mp(k + 19u); let cy = mp(k + 17u) * perez(k + 10u, th, g) * mp(k + 20u);
	let x = cx / cy * y; let z = (1. - cx - cy) / cy * y;
	let c = max(vec3f(3.2405 * x - 1.5371 * y - .4985 * z, -.9693 * x + 1.876 * y + .0416 * z, .0556 * x - .204 * y + 1.0572 * z), vec3f(0.));
	let ground = select(1., .3 * (1. - (up / 3.1415927 - .5) * 1.2), up > 1.5707963);
	return c * mp(k + 27u) * ground + select(vec3f(0.), mp3(k + 24u), dot(d, s) > mp(k + 28u) && d.z > 0.);
}
//@ sky_plain: sky
fn sky_perez(v: vec3f, k: u32) -> vec3f {
	let d = v / max(length(v), 1e-9); let th = min(acos(clamp(d.z, -1., 1.)), 1.57); let g = acos(clamp(dot(d, mp3(k + 21u)), -1., 1.));
	let y = mp(k + 15u) * perez(k, th, g) * mp(k + 18u); let cx = mp(k + 16u) * perez(k + 5u, th, g) * mp(k + 19u); let cy = mp(k + 17u) * perez(k + 10u, th, g) * mp(k + 20u);
	let x = cx / cy * y; let z = (1. - cx - cy) / cy * y;
	return max(vec3f(3.2405 * x - 1.5371 * y - .4985 * z, -.9693 * x + 1.876 * y + .0416 * z, .0556 * x - .204 * y + 1.0572 * z), vec3f(0.)) * mp3(k + 24u);
}
//@ sky_air:
// Picture of the sky from tex/air.rs: 13 numbers (sun, its radius, light at its lower and upper rim, columns, rows), then colours
fn sky_px(k: u32, w: u32, x: u32, y: u32) -> vec3f { return mp3(k + 13u + (y * w + x) * 3u); }
fn sky_air(v: vec3f, k: u32) -> vec3f {
	let d = v / max(length(v), 1e-9); let s = mp3(k); let w = u32(mp(k + 10u)); let h = u32(mp(k + 11u));
	let az = acos(clamp(dot(d.xy / max(length(d.xy), 1e-9), s.xy / max(length(s.xy), 1e-9)), -1., 1.)) / 3.1415927; let e = asin(clamp(d.z, -1., 1.)) / 1.5707963;
	let q = vec2f(sqrt(az) * f32(w - 1u), (sign(e) * sqrt(abs(e)) * .5 + .5) * f32(h - 1u)); let i = min(vec2u(q), vec2u(w - 2u, h - 2u)); let f = q - vec2f(i);
	let c = mix(mix(sky_px(k, w, i.x, i.y), sky_px(k, w, i.x + 1u, i.y), f.x), mix(sky_px(k, w, i.x, i.y + 1u), sky_px(k, w, i.x + 1u, i.y + 1u), f.x), f.y);
	let size = mp(k + 3u); let r = length(d - s) / max(size, 1e-9); if (r >= 1. || d.z < 0.) { return c; }
	let lo = mp3(k + 4u); return c + lo * pow(mp3(k + 7u) / lo, vec3f(clamp((d.z - s.z) / size, -1., 1.) * .5 + .5)) * 1.25 * (1. - .6 * (1. - sqrt(max(0., 1. - r * r))));
}
//@ env_uv2:
fn env_equi(d: vec3f) -> vec2f { return vec2f(fract(.5 - atan2(d.y, d.x) / 6.2831853), 1. - acos(clamp(d.z / max(length(d), 1e-9), -1., 1.)) / 3.1415927); }
fn env_ball(v: vec3f) -> vec2f { let d = v / max(length(v), 1e-9); let q = d - vec3f(0., 1., 0.); let l = length(q); return q.xz / max(l, 1e-6) * .5 * select(0., 1., l > 1e-6) + .5; }
//@ image_more:
#if TEXTURES
fn image_cubic(t: u32, q: vec2f, mode: u32) -> vec4f { // B-spline weights through four linear lookups (Sigg & Hadwiger 2005)
	if (t >= TEXTURES) { return vec4f(1., 0., 1., 1.); }
	let z = vec2f(textureDimensions(textures[t])); let p = q * z - .5; let i = floor(p); let f = p - i; let g = 1. - f;
	let w0 = g * g * g / 6.; let w1 = 2. / 3. - .5 * f * f * (2. - f); let w2 = 2. / 3. - .5 * g * g * (2. - g); let w3 = f * f * f / 6.;
	let a = w0 + w1; let b = w2 + w3; let u = (i - .5 + w1 / a) / z; let v = (i + 1.5 + w3 / b) / z;
	return (image_at(t, u, mode) * a.x + image_at(t, vec2f(v.x, u.y), mode) * b.x) * a.y + (image_at(t, vec2f(u.x, v.y), mode) * a.x + image_at(t, v, mode) * b.x) * b.y;
}
fn image_edges(t: u32, p: vec3f, n: vec3f, blend: f32, mode: u32, cubic: bool) -> vec4f { // box whose sides mix only near the edges
	let b = max(blend, 1e-4); var m = abs(n); let s = m.x + m.y + m.z; var w = ((3. - b) * m - (1. - b) * s) / (2. * b * s); let low = min(w.x, min(w.y, w.z));
	if (low < 0.) { // the weakest side is out: two are left
		if (w.x == low) { m.x = 0.; } else if (w.y == low) { m.y = 0.; } else { m.z = 0.; }
		w = select(vec3f(0.), clamp((m / (m.x + m.y + m.z) - (1. - b) * .5) / b, vec3f(0.), vec3f(1.)), m > vec3f(0.));
	}
	let q = array(select(vec2f(1. - p.y, p.z), p.yz, n.x >= 0.), select(p.xz, vec2f(1. - p.x, p.z), n.y >= 0.), select(p.yx, vec2f(1. - p.y, p.x), n.z >= 0.)); var c = vec4f(0.);
	for (var i = 0; i < 3; i++) { if (w[i] > 0.) { if (cubic) { c += w[i] * image_cubic(t, q[i], mode); } else { c += w[i] * image_at(t, q[i], mode); } } }
	return c;
}
#endif
fn map_sphere(v: vec3f) -> vec2f { let p = v * 2. - 1.; let l = length(p); return vec2f(fract(atan2(p.x, -p.y) / 6.2831853 + .5), 1. - acos(clamp(p.z / max(l, 1e-9), -1., 1.)) / 3.1415927); }
fn map_tube(v: vec3f) -> vec2f { let p = v * 2. - 1.; return vec2f(fract(atan2(p.x, -p.y) / 6.2831853 + .5), v.z); }
//@ ies:
// Strength of a lamp at k (see ies_table): a Catmull-Rom curve through the angles of the file, dark outside of them.
fn ies_find(k: u32, n: u32, x: f32) -> vec2f { // the angle before x, and how far x is to the next
	if (n < 2u) { return vec2f(0.); } var a = 0u; var b = n - 1u; for (var i = 0; i < 12 && b - a > 1u; i++) { let m = (a + b) / 2u; if (mp(k + m) <= x) { a = m; } else { b = m; } }
	return vec2f(f32(a), (x - mp(k + a)) / (mp(k + b) - mp(k + a)));
}
fn ies_curve(x: f32) -> vec4f { return vec4f(.5 * x * (x * (2. - x) - 1.), 1. + .5 * x * x * (3. * x - 5.), .5 * x * (1. + x * (4. - 3. * x)), .5 * x * x * (x - 1.)); }
fn ies_at(k: u32, w: vec3f) -> f32 {
	let nh = u32(mp(k)); let nv = u32(mp(k + 1u)); let H = k + 2u; let V = H + nh; let C = V + nv; let d = w / max(length(w), 1e-9);
	let v = acos(clamp(-d.z, -1., 1.)) * 57.29578; let h = fract((270. - atan2(d.y, d.x) * 57.29578) / 360.) * 360.;
	if (v < mp(V) - 1e-3 || v > mp(V + nv - 1u) + 1e-3 || h < mp(H) - 1e-3 || h > mp(H + nh - 1u) + 1e-3) { return 0.; }
	let a = ies_find(H, nh, h); let b = ies_find(V, nv, v); let i = i32(a.x); let j = i32(b.x); let ch = ies_curve(a.y); let cv = ies_curve(b.y); let eh = i32(nh) - 1; let ev = i32(nv) - 1; var sum = 0.;
	for (var x = 0; x < 4; x++) {
		var q = max(i + x - 1, 0); if (q > eh) { q = max(eh - 1, 0); }
		for (var y = 0; y < 4; y++) {
			var r = j + y - 1; if (r < 0) { r = select(0, min(1, ev), mp(V) == 0.); }
			sum += ch[x] * cv[y] * mp(C + u32(q) * nv + u32(min(r, ev)));
		}
	}
	return sum;
}

//@ curve:
// 257 numbers of a drawn curve over its range, straight on past the ends when asked
fn curve_at(k: u32, x: f32, lo: f32, hi: f32, extend: bool) -> f32 {
	let t = (x - lo) / (hi - lo) * 256.; let q = clamp(t, 0., 255.999); let i = u32(q); let a = mp(k + i); let b = mp(k + i + 1u);
	return mix(a, b, select(clamp(t - f32(i), 0., 1.), t - f32(i), extend));
}
//@ hsl:
fn rgb_hsl(c: vec3f) -> vec3f {
	let mx = max(c.r, max(c.g, c.b)); let mn = min(c.r, min(c.g, c.b)); let l = (mx + mn) * .5; let d = mx - mn; if (d <= 0.) { return vec3f(0., 0., l); }
	var h = 0.; if (mx == c.r) { h = (c.g - c.b) / d; } else if (mx == c.g) { h = 2. + (c.b - c.r) / d; } else { h = 4. + (c.r - c.g) / d; }
	let k = select(2. - mx - mn, mx + mn, l <= .5); return vec3f(fract(h / 6.), d / select(k, 1e-6, abs(k) < 1e-6), min(l, 1.));
}
fn hsl_rgb(c: vec3f) -> vec3f { let q = clamp(abs(fract(c.xxx + vec3f(0., 2. / 3., 1. / 3.)) * 6. - 3.) - 1., vec3f(0.), vec3f(1.)); return (q - .5) * (1. - abs(2. * c.z - 1.)) * c.y + c.z; }
//@ mix_hsv: hsv
fn mix_hue(a: vec3f, b: vec3f) -> vec3f { let q = rgb_hsv(b); if (q.y == 0.) { return a; } let p = rgb_hsv(a); return hsv_rgb(vec3f(q.x, p.y, p.z)); }
fn mix_sat(a: vec3f, b: vec3f) -> vec3f { let p = rgb_hsv(a); if (p.y == 0.) { return a; } return hsv_rgb(vec3f(p.x, rgb_hsv(b).y, p.z)); }
fn mix_val(a: vec3f, b: vec3f) -> vec3f { let p = rgb_hsv(a); return hsv_rgb(vec3f(p.x, p.y, rgb_hsv(b).z)); }
fn mix_col(a: vec3f, b: vec3f) -> vec3f { let q = rgb_hsv(b); if (q.y == 0.) { return a; } return hsv_rgb(vec3f(q.x, q.y, rgb_hsv(a).z)); }
//@ hue_sat: hsv
// `most`: largest saturation there is. In a picture it goes on, and only what falls below nothing is lost.
fn hue_sat(c: vec3f, h: f32, s: f32, v: f32, f: f32, most: f32) -> vec3f {
	let q = rgb_hsv(c); return mix(c, max(hsv_rgb(vec3f(fract(q.x + h + .5), clamp(q.y * s, 0., most), q.z * v)), vec3f(0.)), f);
}
//@ hue_mix:
// Between two hues: 0 the near way, 1 the far way, 2 clockwise, 3 counter-clockwise
fn hue_mix(a: f32, b: f32, t: f32, way: u32) -> f32 {
	var d = b - a; if (way == 0u) { d -= round(d); } else if (way == 1u) { d -= round(d); d -= select(sign(d), 1., d == 0.); } else if (way == 2u) { d = fract(d) - 1.; } else { d = fract(d); }
	return fract(a + d * t + 1.);
}
//@ ramp:
fn ramp_cubic(a: vec4f, b: vec4f, c: vec4f, d: vec4f, t: f32, spline: bool) -> vec4f {
	let t2 = t * t; let t3 = t2 * t;
	if (spline) { return (a * (1. - 3. * t + 3. * t2 - t3) + b * (4. - 6. * t2 + 3. * t3) + c * (1. + 3. * t + 3. * t2 - 3. * t3) + d * t3) / 6.; }
	let k = .71; return a * (-k * t3 + 2. * k * t2 - k * t) + b * ((2. - k) * t3 + (k - 3.) * t2 + 1.) + c * ((k - 2.) * t3 + (3. - 2. * k) * t2 + k * t) + d * (k * t3 - k * t2);
}
//@ mix_burn:
// the factor weakens the second colour, not the result
fn mix_color_burn(a: vec3f, b: vec3f, f: f32) -> vec3f { let t = 1. - f + f * b; return select(clamp(1. - (1. - a) / t, vec3f(0.), vec3f(1.)), vec3f(0.), t <= vec3f(0.)); }
fn mix_color_dodge(a: vec3f, b: vec3f, f: f32) -> vec3f { let t = 1. - f * b; return select(select(min(a / t, vec3f(1.)), vec3f(1.), t <= vec3f(0.)), vec3f(0.), a == vec3f(0.)); }
//@ blackbody:
// Kang et al. 2002, luminance 1
fn blackbody(q: f32) -> vec3f {
	let t = 1000. / clamp(q, 1667., 25000.); var x: f32; var y: f32;
	if (q < 4000.) { x = -.2661239 * t * t * t - .2343589 * t * t + .8776956 * t + .17991; } else { x = -3.0258469 * t * t * t + 2.1070379 * t * t + .2226347 * t + .24039; }
	if (q < 2222.) { y = -1.1063814 * x * x * x - 1.3481102 * x * x + 2.18555832 * x - .20219683; } else if (q < 4000.) { y = -.9549476 * x * x * x - 1.37418593 * x * x + 2.09137015 * x - .16748867; } else { y = 3.081758 * x * x * x - 5.8733867 * x * x + 3.75112997 * x - .37001483; }
	let X = x / y; let Z = (1. - x - y) / y; let c = max(vec3f(3.2404542 * X - 1.5371385 - .4985314 * Z, -.969266 * X + 1.8760108 + .041556 * Z, .0556434 * X - .2040259 + 1.0572252 * Z), vec3f(0.));
	return c / dot(c, vec3f(.2126, .7152, .0722));
}
//@ wavelength:
// Colour of light of one wavelength in nanometres (fit of the CIE 1931 observer by Wyman, Sloan and Shirley 2013)
fn lobe(x: f32, m: f32, a: f32, b: f32) -> f32 { let t = (x - m) * select(b, a, x < m); return exp(-.5 * t * t); }
fn wavelength(w: f32) -> vec3f {
	let x = 1.056 * lobe(w, 599.8, .0264, .0323) + .362 * lobe(w, 442., .0624, .0374) - .065 * lobe(w, 501.1, .049, .0382);
	let y = .821 * lobe(w, 568.8, .0213, .0247) + .286 * lobe(w, 530.9, .0613, .0322); let z = 1.217 * lobe(w, 437., .0845, .0278) + .681 * lobe(w, 459., .0385, .0725);
	return max(vec3f(3.2404542 * x - 1.5371385 * y - .4985314 * z, -.969266 * x + 1.8760108 * y + .041556 * z, .0556434 * x - .2040259 * y + 1.0572252 * z), vec3f(0.)) * .4;
}

//@ turn:
fn turn(v: vec3f, axis: vec3f, a: f32) -> vec3f { let l = length(axis); if (l == 0.) { return v; } let k = axis / l; let c = cos(a); return v * c + cross(k, v) * sin(a) + k * (dot(k, v) * (1. - c)); }
//@ vmath:
fn safe_div3(a: vec3f, b: vec3f) -> vec3f { return vec3f(safe_div(a.x, b.x), safe_div(a.y, b.y), safe_div(a.z, b.z)); }
fn safe_norm(a: vec3f) -> vec3f { let l = length(a); return select(vec3f(0.), a / l, l > 0.); }
fn project3(a: vec3f, b: vec3f) -> vec3f { let l = dot(b, b); return select(vec3f(0.), b * (dot(a, b) / l), l != 0.); }
fn wrap3(v: vec3f, hi: vec3f, lo: vec3f) -> vec3f { let r = hi - lo; return select(lo, v - r * floor((v - lo) / r), r != vec3f(0.)); }
//@ wire:
fn wireframe(s: ptr<function, Sh>, size: f32, pixels: bool) -> f32 {
	let h = (*s).mesh; let io = heap[h] + (*s).tri * 3u; let po = heap[h + 1u] + slice_of(h) * heap[h + 8u];
	let a = pos_at(po, heap[io]); let b = pos_at(po, heap[io + 1u]); let c = pos_at(po, heap[io + 2u]); let p = (*s).Po; let k = (*s).size * select(1., bump_step(s), pixels) * size * .5;
	let d = min(min(length(cross(p - a, b - a)) / max(distance(a, b), 1e-20), length(cross(p - b, c - b)) / max(distance(b, c), 1e-20)), length(cross(p - c, a - c)) / max(distance(a, c), 1e-20));
	return select(0., 1., d < k);
}
//@ to_world:
fn dir_world(s: ptr<function, Sh>, v: vec3f) -> vec3f { return (*s).o2w * v / (*s).size; }
fn dir_object(s: ptr<function, Sh>, v: vec3f) -> vec3f { return v * (*s).o2w * (*s).size; }
fn origin_of(s: ptr<function, Sh>) -> vec3f { return (*s).P - (*s).o2w * (*s).Po / (*s).size; }
fn dir_camera(v: vec3f) -> vec3f { let c = cams[cur]; return vec3f(dot(v, c.x), dot(v, c.y), dot(v, c.z)); }
fn camera_dir(v: vec3f) -> vec3f { let c = cams[cur]; return c.x * v.x + c.y * v.y + c.z * v.z; }
//@ film:
// Colour of a thin film on a surface (after Belcour and Barla 2017): Airy sum of the first three orders, for the angle of view.
fn film_phase(o: f32, shift: vec3f) -> vec3f { // spectral response of the three primaries as Gaussians in frequency space
	let v = vec3f(5.4856e-13, 4.4201e-13, 5.2481e-13); let m = vec3f(1.681e6, 1.7953e6, 2.2084e6); let q = vec3f(4.3278e9, 9.3046e9, 6.6121e9);
	var x = v * sqrt(6.2831853 * q) * cos(m * o + shift) * exp(-q * o * o); x.x += 9.747e-14 * sqrt(6.2831853 * 4.5282e9) * cos(2.2399e6 * o + shift.x) * exp(-4.5282e9 * o * o); x /= 1.0685e-7;
	return vec3f(3.2404542 * x.x - 1.5371385 * x.y - .4985314 * x.z, -.969266 * x.x + 1.8760108 * x.y + .041556 * x.z, .0556434 * x.x - .2040259 * x.y + 1.0572252 * x.z);
}
fn thin_film(c1: f32, nm: f32, n: f32, f0: vec3f) -> vec3f {
	let q = mix(1., n, smoothstep(0., 30., nm)); let s2 = (1. - c1 * c1) / (q * q); let k = 1. - s2; if (k < 0.) { return vec3f(1.); } let c2 = sqrt(k);
	let q0 = (q - 1.) / (q + 1.); let r0 = q0 * q0; let r12 = r0 + (1. - r0) * pow(1. - c1, 5.); let t121 = 1. - r12; let ph = select(0., 3.1415927, q < 1.);
	let root = sqrt(clamp(f0, vec3f(0.), vec3f(.9999))); let base = (1. + root) / (1. - root); let e = (base - q) / (base + q); let r1 = e * e; let r23 = r1 + (1. - r1) * pow(1. - c2, 5.);
	let shift = vec3f(3.1415927 - ph) + select(vec3f(0.), vec3f(3.1415927), base < vec3f(q)); let opd = 2. * q * nm * 1e-9 * c2; let r = sqrt(clamp(r12 * r23, vec3f(1e-5), vec3f(.9999)));
	let rs = t121 * t121 * r23 / (1. - r * r); var I = vec3f(r12) + rs; var C = rs - t121;
	for (var m = 1; m <= 2; m++) { C *= r; I += C * 2. * film_phase(f32(m) * opd * 6.2831853, f32(m) * shift); }
	return clamp(I, vec3f(0.), vec3f(1.));
}
//@ film_metal: film_glass
// The same film on a conductor, whose bare surface turns the phase of the light: `n` and `k` are its optical constants.
fn thin_on_metal(c1: f32, nm: f32, film: f32, n: vec3f, k: vec3f) -> vec3f { return thin_layer(c1, nm, film, n, k, vec3f(-1.)); }
fn thin_layer(c1: f32, nm: f32, film: f32, n: vec3f, k: vec3f, f0: vec3f) -> vec3f { // f0: strength of the metal under the film from the front, if it goes by Schlick's rule
	let q = film; let s1 = 1. - c1 * c1; let c = 1. - s1 / (q * q); if (c < 0.) { return vec3f(1.); } let c2 = sqrt(c);
	let u = n * n - k * k; let v = 2. * n * k; let w = u - s1; let h = sqrt(w * w + v * v); let A = sqrt(max((h + w) * .5, vec3f(0.))); let B = sqrt(max((h - w) * .5, vec3f(0.)));
	let opd = 2. * q * nm * 1e-9 * c2; var sum = vec3f(0.);
	for (var p = 0; p < 2; p++) { // both directions of swing
		var a = (c1 - q * c2) / (c1 + q * c2); var re = q * q * c2 * c2 - A * A - B * B; var im = -2. * q * c2 * B; var den = (q * c2 + A) * (q * c2 + A) + B * B;
		if (p == 1) { a = (q * c1 - c2) / (q * c1 + c2); let C = u * c2; let D = v * c2; let E = A * q; let F = B * q; re = C * C - E * E + D * D - F * F; im = 2. * (D * E - C * F); den = (C + E) * (C + E) + (D + F) * (D + F); }
		let R12 = a * a; let T = 1. - R12; var R23 = min((re * re + im * im) / max(den * den, vec3f(1e-20)), vec3f(1.)); if (f0.x >= 0.) { R23 = f0 + (1. - f0) * pow(1. - c2, 5.); } let shift = select(0., 3.1415927, a > 0.) + atan2(im, re);
		let r = sqrt(clamp(R12 * R23, vec3f(1e-9), vec3f(.9999))); let rs = T * T * R23 / (1. - r * r); var I = vec3f(R12) + rs; var C = rs - T;
		for (var m = 1; m <= 3; m++) { C *= r; I += C * 2. * film_waves(f32(m) * opd * 6.2831853, f32(m) * shift); }
		sum += I * .5;
	}
	return clamp(sum, vec3f(0.), vec3f(1.));
}
// Refraction and extinction from the colour in front and the one at 82 degrees: Gulbrandsen, "Artist Friendly Metallic Fresnel" (2014).
fn thin_metal(c1: f32, nm: f32, film: f32, f0: vec3f, edge: vec3f) -> vec3f {
	let f = clamp(f0, vec3f(0.), vec3f(.9995)); let r = sqrt(f); let n = mix((1. + r) / (1. - r), (1. - f) / (1. + f), clamp(edge, vec3f(0.), vec3f(1.)));
	let k2 = max((f * (n + 1.) * (n + 1.) - (n - 1.) * (n - 1.)) / (1. - f), vec3f(0.)); let a = film - n; let b = film + n;
	return thin_layer(c1, nm, film, n, sqrt(k2), (a * a + k2) / (b * b + k2));
}
//@ film_glass:
// The same film between two clear bodies (indices n1, n2, n3), with both directions of swing: Airy's sum to the third order.
// The answer of the three primaries to a path difference is an own fit to the CIE 1931 curves, white light giving white.
fn film_wave(o: f32, shift: f32) -> vec3f {
	let w = cos(vec4f(1738625.6, 1634438.5, 1817371.9, 2216660.2) * o + shift) * exp(vec4f(-4.7761334e9, -2.4647066e9, -8.6348018e9, -6.1870826e9) * (o * o));
	return vec3f(dot(w, vec4f(1.1450164, 1.0398685, -1.2533511, .0684712)), dot(w, vec4f(-.0914761, -.3127153, 1.5295047, -.1249156)), dot(w, vec4f(-.0664706, .0188118, -.1072593, 1.1553169)));
}
fn film_waves(o: f32, shift: vec3f) -> vec3f { return vec3f(film_wave(o, shift.x).x, film_wave(o, shift.y).y, film_wave(o, shift.z).z); }
fn film_glass(c1: f32, nm: f32, n1: f32, n2: f32, n3: f32) -> vec3f {
	let s = (1. - c1 * c1) * n1 * n1; let k2 = 1. - s / (n2 * n2); let k3 = 1. - s / (n3 * n3); if (k2 <= 0. || k3 <= 0.) { return vec3f(1.); }
	let c2 = sqrt(k2); let c3 = sqrt(k3); let o = 12.566371 * n2 * nm * 1e-9 * c2; var sum = vec3f(0.);
	for (var p = 0; p < 2; p++) {
		var a = (n1 * c1 - n2 * c2) / (n1 * c1 + n2 * c2); var b = (n2 * c2 - n3 * c3) / (n2 * c2 + n3 * c3);
		if (p == 1) { a = (n2 * c1 - n1 * c2) / (n2 * c1 + n1 * c2); b = (n3 * c2 - n2 * c3) / (n3 * c2 + n2 * c3); }
		let A = a * a; let B = b * b; let T = 1. - A; let r = sqrt(A * B); let q = T * T * B / max(1. - A * B, 1e-9); let shift = select(0., 3.1415927, a > 0.) + select(0., 3.1415927, b < 0.);
		var I = vec3f(A + q); var C = q - T; for (var m = 1; m <= 3; m++) { C *= r; I += 2. * C * film_wave(f32(m) * o, f32(m) * shift); }
		sum += I * .5;
	}
	return clamp(sum, vec3f(0.), vec3f(1.));
}
//@ vol:
// What fills a closed mesh, per unit of length.
#if PHASE
struct Vol { absorb: vec3f, scatter: vec3f, emit: vec3f, g: f32, ph: u32, pa: vec4f } // ph: how it scatters, 0 = Henyey-Greenstein by g; pa: its settings (media.wgsl)
#else
struct Vol { absorb: vec3f, scatter: vec3f, emit: vec3f, g: f32 }
#endif
fn vol_new() -> Vol { var v: Vol; return v; }
fn vol_or_one(v: vec4f) -> vec4f { return select(vec4f(1.), v, v.w > 0.); } // a grid that is not there changes nothing
#if PHASE
fn vol_add(a: Vol, b: Vol) -> Vol { // two ways to scatter have no middle: one of them is taken, by its share (of all three colours together, as in the reference)
	var v: Vol; v.absorb = a.absorb + b.absorb; v.scatter = a.scatter + b.scatter; v.emit = a.emit + b.emit; let x = dot(a.scatter, vec3f(1.)); let y = dot(b.scatter, vec3f(1.));
	if (x + y <= 0.) { return v; } if (a.ph + b.ph == 0u && a.g == b.g) { v.g = a.g; return v; }
	if (y <= 0. || (x > 0. && rnd1() * (x + y) < x)) { v.g = a.g; v.ph = a.ph; v.pa = a.pa; } else { v.g = b.g; v.ph = b.ph; v.pa = b.pa; }
	return v;
}
#else
fn vol_add(a: Vol, b: Vol) -> Vol { var v: Vol; v.absorb = a.absorb + b.absorb; v.scatter = a.scatter + b.scatter; v.emit = a.emit + b.emit; let x = dot(a.scatter, vec3f(1.)); let y = dot(b.scatter, vec3f(1.)); v.g = select(0., (a.g * x + b.g * y) / (x + y), x + y > 0.); return v; }
#endif
fn vol_scale(a: Vol, k: f32) -> Vol { var v = a; v.absorb *= k; v.scatter *= k; v.emit *= k; return v; }
fn vol_mix(a: Vol, b: Vol, f: f32) -> Vol { let k = clamp(f, 0., 1.); return vol_add(vol_scale(a, 1. - k), vol_scale(b, k)); }
//@ phase:
// Settings of phase functions from what is known of the particles. Fournier and Forand (1999) with the slope for a share of light
// thrown back (Mobley 2002); drops of water by their diameter in micrometres (fits of Jendersie and d'Eon 2023): share and
// direction of Draine's part, the other part is Henyey-Greenstein.
fn forand_fit(n: f32, back: f32) -> vec4f { let m = max(n - 1., 1e-3); let k = 4. / (3. * m * m); let h = select(k * .5, 1.001, abs(k * .5 - 1.) < .001); return vec4f(k, -log(2. * clamp(back, 0., .5) * (h - 1.) + 1.) / log(h), 0., 0.); }
fn mie_fit(diameter: f32) -> vec4f { // direction of the plain part; direction, alpha and share of Draine's
	let d = clamp(diameter, 0., 50.); let l = log(max(d, 1e-9));
	if (d <= .1) { return vec4f(13.8 * d * d, 1.1456 * d * sin(9.29044 * d), 250., .252977 - 312.983 * pow(d, 4.3)); }
	if (d < 1.5) { return vec4f(.862 - .143 * l * l, .379685 * cos(1.19692 * cos((l - .238604) * (l + 1.00667) / (.507522 - .15677 * l)) + 1.37932 * l + .0625835) + .344213, 250., .146209 * cos(3.38707 * l + 2.11193) + .316072 + .0778917 * l); }
	if (d < 5.) { return vec4f(.0604931 * log(l) + .940256, .500411 - .081287 / (-2. * l + tan(l) + 1.27551), 7.30354 * l + 6.31675, .026914 * (l - cos(5.68947 * (log(l) - .0292149))) + .376475); }
	return vec4f(exp(-.0990567 / (d - 1.67154)), exp(-2.20679 / (d + 3.91029) - .428934), exp(3.62489 - 8.29288 / (d + 5.52825)), exp(-.599085 / (d - .641583) - .665888));
}
//@ hair:
// Fibres after Chiang, Bitterli, Tappan and Burley, "A Practical and Controllable Hair and Fur Model" (2016). Directions in the
// frame of the strand: x along it. h = where across the strand the ray meets it, -1..1.
fn hair_melanin(m: f32, red: f32) -> vec3f { let q = -log(max(1. - m, 1e-4)); return max(q * (1. - red) * vec3f(.419, .697, 1.37) + q * red * vec3f(.187, .4, 1.05), vec3f(0.)); }
fn hair_sigma(c: vec3f, bn: f32) -> vec3f { let b2 = bn * bn; let k = 5.969 - .215 * bn + 2.532 * b2 - 10.73 * b2 * bn + 5.574 * b2 * b2 + .245 * b2 * b2 * bn; let s = log(clamp(c, vec3f(1e-5), vec3f(1.))) / k; return s * s; }
fn hair_offset(N: vec3f, T: vec3f, w: vec3f) -> f32 { let t = T / max(length(T), 1e-9); let p = w - t * dot(w, t); return clamp(dot(cross(N, p / max(length(p), 1e-6)), t), -.999, .999); }
fn hair_i0(x: f32) -> f32 { var v = 0.; var q = 1.; var f = 1.; let y = x * x * .25; for (var i = 0; i < 10; i++) { if (i > 0) { f *= f32(i) * f32(i); q *= y; } v += q / f; } return v; }
fn hair_log_i0(x: f32) -> f32 { return select(log(hair_i0(min(x, 12.))), x + .5 * (-log(6.2831853) + log(1. / max(x, 1e-6)) + 1. / (8. * max(x, 1e-6))), x > 12.); }
fn hair_long(cti: f32, cto: f32, sti: f32, sto: f32, v: f32) -> f32 { // spread along the strand (d'Eon et al. 2011)
	let a = cti * cto / v; let b = sti * sto / v;
	if (v <= .1) { return exp(hair_log_i0(a) - b - 1. / v + .6931 + log(1. / (2. * v))); }
	return exp(-b) * hair_i0(a) / (.5 * (exp(1. / v) - exp(-1. / v)) * 2. * v);
}
fn hair_logistic(x: f32, s: f32) -> f32 { let e = exp(-abs(x) / s); return e / (s * (1. + e) * (1. + e)); }
fn hair_cdf(x: f32, s: f32) -> f32 { return 1. / (1. + exp(-x / s)); }
fn hair_wrap(p: f32) -> f32 { return p - 6.2831853 * floor((p + 3.1415927) / 6.2831853); }
fn hair_round(phi: f32, s: f32) -> f32 { return hair_logistic(hair_wrap(phi), s) / (hair_cdf(3.1415927, s) - hair_cdf(-3.1415927, s)); }
fn hair_fresnel(c: f32, eta: f32) -> f32 { let s2 = (1. - c * c) / (eta * eta); if (s2 >= 1.) { return 1.; } let t = sqrt(1. - s2); let a = (eta * c - t) / (eta * c + t); let b = (c - eta * t) / (c + eta * t); return .5 * (a * a + b * b); }
struct Hair { ap: array<vec3f, 4>, pick: array<f32, 4>, v: array<f32, 4>, s: f32, go: f32, gt: f32, sto: f32, cto: f32, phi: f32, alpha: f32 }
fn hair_new(w: vec3f, h: f32, eta: f32, sigma: vec3f, bm: f32, bn: f32, alpha: f32, coat: f32) -> Hair {
	var o: Hair; o.alpha = alpha; o.sto = clamp(w.x, -.9999, .9999); o.cto = sqrt(1. - o.sto * o.sto); o.phi = atan2(w.z, w.y);
	let m2 = bm * bm; let m20 = pow(bm, 20.); let q = .726 * bm + .812 * m2 + 3.7 * m20; o.v[0] = max(q * q * (1. - coat) * (1. - coat), 1e-4); o.v[1] = max(.25 * q * q, 1e-4); o.v[2] = max(4. * q * q, 1e-4); o.v[3] = o.v[2];
	o.s = max(.626657069 * (.265 * bn + 1.194 * bn * bn + 5.372 * pow(bn, 22.)), 1e-3);
	let se = o.sto / eta; let ctt = sqrt(1. - se * se); let etap = sqrt(eta * eta - o.sto * o.sto) / o.cto; let sgt = h / etap; o.gt = asin(clamp(sgt, -1., 1.)); o.go = asin(clamp(h, -1., 1.));
	let T = exp(-sigma * (2. * sqrt(max(1. - sgt * sgt, 0.)) / ctt)); let f = hair_fresnel(o.cto * sqrt(max(1. - h * h, 0.)), eta);
	o.ap[0] = vec3f(f); o.ap[1] = (1. - f) * (1. - f) * T; o.ap[2] = o.ap[1] * T * f; o.ap[3] = o.ap[2] * T * f / max(1. - T * f, vec3f(1e-4));
	var sum = 0.; for (var i = 0; i < 4; i++) { o.pick[i] = dot(o.ap[i], vec3f(.2126, .7152, .0722)); sum += o.pick[i]; } for (var i = 0; i < 4; i++) { o.pick[i] /= max(sum, 1e-9); }
	return o;
}
// The scales tilt every kind of path by its own multiple of the angle.
fn hair_tilt(o: ptr<function, Hair>, p: i32) -> vec2f { var k = array<f32, 4>(2., -1., -4., 0.); let a = k[p] * (*o).alpha; let s = sin(a); let c = cos(a); return vec2f((*o).sto * c - (*o).cto * s, abs((*o).cto * c + (*o).sto * s)); }
fn hair_dphi(o: ptr<function, Hair>, p: i32) -> f32 { return 2. * f32(p) * (*o).gt - 2. * (*o).go + f32(p) * 3.1415927; }
// Light sent from direction l towards the eye, cosine included, and the density of picking l: xyz, w.
fn hair_eval(o: ptr<function, Hair>, l: vec3f) -> vec4f {
	let sti = clamp(l.x, -.9999, .9999); let cti = sqrt(1. - sti * sti); let phi = atan2(l.z, l.y) - (*o).phi; var f = vec3f(0.); var pdf = 0.;
	for (var p = 0; p < 4; p++) {
		let t = hair_tilt(o, p); let m = hair_long(cti, t.y, sti, t.x, (*o).v[p]); var n = .15915494; if (p < 3) { n = hair_round(phi - hair_dphi(o, p), (*o).s); }
		f += (*o).ap[p] * (m * n); pdf += (*o).pick[p] * m * n;
	}
	return vec4f(f, pdf);
}
fn hair_pick(o: ptr<function, Hair>, u: vec2f, w: vec2f) -> vec3f {
	var p = 0; var r = u.x; for (; p < 3; p++) { if (r < (*o).pick[p]) { break; } r -= (*o).pick[p]; }
	let t = hair_tilt(o, p); let v = (*o).v[p]; let k = max(u.y, 1e-5); let ct = 1. + v * log(k + (1. - k) * exp(-2. / v)); let st = sqrt(max(1. - ct * ct, 0.));
	let sti = clamp(-ct * t.x + st * cos(6.2831853 * w.x) * t.y, -.9999, .9999); let cti = sqrt(1. - sti * sti); var d = 6.2831853 * w.y;
	if (p < 3) { let a = hair_cdf(-3.1415927, (*o).s); let q = clamp(w.y * (hair_cdf(3.1415927, (*o).s) - a) + a, 1e-6, 1. - 1e-6); d = hair_dphi(o, p) - (*o).s * log(1. / q - 1.); }
	let phi = (*o).phi + d; return vec3f(sti, cti * cos(phi), cti * sin(phi));
}
//@ surf_add:
// Two surfaces on top of each other: light adds up, one of them is followed at twice the weight.
fn surf_double(a: Surf, k: f32) -> Surf { var s = a; s.base *= k; s.tint *= k; s.sheen_tint *= k; s.thru *= k; return s; }
fn surf_add(a: Surf, b: Surf, u: f32, blend: bool) -> Surf {
	let x = a.alpha <= 0. && all(a.thru <= vec3f(0.)); let y = b.alpha <= 0. && all(b.thru <= vec3f(0.)); var s: Surf;
	if (x) { s = b; } else if (y) { s = a; } else if (blend) { s = surf_double(surf_mix(a, b, .5), 2.); } else if (u < .5) { s = surf_double(a, 2.); } else { s = surf_double(b, 2.); }
	s.emit = a.emit + b.emit; return s;
}
//@ round_tangent:
// Round an axis: p = place from the middle, in the space of the object.
fn round_tangent(s: ptr<function, Sh>, p: vec3f, axis: u32) -> vec3f {
	var d = vec3f(-p.y, p.x, 0.); if (axis == 0u) { d = vec3f(0., -p.z, p.y); } else if (axis == 1u) { d = vec3f(-p.z, 0., p.x); }
	let N = (*s).N; let t = cross((*s).o2w * d, N); let l = length(t);
	if (l < 1e-12) { return any_tangent(N); }
	return cross(N, t / l);
}
//@ conductor:
// Reflectance of a bare metal at the cosine c, from its index of refraction and extinction.
fn conductor(c: f32, n: vec3f, k: vec3f) -> vec3f {
	let c2 = c * c; let s2 = 1. - c2; let q = n * n - k * k - s2; let w = sqrt(q * q + 4. * n * n * k * k); let a = sqrt(max(.5 * (w + q), vec3f(0.)));
	let t1 = w + c2; let t2 = 2. * c * a; let rs = (t1 - t2) / max(t1 + t2, vec3f(1e-12)); let t3 = c2 * w + s2 * s2; let t4 = t2 * s2;
	return clamp(.5 * rs * (1. + (t3 - t4) / max(t3 + t4, vec3f(1e-12))), vec3f(0.), vec3f(1.));
}
// The kernel blends from the colour f0 to a rim colour with (1 - cos)^5: the rim that gives `at` at 82 degrees.
const METAL_RIM = .46266436;
fn metal_rim(f0: vec3f, at: vec3f) -> vec3f { return max(f0 + (at - f0) / METAL_RIM, vec3f(0.)); }
//@ radial_tile:
// Sector of a (rounded) polygon round the origin: xy = place in the sector, z = its number, w = half its width; the turn is in `turn`.
struct Sector { p: vec2f, id: f32, wide: f32, turn: f32 }
fn radial_tile(q: vec2f, n: f32, soft: f32, unit: bool) -> Sector {
	let s = max(n, 2.); let b = clamp(soft, 0., 1.); let r = length(q); var th = atan2(q.y, q.x); if (th < 0.) { th += 6.2831853; }
	let a = 6.2831853 / s; let i = floor(th / a); let lo = i * a; let hi = min(lo + a, 6.2831853); let mid = (lo + hi) * .5; let h = max((hi - lo) * .5, 1e-6); let f = th - mid; let g = abs(f);
	let part = select(1., cos(a * .5) / max(cos(h), 1e-6), hi - lo < a - 1e-5 && s > 2.);
	let f0 = select(atan((1. - b) * tan(min(h, 1.5707))), h, b <= 0.); let t0 = tan(min(f0, 1.5707)); let straight = g <= f0;
	let d = (1. - b) / max(cos(h), 1e-6); let e = d * sin(h - g);
	let l = r * part / select(d * cos(h - g) + sqrt(max(b * b - e * e, 0.)), 1. / max(cos(g), 1e-6), straight);
	let flat = s == 2. && b <= 0.; let x = select(t0 + g - f0, tan(min(g, 1.5707)), straight); let wide = select(t0 + h - f0, 0., flat);
	var o: Sector; o.id = i; o.wide = wide; o.turn = mid;
	if (unit) { o.p = vec2f(select(sign(f) * x / max(2. * wide, 1e-9), r * sin(f) * .5, flat) + .5, l); }
	else { o.p = vec2f(sign(f) * select(select(l * t0 + g - f0, l * x, straight), r * sin(g), flat), l - 1.); }
	return o;
}
