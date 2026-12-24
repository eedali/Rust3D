// Kernels of the nodes with passes of their own. Each piece has a `main`; `id.xy` is the pixel that is written.
//@ cw_at:
@compute @workgroup_size(1) fn main() { textureStore(dst, vec2u(0u), dot1(t0, vec2i(vec2f(mp(0u), mp(1u))))); }
//@ cw_fill:
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) { textureStore(dst, id.xy, mp4(0u)); }
//@ cw_as:
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
	let v = dot1(t0, vec2i(id.xy)); let k = u32(mp(0u)); var o = vec4f(v.x, v.x, v.x, 1.);
	if (k == 1u) { o = vec4f(lum(v.rgb)); } if (k == 2u) { o = vec4f((v.x + v.y + v.z) / 3.); } textureStore(dst, id.xy, o);
}
//@ cw_plate:
// Numbers from outside onto the canvas: the same size as they are, smaller as the mean, larger between them
fn from_buf(x: i32, y: i32) -> vec4f {
	let w = i32(mp(0u)); let h = i32(mp(1u)); let n = u32(mp(2u)); let i = u32(clamp(y, 0, h - 1) * w + clamp(x, 0, w - 1)) * u32(mp(4u)) + u32(mp(5u)); var v = vec4f(0., 0., 0., 1.);
	for (var k = 0u; k < n; k++) { v[k] = b0[i + k]; } let s = mp(3u); if (n == 4u) { return v * s; } return vec4f(v.rgb * s, 1.);
}
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
	let size = vec2f(textureDimensions(dst)); let from_ = vec2f(mp(0u), mp(1u)); if (any(id.xy >= textureDimensions(dst))) { return; }
	if (all(size == from_)) { textureStore(dst, id.xy, from_buf(i32(id.x), i32(id.y))); return; }
	let k = from_ / size; let p = vec2f(id.xy) * k;
	if (all(k <= vec2f(1.))) { let q = p + k * .5 - .5; let i = floor(q); let f = q - i; let x = i32(i.x); let y = i32(i.y); textureStore(dst, id.xy, mix(mix(from_buf(x, y), from_buf(x + 1, y), f.x), mix(from_buf(x, y + 1), from_buf(x + 1, y + 1), f.x), f.y)); return; }
	let n = vec2i(clamp(ceil(k), vec2f(1.), vec2f(12.))); var s = vec4f(0.);
	for (var j = 0; j < n.y; j++) { for (var i = 0; i < n.x; i++) { let q = p + (vec2f(f32(i), f32(j)) + .5) / vec2f(n) * k; s += from_buf(i32(q.x), i32(q.y)); } }
	textureStore(dst, id.xy, s / f32(n.x * n.y));
}
//@ cw_decode: c_space
// Pixels of a file as light: how they were written, from which primaries, and whether the cover is in them already
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
	if (any(id.xy >= textureDimensions(dst))) { return; }
	let v = textureLoad(t0, id.xy, 0); let k = u32(mp(0u)); var c = v.rgb; let a = v.a; let given = mp(1u) > 0.;
	if (given && k != 0u && a > 0.) { c /= a; } if (k != 0u) { c = min(curve_in(k, c), vec3f(6e4)); } c = mat3x3f(mp3(2u), mp3(5u), mp3(8u)) * c;
	if (!given || k != 0u) { c *= a; } textureStore(dst, id.xy, vec4f(c, a));
}
//@ cw_place: c_foot
// A picture through a matrix that leads from the canvas to its pixels
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
	let p = vec3f(vec2f(id.xy) + .5, 1.); let a = mp3(0u); let b = mp3(3u); let q = vec2f(dot(a, p), dot(b, p)); let x = vec2f(a.x, b.x); let y = vec2f(a.y, b.y); var e = u32(mp(6u)); var k = 1.;
	// an edge stays sharp however large the pixels are
	if (e == 0u) { let z = vec2f(textureDimensions(t0)); k = c_inside(q / z, x / z, y / z); e = 1u; if (k == 0.) { textureStore(dst, id.xy, vec4f(0.)); return; } }
	textureStore(dst, id.xy, c_foot(t0, q, x, y, e, u32(mp(7u))) * k);
}
//@ cw_bokeh: c_bokeh
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
	let size = vec2f(mats[4], mats[5]); let r = select(min(size.x, size.y) * .5, mp(5u), mp(5u) > 0.); var s = vec3f(0.);
	for (var i = 0; i < 16; i++) { let q = (vec2f(id.xy) + (vec2f(f32(i % 4), f32(i / 4)) + .5) / 4. - vec2f(mats[2], mats[3]) - size * .5) / r; s += c_bokeh(vec2f(q.x, -q.y)); }
	s /= 16.; textureStore(dst, id.xy, vec4f(s, max(s.r, max(s.g, s.b))));
}
//@ c_bokeh:
// The opening of a lens: blades, turn, roundness, share of the middle that is covered, spread of the colours
fn c_blade(q: vec2f) -> f32 {
	let n = max(mp(0u), 3.); let k = 2. * PI / n; let a = atan2(q.x, q.y) - mp(1u); let b = a - k * floor(a / k) - k * .5; let edge = mix(cos(k * .5) / cos(b), 1., mp(2u)); let l = length(q) / edge;
	return select(0., 1., l <= 1. && l >= mp(3u));
}
// (one end of the colours keeps its size, the other becomes smaller by the whole spread, green by half of it)
fn c_bokeh(q: vec2f) -> vec3f { let d = min(abs(mp(4u)), .999); return vec3f(c_blade(q / (1. - select(0., d, mp(4u) > 0.))), c_blade(q / (1. - d * .5)), c_blade(q / (1. - select(0., d, mp(4u) < 0.)))); }

//@ cw_down:
// The mean of blocks, two pixels with every look: 0 size of a block, 2 nothing lies beyond the edge, 3 blocks before the first
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
	let f = vec2i(vec2f(mp(0u), mp(1u))); let n = max(f / 2, vec2i(1)); let o = vec2f((vec2i(id.xy) - vec2i(vec2f(mp(3u), mp(4u)))) * f); let step = vec2f(f) / vec2f(n); var s = vec4f(0.); let size = vec2f(textureDimensions(t0)); let cut = mp(2u) > 0.;
	for (var j = 0; j < n.y; j++) { for (var i = 0; i < n.x; i++) { let p = o + (vec2f(f32(i), f32(j)) + .5) * step; var v = tap(t0, p); if (cut) { let k = clamp((size - (p - step * .5)) / step, vec2f(0.), vec2f(1.)); v *= k.x * k.y; } s += v; } }
	textureStore(dst, id.xy, s / f32(n.x * n.y));
}
//@ cw_spline:
// Cubic B-spline between the pixels of a smaller picture (Sigg and Hadwiger 2005: four looks)
fn spline(t: texture_2d<f32>, p: vec2f) -> vec4f {
	let q = p - .5; let i = floor(q); let f = q - i; let a = 1. - f; let w0 = a * a * a / 6.; let w1 = (4. - 6. * f * f + 3. * f * f * f) / 6.; let w3 = f * f * f / 6.; let w2 = 1. - w0 - w1 - w3;
	let g0 = w0 + w1; let g1 = w2 + w3; let h0 = i - .5 + w1 / g0; let h1 = i + 1.5 + w3 / g1;
	return (tap(t, vec2f(h0.x, h0.y)) * g0.x + tap(t, vec2f(h1.x, h0.y)) * g1.x) * g0.y + (tap(t, vec2f(h0.x, h1.y)) * g0.x + tap(t, vec2f(h1.x, h1.y)) * g1.x) * g1.y;
}
//@ cw_up: cw_spline
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
	let k = vec2f(mp(0u), mp(1u)); let p = (vec2f(id.xy) + .5) / k + vec2f(mp(2u), mp(3u)); if (all(k == vec2f(1.))) { textureStore(dst, id.xy, textureLoad(t0, id.xy, 0)); return; }
	// in a direction that was not made smaller nothing is smoothed
	if (k.x == 1. || k.y == 1.) {
		let along = select(vec2f(1., 0.), vec2f(0., 1.), k.x == 1.); let q = dot(p, along) - .5; let i = floor(q); let f = q - i; let a = 1. - f; let w0 = a * a * a / 6.; let w1 = (4. - 6. * f * f + 3. * f * f * f) / 6.; let w3 = f * f * f / 6.; let g0 = w0 + w1; let g1 = 1. - g0;
		let rest = p * (1. - along); textureStore(dst, id.xy, tap(t0, rest + along * (i - .5 + w1 / g0)) * g0 + tap(t0, rest + along * (i + 1.5 + w3 / g1)) * g1); return;
	}
	textureStore(dst, id.xy, spline(t0, p));
}
//@ cw_line: c_tap
// Weights along a line: 0 direction, 2 edge, 3 how many pairs, 4 weight of the middle, then place and weight of each pair
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
	let p = vec2f(id.xy) + .5; let d = vec2f(mp(0u), mp(1u)); let e = u32(mp(2u)); let n = u32(mp(3u)); var s = c_look(t0, p, e) * mp(4u);
	if (e == 1u) { let k = 1. / vec2f(textureDimensions(t0)); for (var i = 0u; i < n; i++) { let o = d * mp(5u + i * 2u); s += (textureSampleLevel(t0, smp, (p - o) * k, 0.) + textureSampleLevel(t0, smp, (p + o) * k, 0.)) * mp(6u + i * 2u); } }
	else { for (var i = 0u; i < n; i++) { let o = d * mp(5u + i * 2u); s += (c_look(t0, p - o, e) + c_look(t0, p + o, e)) * mp(6u + i * 2u); } }
	textureStore(dst, id.xy, s);
}
//@ cw_stack:
// A blur of its own width at every pixel, between pictures of fixed width: 0 widest deviation, 1 how many pictures, 2 their deviations, and what makes 1 of the largest number
fn level(i: u32, p: vec2i) -> vec4f { switch i { case 0u: { return dot1(t0, p); } case 1u: { return dot1(t2, p); } case 2u: { return dot1(t3, p); } case 3u: { return dot1(t4, p); } case 4u: { return dot1(t5, p); } case 5u: { return dot1(t6, p); } default: { return dot1(t7, p); } } }
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
	let p = vec2i(id.xy); let n = u32(mp(1u)); let s = clamp(dot1(t1, p).x * mp(2u + n), 0., 1.) * mp(0u); var i = 0u; for (var k = 1u; k + 1u < n; k++) { if (mp(2u + k) <= s) { i = k; } }
	let a = mp(2u + i); let b = mp(3u + i); let f = clamp((s * s - a * a) / max(b * b - a * a, 1e-9), 0., 1.); textureStore(dst, id.xy, mix(level(i, p), level(i + 1u, p), f));
}
//@ cw_along: c_tap
// The mean along the way a pixel takes: 0 middle, 2 shift, 4 turn, 5 zoom, 6 edge, 7 both ways
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
	let p = vec2f(id.xy) + .5; let c = vec2f(mp(0u), mp(1u)); let v = vec2f(mp(2u), mp(3u)); let q = p - c; let e = u32(mp(6u)); let both = mp(7u) * .5;
	let way = length(v) + length(q) * (abs(mp(4u)) + abs(mp(5u))); let n = i32(clamp(ceil(way), 1., 160.)); var s = vec4f(0.);
	for (var i = 0; i < n; i++) { let t = (f32(i) + .5) / f32(n) - both; let a = mp(4u) * t; let k = 1. / max(1. + (exp(mp(5u)) - 1.) * t, 1e-3); let x = cos(a) * k; let y = sin(a) * k; s += c_look(t0, c + vec2f(q.x * x - q.y * y, q.x * y + q.y * x) + v * t, e); }
	textureStore(dst, id.xy, s / f32(n));
}
//@ cw_bilateral:
// Tomasi and Manduchi 1998, the weights by a second picture when there is one: 0 radius, 1 spread of colours, 2 step, 3 a plain
// square of all that differ by less in the mean of the channels
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
	let p = vec2i(id.xy); let r = mp(0u); let n = i32(ceil(r / mp(2u))); let g = dot1(t1, p); var s = vec4f(0.); var w = 0.;
	if (mp(3u) > 0.) { let n = i32(r); for (var y = -n; y <= n; y++) { for (var x = -n; x <= n; x++) { let q = p + vec2i(x, y); let d = abs(dot1(t1, q).rgb - g.rgb); if (d.x + d.y + d.z < mp(1u) * 3.) { s += dot1(t0, q); w += 1.; } } } textureStore(dst, id.xy, s / max(w, 1.)); return; }
	let kr = -.5 / max(mp(1u) * mp(1u), 1e-9); let ks = -4.5 / max(r * r, 1e-6);
	for (var y = -n; y <= n; y++) { for (var x = -n; x <= n; x++) { let o = vec2f(f32(x), f32(y)) * mp(2u); let l = dot(o, o); if (l > r * r + .01) { continue; } let q = p + vec2i(round(o)); let d = dot1(t1, q) - g; let k = exp(dot(d, d) * kr + l * ks); s += dot1(t0, q) * k; w += k; } }
	textureStore(dst, id.xy, s / w);
}

//@ cw_pad:
// A picture into the corner of a larger one for the transform, `0` pixels beside it as the edges go on
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
	let n = vec2i(textureDimensions(t0)); let z = vec2i(textureDimensions(dst)); var p = vec2i(id.xy); let m = i32(mp(0u)); if (p.x >= n.x + m) { p.x -= z.x; } if (p.y >= n.y + m) { p.y -= z.y; }
	let out = any(p < vec2i(-m)) || any(p >= n + m); var v = dot1(t0, p); if (mp(1u) > 0. && (any(p < vec2i(0)) || any(p >= n))) { v = vec4f(0.); } textureStore(dst, id.xy, select(v, vec4f(0.), out));
}
//@ c_fft:
// Fourier transform of a line in the memory of a work group, two complex numbers side by side (Cooley and Tukey 1965). Twiddles
// lie in the numbers from 4 on.
var<workgroup> line: array<vec4f, N>;
fn twist(v: vec4f, k: u32, sign: f32) -> vec4f { let i = 4u + k * 2u; let w = vec2f(mats[i], mats[i + 1u] * sign); return vec4f(v.x * w.x - v.y * w.y, v.x * w.y + v.y * w.x, v.z * w.x - v.w * w.y, v.z * w.y + v.w * w.x); }
fn flip(i: u32) -> u32 { return reverseBits(i) >> (32u - LOG); }
fn step_in(li: u32, s: u32, sign: f32) { // order of bits reversed in, natural out
	let h = 1u << (s - 1u); for (var q = li; q < N / 2u; q += 128u) { let k = q & (h - 1u); let i = ((q >> (s - 1u)) << s) + k; let a = line[i]; let b = twist(line[i + h], k << (LOG - s), sign); line[i] = a + b; line[i + h] = a - b; }
}
fn step_out(li: u32, s: u32, sign: f32) { // the other way round
	let h = 1u << (s - 1u); for (var q = li; q < N / 2u; q += 128u) { let k = q & (h - 1u); let i = ((q >> (s - 1u)) << s) + k; let a = line[i]; let b = line[i + h]; line[i] = a + b; line[i + h] = twist(a - b, k << (LOG - s), sign); }
}
//@ cw_fft_rows: c_fft
// 0: sign, 1: scale
@compute @workgroup_size(128) fn main(@builtin(local_invocation_index) li: u32, @builtin(workgroup_id) g: vec3u) {
	for (var i = li; i < N; i += 128u) { line[flip(i)] = textureLoad(t0, vec2u(i, g.x), 0); }
	for (var s = 1u; s <= LOG; s++) { workgroupBarrier(); step_in(li, s, mp(0u)); } workgroupBarrier();
	for (var i = li; i < N; i += 128u) { textureStore(dst, vec2u(i, g.x), line[i] * mp(1u)); }
}
//@ cw_fft_columns: c_fft
// Down the columns and nothing else: the spectrum of a kernel stays in the order the next piece needs
@compute @workgroup_size(128) fn main(@builtin(local_invocation_index) li: u32, @builtin(workgroup_id) g: vec3u) {
	for (var i = li; i < N; i += 128u) { line[i] = textureLoad(t0, vec2u(g.x, i), 0); }
	for (var s = LOG; s >= 1u; s--) { workgroupBarrier(); step_out(li, s, 1.); } workgroupBarrier();
	for (var i = li; i < N; i += 128u) { textureStore(dst, vec2u(g.x, i), line[i]); }
}
//@ cw_fft_through: c_fft
// Down the columns, times the spectrum of the kernel (a real one: both numbers get the same), and up again
@compute @workgroup_size(128) fn main(@builtin(local_invocation_index) li: u32, @builtin(workgroup_id) g: vec3u) {
	for (var i = li; i < N; i += 128u) { line[i] = textureLoad(t0, vec2u(g.x, i), 0); }
	for (var s = LOG; s >= 1u; s--) { workgroupBarrier(); step_out(li, s, 1.); } workgroupBarrier();
	for (var i = li; i < N; i += 128u) { let v = line[i]; let k = textureLoad(t1, vec2u(g.x, i), 0).xy; line[i] = vec4f(v.x * k.x - v.y * k.y, v.x * k.y + v.y * k.x, v.z * k.x - v.w * k.y, v.z * k.y + v.w * k.x); }
	for (var s = 1u; s <= LOG; s++) { workgroupBarrier(); step_in(li, s, -1.); } workgroupBarrier();
	for (var i = li; i < N; i += 128u) { textureStore(dst, vec2u(g.x, i), line[i] / f32(N)); }
}
//@ cw_cut:
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) { if (all(id.xy < textureDimensions(dst))) { textureStore(dst, id.xy, textureLoad(t0, id.xy, 0)); } }
//@ cw_up_sharp: c_tap
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) { if (mp(0u) == 1.) { textureStore(dst, id.xy, dot1(t0, vec2i(id.xy))); return; } textureStore(dst, id.xy, c_cubic(t0, (vec2f(id.xy) + .5) / mp(0u), 1u)); }
//@ cw_kernel_pad:
// The kernel with its middle in the corner, the rest wrapped round
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
	let z = vec2i(textureDimensions(dst)); let n = vec2i(textureDimensions(t0)); let r = n / 2; var p = vec2i(id.xy); if (p.x > z.x / 2) { p.x -= z.x; } if (p.y > z.y / 2) { p.y -= z.y; } p += r;
	var v = 0.; if (all(p >= vec2i(0)) && all(p < n)) { v = textureLoad(t0, p, 0)[u32(mp(0u))]; } textureStore(dst, id.xy, vec4f(v, 0., 0., 0.));
}
//@ cw_direct:
// A small kernel as it is written: every pixel looks at all others in reach
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
	let n = vec2i(textureDimensions(t1)); let r = n / 2; let p = vec2i(id.xy); let zero = mp(0u) > 0.; var s = vec4f(0.);
	for (var y = 0; y < n.y; y++) { for (var x = 0; x < n.x; x++) { let k = textureLoad(t1, vec2i(x, y), 0); if (k.w == 0.) { continue; } let q = p + r - vec2i(x, y); s += select(dot1(t0, q), dot0(t0, q), zero) * k; } }
	textureStore(dst, id.xy, s);
}
//@ cw_channels:
// One channel from each of three pictures, the cover from the middle one
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) { let p = vec2i(id.xy); let g = dot1(t1, p); textureStore(dst, id.xy, vec4f(dot1(t0, p).r, g.g, dot1(t2, p).b, g.a)); }
//@ cw_mask_mix:
// Between two pictures by a third, times a number
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) { let p = vec2i(id.xy); textureStore(dst, id.xy, mix(dot1(t0, p), dot1(t1, p), clamp(dot1(t2, p).x * mp(0u), 0., 1.))); }

//@ cw_coc:
// Radius of the blur in pixels from the distance, behind the sharp plane above 0: 0 how it is worked out, 1 sharp distance, 2 factor, 3 most
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
	let z = dot1(t1, vec2i(id.xy)).x; var r = z * mp(2u); if (mp(0u) == 0.) { r = select(1., (z - mp(1u)) / max(z, 1e-6), z < 1e9) * mp(2u); }
	let c = dot1(t0, vec2i(id.xy)); textureStore(dst, id.xy, c); textureStore(dst2, id.xy, vec4f(clamp(r, -mp(3u), mp(3u)), 0., 0., 0.));
}
//@ cw_tiles:
// Largest radius in blocks of 16, then in the blocks round them as far as the blur reaches: 0 first or second pass, 1 reach
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
	var m = vec2f(0.); let p = vec2i(id.xy);
	if (mp(0u) == 0.) { for (var y = 0; y < 16; y++) { for (var x = 0; x < 16; x++) { let r = dot1(t0, p * 16 + vec2i(x, y)).x; m = max(m, vec2f(abs(r), max(-r, 0.))); } } }
	else { let n = i32(mp(1u)); for (var y = -n; y <= n; y++) { for (var x = -n; x <= n; x++) { let v = dot1(t0, p + vec2i(x, y)).xy; let d = max(length(vec2f(f32(max(abs(x) - 1, 0)), f32(max(abs(y) - 1, 0)))) * 16., 0.); m = max(m, select(vec2f(0.), v, v >= vec2f(d))); } } }
	textureStore(dst, id.xy, vec4f(m, 0., 0.));
}
//@ cw_defocus: mixh
// Every pixel gathers those whose discs reach it (scatter as gather): discs of the same light everywhere, blades as in the lens.
// 0 how many looks, 1 blades, 2 turn, 3 roundness
fn open(a: f32) -> f32 { let n = mp(1u); if (n < 3.) { return 1.; } let k = 2. * PI / n; let b = a - k * floor(a / k) - k * .5; return mix(cos(k * .5) / cos(b), 1., mp(3u)); }
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
	let p = vec2i(id.xy); if (any(id.xy >= textureDimensions(dst))) { return; } let c = dot1(t0, p); let rc = dot1(t1, p).x; let most = dot1(t2, p / 16).xy; if (most.x < .75) { textureStore(dst, id.xy, c); return; }
	let reach = max(max(abs(rc), most.x), 1.); let n = i32(clamp(ceil(reach * reach * 1.2), 12., mp(0u)));
	let turn = f32(mixh(id.x + mixh(id.y)) >> 8u) / 16777216. * 2. * PI; let own = 1. / max(PI * rc * rc, 1.); var s = c * own; var w = own; let area = reach * reach / f32(n);
	for (var i = 0; i < n; i++) {
		let l = sqrt((f32(i) + .5) / f32(n)) * reach; let a = f32(i) * 2.39996323 + turn; let q = vec2f(p) + .5 + vec2f(cos(a), sin(a)) * l; let v = tap(t0, q); var r = dot1(t1, vec2i(q)).x;
		// what lies behind may not spill over what is sharper in front of it
		if (r > rc) { r = min(r, max(abs(rc) * 1.6 + 1., 0.)); }
		let e = open(a - mp(2u)) * abs(r); let k = clamp(e - l + .5, 0., 1.) * area * PI / max(PI * r * r, 1.); s += v * k; w += k;
	}
	textureStore(dst, id.xy, s / w);
}
//@ cw_velocity:
// Movement of a pixel while the shutter is open, half to each side, in pixels: 0 factor, 1 most
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
	let v = dot1(t0, vec2i(id.xy)); var d = vec2f(-v.x - v.z, v.y + v.w) * .25 * mp(0u); let l = length(d); if (l > mp(1u)) { d *= mp(1u) / l; } textureStore(dst, id.xy, vec4f(d, dot1(t1, vec2i(id.xy)).x, 0.));
}
//@ cw_fastest:
// The fastest movement in blocks of 16, then among the neighbours
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
	let p = vec2i(id.xy); var b = vec2f(0.); var l = -1.; let n = i32(mp(1u));
	if (mp(0u) == 0.) { for (var y = 0; y < 16; y++) { for (var x = 0; x < 16; x++) { let v = dot1(t0, p * 16 + vec2i(x, y)).xy; let k = dot(v, v); if (k > l) { l = k; b = v; } } } }
	else { for (var y = -n; y <= n; y++) { for (var x = -n; x <= n; x++) { let v = dot1(t0, p + vec2i(x, y)).xy; let k = dot(v, v); if (k > l && sqrt(k) >= max(length(vec2f(f32(x), f32(y))) - 1.5, 0.) * 16.) { l = k; b = v; } } } }
	textureStore(dst, id.xy, vec4f(b, 0., 0.));
}
//@ cw_motion: mixh
// The line search of McGuire et al. 2012 ("A Reconstruction Filter for Plausible Motion Blur") and Guertin et al. 2014, but with
// weights that are shares of the shutter time: a thing that sweeps `2 l` pixels covers each of them for `1 / 2l` of the time.
// What is nearer covers first, then the pixel's own surface; the time that is left shows what lies behind. 0 looks
fn tube(d: f32, v: f32) -> f32 { return clamp(v - d + .5, 0., 1.); }
// 1 nearer than `z`, 0 as far, -1 behind
fn side(a: f32, z: f32) -> f32 { return clamp((z - a) / max(min(abs(a), abs(z)) * .02, 1e-5), -1., 1.); }
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
	let p = vec2i(id.xy); if (any(id.xy >= textureDimensions(dst))) { return; } let c = dot1(t0, p); let vn = dot1(t2, p / 16).xy; let ln = length(vn); if (ln < .5) { textureStore(dst, id.xy, c); return; }
	let me = dot1(t1, p); let vc = length(me.xy); let zc = me.z; let n = i32(clamp(mp(0u), 4., 128.)); let j = f32(mixh(id.x + mixh(id.y)) >> 8u) / 16777216.; let mid = vec2f(p) + .5;
	var near = vec4f(0.); var nw = 0.; var own = vec4f(0.); var ow = 0.; var far = vec4f(0.); var fw = 0.;
	for (var i = 0; i < n; i++) {
		let t = (f32(i) + j) * 2. / f32(n) - 1.; let q = mid + vn * t; let v = dot1(t1, vec2i(floor(q))); let k = max(side(v.z, zc), 0.);
		if (k > 0.) { let l = abs(dot(v.xy, vn)) / ln; let a = k * tube(abs(t) * ln, l) * ln / (max(l, .5) * f32(n)); near += tap(t0, q) * a; nw += a; }
	}
	if (vc > .5) {
		for (var i = 0; i < n; i++) {
			let t = (f32(i) + j) * 2. / f32(n) - 1.; let q = mid + me.xy * t; let v = dot1(t1, vec2i(floor(q))); let k = side(v.z, zc); let o = tap(t0, q);
			if (k < 0.) { let a = -k * (1.05 - abs(t)); far += o * a; fw += a; }
			if (k > -1. && k < 1.) { let l = abs(dot(v.xy, me.xy)) / vc; let a = (1. - abs(k)) * tube(abs(t) * vc, l) * vc / (max(l, .5) * f32(n)); own += o * a; ow += a; }
		}
	}
	// what hardly moves is there all the time
	let still = clamp(1.5 - vc, 0., 1.); own = mix(own, c, still); ow = mix(ow, 1., still);
	if (ow > 1.) { own /= ow; ow = 1.; } if (nw > 1.) { near /= nw; nw = 1.; }
	let rest = select(select(c, own / max(ow, 1e-6), ow > .02), far / max(fw, 1e-6), fw > 1e-4);
	textureStore(dst, id.xy, near + (own + rest * (1. - ow)) * (1. - nw));
}

//@ cw_bright:
// What is brighter than a threshold: 0 threshold, 1 width of the soft steps at both ends, 2 most (0 = none)
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
	let v = dot1(t0, vec2i(id.xy)); let k = mp(1u); let b = max(v.r, max(v.g, v.b)); let q = clamp(b - mp(0u) + k, 0., 2. * k); var e = max(select(0., q * q / (4. * k), k > 1e-6), b - mp(0u));
	if (mp(2u) > 0.) { let h = max(k - abs(e - mp(2u)), 0.); e = min(e, mp(2u)) - select(0., h * h / (4. * k), k > 1e-6); } textureStore(dst, id.xy, vec4f(max(v.rgb, vec3f(0.)) * max(e, 0.) / max(b, 1e-6), v.a));
}
//@ cw_bloom_down:
// Thirteen looks, the first time with the bright single pixels held back (Jimenez, SIGGRAPH 2014)
fn weigh(c: vec3f, on: bool) -> f32 { return select(1., 1. / (1. + max(c.r, max(c.g, c.b))), on); }
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
	let k = vec2f(textureDimensions(t0)) / vec2f(textureDimensions(dst)); let p = (vec2f(id.xy) + .5) * k; let first = mp(0u) > 0.; var v: array<vec4f, 13>; let o = array<vec2f, 13>(vec2f(-2., -2.), vec2f(0., -2.), vec2f(2., -2.), vec2f(-1., -1.), vec2f(1., -1.), vec2f(-2., 0.), vec2f(0.), vec2f(2., 0.), vec2f(-1., 1.), vec2f(1., 1.), vec2f(-2., 2.), vec2f(0., 2.), vec2f(2., 2.));
	for (var i = 0; i < 13; i++) { v[i] = tap(t0, p + o[i]); }
	let g = array<vec4f, 5>((v[3] + v[4] + v[8] + v[9]) * .25, (v[0] + v[1] + v[5] + v[6]) * .25, (v[1] + v[2] + v[6] + v[7]) * .25, (v[5] + v[6] + v[10] + v[11]) * .25, (v[6] + v[7] + v[11] + v[12]) * .25);
	var s = vec4f(0.); var w = 0.; for (var i = 0; i < 5; i++) { let a = select(.125, .5, i == 0) * weigh(g[i].rgb, first); s += g[i] * a; w += a; } textureStore(dst, id.xy, s / w);
}
//@ cw_bloom_up:
// The smaller picture through a tent, over the present one: 0 share of the smaller one, 1 radius
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
	let k = vec2f(textureDimensions(t0)) / vec2f(textureDimensions(dst)); let p = (vec2f(id.xy) + .5) * k; let r = mp(1u); var s = vec4f(0.);
	for (var y = -1; y <= 1; y++) { for (var x = -1; x <= 1; x++) { s += tap(t0, p + vec2f(f32(x), f32(y)) * r) * f32((2 - abs(x)) * (2 - abs(y))) / 16.; } }
	textureStore(dst, id.xy, dot1(t1, vec2i(id.xy)) * mp(2u) + s * mp(0u));
}
//@ cw_up_soft: cw_spline
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) { textureStore(dst, id.xy, spline(t0, (vec2f(id.xy) + .5) * vec2f(textureDimensions(t0)) / vec2f(textureDimensions(dst)))); }
//@ cw_streak:
// Four looks along a line, every pass four times as far (Kawase, GDC 2003): 0 step, 2 fade, 3 colours
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
	let p = vec2f(id.xy) + .5; let d = vec2f(mp(0u), mp(1u)); let f = mp(2u); let m = mp(3u); let n = vec2f(textureDimensions(t0)); var s = vec3f(0.); var w = vec3f(0.); let hue = array<vec3f, 4>(vec3f(1.), vec3f(1., 1. - m, 1. - m), vec3f(1. - m, 1., 1. - m), vec3f(1. - m, 1. - m, 1.));
	for (var i = 0; i < 4; i++) { let q = p + d * f32(i); let k = hue[i] * pow(f, f32(i)); w += k; if (all(q >= vec2f(0.)) && all(q < n)) { s += tap(t0, q).rgb * k; } } textureStore(dst, id.xy, vec4f(s / w, 1.));
}
//@ cw_streak_even:
// The same in whole steps, one after the other: 0 step, 2 what is left after a pixel, 3 how much the colours lose, 4 factor, 5 length of the step
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
	let p = vec2f(id.xy) + .5; let d = vec2f(mp(0u), mp(1u)) * mp(5u); let m = 1. - mp(3u); let n = vec2f(textureDimensions(t0)); var s = vec3f(0.); let hue = array<vec3f, 4>(vec3f(1.), vec3f(1., m, m), vec3f(m, m, 1.), vec3f(m, 1., m));
	for (var i = 0; i < 4; i++) { let q = p + d * f32(i); if (all(q >= vec2f(0.)) && all(q < n)) { s += tap(t0, q).rgb * hue[i] * pow(mp(2u), f32(i) * mp(5u)); } } textureStore(dst, id.xy, vec4f(s * mp(4u), 1.));
}
//@ cw_rays_even:
// Towards a light, less by the square of the way that is left: 0 light, 2 longest way, 3 looks
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
	let p = vec2f(id.xy) + .5; let to = vec2f(mp(0u), mp(1u)) - p; let l = length(to); let far = min(l, mp(2u)); let n = i32(clamp(ceil(far), 1., mp(3u))); let way = to / max(l, 1e-6); var s = vec3f(0.); var w = 0.;
	for (var i = 0; i < n; i++) { let t = f32(i) / f32(n) * far; let k = 1. - f32(i) / f32(n); s += tap(t0, p + way * t).rgb * k * k; w += k * k; } textureStore(dst, id.xy, vec4f(s / w, 1.));
}
//@ cw_ghosts:
// The bright parts turned over through the middle at some sizes, in the colours of the coats of a lens: 0 how many, 1 colours, 2 middle
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
	let z = vec2f(textureDimensions(dst)); let c = vec2f(mp(2u), mp(3u)); let p = (vec2f(id.xy) + .5) / z - c; let n = i32(mp(0u)); let m = mp(1u); var s = vec3f(0.);
	for (var i = 0; i < n; i++) {
		let f = f32(i); let k = select(1., -1., i % 2 == 0) * (.35 + .55 * f); let q = p * k; let e = clamp(1. - length(q) * 1.5, 0., 1.); let shift = .012 * m * (f + 1.); let h = clamp(abs(fract(vec3f(f * .381966) + vec3f(0., 2. / 3., 1. / 3.)) * 6. - 3.) - 1., vec3f(0.), vec3f(1.));
		let sz = vec2f(textureDimensions(t0)); let v = vec3f(tap(t0, (q * (1. - shift) + c) * sz).r, tap(t0, (q + c) * sz).g, tap(t0, (q * (1. + shift) + c) * sz).b); s += v * mix(vec3f(1.), h, m) * e * e;
	}
	textureStore(dst, id.xy, vec4f(s / f32(max(n, 1)), 1.));
}
//@ cw_rays:
// Towards a light, every pass eight looks over a part of the way (after Mitchell, GPU Gems 3): 0 light, 2 part of this pass, 3 weight at its end
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
	let p = vec2f(id.xy) + .5; let to = vec2f(mp(0u), mp(1u)) - p; let l = length(to); let way = to / max(l, 1e-6) * min(l, mp(4u)); let e = mp(2u) * mp(5u); var s = vec4f(0.); var w = 0.;
	for (var i = 0; i < 8; i++) { let t = f32(i) / 8. * e; let k = pow(mp(3u), t) * (1. - t / max(mp(5u), 1e-4)); s += tap(t0, p + way * t) * k; w += k; } textureStore(dst, id.xy, vec4f(s.rgb / w, 1.));
}
//@ cw_add:
// 0 factor of the first, 1 of the second, 2 tint of the second; the cover grows with light that is added
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
	let p = vec2i(id.xy); let a = dot1(t0, p); let k = 1. / vec2f(textureDimensions(dst)); let b = textureSampleLevel(t1, smp, (vec2f(id.xy) + .5) * k, 0.); var c = b.rgb; c = mix(vec3f(lum(c)), c, mp(5u)) * mp3(2u) * mp(1u); textureStore(dst, id.xy, vec4f(a.rgb * mp(0u) + c, a.a));
}
//@ cw_sum:
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) { let p = vec2i(id.xy); textureStore(dst, id.xy, dot1(t0, p) * mp(0u) + dot1(t1, p) * mp(1u)); }

//@ cw_edge_points:
// Where the line of one half crosses between pixels, the nearest of the four sides
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
	let p = vec2i(id.xy); let n = vec2i(textureDimensions(t0)); let m = dot1(t0, p).x - .5; var b = vec3f(0., 0., 1e30); let o = array<vec2i, 4>(vec2i(1, 0), vec2i(-1, 0), vec2i(0, 1), vec2i(0, -1));
	for (var i = 0; i < 4; i++) { let q = p + o[i]; if (any(q < vec2i(0)) || any(q >= n)) { continue; } let v = dot1(t0, q).x - .5; if ((m >= 0.) == (v >= 0.)) { continue; } let t = m / (m - v); if (t < b.z) { b = vec3f(vec2f(p) + .5 + vec2f(o[i]) * t, t); } }
	textureStore(dst, id.xy, vec4f(b.xy, select(0., 1., b.z < 1e29), 0.));
}
//@ cw_jump:
// The nearest of all points by jumps (Rong and Tan 2006): 0 length of the jump
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
	let p = vec2i(id.xy); let n = vec2i(textureDimensions(t0)); let s = i32(mp(0u)); let c = vec2f(p) + .5; var b = vec4f(0.); var l = 1e30;
	for (var i = 0; i < 9; i++) { let q = p + vec2i(i % 3 - 1, i / 3 - 1) * s; if (any(q < vec2i(0)) || any(q >= n)) { continue; } let v = textureLoad(t0, q, 0); if (v.z == 0.) { continue; } let d = v.xy - c; let k = dot(d, d); if (k < l) { l = k; b = v; } }
	textureStore(dst, id.xy, b);
}
//@ cw_distance:
// How far from the line, below 0 inside
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
	let p = vec2i(id.xy); let v = dot1(t0, p); let m = dot1(t1, p).x >= .5; let d = select(1e6, distance(v.xy, vec2f(p) + .5), v.z > 0.); textureStore(dst, id.xy, vec4f(select(d, -d, m)));
}
//@ cw_grow:
// From the distance to a mask that was moved out or in: 0 by how much, 1 soft edge, which lies inside the new line
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
	// (a soft edge counts whole pixels, the first on either side is 1)
	let d = dot1(t0, vec2i(id.xy)).x; let k = min(mp(1u), 1.); textureStore(dst, id.xy, vec4f(clamp((mp(0u) - d + .5 * (1. - k) - select(-.5, .5, d > 0.) * k) / max(mp(1u), 1.), 0., 1.)));
}
//@ cw_round:
// The largest in a circle, or the smallest: 0 radius, 1 = -1 for the smallest
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
	let p = vec2i(id.xy); let r = mp(0u); let s = mp(1u); let n = i32(floor(r)); var m = dot1(t0, p) * s;
	for (var y = -n; y <= n; y++) { let w = i32(floor(sqrt(max(r * r - f32(y * y), 0.)) + 1e-3)); for (var x = -w; x <= w; x++) { m = max(m, dot1(t0, p + vec2i(x, y)) * s); } }
	textureStore(dst, id.xy, m * s);
}
//@ cw_feather:
// Along a line: the mean by a Gauss, and the largest value less what its distance takes; where that is large it counts, else the
// mean. 0 direction, 2 reach (below 0 the dark grows), 3 how the distance counts
fn fade(t: f32, k: u32) -> f32 { switch k { case 0u: { return t * t * (3. - 2. * t); } case 1u: { return sqrt(max(t * (2. - t), 0.)); } case 2u: { return sqrt(t); } case 3u: { return t * t; } case 5u: { return t * (2. - t); } default: { return t; } } }
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
	let p = vec2i(id.xy); let d = vec2i(i32(mp(0u)), i32(mp(1u))); let r = abs(mp(2u)); let dark = mp(2u) < 0.; let n = i32(floor(r)); let kind = u32(mp(3u)); var m = 0.; var w = 0.; var most = 0.;
	for (var i = -n; i <= n; i++) { var v = dot1(t0, p + d * i).x; if (dark) { v = 1. - v; } let t = f32(abs(i)) / r; let k = exp(-4.5 * t * t); m += v * k; w += k; most = max(most, v * fade(1. - t, kind)); }
	let v = mix(m / w, most, most); textureStore(dst, id.xy, vec4f(select(v, 1. - v, dark)));
}
//@ cw_most:
// The largest (or smallest, 2 = -1) of nine along a line: 0 direction, 3 places
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
	let p = vec2i(id.xy); let d = vec2i(i32(mp(0u)), i32(mp(1u))); let s = mp(2u); var m = dot1(t0, p) * s; for (var i = 0u; i < 4u; i++) { let o = d * i32(mp(3u + i)); m = max(m, max(dot1(t0, p + o) * s, dot1(t0, p - o) * s)); } textureStore(dst, id.xy, m * s);
}
//@ cw_double_edge:
// From 1 at the inner mask to 0 at the outer one, by the distances to both
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
	let p = vec2i(id.xy); let a = dot1(t0, p).x; let b = -dot1(t1, p).x; textureStore(dst, id.xy, vec4f(select(select(clamp(b / max(a + b, 1e-6), 0., 1.), 0., b <= 0.), 1., a <= 0.)));
}
//@ cw_pull:
// Half the size: the mean of what is there, weighed by its cover (Grossman and Dally 1998)
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
	let p = vec2i(id.xy) * 2; let s = dot0(t0, p) + dot0(t0, p + vec2i(1, 0)) + dot0(t0, p + vec2i(0, 1)) + dot0(t0, p + vec2i(1, 1)); let k = select(1., 1. / s.a, s.a > 1.); textureStore(dst, id.xy, s * k);
}
//@ cw_push:
// Holes from the smaller picture
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
	let v = dot1(t0, vec2i(id.xy)); if (v.a >= 1.) { textureStore(dst, id.xy, v); return; } let s = tap(t1, (vec2f(id.xy) + .5) * .5); textureStore(dst, id.xy, v + s * (1. - v.a));
}
//@ cw_inpaint:
// The filled picture as far as asked: 0 distance
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
	let p = vec2i(id.xy); let v = dot1(t0, p); let f = dot1(t1, p); let d = dot1(t2, p).x; textureStore(dst, id.xy, select(v, v + f * (1. - v.a) * clamp(mp(0u) + .5 - d, 0., 1.), v.a < 1.));
}
//@ cw_first:
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) { textureStore(dst, id.xy, vec4f(dot1(t0, vec2i(id.xy)).x)); }
//@ cw_opaque:
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) { textureStore(dst, id.xy, vec4f(dot1(t0, vec2i(id.xy)).a)); }

//@ cw_kuwahara:
// Four squares round the pixel, the calmest wins (Kuwahara 1976): 0 radius, 1 step
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
	let p = vec2i(id.xy); let r = i32(mp(0u)); let st = i32(mp(1u)); var best = vec4f(0.); var low = 1e30;
	for (var q = 0; q < 4; q++) { let sx = select(-1, 1, (q & 1) == 1); let sy = select(-1, 1, (q & 2) == 2); var m = vec4f(0.); var m2 = vec3f(0.); var n = 0.;
		for (var y = 0; y <= r; y += st) { for (var x = 0; x <= r; x += st) { let v = dot1(t0, p + vec2i(x * sx, y * sy)); m += v; m2 += v.rgb * v.rgb; n += 1.; } } m /= n; let k = dot(max(m2 / n - m.rgb * m.rgb, vec3f(0.)), vec3f(1.)); if (k < low) { low = k; best = m; } }
	textureStore(dst, id.xy, best);
}
//@ cw_tensor:
// Structure tensor from Sobel differences
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
	let p = vec2i(id.xy); var v: array<vec3f, 9>; for (var i = 0; i < 9; i++) { let c = max(dot1(t0, p + vec2i(i % 3 - 1, i / 3 - 1)).rgb, vec3f(0.)); v[i] = c / (1. + c); }
	let x = (v[2] + 2. * v[5] + v[8] - v[0] - 2. * v[3] - v[6]) * .25; let y = (v[6] + 2. * v[7] + v[8] - v[0] - 2. * v[1] - v[2]) * .25; textureStore(dst, id.xy, vec4f(dot(x, x), dot(x, y), dot(y, y), 1.));
}
//@ cw_painted:
// Kyprianidis, Semmo, Kang and Doellner 2010/2011: eight sectors of an ellipse along the brush, weighed by how calm they are.
// 0 radius, 1 sharpness, 2 how long the ellipse gets, 3 step
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
	let p = vec2i(id.xy); let t = dot1(t1, p); let r = mp(0u); let q = sqrt(max((t.x - t.z) * (t.x - t.z) + 4. * t.y * t.y, 0.)); let l1 = .5 * (t.x + t.z + q); let l2 = .5 * (t.x + t.z - q); let a = select(0., (l1 - l2) / (l1 + l2), l1 + l2 > 1e-9);
	let phi = .5 * atan2(2. * t.y, t.x - t.z) + PI * .5; let al = 1. / max(mp(2u), 1e-3); let ex = r * clamp((al + a) / al, 1., 2.5); let ey = r * clamp(al / (al + a), .3, 1.); let c = cos(phi); let s = sin(phi); let bx = i32(ceil(sqrt(ex * ex * c * c + ey * ey * s * s))); let by = i32(ceil(sqrt(ex * ex * s * s + ey * ey * c * c)));
	var m: array<vec4f, 8>; var v2: array<vec3f, 8>; var wa: array<f32, 8>; let st = i32(mp(3u)); let zeta = 2. / max(r, 1.); let eta = .8 * (zeta + 1.) / (.3826834 * .3826834);
	for (var y = -by; y <= by; y += st) { for (var x = -bx; x <= bx; x += st) {
		let o = vec2f(f32(x), f32(y)); let e = vec2f((o.x * c + o.y * s) / ex, (-o.x * s + o.y * c) / ey); let d = dot(e, e); if (d > 1.) { continue; } let col = dot1(t0, p + vec2i(x, y)); let g = exp(-3.125 * d); let u = e * .5; var z: array<f32, 8>; var sum = 0.; let vx = zeta - eta * u.x * u.x; let vy = zeta - eta * u.y * u.y;
		z[0] = pow(max(u.y + vx, 0.), 2.); z[2] = pow(max(-u.x + vy, 0.), 2.); z[4] = pow(max(-u.y + vx, 0.), 2.); z[6] = pow(max(u.x + vy, 0.), 2.); let h = .70710678 * vec2f(u.x - u.y, u.x + u.y); let hx = zeta - eta * h.x * h.x; let hy = zeta - eta * h.y * h.y;
		z[1] = pow(max(h.y + hx, 0.), 2.); z[3] = pow(max(-h.x + hy, 0.), 2.); z[5] = pow(max(-h.y + hx, 0.), 2.); z[7] = pow(max(h.x + hy, 0.), 2.); for (var k = 0; k < 8; k++) { sum += z[k]; } if (sum <= 0.) { continue; }
		for (var k = 0; k < 8; k++) { let w = z[k] * g / sum; m[k] += col * w; v2[k] += col.rgb * col.rgb * w; wa[k] += w; }
	} }
	var q8: array<f32, 8>; var low = 1e30; for (var k = 0; k < 8; k++) { if (wa[k] <= 0.) { continue; } let av = m[k] / wa[k]; let sd = sqrt(max(v2[k] / wa[k] - av.rgb * av.rgb, vec3f(0.))); q8[k] = dot(sd, vec3f(1.)) / max(lum(abs(av.rgb)), .02) * 8.; low = min(low, q8[k]); }
	// the calmest sector is the measure, or all weights could be nothing
	low = max(low, 1.); var o = vec4f(0.); var ow = 0.; for (var k = 0; k < 8; k++) { if (wa[k] <= 0.) { continue; } let w = 1. / (pow(1. / low, mp(1u)) + pow(q8[k] / low, mp(1u))); o += m[k] / wa[k] * w; ow += w; }
	textureStore(dst, id.xy, o / max(ow, 1e-9));
}

//@ cw_facts:
// Sums over blocks of eight: of brightness, its logarithm, colours (dst) and the smallest, largest, and how many (dst2).
// 0 first pass, 1 which channel counts as brightness (0 all), 2 take the value as it is
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
	let n = vec2i(textureDimensions(t0)); let p = vec2i(id.xy) * 8; var s = vec4f(0.); var e = vec4f(1e30, -1e30, 0., 0.); let first = mp(0u) > 0.; let ch = u32(mp(1u));
	for (var y = 0; y < 8; y++) { for (var x = 0; x < 8; x++) { let q = p + vec2i(x, y); if (any(q >= n)) { continue; } let v = textureLoad(t0, q, 0);
		if (first) { var l = lum(v.rgb); if (ch > 0u) { l = v[ch - 1u]; } if (mp(2u) > 0.) { l = v.x; if (abs(l) >= 1e9) { continue; } } s += vec4f(l, log(max(l, 0.) + 1e-4), l * l, 0.); e = vec4f(min(e.x, l), max(e.y, l), e.z + 1., 0.); }
		else { let w = textureLoad(t1, q, 0); s += v; e = vec4f(min(e.x, w.x), max(e.y, w.y), e.z + w.z, 0.); } } }
	textureStore(dst, id.xy, s); textureStore(dst2, id.xy, e);
}
//@ cw_mean_color:
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
	let n = vec2i(textureDimensions(t0)); let p = vec2i(id.xy) * 8; var s = vec4f(0.); for (var y = 0; y < 8; y++) { for (var x = 0; x < 8; x++) { let q = p + vec2i(x, y); if (any(q >= n)) { continue; } let v = textureLoad(t0, q, 0); s += select(v, vec4f(max(v.rgb, vec3f(0.)), 1.), mp(0u) > 0.); } } textureStore(dst, id.xy, s);
}
//@ cw_tonemap:
// 0 kind; Reinhard et al. 2002: 1 key, 2 offset, 3 gamma; Reinhard and Devlin 2005: 1 strength, 2 contrast, 3 adaptation, 4 colour
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
	let v = dot1(t0, vec2i(id.xy)); let s = dot1(t1, vec2i(0)); let e = dot1(t2, vec2i(0)); let n = max(e.z, 1.); let c = max(v.rgb, vec3f(0.)); var o = c;
	if (mp(0u) == 0.) { let k = mp(1u) / max(exp(s.y / n), 1e-9); let x = c * k; o = pow(x / (x + mp(2u)), vec3f(1. / max(mp(3u), 1e-3))); }
	else {
		let mean = dot1(t3, vec2i(0)); let ca = mean.rgb / max(mean.w, 1.); let la = s.x / n; let lg = s.y / n; let lo = log(max(e.x, 0.) + 1e-4); let hi = log(max(e.y, 0.) + 1e-4); let k = select((hi - lg) / (hi - lo), .5, hi - lo < 1e-6); var m = mp(2u); if (m <= 0.) { m = .3 + .7 * pow(max(k, 0.), 1.4); } let f = exp(-mp(1u)); let l = lum(c);
		let il = mix(vec3f(l), c, mp(4u)); let ig = mix(vec3f(la), ca, mp(4u)); let ia = mix(ig, il, mp(3u)); o = c / (c + pow(max(f * ia, vec3f(1e-9)), vec3f(m)));
	}
	textureStore(dst, id.xy, vec4f(o, v.a));
}
//@ cw_normalize:
// Smallest to 0, largest to 1; what is infinitely far to 1
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) { let v = dot1(t0, vec2i(id.xy)).x; let e = dot1(t1, vec2i(0)); textureStore(dst, id.xy, vec4f(clamp(select((v - e.x) / max(e.y - e.x, 1e-20), select(0., 1., v > 0.), abs(v) >= 1e9 || e.y <= e.x), 0., 1.))); }
//@ cw_levels:
@compute @workgroup_size(1) fn main() { let s = dot1(t0, vec2i(0)); let n = max(dot1(t1, vec2i(0)).z, 1.); let m = s.x / n; textureStore(dst, vec2u(0u), vec4f(m)); textureStore(dst2, vec2u(0u), vec4f(sqrt(max(s.z / n - m * m, 0.)))); }
//@ cw_ends:
@compute @workgroup_size(1) fn main() { let e = dot1(t0, vec2i(0)); textureStore(dst, vec2u(0u), vec4f(e.x)); textureStore(dst2, vec2u(0u), vec4f(e.y)); }
//@ cw_lut: c_space
// A table of colours: 0 points of the cube (0 none), 1 points of the curve (0 none), 2 lowest and 5 highest of the cube, 8 and 11 of the
// curve, 14 strength, 15 how the numbers are written (-1 as they come), 16 matrix to its primaries, 25 how the result is written, 26 matrix back
fn cell(i: vec3i, n: i32) -> vec3f { return textureLoad(t1, vec2i(i.x + i.y * n, i.z), 0).rgb; }
fn cube(c: vec3f, n: i32) -> vec3f {
	let p = clamp(c, vec3f(0.), vec3f(1.)) * f32(n - 1); let i = min(vec3i(p), vec3i(n - 2)); let f = p - vec3f(i); let a = step(f.yzx, f.xyz); let b = 1. - a; let hi = max(f.x, max(f.y, f.z)); let lo = min(f.x, min(f.y, f.z)); let mid = f.x + f.y + f.z - hi - lo;
	// the corners in the order of the fractions, greatest first
	var one = vec3i(0, 0, 1); if (f.x >= f.y && f.x >= f.z) { one = vec3i(1, 0, 0); } else if (f.y >= f.z) { one = vec3i(0, 1, 0); }
	var last = vec3i(1, 0, 0); if (f.z <= f.x && f.z <= f.y) { last = vec3i(0, 0, 1); } else if (f.y <= f.x) { last = vec3i(0, 1, 0); }
	return cell(i, n) * (1. - hi) + cell(i + one, n) * (hi - mid) + cell(i + 1 - last, n) * (mid - lo) + cell(i + 1, n) * lo;
}
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
	let v = dot1(t0, vec2i(id.xy)); let a = select(1., v.a, v.a > 0.); let light = v.rgb / a; let k = i32(mp(15u)); var c = light; if (k >= 0) { c = curve_out(u32(k), mat3x3f(mp3(16u), mp3(19u), mp3(22u)) * light); } let before = c;
	let m = i32(mp(1u)); if (m > 0) { let q = clamp((c - mp3(8u)) / (mp3(11u) - mp3(8u)), vec3f(0.), vec3f(1.)) * f32(m - 1); let i = min(vec3i(q), vec3i(m - 2)); let f = q - vec3f(i); let W = 1024; for (var j = 0; j < 3; j++) { c[j] = mix(textureLoad(t2, vec2i(i[j] % W, i[j] / W), 0)[j], textureLoad(t2, vec2i((i[j] + 1) % W, (i[j] + 1) / W), 0)[j], f[j]); } }
	let n = i32(mp(0u)); if (n > 0) { c = cube((c - mp3(2u)) / (mp3(5u) - mp3(2u)), n); }
	let back = i32(mp(25u)); if (back >= 0) { c = mat3x3f(mp3(26u), mp3(29u), mp3(32u)) * curve_in(u32(back), c); } textureStore(dst, id.xy, vec4f(mix(light, c, mp(14u)) * a, v.a));
}
//@ cw_view: c_show c_space
// The way to a screen: 0 light times this, 1 the numbers become light again (sRGB)
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) { let v = dot1(t0, vec2i(id.xy)); let a = select(1., v.a, v.a > 0.); var c = show_table(v.rgb / a * mp(0u)); if (mp(1u) > 0.) { c = curve_in(1u, c); } textureStore(dst, id.xy, vec4f(c * a, v.a)); }

//@ cw_key: c_ycc
// Colour difference key (Vlahos): 0 key colour, 3 channel, 4 balance, 5 black, 6 white
fn over(c: vec3f) -> f32 { let k = u32(mp(3u)); var a = c.y; var b = c.z; if (k == 1u) { a = c.x; } if (k == 2u) { a = c.x; b = c.y; } return c[k] - mix(min(a, b), max(a, b), mp(4u)); }
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
	let p = vec2i(id.xy); let v = dot1(t0, p); let k = max(over(mp3(0u)), 1e-6); let m = 1. - clamp(over(v.rgb) / k, 0., 1.); var a = clamp((m - mp(5u)) / max(mp(6u) - mp(5u), 1e-6), 0., 1.);
	a = max(a, clamp(dot1(t2, p).x, 0., 1.)); a = min(a, 1. - clamp(dot1(t1, p).x, 0., 1.)); textureStore(dst, id.xy, vec4f(a));
}
//@ cw_chroma_blur: c_ycc
// Brightness of the first, colour of the second
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) { let p = vec2i(id.xy); let v = dot1(t0, p); let a = c_ycc(v.rgb, 2u); let b = c_ycc(dot1(t1, p).rgb, 2u); textureStore(dst, id.xy, vec4f(c_rgb(vec3f(a.x, b.yz), 2u), v.a)); }
//@ cw_unspill:
// 0 key colour, 3 channel, 4 how much, 5 balance
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
	let p = vec2i(id.xy); let v = dot1(t0, p); let m = dot1(t1, p).x; let k = u32(mp(3u)); var a = v.y; var b = v.z; if (k == 1u) { a = v.x; } if (k == 2u) { a = v.x; b = v.y; } let d = max(v[k] - mix(min(a, b), max(a, b), mp(5u)), 0.) * mp(4u); var c = v.rgb; c[k] -= d; textureStore(dst, id.xy, vec4f(c, v.a) * m);
}
//@ cw_near_edge:
// Where the matte changes within a reach: 0 radius, 1 tolerance
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
	let p = vec2i(id.xy); let r = i32(mp(0u)); let c = dot1(t0, p).x; var hi = c; var lo = c; for (var y = -r; y <= r; y++) { for (var x = -r; x <= r; x++) { let v = dot1(t0, p + vec2i(x, y)).x; hi = max(hi, v); lo = min(lo, v); } } textureStore(dst, id.xy, vec4f(select(0., 1., hi - lo > mp(1u))));
}
//@ cw_thumb: c_show c_space
// A small picture for the node editor, one of many on a sheet: 0 kind (0 colour, 1 number, 2 direction), 1 factor, where it goes,
// 4 no more than the curve of the screen
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
	if (any(id.xy >= textureDimensions(t0))) { return; } let v = dot1(t0, vec2i(id.xy)); let k = u32(mp(0u)); var c: vec3f; var a = 1.;
	if (k == 0u) { a = clamp(v.a, 0., 1.); c = v.rgb / max(a, 1e-4) * mp(1u); if (mp(4u) > 0.) { c = curve_out(1u, clamp(c, vec3f(0.), vec3f(1.))); } else { c = show_table(c); } } else { c = curve_out(1u, clamp(select(abs(v.xyz), v.xxx, k == 1u), vec3f(0.), vec3f(1.))); }
	textureStore(dst, id.xy + vec2u(u32(mp(2u)), u32(mp(3u))), vec4f(clamp(c, vec3f(0.), vec3f(1.)), a));
}
//@ cw_gain:
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) { let v = dot1(t0, vec2i(id.xy)); textureStore(dst, id.xy, vec4f(v.rgb * mp3(0u), v.a)); }
//@ cw_times:
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) { textureStore(dst, id.xy, dot1(t0, vec2i(id.xy)) * mp(0u)); }
