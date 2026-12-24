// The viewport: surfaces go into a small G-buffer, one pass lights them, overlays follow, and jittered pictures add up
// to a smooth one while nothing moves.
struct Frame {
	vp: mat4x4f,
	inv: mat4x4f,
	view: mat4x4f,
	eye: vec4f,		// w: 1 = perspective
	res: vec2f,
	sample: u32,
	flags: u32,
	bg_a: vec4f,
	bg_b: vec4f,
	select: vec4f,
	active_: vec4f,
	single: vec4f,		// w: size of a pixel of the traced picture
	xray: f32,
	wire: f32,
	light: u32,
	cavity: f32,
	grid: f32,		// size of the fine cells
	grid_fade: f32,
	film_n: f32,
	exposure: f32,
	tone: vec4f,	// slope, power, saturation, 1 / gamma
	view_kind: u32,
	film_w: u32,
	ao: f32,
	plane: u32,		// grid lies across this axis: 0 = Z, 1 = Y, 2 = X
	back_at: vec4f,	// a picture behind the scene: left, top, width, height in pixels
	back: vec4u,
	back_k: vec4f,	// how much of it is seen; 1 = over the scene; its pixels per pixel of the view
}
struct Item {
	model: mat4x4f,
	normal: mat3x3f,
	color: vec4f,
	idx: u32, pos: u32, nrm: u32, slots: u32,
	mats: u32, slot_count: u32, id: u32, edges: u32,
	color_attr: u32,
	flags: u32,		// 1 = normals per vertex, 2 = colours per vertex
	mask: u32, cover: u32, uv: u32,
	mask_k: f32, cover_k: f32, pad: u32,
}
@group(0) @binding(0) var<uniform> f: Frame;
@group(0) @binding(1) var<storage, read> heap: array<u32>;
@group(0) @binding(2) var<storage, read> items: array<Item>;
@group(0) @binding(3) var<storage, read> mats: array<vec4f>;	// per slot: colour; metallic, roughness, alpha; picture

const SELECTED = 0x80000000u;
const ACTIVE = 0x40000000u;
const GHOSTED = 0x20000000u;
const ID = 0x00ffffffu;

fn at3(o: u32) -> vec3f { return bitcast<vec3f>(vec3u(heap[o], heap[o + 1u], heap[o + 2u])); }
fn oct(v: u32) -> vec3f {
	let e = vec2f(f32(i32(v << 16u) >> 16u), f32(i32(v) >> 16u)) / 32767.;
	var n = vec3f(e, 1. - abs(e.x) - abs(e.y));
	if (n.z < 0.) { n = vec3f((1. - abs(n.yx)) * select(vec2f(-1.), vec2f(1.), n.xy >= vec2f(0.)), n.z); }
	return normalize(n);
}
fn noise(p: vec2f, s: u32) -> f32 {
	// interleaved gradient noise, moved on for every sample
	let q = p + 5.588238 * f32(s % 64u);
	return fract(52.9829189 * fract(dot(q, vec2f(0.06711056, 0.00583715))));
}

// ---------------------------------------------------------------- surfaces
struct Surface {
	@builtin(position) p: vec4f,
	@location(0) n: vec3f,
	@location(1) w: vec3f,
	@location(2) @interpolate(flat) item: u32,
	@location(3) @interpolate(flat) slot: u32,
	@location(4) tint: vec4f,
	@location(5) uv: vec2f,
	@location(6) mask: f32,
}
@vertex fn surface_vs(@builtin(vertex_index) v: u32, @builtin(instance_index) i: u32) -> Surface {
	let k = items[i];
	let t = v / 3u;
	let p = at3(k.pos + heap[k.idx + v] * 3u);
	var o: Surface;
	let w = k.model * vec4f(p, 1.);
	o.p = f.vp * w;
	o.w = w.xyz;
	if (k.nrm != 0u) { o.n = k.normal * oct(heap[k.nrm + select(v, heap[k.idx + v], (k.flags & 1u) != 0u)]); } else {
		let a = at3(k.pos + heap[k.idx + t * 3u] * 3u); let b = at3(k.pos + heap[k.idx + t * 3u + 1u] * 3u); let c = at3(k.pos + heap[k.idx + t * 3u + 2u] * 3u);
		o.n = k.normal * cross(b - a, c - a);
	}
	o.item = i;
	o.slot = 0u;
	if (k.slots != 0u) { o.slot = min(heap[k.slots + t], k.slot_count - 1u); }
	o.tint = vec4f(1.);
	if (k.color_attr != 0u) { let u = unpack4x8unorm(heap[k.color_attr + select(v, heap[k.idx + v], (k.flags & 2u) != 0u)]); o.tint = vec4f(u.rgb, 1.); if (mats[k.mats + 1u].w > 0.) { o.tint = vec4f(u.rgb * u.rgb, u.a); } }
	o.uv = vec2f(0.);
	if (k.uv != 0u) { o.uv = bitcast<vec2f>(vec2u(heap[k.uv + v * 2u], heap[k.uv + v * 2u + 1u])); }
	o.mask = 0.;
	if (k.mask != 0u) { o.mask = bitcast<f32>(heap[k.mask + heap[k.idx + v]]) * k.mask_k; }
	if (k.cover != 0u) {
		let c = heap[k.cover + t];
		if (c >= 0xff000000u) { o.p = vec4f(2., 2., 2., 1.); }
		o.tint = vec4f(o.tint.rgb * mix(vec3f(1.), unpack4x8unorm(c).rgb, k.cover_k), o.tint.a);
	}
	return o;
}
// a picture in tiles of 64 x 64 pixels, followed by its smaller versions
fn linear(c: vec3f) -> vec3f { return select(pow((c + .055) / 1.055, vec3f(2.4)), c / 12.92, c <= vec3f(.04045)); }
fn texel(at: u32, w: u32, p: vec2u, decode: bool) -> vec4f {
	let c = unpack4x8unorm(heap[at + ((p.x >> 6u) + (p.y >> 6u) * ((w + 63u) >> 6u)) * 4096u + (p.x & 63u) + (p.y & 63u) * 64u]);
	if (decode) { return vec4f(linear(c.rgb), c.a); }
	return c;
}
fn picture_at(q: vec4u, uv: vec2f, size: f32) -> vec4f {
	var at = q.x; var w = q.y; var h = q.z;
	var l = u32(max(log2(max(size, 1e-6)), 0.));
	while (l > 0u && (w > 64u || h > 64u)) { at += ((w + 63u) >> 6u) * ((h + 63u) >> 6u) * 4096u; w = max(w / 2u, 1u); h = max(h / 2u, 1u); l--; }
	let p = fract(vec2f(uv.x, 1. - uv.y)) * vec2f(f32(w), f32(h)) - .5;
	let b = floor(p); let d = p - b;
	let a = vec2u((vec2i(b) + vec2i(i32(w), i32(h))) % vec2i(i32(w), i32(h)));
	let e = vec2u((a.x + 1u) % w, (a.y + 1u) % h);
	let k = q.w != 0u;
	return mix(mix(texel(at, w, a, k), texel(at, w, vec2u(e.x, a.y), k), d.x), mix(texel(at, w, vec2u(a.x, e.y), k), texel(at, w, e, k), d.x), d.y);
}
struct GBuffer {
	@location(0) color: vec4f,
	@location(1) normal: vec4f,
	@location(2) id: u32,
}
@fragment fn surface_fs(s: Surface, @builtin(front_facing) front: bool) -> GBuffer {
	let k = items[s.item];
	let m = mats[k.mats + s.slot * 3u];
	let q = mats[k.mats + s.slot * 3u + 1u];
	let tex = bitcast<vec4u>(mats[k.mats + s.slot * 3u + 2u]);
	let du = dpdx(s.uv); let dv = dpdy(s.uv);
	var o: GBuffer;
	var a = q.z * f.xray * s.tint.a;
	if ((k.id & GHOSTED) != 0u) { a *= .35; }
	if (a < 1. && noise(s.p.xy, f.sample * 7u + s.item) >= a) { discard; }
	var n = normalize((f.view * vec4f(normalize(s.n), 0.)).xyz);
	// seen from behind, surfaces are lit from behind
	let to_eye = select(vec3f(0., 0., 1.), normalize(-(f.view * vec4f(s.w, 1.)).xyz), f.eye.w > .5);
	if (dot(n, to_eye) < 0.) { n = -n; }
	var c = m.rgb * s.tint.rgb;
	if (tex.x != 0u && k.uv != 0u) {
		let r = vec2f(f32(tex.y), f32(tex.z));
		let t = picture_at(tex, s.uv, max(length(du * r), length(dv * r)));
		// what is not painted shows a faint pattern
		let ch = select(.25, .32, ((u32(s.p.x) >> 3u) + (u32(s.p.y) >> 3u)) % 2u == 0u);
		c *= mix(vec3f(ch), t.rgb, t.a);
	}
	c *= 1. - .75 * clamp(s.mask, 0., 1.);
	if ((f.flags & 2u) != 0u) { c = select(vec3f(.9, .25, .22), vec3f(.25, .4, .95), front); }	// face orientation
	o.color = vec4f(c, q.x);
	o.normal = vec4f(n, select(q.y, -1., q.w > 1.5));	// ink takes no light
	o.id = k.id;
	return o;
}

// ---------------------------------------------------------------- light
@group(1) @binding(0) var g_color: texture_2d<f32>;
@group(1) @binding(1) var g_normal: texture_2d<f32>;
@group(1) @binding(2) var g_id: texture_2d<u32>;
@group(1) @binding(3) var g_depth: texture_depth_2d;
@group(1) @binding(4) var<storage, read> film: array<vec4f>;
@group(1) @binding(5) var<storage, read> tone_: array<vec4f>;
fn show_at(i: u32) -> vec4f { return tone_[i]; }

@vertex fn full_vs(@builtin(vertex_index) v: u32) -> @builtin(position) vec4f {
	return vec4f(f32(v & 1u) * 4. - 1., f32(v >> 1u) * 4. - 1., 0., 1.);
}
fn world(p: vec2f, d: f32) -> vec3f {
	let h = f.inv * vec4f(p.x / f.res.x * 2. - 1., 1. - p.y / f.res.y * 2., d, 1.);
	return h.xyz / h.w;
}
fn lobe(n: vec3f, l: vec3f, v: vec3f, r: f32) -> f32 {
	let h = normalize(l + v);
	let a = max(r * r, .003);
	let k = dot(n, h) * dot(n, h) * (a * a - 1.) + 1.;
	return min(a * a / (3.14159 * k * k), 24.) * max(dot(n, l), 0.) * .25;
}
fn studio(base: vec3f, metal: f32, rough: f32, n: vec3f, v: vec3f) -> vec3f {
	const L = array<vec3f, 3>(vec3f(-.42, .62, .66), vec3f(.83, .22, .35), vec3f(-.2, -.75, .3));
	const C = array<vec3f, 3>(vec3f(.60, .59, .57), vec3f(.20, .22, .26), vec3f(.09, .085, .10));
	var d = mix(vec3f(.11, .11, .125), vec3f(.24, .25, .27), n.y * .5 + .5);
	var s = vec3f(0.);
	for (var i = 0u; i < 3u; i++) {
		let l = normalize(L[i]);
		d += C[i] * max(dot(n, l) * .85 + .15, 0.);
		s += C[i] * lobe(n, l, v, max(rough, .12));
	}
	// a soft window in the reflection, so that metal reads as metal
	let r = reflect(-v, n);
	let env = mix(vec3f(.10, .10, .12), vec3f(.85, .86, .9), smoothstep(-.35, .75, r.y + r.x * -.25));
	let f0 = mix(vec3f(.04), base, metal);
	let fr = f0 + (1. - f0) * pow(1. - max(dot(n, v), 0.), 5.) * (1. - rough * .8);
	return base * d * (1. - metal) + (s + env * mix(.35, 1., metal)) * fr;
}
fn matcap(n: vec3f, base: vec3f, kind: u32) -> vec3f {
	let u = n.xy;
	switch kind {
		case 2u: { // clay
			let l = max(dot(n, normalize(vec3f(-.35, .6, .7))), 0.);
			let rim = pow(1. - n.z, 3.);
			return base * mix(vec3f(.42, .22, .16), vec3f(1.0, .72, .58), l) * 1.1 + rim * vec3f(.22, .18, .2);
		}
		case 3u: { // polished
			let y = u.y * .8 + u.x * -.25;
			let c = smoothstep(.05, .12, y) * (1. - smoothstep(.55, .9, y)) + .35 * smoothstep(-.5, -.95, y);
			return base * mix(vec3f(.07, .08, .1), vec3f(1.1), c) + pow(max(n.z, 0.), 40.) * .15;
		}
		case 4u: { // pearl
			let k = 1. - n.z;
			return base * (.55 + .5 * max(dot(n, normalize(vec3f(-.3, .7, .6))), 0.)) + .28 * k * (.5 + .5 * cos(6.283 * (vec3f(0., .33, .67) + k * 1.2 + u.y * .4)));
		}
		case 5u: { return n * .5 + .5; } // normals
		default: { return base; } // flat
	}
}
const AGX = mat3x3f(vec3f(.842479, .042328, .042376), vec3f(.078434, .878469, .078434), vec3f(.079224, .079166, .879143));
const AGX_BACK = mat3x3f(vec3f(1.196879, -.052897, -.052972), vec3f(-.098021, 1.151903, -.098043), vec3f(-.099030, -.098961, 1.151074));
fn srgb(c: vec3f) -> vec3f { return select(1.055 * pow(max(c, vec3f(1e-9)), vec3f(1. / 2.4)) - .055, c * 12.92, c <= vec3f(.0031308)); }
/// the response of the film, as in film.rs
fn develop(light: vec3f) -> vec3f {
	let c = light * f.exposure;
	var d: vec3f;
	switch f.view_kind {
		case 1u: {
			let v = clamp((log2(max(AGX * c, vec3f(1e-10))) + 12.47393) / 16.5, vec3f(0.), vec3f(1.));
			let v2 = v * v; let v4 = v2 * v2;
			let k = 15.5 * v4 * v2 - 40.14 * v4 * v + 31.96 * v4 - 6.868 * v2 * v + .4298 * v2 + .1191 * v - .00232;
			let x = pow(max(k * f.tone.x, vec3f(0.)), vec3f(f.tone.y));
			let y = dot(x, vec3f(.2126, .7152, .0722));
			d = clamp(AGX_BACK * (y + (x - y) * f.tone.z), vec3f(0.), vec3f(1.));
		}
		case 2u: {
			let v = mat3x3f(vec3f(.59719, .076, .0284), vec3f(.35458, .90834, .13383), vec3f(.04823, .01566, .83777)) * c;
			let q = (v * (v + .0245786) - .000090537) / (v * (.983729 * v + .432951) + .238081);
			d = srgb(clamp(mat3x3f(vec3f(1.60475, -.10208, -.00327), vec3f(-.53108, 1.10813, -.07276), vec3f(-.07367, -.00605, 1.07602)) * q, vec3f(0.), vec3f(1.)));
		}
		case 6u: { d = c; }
		case 7u: { return show_table(c); }
		default: { d = srgb(clamp(c, vec3f(0.), vec3f(1.))); }
	}
	return pow(max(d, vec3f(0.)), vec3f(f.tone.w));
}
fn grid_lines(p: vec2f, w: vec2f, cell: f32) -> f32 {
	let q = p / cell;
	let d = abs(fract(q - .5) - .5) / max(w / cell, vec2f(1e-6));
	return 1. - min(min(d.x, d.y), 1.);
}
// the picture of the camera over a colour
fn behind(c: vec3f, at: vec2f) -> vec3f {
	let q = (at - f.back_at.xy) / max(f.back_at.zw, vec2f(1e-6));
	if (any(q < vec2f(0.)) || any(q >= vec2f(1.))) { return c; }
	// half a pixel in, so that opposite edges do not run into each other
	let e = .5 / vec2f(f.back.yz);
	let t = picture_at(f.back, clamp(vec2f(q.x, 1. - q.y), e, 1. - e), f.back_k.z);
	return mix(c, srgb(clamp(t.rgb, vec3f(0.), vec3f(1.))), t.a * f.back_k.x);
}
@fragment fn light_fs(@builtin(position) at: vec4f) -> @location(0) vec4f {
	let p = vec2i(at.xy);
	let id = textureLoad(g_id, p, 0).r;
	let z = textureLoad(g_depth, p, 0);
	let t = at.y / f.res.y;
	var back = mix(f.bg_a.rgb, f.bg_b.rgb, t);
	if (f.back_k.x > 0. && f.back_k.y < .5) { back = behind(back, at.xy); }
	var c = back;
	if (f.film_n > 0.) {
		// the path traced picture
		var v: vec4f;
		if ((f.flags & 32u) != 0u) { // cleaned: one entry per pixel, smooth when it is smaller than the view
			let q = max(at.xy / f.single.w - .5, vec2f(0.)); let a = vec2u(q); let r = q - vec2f(a); let w = f.film_w & 0xffffu; let h = f.film_w >> 16u;
			let x = min(vec2u(a.x, a.x + 1u), vec2u(w - 1u)); let y = min(vec2u(a.y, a.y + 1u), vec2u(h - 1u)) * w;
			v = mix(mix(film[y.x + x.x], film[y.x + x.y], r.x), mix(film[y.y + x.x], film[y.y + x.y], r.x), r.y);
		} else { v = film[(u32(at.y / f.single.w) * f.film_w + min(u32(at.x / f.single.w), f.film_w - 1u)) * 3u]; }
		let k = 1. / f.film_n;
		c = develop(v.rgb * k);
		if ((f.flags & 16u) != 0u) { c = c + back * (1. - v.w * k); }
	} else if (id != 0u) {
		let g = textureLoad(g_color, p, 0);
		let nr = textureLoad(g_normal, p, 0);
		let n = nr.xyz;
		let w = world(at.xy, z);
		let v = select(vec3f(0., 0., 1.), normalize(-(f.view * vec4f(w, 1.)).xyz), f.eye.w > .5);
		if (nr.w < 0.) { c = srgb(g.rgb); }
		else if (f.light == 0u) { let l = studio(g.rgb, g.a, nr.w, n, v); c = srgb(l / (1. + max(l - .6, vec3f(0.)) * .55)); }
		else if (f.light == 5u) { c = matcap(n, g.rgb, f.light); } else { c = srgb(clamp(matcap(n, g.rgb, f.light), vec3f(0.), vec3f(1.))); }
		let last = vec2i(f.res) - 1;
		if (f.cavity > 0.) {
			// ridges catch light, valleys keep dirt
			let r = textureLoad(g_normal, clamp(p + vec2i(1, 0), vec2i(0), last), 0); let l = textureLoad(g_normal, clamp(p - vec2i(1, 0), vec2i(0), last), 0);
			let u = textureLoad(g_normal, clamp(p - vec2i(0, 1), vec2i(0), last), 0); let d = textureLoad(g_normal, clamp(p + vec2i(0, 1), vec2i(0), last), 0);
			let k = clamp((r.x - l.x) + (u.y - d.y), -1., 1.);
			let one = textureLoad(g_id, clamp(p + vec2i(1, 1), vec2i(0), last), 0).r == id && textureLoad(g_id, clamp(p - vec2i(1, 1), vec2i(0), last), 0).r == id;
			if (one) { c *= 1. + f.cavity * select(k * .7, k * .22, k > 0.); }
		}
		if (f.ao > 0. && nr.w >= 0.) {
			let wn = (transpose(mat3x3f(f.view[0].xyz, f.view[1].xyz, f.view[2].xyz)) * n);
			let e = f.eye.w > .5;
			let dist = select(1., distance(w, f.eye.xyz), e);
			let radius = f.ao * dist * .08;
			var hit = 0.;
			let a0 = noise(at.xy, f.sample) * 6.2832;
			for (var i = 0u; i < 5u; i++) {
				let a = a0 + f32(i) * 2.3999632;
				let h = (f32(i) + .5) / 5.;
				let dir = vec3f(cos(a) * sqrt(h), sin(a) * sqrt(h), sqrt(1. - h));
				let tx = normalize(cross(wn, select(vec3f(0., 0., 1.), vec3f(1., 0., 0.), abs(wn.z) > .9)));
				let s = w + (tx * dir.x + cross(wn, tx) * dir.y + wn * dir.z) * radius * (.2 + .8 * fract(a0 + f32(i) * .618));
				let q = f.vp * vec4f(s, 1.);
				let sp = vec2f(q.x / q.w * .5 + .5, .5 - q.y / q.w * .5) * f.res;
				if (any(sp < vec2f(0.)) || any(sp >= f.res)) { continue; }
				let sz = textureLoad(g_depth, vec2i(sp), 0);
				if (sz > q.z / q.w && sz > 0.) {
					let o = world(sp, sz);
					hit += smoothstep(2.5 * radius, radius * .5, distance(o, w));
				}
			}
			c *= 1. - .75 * hit / 5.;
		}
	}
	if (f.back_k.x > 0. && f.back_k.y > .5) { c = behind(c, at.xy); }
	// the floor
	if (f.grid > 0.) {
		let q = floor_at(at.xy);
		if (q.hit) {
			let h = f.vp * vec4f(from_floor(q.p), 1.);
			if (h.w > 0. && h.z / h.w > z) {
				let w = abs(floor_at(at.xy + vec2f(1., 0.)).p.xy - q.p.xy) + abs(floor_at(at.xy + vec2f(0., 1.)).p.xy - q.p.xy);
				let m = max(w.x, w.y);
				var k = grid_lines(q.p.xy, w, f.grid) * .10 * clamp(1. - m * 3. / f.grid, 0., 1.);
				k = max(k, grid_lines(q.p.xy, w, f.grid * 10.) * .24 * clamp(1. - m * .3 / f.grid, 0., 1.));
				k *= q.slope * f.grid_fade;
				var gc = vec3f(.62);
				let ax = 1. - min(abs(q.p.y) / max(w.y, 1e-9) * .8, 1.); let ay = 1. - min(abs(q.p.x) / max(w.x, 1e-9) * .8, 1.);
				const AXIS = array<vec3f, 3>(vec3f(.86, .24, .30), vec3f(.48, .76, .22), vec3f(.22, .50, .90));
				if (ax > 0.) { gc = mix(gc, AXIS[select(0u, 1u, f.plane == 2u)], ax); k = max(k, ax * .85 * q.slope); }
				if (ay > 0.) { gc = mix(gc, AXIS[select(2u, 1u, f.plane == 0u)], ay); k = max(k, ay * .85 * q.slope); }
				c = mix(c, gc, k);
			}
		}
	}
	// outline of the selection
	if ((f.flags & 4u) != 0u) {
		var best = 0u;
		let last = vec2i(f.res) - 1;
		const O = array<vec2i, 8>(vec2i(1, 0), vec2i(-1, 0), vec2i(0, 1), vec2i(0, -1), vec2i(1, 1), vec2i(-1, 1), vec2i(1, -1), vec2i(-1, -1));
		for (var i = 0u; i < 8u; i++) {
			let q = textureLoad(g_id, clamp(p + O[i], vec2i(0), last), 0).r;
			if (q != id && (q & SELECTED) != 0u) { best = max(best, q); }
		}
		if (best != 0u && (id & SELECTED) == 0u) { c = select(f.select, f.active_, (best & ACTIVE) != 0u).rgb; }
	}
	return vec4f(c, 1.);
}
struct Floor { p: vec3f, hit: bool, slope: f32 }
// the plane of the grid as x, y with its normal as z
fn to_floor(p: vec3f) -> vec3f { if (f.plane == 0u) { return p; } if (f.plane == 1u) { return p.xzy; } return p.yzx; }
fn from_floor(p: vec3f) -> vec3f { if (f.plane == 0u) { return p; } if (f.plane == 1u) { return p.xzy; } return p.zxy; }
fn floor_at(at: vec2f) -> Floor {
	let a = to_floor(world(at, 1.)); let b = to_floor(world(at, select(0., 1e-4, f.eye.w > .5)));
	let d = b - a;
	var o: Floor;
	o.hit = false;
	if (abs(d.z) < 1e-9) { return o; }
	let s = -a.z / d.z;
	o.p = a + d * s;
	o.hit = s > 0. || f.eye.w < .5;
	o.slope = clamp(abs(normalize(d).z) * 6., 0., 1.);
	return o;
}

// ---------------------------------------------------------------- lines and points
struct Mark {
	@builtin(position) p: vec4f,
	@location(0) color: vec4f,
	@location(1) uv: vec2f,
	@location(2) @interpolate(flat) half: vec2f,
}
fn px(p: vec4f) -> vec2f { return p.xy / p.w * f.res * .5; }
// a segment as a rectangle of constant width on the screen; `lift` pulls it towards the eye
fn stroke(a: vec3f, b: vec3f, corner: u32, width: f32, color: vec4f, lift: f32) -> Mark {
	var p = f.vp * vec4f(a, 1.); var q = f.vp * vec4f(b, 1.);
	var o: Mark;
	let near = 1e-5;
	if (f.eye.w > .5) {
		if (p.w < near && q.w < near) { o.p = vec4f(2., 2., 2., 1.); return o; }
		if (p.w < near) { p = mix(p, q, (near - p.w) / (q.w - p.w)); }
		if (q.w < near) { q = mix(q, p, (near - q.w) / (p.w - q.w)); }
	}
	let d = px(q) - px(p);
	let l = max(length(d), 1e-6);
	let u = d / l;
	let end = corner == 2u || corner == 4u || corner == 5u;
	let side = select(-1., 1., corner == 1u || corner == 2u || corner == 4u);
	let h = width * .5 + .5;
	let c = select(p, q, end);
	let off = (vec2f(-u.y, u.x) * side + u * select(-1., 1., end) * .0) * h;
	o.p = vec4f(c.xy + off / (f.res * .5) * c.w, c.z * (1. + lift), c.w);
	o.color = color;
	o.uv = vec2f(side * h, 0.);
	o.half = vec2f(width * .5, 0.);
	return o;
}
struct Segment { a: vec3f, color: u32, b: vec3f, width: f32 }
struct Dot { p: vec3f, color: u32, size: f32, shape: u32, x: u32, y: u32 }
struct Tint { x: f32, y: f32, z: f32, color: u32 }
@group(1) @binding(0) var<storage, read> segments: array<Segment>;
@group(1) @binding(1) var<storage, read> dots: array<Dot>;
@group(1) @binding(2) var<storage, read> tints: array<Tint>;
@vertex fn line_vs(@builtin(vertex_index) v: u32) -> Mark {
	let s = segments[v / 6u];
	return stroke(s.a, s.b, v % 6u, s.width, unpack4x8unorm(s.color), 2e-4);
}
fn spot(p: vec3f, corner: u32, size: f32, color: vec4f, shape: u32, lift: f32) -> Mark {
	const C = array<vec2f, 6>(vec2f(-1., -1.), vec2f(-1., 1.), vec2f(1., 1.), vec2f(-1., -1.), vec2f(1., 1.), vec2f(1., -1.));
	var o: Mark;
	let c = f.vp * vec4f(p, 1.);
	let h = size * .5 + 1.;
	o.p = vec4f(c.xy + C[corner] * h / (f.res * .5) * c.w, c.z * (1. + lift), c.w);
	o.color = color;
	o.uv = C[corner] * h;
	o.half = vec2f(size * .5, f32(shape + 1u));
	return o;
}
@vertex fn dot_vs(@builtin(vertex_index) v: u32) -> Mark {
	let d = dots[v / 6u];
	return spot(d.p, v % 6u, d.size, unpack4x8unorm(d.color), d.shape, 4e-4);
}
@vertex fn tint_vs(@builtin(vertex_index) v: u32) -> Flat {
	let t = tints[v];
	var o: Flat;
	o.p = f.vp * vec4f(t.x, t.y, t.z, 1.);
	o.p.z *= 1. + 5e-5;
	o.color = unpack4x8unorm(t.color);
	o.id = 0u;
	return o;
}
@fragment fn mark_fs(m: Mark) -> @location(0) vec4f {
	var a: f32;
	if (m.half.y == 0.) { a = clamp(m.half.x + .5 - abs(m.uv.x), 0., 1.); }
	else {
		var d = length(m.uv);
		if (m.half.y == 2.) { d = max(abs(m.uv.x), abs(m.uv.y)); }
		if (m.half.y == 3.) { d = abs(m.uv.x) + abs(m.uv.y); }
		a = clamp(m.half.x + .5 - d, 0., 1.);
		if (m.half.y == 4.) { a *= clamp(d - m.half.x + 2., 0., 1.); }
	}
	if (a <= 0.) { discard; }
	return vec4f(m.color.rgb, m.color.a * a);
}
@vertex fn wire_vs(@builtin(vertex_index) v: u32, @builtin(instance_index) i: u32) -> Mark {
	let k = items[i];
	let e = k.edges + v / 6u * 2u;
	let a = k.model * vec4f(at3(k.pos + heap[e] * 3u), 1.); let b = k.model * vec4f(at3(k.pos + heap[e + 1u] * 3u), 1.);
	var c = vec4f(.05, .05, .05, f.wire);
	if ((f.flags & 1u) != 0u) { c = vec4f(.75, .75, .75, .9); }
	if ((k.id & SELECTED) != 0u) { c = vec4f(select(f.select, f.active_, (k.id & ACTIVE) != 0u).rgb, max(f.wire, .8)); }
	return stroke(a.xyz, b.xyz, v % 6u, 1., c, 1e-4);
}

// ---------------------------------------------------------------- the mesh being edited
struct Edit {
	model: mat4x4f,
	verts: u32, edges: u32, tris: u32, show: u32,	// 1 vertices, 2 edges, 4 faces
	first_edge: u32, first_vert: u32, id: u32, offset: f32,
}
@group(1) @binding(0) var<uniform> e: Edit;
@group(1) @binding(1) var<storage, read> epos: array<f32>;
@group(1) @binding(2) var<storage, read> everts: array<u32>;	// flags: 1 selected, 2 active, 4 hidden
@group(1) @binding(3) var<storage, read> eedges: array<vec4u>;	// a, b, flags, own colour
@group(1) @binding(4) var<storage, read> etris: array<vec4u>;	// a, b, c, flags | face << 4
fn epoint(i: u32) -> vec3f { return (e.model * vec4f(epos[i * 3u], epos[i * 3u + 1u], epos[i * 3u + 2u], 1.)).xyz; }
// towards the viewer by the distance at which it is still to be seen through other things
fn lift(p: vec4f, near: f32) -> f32 {
	let ortho = f.vp[0].w == 0. && f.vp[1].w == 0. && f.vp[2].w == 0.;
	let n = vec4f(f.vp[0].z, f.vp[1].z, f.vp[2].z, 0.);
	return select(p.z * (1. + near + e.offset / max(p.w - e.offset, e.offset + 1e-6)), p.z * (1. + near) + length(n.xyz) * e.offset * p.w, ortho);
}
fn lifted(m: Mark, near: f32) -> Mark {
	var o = m;
	o.p.z = lift(vec4f(m.p.xy, m.p.z / (1. + near), m.p.w), near);
	return o;
}
struct Flat { @builtin(position) p: vec4f, @location(0) color: vec4f, @location(1) @interpolate(flat) id: u32 }
@vertex fn eface_vs(@builtin(vertex_index) v: u32) -> Flat {
	let t = etris[v / 3u];
	var o: Flat;
	o.p = f.vp * vec4f(epoint(t[v % 3u]), 1.);
	o.p.z = lift(o.p, 5e-5);
	o.color = select(vec4f(.25, .5, .95, select(0., .3, (e.show & 8u) != 0u)), vec4f(f.select.rgb, .24), (t.w & 1u) != 0u);
	if ((t.w & 2u) != 0u) { o.color = vec4f(1., 1., 1., .28); }
	o.id = (t.w >> 4u) + 1u;
	return o;
}
@fragment fn flat_fs(o: Flat) -> @location(0) vec4f { if (o.color.a <= 0.) { discard; } return o.color; }
@vertex fn eedge_vs(@builtin(vertex_index) v: u32) -> Mark {
	let k = eedges[v / 6u];
	var c = vec4f(.04, .04, .04, .85);
	var w = 1.;
	if (k.w != 0u) { c = unpack4x8unorm(k.w); w = 2.; }
	let end = v % 6u == 2u || v % 6u >= 4u;
	if ((k.z & 1u) != 0u) { c = vec4f(f.select.rgb, 1.); w = max(w, 1.6); }
	else if ((e.show & 1u) != 0u && (everts[select(k.x, k.y, end)] & 1u) != 0u) { c = vec4f(f.select.rgb, .9); }
	if ((k.z & 2u) != 0u) { c = vec4f(1.); w = 2.; }
	return lifted(stroke(epoint(k.x), epoint(k.y), v % 6u, w, c, 3e-4), 3e-4);
}
@vertex fn evert_vs(@builtin(vertex_index) v: u32) -> Mark {
	let i = v / 6u;
	let s = everts[i];
	var c = vec4f(.03, .03, .03, 1.);
	if ((s & 1u) != 0u) { c = vec4f(f.select.rgb, 1.); }
	if ((s & 2u) != 0u) { c = vec4f(1.); }
	if ((s & 4u) != 0u) { var o: Mark; o.p = vec4f(2., 2., 2., 1.); return o; }
	return lifted(spot(epoint(i), v % 6u, 4.5, c, 0u, 6e-4), 6e-4);
}
// picking: the same shapes with their number instead of a colour, fatter
struct Pick { @builtin(position) p: vec4f, @location(0) @interpolate(flat) id: u32 }
@vertex fn pick_edge_vs(@builtin(vertex_index) v: u32) -> Pick {
	let k = eedges[v / 6u];
	let m = lifted(stroke(epoint(k.x), epoint(k.y), v % 6u, 2.5, vec4f(1.), 3e-4), 3e-4);
	var o: Pick; o.p = m.p; o.id = e.first_edge + v / 6u + 1u; return o;
}
@vertex fn pick_vert_vs(@builtin(vertex_index) v: u32) -> Pick {
	let m = lifted(spot(epoint(v / 6u), v % 6u, 5., vec4f(1.), 0u, 6e-4), 6e-4);
	var o: Pick; o.p = m.p; o.id = e.first_vert + v / 6u + 1u;
	if ((everts[v / 6u] & 4u) != 0u) { o.p = vec4f(2., 2., 2., 1.); }
	return o;
}
@fragment fn pick_fs(p: Pick) -> @location(0) u32 { return p.id; }
@fragment fn pick_face_fs(p: Flat) -> @location(0) u32 { return p.id; }

// ---------------------------------------------------------------- adding up
@group(1) @binding(0) var picture: texture_2d<f32>;
@fragment fn add_fs(@builtin(position) at: vec4f) -> @location(0) vec4f { return textureLoad(picture, vec2i(at.xy), 0); }
@fragment fn show_fs(@builtin(position) at: vec4f) -> @location(0) vec4f {
	let c = textureLoad(picture, vec2i(at.xy), 0);
	let n = fract(52.9829189 * fract(dot(at.xy, vec2f(0.06711056, 0.00583715)))) - .5;
	return vec4f(c.rgb / max(c.a, 1.) + n / 255., 1.);
}
