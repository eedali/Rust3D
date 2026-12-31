// Pieces for nodes that go pixel by pixel, and for looking at pictures away from the pixel.
//@ c_tap:
fn c_wrap(p: vec2f, n: vec2f, edge: u32) -> vec2f {
	if (edge == 2u) { return (fract(p / n)) * n; }
	if (edge == 3u) { let q = fract(p / n * .5) * 2.; return (1. - abs(1. - q)) * n; }
	return p;
}
// edge: 0 nothing outside, 1 the last pixel goes on, 2 again from the start, 3 mirrored
fn c_look(t: texture_2d<f32>, p0: vec2f, edge: u32) -> vec4f {
	let n = vec2f(textureDimensions(t)); if (n.x == 1. && n.y == 1.) { return textureLoad(t, vec2i(0), 0); }
	let p = c_wrap(p0, n, edge); let v = tap(t, p); if (edge != 0u) { return v; }
	let k = clamp(p + .5, vec2f(0.), vec2f(1.)) * clamp(n - p + .5, vec2f(0.), vec2f(1.)); return v * (k.x * k.y);
}
fn c_near(t: texture_2d<f32>, p: vec2f, edge: u32) -> vec4f { if (edge == 0u) { return dot0(t, vec2i(floor(p))); } return dot1(t, vec2i(floor(c_wrap(p, vec2f(textureDimensions(t)), edge)))); }
// Catmull and Rom 1974 in nine looks
fn c_cubic(t: texture_2d<f32>, p: vec2f, edge: u32) -> vec4f {
	let c = floor(p - .5) + .5; let f = p - c; let w0 = f * (-.5 + f * (1. - .5 * f)); let w1 = 1. + f * f * (-2.5 + 1.5 * f); let w2 = f * (.5 + f * (2. - 1.5 * f)); let w3 = f * f * (-.5 + .5 * f);
	let w = w1 + w2; let m = c + w2 / w; let a = c - 1.; let b = c + 2.;
	return (c_look(t, vec2f(a.x, a.y), edge) * w0.x + c_look(t, vec2f(m.x, a.y), edge) * w.x + c_look(t, vec2f(b.x, a.y), edge) * w3.x) * w0.y
		+ (c_look(t, vec2f(a.x, m.y), edge) * w0.x + c_look(t, vec2f(m.x, m.y), edge) * w.x + c_look(t, vec2f(b.x, m.y), edge) * w3.x) * w.y
		+ (c_look(t, vec2f(a.x, b.y), edge) * w0.x + c_look(t, vec2f(m.x, b.y), edge) * w.x + c_look(t, vec2f(b.x, b.y), edge) * w3.x) * w3.y;
}
fn c_get(t: texture_2d<f32>, p: vec2f, edge: u32, how: u32) -> vec4f { if (how == 0u) { return c_near(t, p, edge); } if (how == 2u) { return c_cubic(t, p, edge); } return c_look(t, p, edge); }
//@ c_foot: c_tap
// The mean over the foot of a pixel that lies on the picture as the parallelogram dx, dy
fn c_foot(t: texture_2d<f32>, p: vec2f, dx: vec2f, dy: vec2f, edge: u32, how: u32) -> vec4f {
	let a = u32(clamp(ceil(length(dx) - .1), 1., 16.)); let b = u32(clamp(ceil(length(dy) - .1), 1., 16.)); if (a * b == 1u) { return c_get(t, p, edge, how); }
	var s = vec4f(0.); for (var j = 0u; j < b; j++) { for (var i = 0u; i < a; i++) { s += c_look(t, p + dx * ((f32(i) + .5) / f32(a) - .5) + dy * ((f32(j) + .5) / f32(b) - .5), edge); } } return s / f32(a * b);
}
// How much of a pixel lies in a picture; `q` counts from 0 to 1 over it
fn c_inside(q: vec2f, dx: vec2f, dy: vec2f) -> f32 { let w = max(abs(dx) + abs(dy), vec2f(1e-6)); let k = clamp((.5 - abs(q - .5)) / w + .5, vec2f(0.), vec2f(1.)); return k.x * k.y; }
//@ c_ycc:
// ITU-R BT.601, BT.709 and JPEG (601 with the full range), values 0 to 1
fn c_ycc(c: vec3f, k: u32) -> vec3f {
	let w = select(vec3f(.299, .587, .114), vec3f(.2126, .7152, .0722), k == 1u); let y = dot(c, w); let q = vec3f(y, (c.b - y) / (2. * (1. - w.b)), (c.r - y) / (2. * (1. - w.r)));
	if (k == 2u) { return q + vec3f(0., .5, .5); } return vec3f(q.x * 219. + 16., q.yz * 224. + 128.) / 255.;
}
fn c_rgb(q0: vec3f, k: u32) -> vec3f {
	var q = q0 - vec3f(0., .5, .5); if (k != 2u) { q = vec3f((q0.x * 255. - 16.) / 219., (q0.yz * 255. - 128.) / 224.); }
	let w = select(vec3f(.299, .587, .114), vec3f(.2126, .7152, .0722), k == 1u); let b = q.x + q.y * 2. * (1. - w.b); let r = q.x + q.z * 2. * (1. - w.r); return vec3f(r, (q.x - w.r * r - w.b * b) / w.g, b);
}
//@ c_yuv:
// The colour differences of analogue television, 0.436 and 0.615 at most, with the brightness of ITU-R BT.709
fn c_yuv(c: vec3f) -> vec3f { let y = dot(c, vec3f(.2126, .7152, .0722)); return vec3f(y, .4699289 * (c.b - y), .7810516 * (c.r - y)); }
fn c_unyuv(q: vec3f) -> vec3f { let b = q.x + q.y / .4699289; let r = q.x + q.z / .7810516; return vec3f(r, (q.x - .2126 * r - .0722 * b) / .7152, b); }
//@ c_curve3:
fn c_srgb(c: vec3f) -> vec3f { let a = max(c, vec3f(0.)); return select(1.055 * pow(a, vec3f(1. / 2.4)) - .055, a * 12.92, a <= vec3f(.0031308)); }
fn c_linear(c: vec3f) -> vec3f { let a = max(c, vec3f(0.)); return select(pow((a + .055) / 1.055, vec3f(2.4)), a / 12.92, a <= vec3f(.04045)); }
//@ c_white:
// Colour of a white by its temperature: a glowing body (Krystek 1985, "An algorithm to calculate correlated colour temperature"),
// and a step off that line, green to magenta. 6500 K and a tint of 10 are D65.
fn c_white(t: f32, tint: f32) -> vec3f {
	// the line in CIE 1960 and the way along it; it is left at a right angle
	let q = clamp(t, 1000., 25000.) * 1e-3; let a = vec3f(1., q, q * q); let da = vec3f(0., 1., 2. * q);
	let nu = dot(a, vec3f(.860117757, .154118254, .128641212)); let mu = dot(a, vec3f(1., .842420235, .708145163)); let nv = dot(a, vec3f(.317398726, .0422806245, .0420481691)); let mv = dot(a, vec3f(1., -.0289741816, .161456053));
	let along = vec2f((dot(da, vec3f(0., .154118254, .128641212)) * mu - nu * dot(da, vec3f(0., .842420235, .708145163))) / (mu * mu), (dot(da, vec3f(0., .0422806245, .0420481691)) * mv - nv * dot(da, vec3f(0., -.0289741816, .161456053))) / (mv * mv));
	let p = vec2f(nu / mu, nv / mv) + normalize(vec2f(along.y, -along.x)) * tint / 3000.; let k = 2. * p.x - 8. * p.y + 4.; let x = 3. * p.x / k; let y = 2. * p.y / k;
	return vec3f(x / y, 1., (1. - x - y) / y);
}
fn c_adapt(c: vec3f, a: vec3f, b: vec3f) -> vec3f { // Bradford, in linear Rec.709
	let m = mat3x3f(.8951, -.7502, .0389, .2664, 1.7135, -.0685, -.1614, .0367, 1.0296); let n = mat3x3f(.9869929, .4323053, -.0085287, -.1470543, .5183603, .0400428, .1599627, .0492912, .9684867);
	let to = mat3x3f(.4123908, .2126390, .0193308, .3575843, .7151687, .1191948, .1804808, .0721923, .9505322); let back = mat3x3f(3.2409699, -.9692436, .0556301, -1.5373832, 1.8759675, -.2039770, -.4986108, .0415551, 1.0569715);
	return back * (n * ((m * (to * c)) * ((m * b) / (m * a))));
}
//@ c_over:
fn c_over(b: vec4f, f0: vec4f, k: f32, straight: bool, how: u32) -> vec4f {
	var f = f0; if (straight) { f = vec4f(f.rgb * f.a, f.a); } f *= k;
	if (how == 1u) { return f + b * select(1., (1. - f.a) / max(b.a, 1e-6), b.a > 1. - f.a); }
	if (how == 2u) { return f + b * select(0., 1. - f.a / max(b.a, 1e-6), b.a > f.a); }
	return f + b * (1. - f.a);
}
//@ c_filter: c_tap
fn c_filter(t: texture_2d<f32>, at: vec2f, kind: u32) -> vec4f {
	let p = vec2i(at); var v: array<vec4f, 9>; for (var i = 0; i < 9; i++) { v[i] = dot1(t, p + vec2i(i % 3 - 1, 1 - i / 3)); }
	let e = v[1] + v[3] + v[5] + v[7]; let c = v[0] + v[2] + v[6] + v[8];
	if (kind == 0u) { return v[4] * .25 + e * .125 + c * .0625; } // soften
	if (kind == 1u) { return v[4] * 9. - e - c; } // box sharpen
	if (kind == 2u) { return v[4] * 5. - e; } // diamond sharpen
	if (kind == 3u) { return vec4f(abs(v[4] - (e + c) / 8.).rgb * 1.41421356, v[4].a); } // Laplace
	if (kind == 7u) { return vec4f((v[0] + v[1] * 2. + v[2] + v[4] - v[6] - v[7] * 2. - v[8]).rgb, v[4].a); } // relief, light from above
	if (kind == 6u) { // two of the compass directions of Kirsch 1971, at a right angle, the length of both
		let a = (v[0] + v[1] + v[2]) * 5. - (v[3] + v[4] + v[5]) * 3. - (v[6] + v[7] + v[8]) * 2.; let b = (v[0] + v[3] + v[6]) * 5. - (v[1] + v[4] + v[7]) * 3. - (v[2] + v[5] + v[8]) * 2.;
		return vec4f(sqrt(a * a + b * b).rgb, v[4].a);
	}
	let w = select(2., 1., kind == 5u); let gx = (v[2] + v[5] * w + v[8]) - (v[0] + v[3] * w + v[6]); let gy = (v[6] + v[7] * w + v[8]) - (v[0] + v[1] * w + v[2]);
	return vec4f(sqrt(gx * gx + gy * gy).rgb, v[4].a); // Sobel, Prewitt
}
//@ c_fxaa: c_tap
// Edges smoothed after Lottes, "FXAA" (NVIDIA white paper 2009): along the edge to its ends, then a step across by how near they are
fn c_shown(c: vec3f) -> f32 { let l = lum(max(c, vec3f(0.))); return sqrt(l / (1. + l)); }
fn c_fxaa(t: texture_2d<f32>, at: vec2f, least: f32, part: f32) -> vec4f {
	let p = vec2i(at); let M = dot1(t, p); let m = c_shown(M.rgb) + M.a * .5; let N = dot1(t, p + vec2i(0, -1)); let S = dot1(t, p + vec2i(0, 1)); let W = dot1(t, p + vec2i(-1, 0)); let E = dot1(t, p + vec2i(1, 0));
	let n = c_shown(N.rgb) + N.a * .5; let s = c_shown(S.rgb) + S.a * .5; let w = c_shown(W.rgb) + W.a * .5; let e = c_shown(E.rgb) + E.a * .5;
	let hi = max(m, max(max(n, s), max(w, e))); let lo = min(m, min(min(n, s), min(w, e))); let range = hi - lo; if (range < max(least, hi * part)) { return M; }
	let q1 = dot1(t, p + vec2i(-1, -1)); let q2 = dot1(t, p + vec2i(1, -1)); let q3 = dot1(t, p + vec2i(-1, 1)); let q4 = dot1(t, p + vec2i(1, 1));
	let nw = c_shown(q1.rgb) + q1.a * .5; let ne = c_shown(q2.rgb) + q2.a * .5; let sw = c_shown(q3.rgb) + q3.a * .5; let se = c_shown(q4.rgb) + q4.a * .5;
	let eh = abs(nw + sw - 2. * w) + 2. * abs(n + s - 2. * m) + abs(ne + se - 2. * e); let ev = abs(nw + ne - 2. * n) + 2. * abs(w + e - 2. * m) + abs(sw + se - 2. * s); let flat = eh >= ev;
	let a = select(w, n, flat); let b = select(e, s, flat); let ga = abs(a - m); let gb = abs(b - m); let up = ga >= gb; let g = max(ga, gb) * .25; let step = select(vec2f(1., 0.), vec2f(0., 1.), flat) * select(1., -1., up);
	let mid = (select(b, a, up) + m) * .5; let along = select(vec2f(0., 1.), vec2f(1., 0.), flat); let o = at + step * .5;
	var d0 = 1.; var d1 = 1.; var e0 = 0.; var e1 = 0.; var f0 = false; var f1 = false;
	for (var i = 0; i < 14; i++) {
		if (!f0) { let c = tap(t, o - along * d0); e0 = c_shown(c.rgb) + c.a * .5 - mid; f0 = abs(e0) >= g; if (!f0) { d0 += select(1., select(2., 4., i > 7), i > 3); } }
		if (!f1) { let c = tap(t, o + along * d1); e1 = c_shown(c.rgb) + c.a * .5 - mid; f1 = abs(e1) >= g; if (!f1) { d1 += select(1., select(2., 4., i > 7), i > 3); } }
		if (f0 && f1) { break; }
	}
	let near = min(d0, d1); let ee = select(e1, e0, d0 < d1); var off = 0.; if ((ee < 0.) != (m - mid < 0.)) { off = .5 - near / (d0 + d1); }
	let mean = (2. * (n + s + w + e) + nw + ne + sw + se) / 12.; let q = smoothstep(0., 1., clamp(abs(mean - m) / range, 0., 1.)); off = max(off, q * q * .75);
	return tap(t, at + step * off);
}
//@ c_blocks: c_tap
fn c_blocks(t: texture_2d<f32>, at: vec2f, size: f32, o: vec2f) -> vec4f {
	// (`o` is the lower left corner of the frame: the blocks are counted from there)
	if (size <= 1.) { return dot1(t, vec2i(at)); } let n = vec2f(textureDimensions(t)); let a = max(floor((at - o) / size) * size + o, vec2f(0.)); let b = min((floor((at - o) / size) + 1.) * size + o, n);
	let k = i32(clamp(ceil(size * .5), 1., 12.)); var s = vec4f(0.); for (var j = 0; j < k; j++) { for (var i = 0; i < k; i++) { s += tap(t, a + (b - a) * (vec2f(f32(i), f32(j)) + .5) / f32(k)); } } return s / f32(k * k);
}
//@ c_lens: c_tap mixh
// Division model (Fitzgibbon 2001, "Simultaneous linear estimation of multiple view geometry and lens distortion"), scaled so that
// the middles of the edges stay; colours apart along the way like through a cheap lens
fn c_lens_look(t: texture_2d<f32>, u: vec2f, k: f32, half: vec2f, mid: vec2f) -> vec4f { let e = 1. - 4. * k * dot(u, u); if (e < 0.) { return vec4f(0.); } return c_look(t, u * 2. / (1. + sqrt(e)) * half + mid, 0u); }
fn c_lens(t: texture_2d<f32>, at: vec2f, k: f32, spread: f32, fit: bool, n: i32, noise: f32) -> vec4f {
	let mid = vec2f(mats[2] + mats[4] * .5, mats[3] + mats[5] * .5); let half = vec2f(mats[4], mats[5]) * .5; let most = clamp(k + spread * .5, -.999, 1.); let u = (at - mid) / half / (1. + most * select(1., 2., fit && most > 0.));
	if (spread == 0.) { return c_lens_look(t, u, most, half, mid); }
	var c = vec4f(0.); var w = vec4f(0.);
	for (var i = 0; i < n; i++) {
		let x = (f32(i) + noise) / f32(n); let m = vec4f(clamp(1. - x * 2., 0., 1.), clamp(1. - abs(x - .5) * 2., 0., 1.), clamp(x * 2. - 1., 0., 1.), 1.);
		c += c_lens_look(t, u, most - x * spread, half, mid) * m; w += m;
	}
	return c / w;
}
fn c_split(t: texture_2d<f32>, at: vec2f, d: f32) -> vec4f { let a = c_look(t, at - vec2f(d, 0.), 0u); let b = c_look(t, at, 0u); let c = c_look(t, at + vec2f(d, 0.), 0u); return vec4f(a.r, b.g, c.b, (a.a + b.a + c.a) / 3.); }
//@ c_pin: c_foot
// A square onto four corners (Heckbert 1989), looked at from the other side
fn c_square(a: vec2f, b: vec2f, c: vec2f, d: vec2f) -> mat3x3f { // (0,0) (1,0) (1,1) (0,1)
	let s = a - b + c - d; let u = b - c; let v = d - c; let k0 = u.x * v.y - u.y * v.x; let k = select(k0, 1., k0 == 0.); let g = (s.x * v.y - s.y * v.x) / k; let h = (u.x * s.y - u.y * s.x) / k;
	return mat3x3f(vec3f(b - a + g * b, g), vec3f(d - a + h * d, h), vec3f(a, 1.));
}
// corners in one line have no inside: then every place lies beside the picture, and no card divides by 0
fn c_inverse(m: mat3x3f) -> mat3x3f { let a = cross(m[1], m[2]); let b = cross(m[2], m[0]); let c = cross(m[0], m[1]); let d = dot(m[0], a); if (d == 0.) { return mat3x3f(vec3f(0.), vec3f(0.), vec3f(-1., -1., 1.)); } return transpose(mat3x3f(a / d, b / d, c / d)); }
fn c_to(m: mat3x3f, p: vec2f) -> vec2f { let q = m * vec3f(p, 1.); return q.xy / q.z; }
//@ c_dist:
fn c_box(p: vec2f, mid: vec2f, half: vec2f, turn: f32) -> f32 { let c = cos(turn); let s = sin(turn); let d = p - mid; let q = abs(vec2f(d.x * c + d.y * s, d.y * c - d.x * s)) - half; return length(max(q, vec2f(0.))) + min(max(q.x, q.y), 0.); }
fn c_ellipse(p: vec2f, mid: vec2f, half: vec2f, turn: f32) -> f32 { let c = cos(turn); let s = sin(turn); let d = p - mid; let h = max(half, vec2f(1e-4)); let q = vec2f(d.x * c + d.y * s, d.y * c - d.x * s); let k = length(q / h); return k * (k - 1.) / max(length(q / (h * h)), 1e-9); }
fn c_cover(d: f32, soft: f32) -> f32 { return smoothstep(0., 1., clamp(.5 - d / max(soft, 1.), 0., 1.)); }
fn c_join(m: f32, v: f32, how: u32) -> f32 { if (how == 1u) { return clamp(m - v, 0., 1.); } if (how == 2u) { return m * v; } if (how == 3u) { return m * (1. - v); } return max(m, v); }
//@ c_shape: c_dist
// Closed lines from the numbers at k: how many points, then x, y of each in pixels. Inside by the winding (after Sunday 2001).
fn c_shape(p: vec2f, k: u32, o: vec2f, s: vec2f) -> f32 {
	let n = u32(mp(k)); var d = 1e20; var w = 0; if (n < 3u) { return 1e10; }
	for (var i = 0u; i < n; i++) {
		let ai = k + 1u + i * 2u; let bi = k + 1u + ((i + 1u) % n) * 2u; let a = o + vec2f(mp(ai), mp(ai + 1u)) * s; let b = o + vec2f(mp(bi), mp(bi + 1u)) * s; let e = b - a; let q = p - a;
		let v = q - e * clamp(dot(q, e) / max(dot(e, e), 1e-12), 0., 1.); d = min(d, dot(v, v)); let c = e.x * q.y - e.y * q.x;
		if (a.y <= p.y) { if (b.y > p.y && c > 0.) { w++; } } else if (b.y <= p.y && c < 0.) { w--; }
	}
	return select(1., -1., w != 0) * sqrt(d);
}
//@ c_key: hsv c_ycc c_yuv
// Keys by colour (after Jack, "Video Demystified"): how much of the pixel lies in a wedge round the key colour
fn c_chroma(c: vec3f, key: vec3f, accept: f32, cut: f32, gain: f32) -> f32 {
	let a = c_ycc(c, 2u).yz - .5; let k = c_ycc(key, 2u).yz - .5; let l = length(k); if (l < 1e-5) { return 1.; } let d = k / l; let x = dot(a, d); let z = abs(a.x * d.y - a.y * d.x);
	let in_ = x - z / tan(clamp(accept * .5, 1e-3, 1.5707)); if (in_ <= 0.) { return 1.; } if (atan2(z, x) < cut * .5) { return 0.; } return clamp(1. - in_ / l * gain, 0., 1.);
}
fn c_in_color(c: vec3f, key: vec3f, h: f32, s: f32, v: f32) -> f32 { let a = rgb_hsv(c); let k = rgb_hsv(key); let d = abs(fract(a.x - k.x + .5) - .5); return select(1., 0., d <= h * .5 && abs(a.y - k.y) <= s && abs(a.z - k.z) <= v); }
fn c_soft(d: f32, tol: f32, fall: f32) -> f32 { return clamp(select((d - tol) / max(fall, 1e-6), 0., d <= tol), 0., 1.); }
fn c_channel(c: vec3f, space: u32) -> vec3f { if (space == 1u) { return rgb_hsv(c); } if (space == 2u) { return c_yuv(c) + vec3f(0., .5, .5); } if (space == 3u) { return c_ycc(c, 2u); } return c; }
//@ c_crypto:
// Cover of the wanted numbers among the ranks of a pixel (Friedman and Jones 2015). The numbers start at k: count, then ids as bits.
fn c_crypto(p: vec4f, k: u32) -> f32 {
	let n = u32(mp(k)); var s = 0.; for (var i = 0u; i < n; i++) { let id = bitcast<u32>(mp(k + 1u + i)); if (bitcast<u32>(p.x) == id) { s += p.y; } if (bitcast<u32>(p.z) == id) { s += p.w; } } return s;
}
fn c_crypto_color(p: vec4f) -> vec3f { if (p.y == 0.) { return vec3f(0.); } let h = bitcast<u32>(p.x); let a = f32(h & 1023u) / 1023.; let b = f32((h >> 10u) & 1023u) / 1023.; let q = clamp(abs(fract(vec3f(a) + vec3f(0., 2. / 3., 1. / 3.)) * 6. - 3.) - 1., vec3f(0.), vec3f(1.)); return mix(vec3f(1.), q, .5 + .5 * b) * .8; }
//@ c_grain: hash4i
// Grain of film: noise of a certain size, strongest in the middle tones
fn c_grain1(p: vec2f, seed: i32) -> vec3f {
	let i = floor(p); let f = p - i; let u = f * f * (3. - 2. * f); let q = vec2i(i);
	let a = hash4i(vec4i(q, seed, 0)).xyz; let b = hash4i(vec4i(q + vec2i(1, 0), seed, 0)).xyz; let c = hash4i(vec4i(q + vec2i(0, 1), seed, 0)).xyz; let d = hash4i(vec4i(q + vec2i(1, 1), seed, 0)).xyz;
	return mix(mix(a, b, u.x), mix(c, d, u.x), u.y) * 2. - 1.;
}
fn c_grain(c: vec3f, p: vec2f, size: f32, amount: f32, color: f32, seed: i32) -> vec3f {
	let q = p / max(size, .5); let n = c_grain1(q, seed) * .65 + c_grain1(q * 2.03 + 17.3, seed + 7919) * .35; let m = mix(vec3f(n.x), n, color); let l = lum(max(c, vec3f(0.))); let s = l / (l + .18);
	return max(c * exp2(m * amount * (1.4 - s)) + m * amount * .004, vec3f(0.));
}
//@ c_zones:
// How much of a colour is shadow, middle and light: they run into each other over a fifth
fn c_zones(c: vec3f, a: f32, b: f32) -> vec3f { let l = dot(c, vec3f(1. / 3.)); let lo = clamp((l - a) * 5. + .5, 0., 1.); let hi = clamp((l - b) * 5. + .5, 0., 1.); return vec3f(1. - lo, lo - min(lo, hi), hi); }
fn c_correct(c: vec3f, sat: f32, con: f32, gam: f32, gain: f32, off: f32) -> vec3f { let l = lum(c); let x = ((vec3f(l) + (c - l) * sat - .5) * con + .5) * gain + off; return pow(max(x, vec3f(0.)), vec3f(1. / max(gam, 1e-4))); }
