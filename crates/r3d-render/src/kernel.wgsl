// Path tracer. One dispatch follows BATCH paths per pixel, each at its own moment of the open shutter; a pixel whose path
// has ended starts its next one at once.
#if !SOFT && !ONE_TLAS
@group(2) @binding(0) var tlas: binding_array<acceleration_structure, BATCH>;
#endif
#if ONE_TLAS
@group(2) @binding(0) var tlas: acceleration_structure;
#endif
@group(2) @binding(1) var<storage, read_write> film: array<vec4f>;

// ---- Owen-scrambled Sobol pairs (Burley 2020)
var<private> r_seed: u32;
var<private> r_dim: u32;
var<private> r_index: u32;
fn lk(v: u32, s: u32) -> u32 { var x = v; x ^= x * 0x3d20adeau; x += s; x *= (s >> 16u) | 1u; x ^= x * 0x05526c56u; x ^= x * 0x53a22864u; return x; }
fn rnd() -> vec2f {
	let s = mixh(r_seed ^ (r_dim * 0x9e3779b9u)); r_dim++;
	let i = reverseBits(lk(reverseBits(r_index), s));
	// second dimension, bit-reversed: every bit is the parity of the index bits whose place contains it
	var x = i & 0xffffu; x ^= (x >> 1u) & 0x5555u; x ^= (x >> 2u) & 0x3333u; x ^= (x >> 4u) & 0x0f0fu; x ^= (x >> 8u) & 0x00ffu;
	let a = reverseBits(lk(i, mixh(s + 1u))); let b = reverseBits(lk(x, mixh(s + 2u)));
	return vec2f(f32(a >> 8u), f32(b >> 8u)) * (1. / 16777216.);
}
fn rnd1() -> f32 { return rnd().x; }

// ---- rays
struct Hit { t: f32, tri: u32, inst: u32, b: vec2f, m: mat4x3f }
#if !SOFT
fn trace(o: vec3f, d: vec3f, near: f32, far: f32, mask: u32) -> Hit {
	var q: ray_query; var h: Hit; h.t = -1.;
	#ray RAY_FLAG_FORCE_OPAQUE, mask, near, far, o, d
	while (rayQueryProceed(&q)) {}
	let i = rayQueryGetCommittedIntersection(&q);
	if (i.kind == RAY_QUERY_INTERSECTION_NONE) { return h; }
	h.t = i.t; h.tri = i.primitive_index; h.inst = i.instance_custom_data + i.geometry_index; h.b = i.barycentrics; h.m = i.object_to_world;
	return h;
}
#if GLASS
// Where two surfaces lie on each other (a stone in its setting), rounding decides which of them a ray meets. The hardware
// rounds the same way over whole patches; this looks at all of them and rounds anew for every ray, so both show.
fn tied(h: Hit, o: vec3f, d: vec3f, near: f32, mask: u32) -> Hit {
	let w = 1e-6 * (1. + max3(abs(o + d * h.t)) + h.t); var q: ray_query; var best = h; var bt = FAR; var n = 1u; var r = mixh(r_seed ^ mixh(r_index * 31u + r_dim));
	#ray RAY_FLAG_FORCE_NO_OPAQUE, mask, max(h.t - w, near), h.t + w, o, d
	for (var k = 0u; k < 24u && rayQueryProceed(&q); k++) {
		let i = rayQueryGetCandidateIntersection(&q); if (i.kind != RAY_QUERY_INTERSECTION_TRIANGLE) { continue; }
		let me = i.instance_custom_data + i.geometry_index; let mesh = insts[me].mesh; let m = i.object_to_world * m4(insts[me].local);
		let io = heap[mesh] + i.primitive_index * 3u; let po = heap[mesh + 1u] + cams[cur].slice * heap[mesh + 8u];
		let a = m * vec4f(pos_at(po, heap[io]), 1.); let e1 = m * vec4f(pos_at(po, heap[io + 1u]), 1.) - a; let e2 = m * vec4f(pos_at(po, heap[io + 2u]), 1.) - a;
		let t = dot(e2, cross(o - a, e1)) * (1. / dot(e1, cross(d, e2)));
		if (t > bt) { continue; }
		if (t == bt) { n++; r = mixh(r + 0x9e3779b9u); if ((r >> 4u) % n != 0u) { continue; } } else { n = 1u; bt = t; }
		best.t = i.t; best.tri = i.primitive_index; best.inst = me; best.b = i.barycentrics; best.m = i.object_to_world;
	}
	return best;
}
#endif
#endif
#if GLASS || VOLUMES
fn m4(m: mat4x3f) -> mat4x4f { return mat4x4f(vec4f(m[0], 0.), vec4f(m[1], 0.), vec4f(m[2], 0.), vec4f(m[3], 1.)); }
#endif
#if !SOFT
fn blocked(o: vec3f, d: vec3f, near: f32, far: f32) -> bool {
	var q: ray_query;
	#ray RAY_FLAG_FORCE_OPAQUE | RAY_FLAG_TERMINATE_ON_FIRST_HIT, KIND_SHADOW, near, far, o, d
	while (rayQueryProceed(&q)) {}
	return rayQueryGetCommittedIntersection(&q).kind != RAY_QUERY_INTERSECTION_NONE;
}
#endif
// How far the smooth surface the normals speak of lies over the flat triangle here. Rays that leave start up there, else
// every triangle near the edge of the light would show (Hanika 2021, "Hacking the Shadow Terminator"). Only for rays that
// would run along the triangle or below it: up there one can already be inside of a thing that stands on a large face.
var<private> lifted: vec3f; var<private> plain: vec3f; // and the smooth normal before any bumps
fn surface_at(h: Hit, d: vec3f, kind: u32) -> Sh {
	var s: Sh; if (kind != KIND_SHADOW) { lifted = vec3f(0.); } let me = h.inst; let mesh = insts[me].mesh; let l = insts[me].local;
	let m = mat3x3f(h.m[0], h.m[1], h.m[2]) * mat3x3f(l[0], l[1], l[2]); let at = h.m * vec4f(l[3], 1.);
	let io = heap[mesh] + h.tri * 3u; let po = heap[mesh + 1u] + cams[cur].slice * heap[mesh + 8u];
	let a = pos_at(po, heap[io]); let e1 = pos_at(po, heap[io + 1u]) - a; let e2 = pos_at(po, heap[io + 2u]) - a;
	s.Po = a + e1 * h.b.x + e2 * h.b.y; s.P = m * s.Po + at;
	// normals follow the cofactors, which also holds for stretched and mirrored objects
	let c = mat3x3f(cross(m[1], m[2]), cross(m[2], m[0]), cross(m[0], m[1])); let turn = select(1., -1., dot(c[0], m[0]) < 0.);
	s.Ng = normalize(c * cross(e1, e2)) * turn; s.N = s.Ng;
	let no = heap[mesh + 2u];
	if (no != 0u) {
		let n = no + cams[cur].slice * heap[mesh + 9u] + h.tri * 3u;
		let n0 = unpack_normal(heap[n]); let n1 = unpack_normal(heap[n + 1u]); let n2 = unpack_normal(heap[n + 2u]); let w0 = 1. - h.b.x - h.b.y;
		s.N = normalize(c * (n0 * w0 + n1 * h.b.x + n2 * h.b.y)) * turn;
		if (g.lift != 0u && kind != KIND_SHADOW) { // what a shadow ray meets on its way does not count
			let side = select(1., -1., dot(s.Ng, d) > 0.); let q0 = e1 * h.b.x + e2 * h.b.y;
			lifted = -(m * (n0 * (w0 * min(dot(q0, n0) * side, 0.)) + n1 * (h.b.x * min(dot(q0 - e1, n1) * side, 0.)) + n2 * (h.b.y * min(dot(q0 - e2, n2) * side, 0.)))) * side;
		}
	}
	s.back = dot(s.Ng, d) > 0.;
	if (kind != KIND_SHADOW) { plain = select(s.Ng, s.N, any(lifted != vec3f(0.))); if (s.back) { plain = -plain; } }
	if (s.back) { s.Ng = -s.Ng; }
	if (dot(s.N, s.Ng) < 0.) { s.N = -s.N; }
	let k = length(m[0]);
	s.o2w = mat3x3f(m[0] / k, normalize(m[1]), normalize(m[2])); s.size = 1. / k;
	s.I = d; s.bary = h.b; s.inst = me; s.mesh = mesh; s.tri = h.tri; s.t = h.t; s.kind = kind; s.uv = uv_at(mesh, h.tri, h.b);
	return s;
}
fn material(s: ptr<function, Sh>) -> Surf {
	let mt = heap[(*s).mesh + 4u]; var i = insts[(*s).inst].mats;
	if (mt != 0u) { i += heap[mt + (*s).tri] * 2u; }
	let k = heap[i]; let m = heap[i + 1u];
//STAGES
	switch (k) {
//PROGRAMS
		default: { return surf_new((*s).N); }
	}
}

// ---- light from outside
fn dome(d: vec3f) -> vec3f {
#if STUDIO
	if (d.z > 0.) { return mix(g.side, g.top, smoothstep(0., 1., d.z)); }
	return mix(g.side, g.low, smoothstep(0., .5, -d.z));
#else
	return g.env;
#endif
}
#if ENV
fn env_uv(d: vec3f) -> vec2f { return vec2f(fract(.5 - atan2(d.y, d.x) / (2. * PI) + g.env_turn), acos(clamp(d.z, -1., 1.)) / PI); }
#if !WORLD
fn env_at(d: vec3f) -> vec3f { let q = env_uv(d); return textureSampleLevel(textures[g.env_tex], tex_linear, q, 0.).rgb * g.env; }
#endif
fn env_pdf(d: vec3f) -> f32 {
	let q = env_uv(d); let w = g.env_w; let i = vec2u(min(u32(q.x * f32(w)), w - 1u), min(u32(q.y * f32(g.env_h)), g.env_h - 1u));
	let row = g.env_cdf + i.y * (w + 1u); let rows = g.env_cdf + g.env_h * (w + 1u) + i.y;
	return (hf(row + i.x + 1u) - hf(row + i.x)) * (hf(rows + 1u) - hf(rows)) * f32(w * g.env_h) / (2. * PI * PI * max(sin(q.y * PI), 1e-4));
}
fn env_pick(u: vec2f) -> vec3f { // direction with density env_pdf
	// a running sum along each row, and one over the rows behind them
	let w = g.env_w; let h = g.env_h; let rows = g.env_cdf + h * (w + 1u); var lo = 0u; var hi = h - 1u;
	for (var k = 0; k < 16 && lo < hi; k++) { let m = (lo + hi) / 2u; if (hf(rows + m + 1u) <= u.x) { lo = m + 1u; } else { hi = m; } }
	let r0 = hf(rows + lo); let fy = clamp((u.x - r0) / max(hf(rows + lo + 1u) - r0, 1e-12), 0., 1.);
	let row = g.env_cdf + lo * (w + 1u); var a = 0u; var b = w - 1u;
	for (var k = 0; k < 16 && a < b; k++) { let m = (a + b) / 2u; if (hf(row + m + 1u) <= u.y) { a = m + 1u; } else { b = m; } }
	let c0 = hf(row + a); let fx = clamp((u.y - c0) / max(hf(row + a + 1u) - c0, 1e-12), 0., 1.);
	let ph = (.5 + g.env_turn - (f32(a) + fx) / f32(w)) * 2. * PI; let th = (f32(lo) + fy) / f32(h) * PI;
	return vec3f(cos(ph) * sin(th), sin(ph) * sin(th), cos(th));
}
#endif
// Radiance of a silk card where the ray meets it; 0 when it does not.
fn card(l: Light, o: vec3f, d: vec3f) -> vec3f {
	let t = dot(l.pos - o, l.n) / dot(d, l.n); if (!(t > 0.)) { return vec3f(0.); }
	let p = o + t * d - l.pos; let q = vec2f(dot(p, l.u), dot(p, l.v));
	let e = 1. - smoothstep(vec2f(1. - l.a), vec2f(1.), abs(q));
	// hotter in the middle of the silk, like a real diffuser with a head behind it
	return l.color * (e.x * e.y * mix(1., exp(-1.3 * dot(q, q)) * 1.45, l.b));
}
// Density, by solid angle, of the light sampler for a point on a flat light.
fn flat_pdf(l: Light, o: vec3f, d: vec3f) -> f32 {
	let c = dot(d, l.n); let t = dot(l.pos - o, l.n) / c; return t * t / max(abs(c) * l.area, 1e-12);
}
fn mis(a: f32, b: f32) -> f32 { return a * a / max(a * a + b * b, 1e-30); }

#if GROUPS
var<private> by_group: array<vec3f, GROUPS>; // light by the group of its source
var<private> part: array<vec3f, GROUPS>;  // what each group had in the last look at several sources at once
var<private> source: u32;                 // group of the source of light, counted from 1
fn grouped(c: vec3f) { if (source != 0u) { by_group[source - 1u] += c; } }
fn shared_out(c: vec3f, whole: vec3f) { source = 0u; for (var i = 0u; i < GROUPS; i++) { by_group[i] += c * (part[i] / max(whole, vec3f(1e-20))); } }
fn portion(k: u32, c: vec3f) { if (k != 0u) { part[k - 1u] += c; } }
#endif
#if WINDOWS
// Openings that the light of the world comes in through (portals of area lamps). They stand behind the lamps; the first one
// knows how many there are (cdf) and how often they are asked (pick).
fn open_sky(d: vec3f) -> vec3f {
#if WORLD
	return world_at(d, KIND_DIFFUSE);
#else
#if ENV
	return env_at(d);
#else
	return dome(d);
#endif
#endif
}
fn sky_pdf(o: vec3f, d: vec3f) -> f32 { // density of all that looks for the sky
	let n = u32(lights[g.lights].cdf); var q = 0.;
	for (var i = 0u; i < n; i++) {
		let l = lights[g.lights + i]; let c = dot(d, l.n); if (c >= -1e-5) { continue; } let t = dot(l.pos - o, l.n) / c; if (t <= 0.) { continue; }
		let w = o + t * d - l.pos; let uv = vec2f(dot(w, l.u), dot(w, l.v)); if (select(dot(uv, uv), max(abs(uv.x), abs(uv.y)), l.kind == LIGHT_RECT) > 1.) { continue; }
		q -= t * t / (c * l.area);
	}
	q *= lights[g.lights].pick / f32(n);
#if ENV
	q += env_pdf(d) * g.env_pick;
#endif
	return q;
}
#endif
fn sky(o: vec3f, d: vec3f, kind: u32, pdf: f32) -> vec3f {
#if GROUPS
	part = array<vec3f, GROUPS>();
#endif
#if BACKDROP
	if (kind == KIND_CAMERA) {
		let c = cams[cur].z; let k = dot(d, c); let t = cams[cur].tan;
		let L = g.back * (1. + g.tilt * d.z + g.halo * exp(-(1. - k * k) / (t * t * .22)));
#if GROUPS
		portion(WORLD_GROUP, L);
#endif
		return L;
	}
#endif
#if WORLD
	var L = world_at(d, kind);
#if WINDOWS
	if (pdf > 0.) { L *= mis(pdf, sky_pdf(o, d)); }
#else
#if ENV && NEE
	if (pdf > 0.) { L *= mis(pdf, env_pdf(d) * g.env_pick); }
#endif
#endif
#else
#if ENV
	var L = env_at(d);
#if WINDOWS
	if (pdf > 0.) { L *= mis(pdf, sky_pdf(o, d)); }
#else
#if NEE
	if (pdf > 0.) { L *= mis(pdf, env_pdf(d) * g.env_pick); }
#endif
#endif
#else
	var L = dome(d);
#if WINDOWS
	if (pdf > 0.) { L *= mis(pdf, sky_pdf(o, d)); }
#endif
#endif
#endif
#if GROUPS
	portion(WORLD_GROUP, L);
#endif
#if CARDS
	for (var i = 0u; i < CARDS; i++) {
		var e = card(lights[i], o, d);
#if LIGHT_NODES
		if (max3(e) > 0.) { let l = lights[i]; e *= gel(i, l, o, d, dot(l.pos - o, l.n) / dot(d, l.n), 0u); }
#endif
#if NEE
		if (pdf > 0. && lights[i].pick > 0.) { e *= mis(pdf, flat_pdf(lights[i], o, d) * lights[i].pick); }
#endif
#if GROUPS
		portion(lights[i].flags >> 8u, e);
#endif
		L += e;
	}
#endif
	return L;
}
#if LAMPS
// Lamps with a size that the ray passes on its way: they shine but never block.
fn lamps(o: vec3f, d: vec3f, far: f32, kind: u32, pdf: f32) -> vec3f {
	var L = vec3f(0.);
#if GROUPS
	part = array<vec3f, GROUPS>();
#endif
	for (var i = CARDS; i < g.lights; i++) {
		let k = lights[i].kind; if (lights[i].radius <= 0. || (kind == KIND_CAMERA && (lights[i].flags & 1u) == 0u)) { continue; }
		let l = lights[i]; var e = l.color; var p = 0.;
#if LIGHT_NODES
		var at = FAR;
#endif
		if (k == LIGHT_SUN) {
			if (far < FAR || dot(d, -l.n) < l.a) { continue; }
			p = l.area;
		} else if (k == LIGHT_RECT || k == LIGHT_DISK) {
			let c = dot(d, l.n); if (c >= 0.) { continue; }
			let t = dot(l.pos - o, l.n) / c; if (t <= 0. || t >= far) { continue; }
			let q = o + t * d - l.pos; let uv = vec2f(dot(q, l.u), dot(q, l.v));
			if (k == LIGHT_RECT) { if (max(abs(uv.x), abs(uv.y)) > 1.) { continue; } } else if (dot(uv, uv) > 1.) { continue; }
#if LIGHT_NODES
			at = t;
#endif
			e *= spread(l, -c); p = t * t / max(-c * l.area, 1e-12);
#if SOFT_LAMPS
		} else if ((l.flags & 4u) != 0u) { // a disc that faces whoever looks
			let q = l.pos - o; let D = sqrt(dot(q, q)); let c = dot(q, d) / D; if (c <= 1e-5) { continue; }
			let t = D / c; let w = d * t - q; if (t >= far || dot(w, w) >= l.radius * l.radius) { continue; }
#if LIGHT_NODES
			at = t;
#endif
			e *= cone(l, d); p = t * t / (c * PI * l.radius * l.radius);
#endif
		} else {
			let q = l.pos - o; let b = dot(q, d); let c2 = dot(q, q) - b * b; let r2 = l.radius * l.radius; if (c2 >= r2) { continue; }
			let t = b - sqrt(r2 - c2); if (t <= 0. || t >= far) { continue; }
#if LIGHT_NODES
			at = t;
#endif
			e *= cone(l, d); let D = dot(q, q); p = 1. / (2. * PI * max(1. - sqrt(max(1. - r2 / D, 0.)), 1e-9));
		}
#if MEDIA
		if (kind == KIND_VOLUME) { e *= l.volume; } else {
#endif
		e *= select(l.specular, l.diffuse, kind == KIND_DIFFUSE);
#if MEDIA
		}
#endif
#if LIGHT_NODES
		e *= gel(i, l, o, d, at, 0u);
#endif
#if NEE
		if (pdf > 0.) { e *= mis(pdf, p * l.pick); }
#endif
#if GROUPS
		portion(l.flags >> 8u, e);
#endif
		L += e;
	}
	return L;
}
fn spread(l: Light, c: f32) -> f32 { if (l.a >= 1.57) { return 1.; } let t = tan(acos(min(c, 1.))) / tan(l.a); return max(1. - t, 0.) * l.b; }
#if OVAL
fn cone(l: Light, d: vec3f) -> f32 { // the cone is squeezed with the lamp
	if (l.kind != LIGHT_SPOT) { return 1.; } return smoothstep(l.a, l.b, -dot(d, l.n) / length(vec3f(dot(d, l.n), dot(d, l.u), dot(d, l.v))));
}
#else
fn cone(l: Light, d: vec3f) -> f32 { if (l.kind != LIGHT_SPOT) { return 1.; } return smoothstep(l.a, l.b, -dot(d, l.n)); }
#endif
#endif

// ---- surfaces
fn vndf(u: vec2f, w: vec3f, a: vec2f) -> vec3f { // visible normals of GGX by spherical caps (Dupuy & Benyoub 2023)
	let q = normalize(vec3f(w.xy * a, w.z)); let f = 2. * PI * u.x; let z = (1. - u.y) * (1. + q.z) - q.z; let s = sqrt(clamp(1. - z * z, 0., 1.));
	let h = vec3f(s * cos(f), s * sin(f), z) + q; return normalize(vec3f(h.xy * a, max(h.z, 1e-6)));
}
fn lambda(w: vec3f, a: vec2f) -> f32 { let k = w.xy * a; return .5 * (sqrt(1. + dot(k, k) / max(w.z * w.z, 1e-9)) - 1.); }
fn ggx(m: vec3f, a: vec2f) -> f32 { let k = m.xy / a; let q = dot(k, k) + m.z * m.z; return 1. / max(PI * a.x * a.y * q * q, 1e-20); }
fn pow5(x: f32) -> f32 { let y = x * x; return y * y * x; }
fn alpha_of(r: vec2f) -> vec2f { let a = max(r, vec2f(.02)); return max(a * a, vec2f(.0012)); }

struct Lobes {
	N: vec3f, X: vec3f, Y: vec3f, w: vec3f, a: vec2f,
	f0: vec3f, f90: vec3f, gain: vec3f, // reflecting layer; gain makes up for light lost between facets
	diff: vec3f,
	pd: f32, ps: f32,
#if ROUGH
	rho: vec3f, rough: f32,
#endif
#if COAT
	coat: f32, coat_a: f32, cN: vec3f, pc: f32, coat_f0: f32,
#endif
#if SHEEN
	sheen: vec3f, sheen_a: f32, ph: f32,
#endif
#if CLOTH
	cloth: u32,
#endif
#if FRESNEL
	exact: u32, n: f32, d0: vec3f, d90: vec3f, dip: vec3f, // the glass-like share apart from the metal, which then has f0 and f90 to itself
#if COAT
	coat_n: f32, coat_g: f32,
#endif
#endif
}
struct Scatter { d: vec3f, s: vec3f, pdf: f32 } // diffuse and glossy share times cosine

fn lobes(s: Surf, N: vec3f, X: vec3f, d: vec3f, floor_a: f32) -> Lobes {
	var b: Lobes; b.N = N; b.X = X; b.Y = cross(N, X); b.w = vec3f(-dot(d, X), -dot(d, b.Y), -dot(d, N));
	b.a = max(alpha_of(s.r), vec2f(floor_a));
	let met = s.metallic; let f0 = mix(s.spec * s.tint, s.base, met); let f90 = mix(vec3f(step(1e-5, s.spec)), s.tint, met);
	let e = lobe_table(b.w.z, sqrt(sqrt(b.a.x * b.a.y))); let E = max(e.x + e.y, .05);
	b.f0 = f0; b.f90 = f90; b.gain = vec3f(1.) + s.fill * f0 * (1. / E - 1.);
#if FRESNEL
	var es = (f0 * e.x + f90 * e.y) * b.gain;
#else
	let es = (f0 * e.x + f90 * e.y) * b.gain;
#endif
	b.diff = s.base * (1. - met) * (1. - max3((s.spec * s.tint * e.x + e.y * step(1e-5, s.spec)) * (1. + s.fill * s.spec * (1. / E - 1.))));
#if FRESNEL
	b.exact = s.exact;
	if (s.exact == 1u) { b.gain = 1. + s.fill * between(f0 + (f90 - f0) / 21., E, sqrt(sqrt(b.a.x * b.a.y))); es = (f0 * e.x + f90 * e.y) * b.gain; }
	if (s.exact == 2u) {
		let q = sqrt(clamp(s.spec, 0., .998)); let r = sqrt(sqrt(b.a.x * b.a.y)); let y = rise_table(b.w.z, r, q); let edge = step(1e-5, s.spec); let less = dip(s.base, s.tint);
		b.n = (1. + q) / (1. - q); let gd = (1. - met) * (1. + s.fill * between(mix(s.spec * s.tint, vec3f(edge), rise_mean(q)), E, r)); let gm = met * (1. + s.fill * between(s.base + (1. - s.base) / 21. - less / 126., E, r));
		b.d0 = s.spec * s.tint * gd; b.d90 = edge * gd; b.f0 = s.base * gm; b.f90 = gm; b.dip = less * gm; b.gain = vec3f(1.);
		let glassy = b.d0 * (e.x + e.y - y) + b.d90 * y; es = b.f0 * e.x + b.f90 * e.y + glassy; b.diff = s.base * (1. - met - max3(glassy));
	}
#endif
#if ROUGH
	b.rho = clamp(s.base, vec3f(0.), vec3f(1.)); b.rough = s.diff_r;
#endif
	var under = 1.;
#if COAT
	b.cN = s.coat_N; if (dot(b.cN, d) > -.02) { b.cN = normalize(b.cN - d * (dot(b.cN, d) + .03)); }
	b.coat = s.coat; b.coat_a = max(alpha_of(vec2f(s.coat_r)).x, floor_a); b.coat_f0 = s.coat_spec;
#if FRESNEL
	var ec = lobe_table(-dot(d, b.cN), s.coat_r); if (s.exact == 2u) { let q = sqrt(clamp(s.coat_spec, 0., .998)); b.coat_n = (1. + q) / (1. - q); let y = rise_table(-dot(d, b.cN), s.coat_r, q); let e = ec.x + ec.y; b.coat_g = 1. + s.fill * between(vec3f(mix(s.coat_spec, 1., rise_mean(q))), e, s.coat_r).x; ec = vec2f(e - y, y) * b.coat_g; }
#else
	let ec = lobe_table(-dot(d, b.cN), s.coat_r);
#endif
	b.pc = s.coat * (s.coat_spec * ec.x + ec.y); under *= 1. - b.pc;
#if FRESNEL
	var ct = mix(vec3f(1.), s.coat_tint, s.coat);
	if (s.exact == 2u) { let c = -dot(d, b.cN); ct = mix(vec3f(1.), pow(max(s.coat_tint, vec3f(0.)), vec3f(1. / sqrt(1. - (1. - c * c) / (b.coat_n * b.coat_n)))), s.coat); } // slanting light goes a longer way through the coat
#else
	let ct = mix(vec3f(1.), s.coat_tint, s.coat);
#endif
	b.diff *= under * ct; b.gain *= under * ct;
#endif
#if SHEEN
#if CLOTH
	b.cloth = s.cloth; b.sheen_a = clamp(s.sheen_r, select(.01, .07, b.cloth == 0u), 1.); let sh = s.sheen * cloth_albedo(b.w.z, b.sheen_a, b.cloth);
#else
	b.sheen_a = clamp(s.sheen_r, .07, 1.); let sh = s.sheen * sheen_albedo(b.w.z, b.sheen_a);
#endif
	b.sheen = s.sheen * s.sheen_tint * under; b.ph = sh * lum(s.sheen_tint) * under;
	under *= 1. - min(sh * max3(s.sheen_tint), 1.); b.diff *= 1. - min(sh * max3(s.sheen_tint), 1.); b.gain *= 1. - min(sh * max3(s.sheen_tint), 1.);
#endif
	b.pd = lum(b.diff); b.ps = lum(es) * under;
	var sum = b.pd + b.ps;
#if COAT
	sum += b.pc;
#endif
#if SHEEN
	sum += b.ph;
#endif
	let k = 1. / max(sum, 1e-9); b.pd *= k; b.ps *= k;
#if COAT
	b.pc *= k;
#endif
#if SHEEN
	b.ph *= k;
#endif
	return b;
}
#if SHEEN
// Cloth: the "Charlie" distribution with the visibility term of Ashikhmin (Estevez & Kulla 2017, Neubelt & Pettineo 2013).
fn sheen_d(c: f32, r: f32) -> f32 { let i = 1. / r; let s2 = max(1. - c * c, .0078125); return (2. + i) * pow(s2, i * .5) / (2. * PI); }
fn sheen_albedo(c: f32, r: f32) -> f32 { let k = 1. - c; return clamp((.05 + .4 * r) * .5 + k * k * k * (1. - .35 * r) * .75, 0., 1.); }
#endif
#if CLOTH
// Two more kinds. Upright fibres that pass light on: a cosine bent towards the eye (Zeltner, Burley and Chiang 2022, with their
// table). Velvet: the bell of Ashikhmin, Premoze and Shirley (2000).
fn fibres(c: f32, r: f32) -> vec3f { // two entries of the matrix, and the share of light sent back
	let p = clamp(vec2f(c, r), vec2f(0.), vec2f(1.)) * 31.; let i = min(vec2u(p), vec2u(30u)); let f = p - vec2f(i); let o = g.lut + 10288u + (i.x * 32u + i.y) * 3u;
	return mix(mix(mp3(o), mp3(o + 96u), f.x), mix(mp3(o + 3u), mp3(o + 99u), f.x), f.y);
}
fn cloth_albedo(c: f32, r: f32, kind: u32) -> f32 {
	if (kind == 0u) { return sheen_albedo(c, r); }
	if (kind == 2u) { return clamp(exp(-2.1 / r * c * sqrt(c)), .05, 1.); } // roughly: only for choosing
	return clamp(fibres(c, r).z, 1e-6, 1.);
}
fn cloth(b: ptr<function, Lobes>, w: vec3f, l: vec3f, m: vec3f) -> vec2f { // light sent back, cosine included, and the density of the pick
	let r = (*b).sheen_a; if ((*b).cloth == 0u) { return vec2f(sheen_d(m.z, r) * l.z / (4. * (l.z + w.z - l.z * w.z)), l.z / PI); }
	if ((*b).cloth == 2u) {
		let c2 = m.z * m.z; let s2 = max(1. - c2, 1e-7); let k = max(dot(w, m), 1e-6); let G = min(1., 2. * m.z * min(w.z, l.z) / k);
		return vec2f(exp(-c2 / (s2 * r * r)) / (PI * r * r * s2 * s2) * G / (4. * w.z), .5 / PI);
	}
	let q = fibres(w.z, r); let h = length(w.xy); let x = select(vec2f(1., 0.), w.xy / h, h > 1e-6); let o = vec3f(q.x * dot(l.xy, x) + q.y * l.z, q.x * (l.y * x.x - l.x * x.y), l.z);
	let k = q.x / dot(o, o); let d = l.z / PI * k * k; return vec2f(max(q.z, 0.) * d, d);
}
fn cloth_pick(b: ptr<function, Lobes>, u: vec2f) -> vec3f {
	if ((*b).cloth == 2u) { let s = sqrt(max(1. - u.x * u.x, 0.)); let f = 2. * PI * u.y; return vec3f(s * cos(f), s * sin(f), u.x); }
	let l = cosine(u); if ((*b).cloth == 0u) { return l; }
	let w = (*b).w; let q = fibres(w.z, (*b).sheen_a); let h = length(w.xy); let x = select(vec2f(1., 0.), w.xy / h, h > 1e-6); let v = vec3f((l.x - l.z * q.y) / q.x, l.y / q.x, l.z);
	return normalize(vec3f(v.x * x.x - v.y * x.y, v.x * x.y + v.y * x.x, v.z));
}
#endif
fn reflect_eval(b: ptr<function, Lobes>, l: vec3f) -> Scatter {
	var r: Scatter; if (l.z <= 1e-5) { return r; }
	let w = (*b).w; let m = normalize(w + l); let D = ggx(m, (*b).a); let lo = lambda(w, (*b).a); let li = lambda(l, (*b).a);
#if FRESNEL
	let k = clamp(dot(w, m), 0., 1.); let k5 = pow5(1. - k); var F = (*b).f0 + ((*b).f90 - (*b).f0) * k5; if ((*b).exact == 2u) { F = max(F - (*b).dip * k * (1. - k) * k5, vec3f(0.)) + mix((*b).d0, (*b).d90, rise(k, (*b).n)); }
#else
	let F = (*b).f0 + ((*b).f90 - (*b).f0) * pow5(1. - clamp(dot(w, m), 0., 1.));
#endif
	r.s = F * (*b).gain * (D / (4. * w.z * (1. + lo + li))); r.pdf = (*b).ps * D / (4. * w.z * (1. + lo));
	r.d = (*b).diff * (l.z / PI); r.pdf += (*b).pd * l.z / PI;
#if ROUGH
	r.d *= rough_diffuse((*b).rho, (*b).rough, w, l);
#endif
#if COAT || SHEEN
	let L = (*b).X * l.x + (*b).Y * l.y + (*b).N * l.z; let W = (*b).X * w.x + (*b).Y * w.y + (*b).N * w.z;
#endif
#if COAT
	if ((*b).pc > 0.) {
		let H = normalize(W + L); let nl = dot((*b).cN, L); let nv = dot((*b).cN, W); let nh = dot((*b).cN, H);
		if (nl > 0. && nv > 0.) {
			let a2 = (*b).coat_a * (*b).coat_a; let q = nh * nh * (a2 - 1.) + 1.; let Dc = a2 / max(PI * q * q, 1e-20);
			let gv = .5 * (sqrt(1. + a2 * (1. - nv * nv) / (nv * nv)) - 1.); let gl = .5 * (sqrt(1. + a2 * (1. - nl * nl) / (nl * nl)) - 1.);
#if FRESNEL
			let kc = clamp(dot(W, H), 0., 1.); var up = pow5(1. - kc); var gc = 1.; if ((*b).exact == 2u) { up = rise(kc, (*b).coat_n); gc = (*b).coat_g; }
			let Fc = (*b).coat * ((*b).coat_f0 + (1. - (*b).coat_f0) * up) * gc;
#else
			let Fc = (*b).coat * ((*b).coat_f0 + (1. - (*b).coat_f0) * pow5(1. - clamp(dot(W, H), 0., 1.)));
#endif
			r.s += vec3f(Fc * Dc / (4. * nv * (1. + gv + gl))); r.pdf += (*b).pc * Dc / (4. * nv * (1. + gv));
		}
	}
#endif
#if SHEEN
#if CLOTH
	if ((*b).ph > 0.) { let c = cloth(b, w, l, m); r.d += (*b).sheen * c.x; r.pdf += (*b).ph * c.y; }
#else
	if ((*b).ph > 0.) { r.d += (*b).sheen * (sheen_d(m.z, (*b).sheen_a) * l.z / (4. * (l.z + w.z - l.z * w.z))); r.pdf += (*b).ph * l.z / PI; }
#endif
#endif
	return r;
}
fn cosine(u: vec2f) -> vec3f { let r = sqrt(u.x); let f = 2. * PI * u.y; return vec3f(r * cos(f), r * sin(f), sqrt(max(1. - u.x, 1e-9))); }
fn frame_x(T: vec3f, N: vec3f) -> vec3f { // grain direction made square to the normal
	if (dot(T, T) < 1e-12) { return any_tangent(N); }
	return normalize(T - N * dot(T, N) + vec3f(1e-6, 2e-6, 0.));
}

// ---- one path
struct Path {
	o: vec3f, d: vec3f, T: vec3f, L: vec3f, albedo: vec3f, normal: vec3f, sigma: vec3f,
	near: f32, pdf: f32, cover: f32,
#if CATCHER
	open: vec3f, shade: vec3f, // light on the place of a shadow catcher without and with the things around it
	share: f32, asking: bool,  // this path asks what the catcher gets, others go on through it
#endif
	depth: u32, glossy: u32, diffuse: u32, trans: u32, soft: u32, through: u32, kind: u32, vol: u32,
#if BLUR
	vague: f32, // the least likely turn so far
#endif
	inside: bool, first: bool, last: bool, // last: the way is as long as it may be, only light it still runs into counts
}
var<private> p: Path;

// Every bit of light that reaches the lens goes through these two.
#if SPLIT
var<private> split: array<vec3f, 13>; // diffuse, glossy, transmission, volume: direct, indirect; emission, environment; colours of the first three
var<private> lane: u32;
fn tint(how: u32, c: vec3f) { if (p.depth == 0u) { split[10u + how] += c; } }
fn turn_off(how: u32) { if (p.depth == 0u) { lane = how; } }
#endif
fn give(c: vec3f, seen: u32) { // found by the path itself; 0 a light, 1 the sky
#if CATCHER
	if (p.asking) { p.shade += c; return; }
#endif
	p.L += c;
#if SPLIT
	if (p.depth == 0u) { split[8u + seen] += c; } else { split[lane * 2u + u32(p.depth > 1u)] += c; }
#endif
#if GROUPS
	grouped(c);
#endif
}
fn lit(c: vec3f, how: u32) { // asked of a light at a place that scatters
#if CATCHER
	if (p.asking) { p.shade += c; return; }
#endif
	p.L += c;
#if SPLIT
	if (p.depth == 0u) { split[how * 2u] += c; } else { split[lane * 2u + 1u] += c; }
#endif
#if GROUPS
	grouped(c);
#endif
}
fn give_all(e: vec3f, k: vec3f, seen: u32) { // of several sources
	let c = k * limit(e);
#if CATCHER
	if (p.asking) { // what the lights send there directly is known already
#if NEE
		if (p.depth > 1u) { p.shade += c; } else if (seen == 1u) { p.shade += k * even_sky(p.d); }
#else
		p.shade += c;
#endif
		return;
	}
#endif
#if GROUPS
	shared_out(c, e);
#endif
	give(c, seen);
}
fn limit(e: vec3f) -> vec3f { // cap on what a bounced ray may bring back
	if (p.depth == 0u) { return e; }
	return min(e, vec3f(select(g.clamp_i, g.clamp_d, p.depth == 1u)));
}
fn offset(P: vec3f) -> f32 { return g.eps + 4e-7 * max3(abs(P)); }

#if NEE
#if VOLUMES
fn clear_path(o: vec3f, d: vec3f, far: f32) -> vec3f { let a = vs; let n = vn; let T = clear_walk(o, d, far); vs = a; vn = n; return T; }
fn clear_walk(o: vec3f, d: vec3f, far: f32) -> vec3f {
#else
fn clear_path(o: vec3f, d: vec3f, far: f32) -> vec3f {
#endif
#if ALPHA
	var T = vec3f(1.); var at = o; var left = far;
	for (var k = 0; k < 12; k++) {
		let h = trace(at, d, g.eps * .05, left, KIND_SHADOW);
#if MEDIA
		T *= dim(at, d, select(h.t, left, h.t < 0.));
#endif
		if (h.t < 0.) { return T; }
		var s = surface_at(h, d, KIND_SHADOW); let m = material(&s); T *= m.thru * (1. - m.alpha);
		if (max3(T) < 1e-3) { return vec3f(0.); }
#if VOLUMES
		cross_over(h.inst, h.m, s.back);
#endif
		let e = h.t + offset(s.P); at += d * e; left -= e; if (left <= 0.) { return T; }
	}
	return vec3f(0.);
#else
	if (blocked(o, d, g.eps * .05, far)) { return vec3f(0.); }
#if MEDIA
	return dim(o, d, far);
#else
	return vec3f(1.);
#endif
#endif
}
struct Shine { d: vec3f, dist: f32, L: vec3f, pdf: f32, diffuse: f32, specular: f32, volume: f32, shadow: bool }
fn shine(o: vec3f, u: vec2f, pick: f32) -> Shine { // a random piece of light and the density of finding it; pdf < 0 = a point
	var r: Shine; r.diffuse = 1.; r.specular = 1.; r.volume = 1.; r.shadow = true; r.dist = FAR;
	var k = pick;
#if ENV
	if (k < g.env_pick) { r.d = env_pick(vec2f(u.x, u.y));
#if GROUPS
		source = WORLD_GROUP;
#endif
#if WORLD
		r.L = world_at(r.d, KIND_DIFFUSE);
#else
		r.L = env_at(r.d);
#endif
#if WINDOWS
	 r.pdf = sky_pdf(o, r.d); return r; }
#else
	 r.pdf = env_pdf(r.d) * g.env_pick; return r; }
#endif
	k -= g.env_pick;
#endif
#if EMITTERS
	if (k < g.emit_pick) {
		k = k / g.emit_pick; var lo = 0u; var hi = g.emitter_count - 1u;
		for (var j = 0; j < 24 && lo < hi; j++) { let m = (lo + hi) / 2u; if (hf(g.emitters + m * 16u + 12u) <= k) { lo = m + 1u; } else { hi = m; } }
		let e = g.emitters + lo * 16u; let a = mp3(e); let e1 = mp3(e + 3u); let e2 = mp3(e + 6u); let s = sqrt(u.x); let b = vec2f(s * (1. - u.y), s * u.y);
		let q = a + e1 * b.x + e2 * b.y - o; r.dist = length(q); r.d = q / r.dist; let n = cross(e1, e2); let ar = length(n) * .5;
		let c = abs(dot(n, r.d)) / max(ar * 2., 1e-20); r.L = mp3(e + 9u); r.pdf = g.emit_pick * hf(e + 13u) * r.dist * r.dist / max(c, 1e-6); r.dist -= offset(o) * 4.;
#if GROUPS
		source = heap[e + 14u];
#endif
		return r;
	}
	k -= g.emit_pick;
#endif
#if WINDOWS
	if (k < lights[g.lights].pick || g.lights == 0u) {
#if GROUPS
		source = WORLD_GROUP;
#endif
		let n = u32(lights[g.lights].cdf); let l = lights[g.lights + min(u32(k / lights[g.lights].pick * f32(n)), n - 1u)];
		var c = u * 2. - 1.; if (l.kind == LIGHT_DISK) { c = sqrt(u.x) * vec2f(cos(2. * PI * u.y), sin(2. * PI * u.y)); }
		r.d = normalize(l.pos + l.hu * c.x + l.hv * c.y - o); r.pdf = 1.; if (dot(r.d, l.n) < -1e-5) { r.L = open_sky(r.d); r.pdf = sky_pdf(o, r.d); } return r;
	}
#endif
	var lo = 0u; var hi = g.lights - 1u;
	for (var j = 0; j < 16 && lo < hi; j++) { let m = (lo + hi) / 2u; if (lights[m].cdf <= pick) { lo = m + 1u; } else { hi = m; } }
	let l = lights[lo]; r.diffuse = l.diffuse; r.specular = l.specular; r.volume = l.volume; r.shadow = (l.flags & 2u) != 0u; r.L = l.color;
#if GROUPS
	source = l.flags >> 8u;
#endif
	switch (l.kind) {
		case LIGHT_CARD: {
			let q = l.pos + l.hu * (u.x * 2. - 1.) + l.hv * (u.y * 2. - 1.) - o; r.d = normalize(q); r.L = card(l, o, r.d); r.pdf = flat_pdf(l, o, r.d) * l.pick;
		}
		case LIGHT_RECT, LIGHT_DISK: {
			var c = u * 2. - 1.; if (l.kind == LIGHT_DISK) { c = sqrt(u.x) * vec2f(cos(2. * PI * u.y), sin(2. * PI * u.y)); }
			let q = l.pos + l.hu * c.x + l.hv * c.y - o; r.dist = length(q); r.d = q / r.dist; let k = -dot(r.d, l.n);
			if (k <= 1e-5) { r.L = vec3f(0.); }
#if LAMPS
			r.L *= spread(l, k);
#endif
			r.pdf = r.dist * r.dist / max(k * l.area, 1e-12) * l.pick;
		}
		case LIGHT_SUN: {
			let z = -l.n; if (l.radius <= 0.) { r.d = z; r.pdf = -l.pick; } else {
				let c = 1. - u.x * (1. - l.a); let s = sqrt(max(1. - c * c, 0.)); let x = any_tangent(z); let y = cross(z, x);
				r.d = x * (s * cos(2. * PI * u.y)) + y * (s * sin(2. * PI * u.y)) + z * c; r.pdf = l.area * l.pick;
			}
		}
		default: {
			let q = l.pos - o; let D = dot(q, q); let z = q / sqrt(D);
#if SOFT_LAMPS
			if (l.radius > 0. && (l.flags & 4u) != 0u) {
				let x = any_tangent(z); let v = q + (x * cos(2. * PI * u.y) + cross(z, x) * sin(2. * PI * u.y)) * (l.radius * sqrt(u.x)); r.dist = length(v); r.d = v / r.dist;
				r.pdf = r.dist * r.dist / max(dot(r.d, z) * PI * l.radius * l.radius, 1e-12) * l.pick;
			} else
#endif
			if (l.radius <= 0. || D <= l.radius * l.radius) { r.d = z; r.dist = sqrt(D); r.L /= D; r.pdf = -l.pick; } else {
				let ca = sqrt(max(1. - l.radius * l.radius / D, 0.)); let c = 1. - u.x * (1. - ca); let s = sqrt(max(1. - c * c, 0.)); let x = any_tangent(z); let y = cross(z, x);
				r.d = x * (s * cos(2. * PI * u.y)) + y * (s * sin(2. * PI * u.y)) + z * c; r.pdf = l.pick / (2. * PI * max(1. - ca, 1e-9));
				r.dist = sqrt(D) * c - sqrt(max(l.radius * l.radius - D * s * s, 0.));
			}
#if LAMPS
			r.L *= cone(l, r.d);
#endif
		}
	}
#if LIGHT_NODES
	if (max3(r.L) > 0.) { r.L *= gel(lo, l, o, r.d, select(r.dist, dot(l.pos - o, l.n) / dot(r.d, l.n), l.kind == LIGHT_CARD), 1u); }
#endif
	return r;
}
fn light_up(b: ptr<function, Lobes>, P: vec3f, Ng: vec3f) {
	let k = rnd1(); let r = shine(P, rnd(), k); if (max3(r.L) <= 0. || dot(r.d, plain) <= 0.) { return; }
	let l = vec3f(dot(r.d, (*b).X), dot(r.d, (*b).Y), dot(r.d, (*b).N)); if (l.z <= 0.) { return; } let f = reflect_eval(b, l);
	var c = r.L * (f.d * r.diffuse + f.s * r.specular) / abs(r.pdf); if (r.pdf > 0.) { c *= mis(r.pdf, f.pdf); }
	if (max3(c) <= 0.) { return; }
	if (r.shadow) {
		var o = P + Ng * offset(P); var d = r.d; var far = r.dist;
		if (dot(r.d, Ng) < .05 && any(lifted != vec3f(0.))) { // from up there to the same place on the light
			o += lifted; if (far < 1e6) { let v = P + r.d * far - o; far = length(v); d = v / far; far *= .9999; }
		}
		c *= clear_path(o, d, far);
	}
	c = p.T * min(c, vec3f(select(g.clamp_i, g.clamp_d, p.depth == 0u)));
#if SPLIT
	let k0 = f.d * r.diffuse; let part = k0 / max(k0 + f.s * r.specular, vec3f(1e-20)); lit(c * part, 0u); lit(c * (1. - part), 1u);
#else
	lit(c, 0u);
#endif
}
#if CATCHER
// Light on a place that is not in the picture, with and without what stands in its way.
fn catch_shadow(s: ptr<function, Sh>) {
	let k = rnd1(); let r = shine((*s).P, rnd(), k); let c = dot(r.d, (*s).N); if (c <= 0. || max3(r.L) <= 0.) { return; }
	let v = r.L * (c / abs(r.pdf)); p.open += v; if (r.shadow) { p.shade += v * clear_path((*s).P + (*s).Ng * offset((*s).P), r.d, r.dist); } else { p.shade += v; }
}
#endif
#endif
#if CATCHER
// Light of the sky that no lamp stands for: `catch_shadow` never asks for it.
fn even_sky(d: vec3f) -> vec3f {
#if WINDOWS
	if (sky_pdf(p.o, d) > 0.) { return vec3f(0.); } return open_sky(d);
#else
#if ENV && NEE
	return vec3f(0.);
#else
#if WORLD
	return world_at(d, KIND_DIFFUSE);
#else
#if ENV
	return env_at(d);
#else
	return dome(d);
#endif
#endif
#endif
#endif
}
#endif

#if SSS
// Light wanders under the skin until it finds the surface again. True when it came out. How much every grain throws back is
// chosen for the colour a deep body shows (Kulla and Conty 2017), so thin parts are darker.
fn wander(s: Surf, n: vec3f, at: ptr<function, Sh>) -> bool {
	let A = clamp(s.base, vec3f(0.), vec3f(1.)); let q = 4.09712 + 4.20863 * A - sqrt(9.59217 + 41.6808 * A + 17.7126 * A * A); var al = 1. - q * q;
#if SSS_G
	al /= 1. - s.sss_g * q * q;
#endif
	let st = 1. / s.sss_r; let ss = st * al; let N = (*at).Ng; var o = (*at).P; var W = vec3f(1.);
	// in through one facet of the surface, bent by it (steeply enough not to need a push: that would cost light where the skin is tight)
	var i = s.sss_ior; if (i <= 0.) { let r = sqrt(min(s.spec, .9)); i = (1. + r) / (1. - r); }
	let X = any_tangent(n); let Y = cross(n, X); let a = alpha_of(s.r); let m = vndf(rnd(), vec3f(-dot(p.d, X), -dot(p.d, Y), -dot(p.d, n)), vec2f(sqrt(a.x * a.y))); let h = X * m.x + Y * m.y + n * m.z;
	let c = -dot(p.d, h); var d = normalize(p.d / i + (c / i - sqrt(max(1. - (1. - c * c) / (i * i), 0.))) * h); let up = dot(d, N); if (up >= 0.) { d = normalize(d - N * (2. * up + 1e-3)); }
	for (var k = 0; k < 1024; k++) {
		let u = rnd(); let q = W * al; let sum = q.x + q.y + q.z; if (sum <= 1e-6) { return false; }
		let pc = q / sum; let t = u.x; var i = 0u; // follow one colour, weigh by all three
		 if (t > pc.x) { i = 1u; if (t > pc.x + pc.y) { i = 2u; } }
		let dist = -log(max(1. - u.y, 1e-9)) / st[i]; let h = trace(o, d, g.eps * .05, dist, 255u);
		if (h.t >= 0.) {
			let tr = exp(-st * h.t); W *= tr / max(dot(pc, tr), 1e-12); *at = surface_at(h, d, KIND_DIFFUSE); p.T *= W;
			// leave on the outside
			(*at).Ng = -(*at).Ng; (*at).N = -(*at).N; plain = (*at).Ng; lifted = vec3f(0.); return true;
		}
		let tr = exp(-st * dist); W *= ss * tr / max(dot(pc, st * tr), 1e-12); o += d * dist;
		let v = rnd();
#if SSS_G
		d = turned(d, s.sss_g, v);
#else
		let z = 1. - 2. * v.x; let r = sqrt(max(1. - z * z, 0.)); d = vec3f(r * cos(2. * PI * v.y), r * sin(2. * PI * v.y), z);
#endif
		if (k > 8) { let m = clamp(max3(W), .05, .98); if (rnd1() > m) { return false; } W /= m; }
	}
	return false;
}
#endif

#if RAYS
// Given rays look for their own surface and pass through what lies on it.
fn seek() -> Hit {
	if (p.depth > 0u || p.through > 0u) { return trace(p.o, p.d, p.near, FAR, p.kind); }
	var h: Hit; h.t = -1.; if (max3(p.T) <= 0.) { return h; }
	for (var k = 0u; k < 32u; k++) { h = trace(p.o, p.d, p.near, g.reach, 255u); if (h.t < 0. || (insts[h.inst].flags & 16u) != 0u) { break; } p.near = h.t + 1e-6 * (1. + h.t); }
	return h;
}
#endif
fn cut_off() { // what the rest of the path would have brought, roughly
#if GROUPS
	source = 0u;
#endif
	lit(p.T * g.side * g.fill, 0u);
}
fn enough() -> bool { if (g.fill > 0.) { cut_off(); return true; } p.last = true; return false; }
fn on() -> bool { if (p.depth < g.depth) { return true; } p.last = true; return g.fill <= 0.; }
fn first_hit(a: vec3f, n: vec3f) { if (p.first) { p.albedo = a; p.normal = n; p.first = false; p.cover = 1.; } }

#if GUIDE
// The surface under the pixel.
var<private> mark: vec4f;
#endif
#if VOLUMES
// Where the path met a surface, to know whether it went through.
struct Gate { on: bool, back: bool, inst: u32, n: vec3f, m: mat4x3f }
var<private> gate: Gate;
fn bounce() -> bool {
	gate.on = false; if (!follow()) { return false; }
	if (gate.on && dot(p.d, gate.n) < 0.) { cross_over(gate.inst, gate.m, gate.back); }
	return true;
}
fn follow() -> bool {
#else
fn bounce() -> bool {
#endif
	// to the next surface; false when the path has ended
#if RAYS
	var h = seek(); if (h.t < 0. && p.depth == 0u) { return false; }
#else
	var h = trace(p.o, p.d, p.near, FAR, p.kind);
#endif
#if GLASS
	if (h.t > 0. && (p.inside || (insts[h.inst].flags & 8u) != 0u)) { h = tied(h, p.o, p.d, p.near, p.kind); }
#endif
	let far = select(h.t, FAR, h.t < 0.);
#if MEDIA
	let tv = travel(far);
#if LAMPS
	give_all(lamps(p.o, p.d, tv.t, p.kind, p.pdf), p.T * select(tv.W, vec3f(1.), tv.hit), 0u);
#endif
	p.T *= tv.W;
	if (tv.hit) {
		if (p.last) { return false; }
		let P = p.o + p.d * tv.t; let k = tv.m.g; if (p.first) { p.albedo = tv.m.scatter / max(tv.m.scatter + tv.m.absorb, vec3f(1e-12)); p.first = false; p.cover = 1.; }
#if NEE
		let u = rnd1(); let r = shine(P, rnd(), u);
#if PHASE
		let ph = phase_at(tv.m, .5 * dot(r.d - p.d, r.d - p.d));
#else
		let ph = hg(dot(r.d, p.d), k);
#endif
		var c = r.L * (ph * r.volume / abs(r.pdf)); if (r.pdf > 0.) { c *= mis(r.pdf, ph); }
		if (max3(c) > 0.) { c = p.T * min(c, vec3f(g.clamp_i)); if (r.shadow) { c *= clear_path(P, r.d, r.dist); } lit(c, 3u); }
#endif
#if SPLIT
		turn_off(3u);
#endif
#if PHASE
		let q = phase_pick(tv.m, p.d, rnd());
#else
		let q = hg_pick(p.d, k, rnd());
#endif
		p.d = q.xyz; p.pdf = -1.; p.o = P; p.near = 0.; p.kind = KIND_VOLUME; p.depth++; p.vol++; if (p.vol >= g.volume) { p.last = true; }
#if NEE
		p.pdf = q.w;
#endif
		if (p.depth > 2u) { let q = clamp(max3(p.T), .05, .97); if (rnd1() > q) { return false; } p.T /= q; }
		return max3(p.T) > 1e-5 && on();
	}
	if (max3(p.T) <= 0.) { return false; }
#else
#if LAMPS
	give_all(lamps(p.o, p.d, far, p.kind, p.pdf), p.T, 0u);
#endif
#endif
	if (h.t < 0.) {
		if (p.kind == KIND_CAMERA && g.transparent != 0u) { return false; }
		give_all(sky(p.o, p.d, p.kind, p.pdf), p.T, 1u); return false;
	}
	if (p.inside) { p.T *= exp(-p.sigma * h.t); }
	var sh = surface_at(h, p.d, p.kind);
#if HOLDOUT
	if (p.depth == 0u && (insts[sh.inst].flags & 4u) != 0u) { return false; } // a hole in the picture
#endif
#if CATCHER
	if (p.depth == 0u && (insts[sh.inst].flags & 2u) != 0u) {
#if NEE
		catch_shadow(&sh);
#endif
		// half of the paths find out what comes back from the things around it, the others go on
		if (p.share == 1.) {
			p.share = 2.; let u = rnd(); let l = cosine(u);
			if (rnd1() < .5) {
				let X = any_tangent(sh.N); p.d = normalize(X * l.x + cross(sh.N, X) * l.y + sh.N * l.z); if (dot(p.d, sh.Ng) <= 0.) { return false; }
				p.asking = true; p.first = false; p.T = vec3f(2. * PI); p.open += p.T * even_sky(p.d); p.pdf = l.z / PI;
				p.kind = KIND_DIFFUSE; p.o = sh.P + sh.Ng * offset(sh.P); p.near = g.eps * .05; p.depth++; p.diffuse++; return true;
			}
			p.T *= 2.;
		}
		p.o = sh.P + p.d * offset(sh.P); p.near = g.eps * .05; p.through++; return p.through < THROUGH;
	}
#endif
#if VOLUMES
	gate = Gate(true, sh.back, h.inst, sh.Ng, h.m);
#endif
	var s = material(&sh); let e = offset(sh.P);
#if GUIDE
	// the number of the part and how rough it is, in one number
	if (p.first) { mark = vec4f(sh.P, f32(sh.inst + 1u) + .9 * select(select(1., .45, s.r.x < .5), clamp(max(s.r.x, s.r.y), 0., 1.), s.metallic > .5 || s.r.x < .12)); }
#endif
#if EMIT
	if (any(s.emit != vec3f(0.))) {
		var E = s.emit;
#if EMITTERS
#if CATCHER
		if (p.asking && p.depth == 1u && insts[sh.inst].light > 0.) { E = vec3f(0.); }
#endif
		if (p.pdf > 0. && insts[sh.inst].light > 0.) { E *= mis(p.pdf, g.emit_pick * insts[sh.inst].light * max(lum(s.emit), 0.) * h.t * h.t / max(-dot(sh.Ng, p.d), 1e-6)); }
#endif
#if GROUPS
		source = insts[sh.inst].flags >> 8u;
#endif
		give(p.T * limit(E), 0u);
	}
#endif
#if ALPHA || EMIT
	if (s.alpha < 1. && (s.alpha <= 0. || rnd1() >= s.alpha)) { // straight on
		if (p.first && max3(s.thru) <= 0.) { first_hit(min(s.emit, vec3f(1.)), sh.N); }
		p.T *= s.thru; p.o = sh.P + p.d * e; p.near = g.eps * .05; p.through++; return max3(p.T) > 1e-5 && p.through < THROUGH;
	}
#endif
#if PATH
	sharp = max(s.r.x, s.r.y) < .00376;
#endif
#if PORTAL
	if (s.lobe == 9u) { return portal(s); }
#endif
	if (p.last) { return false; }
#if BLUR
	// After a turn that could have gone anywhere, nobody sees whether a surface is sharp, but a lamp behind glass is found
	// far more often when it is not (the rule for `Filter Glossy` as three-gpu-pathtracer has it, MIT).
	if (p.pdf > 0.) { p.vague = min(p.vague, p.pdf); }
	let blur = sqrt(sqrt(clamp(1. - g.blur * p.vague, 0., 1.)) * .5); s.r = max(s.r, vec2f(blur)); s.coat_r = max(s.coat_r, blur);
#endif
#if EXTRA
	if (s.lobe != 0u) { return extra_bounce(&sh, s, e); }
#endif
#if GLASS
	let pg = (1. - s.metallic) * s.trans;
	if (pg > 0. && (pg >= 1. || rnd1() < pg)) {
#if GLASS_PLUS
		if (s.film.x > 0. || s.facets != 0u) { return glass_plus(&sh, s, e); }
#endif
		let enter = !sh.back; let m = sh.Ng; var mn = s.N; if (dot(mn, p.d) >= -1e-3) { mn = m; }
		var W = 1.; var ga = vec2f(0.); var wv = vec3f(0.); var X = vec3f(0.); let nn = mn;
		if (s.r.x > .0) {
			ga = max(alpha_of(s.r), vec2f(select(0., g.regular, p.soft > 0u))); X = any_tangent(nn); wv = vec3f(-dot(p.d, X), -dot(p.d, cross(nn, X)), -dot(p.d, nn));
			let k = vndf(rnd(), wv, ga); mn = X * k.x + cross(nn, X) * k.y + nn * k.z;
		}
		// before anything can go wrong on the way
		first_hit(s.base * exp(-s.absorb * (1.39 / max((s.absorb.x + s.absorb.y + s.absorb.z) / 3., 1e-9))), mn);
		let eta = select(s.ior, 1. / s.ior, enter); let c = -dot(p.d, mn); let k = 1. - eta * eta * (1. - c * c); var F = 1.;
		if (k > 0.) {
			let ct = sqrt(k); let rs = (eta * c - ct) / (eta * c + ct); let rp = (c - eta * ct) / (c + eta * ct); F = .5 * (rs * rs + rp * rp);
			if (enter) { F *= s.entry; } // a coating keeps the body colour readable
		}
		var go = false; if (k > 0.) { go = rnd1() >= F; }
		var nd = reflect(p.d, mn); if (go) { nd = eta * p.d + (eta * c - sqrt(k)) * mn; }
		nd = normalize(nd);
		if (s.r.x > .0) {
			let l = vec3f(dot(nd, X), dot(nd, cross(nn, X)), dot(nd, nn)); if ((l.z > 0.) == go) { return false; }
			let lo = lambda(wv, ga); W = (1. + lo) / (1. + lo + lambda(l, ga));
#if BLUR
			p.vague = min(p.vague, 1. / (PI * ga.x * ga.y));
#endif
		}
#if SPLIT
		if (go) { tint(2u, s.base); turn_off(2u); } else { tint(1u, vec3f(1.)); turn_off(1u); }
#endif
		p.T *= W; if (go) { p.T *= s.base; }
		p.inside = select(!enter, enter, go); if (p.inside) { p.sigma = s.absorb; }
		p.o = sh.P + select(m, -m, go) * e; p.d = nd; p.near = g.eps * .05; p.pdf = -1.; p.kind = select(KIND_GLOSSY, KIND_TRANSMISSION, go); p.depth++; p.trans++;
		return on() && (p.trans < g.trans || !enough());
	}
	s.metallic = s.metallic / max(1. - pg, 1e-6);
#endif
	var N = s.N; if (dot(N, p.d) > -.02) { N = normalize(N - p.d * (dot(N, p.d) + .03)); }
	let X = frame_x(s.T, N); let soft = select(0., g.regular, p.soft > 0u); var nd: vec3f; var glossy = true;
#if LAYERS
	if (s.metallic < 1. || s.coat > 0. || s.sheen > 0.) {
		var b = lobes(s, N, X, p.d, soft);
#if FRESNEL
		let shiny = b.f0 + b.d0;
#else
		let shiny = b.f0;
#endif
		first_hit(b.diff + shiny, N);
#if SPLIT
		tint(0u, b.diff); tint(1u, shiny);
#endif
#if SSS
		let skin = s.sss * b.pd; var sss = false; let whole = b.diff / max(s.base * b.pd, vec3f(1e-6)); b.diff *= 1. - s.sss; b.pd -= skin;
#endif
#if NEE
		light_up(&b, sh.P, sh.Ng);
#endif
		var u = rnd1(); let v = rnd(); var l: vec3f;
#if SSS
		if (u < skin) {
#if VOLUMES
			gate.on = false;
#endif
			p.T *= whole; if (!wander(s, N, &sh)) { return false; }
			N = sh.Ng; var q: Lobes; q.N = N; q.X = any_tangent(N); q.Y = cross(N, q.X); q.w = vec3f(0., 0., 1.); q.a = vec2f(1.); q.diff = vec3f(1.); q.pd = 1.; q.gain = vec3f(0.);
#if NEE
			light_up(&q, sh.P, sh.Ng);
#endif
			l = cosine(v); nd = q.X * l.x + q.Y * l.y + N * l.z; p.pdf = l.z / PI; glossy = false; sss = true;
		}
		if (!sss) {
#if COAT
		if (u <= 1. - b.pc) { u -= skin; }
#else
		u -= skin;
#endif
#endif
		// pick a lobe, then weigh the direction by all of them
		if (u < b.pd) { l = cosine(v); glossy = false; }
#if CLOTH
		else if (u < b.pd + b.ph) { l = cloth_pick(&b, v); glossy = false; }
#else
#if SHEEN
		else if (u < b.pd + b.ph) { l = cosine(v); glossy = false; }
#endif
#endif
#if COAT
		else if (u > 1. - b.pc) {
			let cx = any_tangent(b.cN); let cy = cross(b.cN, cx); let w = vec3f(-dot(p.d, cx), -dot(p.d, cy), -dot(p.d, b.cN)); let r = reflect(-w, vndf(v, w, vec2f(b.coat_a)));
			let W = cx * r.x + cy * r.y + b.cN * r.z; l = vec3f(dot(W, b.X), dot(W, b.Y), dot(W, b.N));
		}
#endif
		else { l = reflect(-b.w, vndf(v, b.w, b.a)); }
		if (l.z <= 1e-5) { return false; }
		nd = b.X * l.x + b.Y * l.y + b.N * l.z; if (dot(nd, plain) <= 0.) { return false; }
		let f = reflect_eval(&b, l); if (f.pdf <= 1e-12) { return false; }
		p.T *= (f.d + f.s) / f.pdf; p.pdf = f.pdf;
#if SSS
		}
#endif
	} else {
#endif
		// a bare conductor
		first_hit(s.base, N);
		let Y = cross(N, X); let a = max(alpha_of(s.r), vec2f(soft)); let w = vec3f(-dot(p.d, X), -dot(p.d, Y), -dot(p.d, N));
		var gain = vec3f(1.); if (s.fill > 0.) { let e = lobe_table(w.z, sqrt(sqrt(a.x * a.y))); gain += s.fill * s.base * (1. / max(e.x + e.y, .05) - 1.); }
#if FRESNEL
		if (s.exact > 0u) {
			let e = lobe_table(w.z, sqrt(sqrt(a.x * a.y))); var f90 = s.tint; var less = vec3f(0.); if (s.exact == 2u) { f90 = vec3f(1.); less = dip(s.base, s.tint); }
			gain = 1. + s.fill * between(s.base + (f90 - s.base) / 21. - less / 126., e.x + e.y, sqrt(sqrt(a.x * a.y)));
		}
#endif
#if NEE
		var b: Lobes; b.N = N; b.X = X; b.Y = Y; b.w = w; b.a = a; b.f0 = s.base; b.f90 = s.tint; b.gain = gain; b.ps = 1.;
#if FRESNEL
		b.exact = s.exact; if (s.exact == 2u) { b.f90 = vec3f(1.); b.dip = dip(s.base, s.tint); }
#endif
		light_up(&b, sh.P, sh.Ng);
#endif
		let m = vndf(rnd(), w, a); var l = reflect(-w, m); if (l.z < 0.) { if (s.fill > 0.) { return false; } l.z = -l.z; }
#if FRESNEL
		let k5 = pow5(1. - clamp(dot(w, m), 0., 1.)); var F = s.base + (s.tint - s.base) * k5; if (s.exact == 2u) { let c = clamp(dot(w, m), 0., 1.); F = max(s.base + (1. - s.base) * k5 - dip(s.base, s.tint) * c * (1. - c) * k5, vec3f(0.)); }
#else
		let F = s.base + (s.tint - s.base) * pow5(1. - clamp(dot(w, m), 0., 1.));
#endif
		let lo = lambda(w, a); let li = lambda(l, a);
		nd = X * l.x + Y * l.y + N * l.z; let k = dot(nd, sh.Ng); if (k <= 0.) { nd = normalize(nd - sh.Ng * (2. * k - 1e-3)); }
		p.T *= F * gain * ((1. + lo) / (1. + lo + li));
#if SPLIT
		tint(1u, s.base);
#endif
#if NEE || BLUR
		p.pdf = ggx(m, a) / (4. * w.z * (1. + lo));
#endif
#if LAYERS
	}
#endif
#if SPLIT
	turn_off(u32(glossy));
#endif
	p.soft++;
	if (glossy) { p.glossy++; p.kind = KIND_GLOSSY; if (p.glossy >= g.glossy && enough()) { return false; } }
	else { p.diffuse++; p.kind = KIND_DIFFUSE; if (p.diffuse >= g.diffuse && enough()) { return false; } }
	if (p.depth > 2u) { let q = clamp(max3(p.T), .05, .97); if (rnd1() > q) { return false; } p.T /= q; }
	p.d = normalize(nd); p.o = sh.P + select(vec3f(0.), lifted, dot(p.d, sh.Ng) < .05) + sh.Ng * e; p.near = g.eps * .05; p.depth++;
	return on();
}
fn begin(k: u32, px: vec2u) {
	cur = k; r_seed = mixh(px.x + px.y * 8192u + mixh(g.seed)); r_dim = 0u; r_index = cams[k].index;
	let j = rnd(); let le = rnd(); _ = rnd1();
	var f: vec2f;
	if (g.filter_kind == 0u) { f = select(1. - sqrt(2. - 2. * j), sqrt(2. * j) - 1., j < vec2f(.5)) * g.filter_r; } // tent
	else if (g.filter_kind == 1u) { f = (j * 2. - 1.) * g.filter_r; }
	else { let q = j * 255.; let i = min(vec2u(q), vec2u(254u)); let t = q - vec2f(i); let o = g.filter_table; f = vec2f(mix(hf(o + i.x), hf(o + i.x + 1u), t.x), mix(hf(o + i.y), hf(o + i.y + 1u), t.y)) * g.filter_r; }
#if SPLIT
	split = array<vec3f, 13>(); lane = 0u;
#endif
#if PORTAL
	portals = 0u;
#endif
#if GROUPS
	by_group = array<vec3f, GROUPS>();
#endif
#if GUIDE
	mark = vec4f(0.);
#endif
	aim(px, f, le);
}
// The ray through a place in a pixel (`f` from its middle) and a place on the lens.
fn aim(px: vec2u, f: vec2f, le: vec2f) {
	let res = vec2f(g.res); let s = (vec2f(px) + .5 + f) / res * 2. - 1.; let c = cams[cur];
#if VOLUMES
	// volumes the lens is in
	vn = 0u; for (var i = 0u; i < heap[g.vol_start]; i++) { let o = g.vol_start + 1u + i * 14u; vs[vn] = Inside(heap[o], heap[o + 1u], mat4x3f(mp3(o + 2u), mp3(o + 5u), mp3(o + 8u), mp3(o + 11u))); vn++; }
#endif
	var P: Path; P.T = vec3f(1.);
#if CATCHER
	P.share = 1.;
#endif
	P.first = true; P.pdf = -1.;
#if BLUR
	P.vague = FAR;
#endif
	 P.kind = KIND_CAMERA; P.near = max(g.eps * .05, c.near);
#if RAYS
	let r = (g.size.x * g.size.y + (g.res.y - 1u - px.y - g.origin.y) * g.size.x + px.x - g.origin.x) * 3u;
	P.o = film[r].xyz + film[r + 1u].xyz * f.x + film[r + 2u].xyz * -f.y; P.d = vec3f(film[r].w, film[r + 1u].w, film[r + 2u].w); P.near = 0.;
	if (dot(P.d, P.d) < .5) { P.T = vec3f(0.); P.d = vec3f(0., 0., 1.); } p = P; return;
#else
#if CAMERA_KINDS
	if (c.kind == 1u) {
		let q = (s * vec2f(1., res.y / res.x) + c.shift * 2.) * c.tan; P.o = c.pos + c.x * q.x + c.y * q.y; P.d = c.z; p = P; return;
	}
	if (c.kind >= 2u) {
		var v: vec3f;
		switch (c.kind) {
			case 2u: { let a = s.x * PI; let b = s.y * PI * .5; v = vec3f(sin(a) * cos(b), sin(b), cos(a) * cos(b)); } // everything round about
			case 3u, 4u, 5u: { // fisheyes: a circle, an ellipse, a real lens
				var q = s; if (c.kind == 3u) { q *= vec2f(1., res.y / res.x) / min(1., res.y / res.x); }
				if (c.kind == 5u) { q = (s * vec2f(1., res.y / res.x) + c.shift * 2.) * c.tan; }
				let r = length(q); var a = r * c.turn; if (c.kind == 5u) { a = 2. * asin(min(r * .5, 1.)); }
				if (a > c.turn || r > 2.) { P.T = vec3f(0.); } v = vec3f(q / max(r, 1e-6) * sin(a), cos(a));
			}
			case 6u: { // the sides of a cube: +X -X +Y above -Y +Z -Z
				let q = (s * .5 + .5) * vec2f(3., 2.); let k = vec2u(min(vec2i(q), vec2i(2, 1))); let t = fract(q) * 2. - 1.;
				switch (k.x + 3u * (1u - k.y)) {
					case 0u: { v = vec3f(1., t.y, -t.x); } case 1u: { v = vec3f(-1., t.y, t.x); } case 2u: { v = vec3f(t.x, 1., -t.y); }
					case 3u: { v = vec3f(t.x, -1., t.y); } case 4u: { v = vec3f(-t.x, t.y, -1.); } default: { v = vec3f(t.x, t.y, 1.); }
				}
				v = normalize(v);
			}
			default: { // what a mirror ball far away shows
				let r = dot(s, s); if (r > 1.) { P.T = vec3f(0.); } let z = sqrt(max(1. - r, 0.)); v = vec3f(s * 2. * z, 2. * z * z - 1.);
			}
		}
		P.o = c.pos; P.d = c.x * v.x + c.y * v.y + c.z * v.z; p = P; return;
	}
	let q = (s * vec2f(1., res.y / res.x) + c.shift * 2.) * c.tan;
	var lens: vec2f;
	if (c.blades >= 3u) { // a polygon of blades
		let n = f32(c.blades); let w = le.x * n; let i = floor(w); let u = sqrt(w - i); let a = c.turn + 2. * PI * i / n; let b = c.turn + 2. * PI * (i + 1.) / n;
		lens = (vec2f(cos(a), sin(a)) * (1. - le.y) + vec2f(cos(b), sin(b)) * le.y) * u * c.aperture;
	} else { lens = sqrt(le.x) * c.aperture * vec2f(cos(2. * PI * le.y), sin(2. * PI * le.y)); }
	lens.x /= c.ratio;
#else
	let q = s * vec2f(1., res.y / res.x) * c.tan;
	let lens = sqrt(le.x) * c.aperture * vec2f(cos(2. * PI * le.y), sin(2. * PI * le.y));
#endif
	let off = c.x * lens.x + c.y * lens.y;
	P.o = c.pos + off; P.d = normalize((c.z + c.x * q.x + c.y * q.y) * c.focus - off); p = P;
#endif
}

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3u) {
	if (any(id.xy >= g.size)) { return; }
	let at = id.xy + g.origin; let px = vec2u(at.x, g.res.y - 1u - at.y);
	var c = vec4f(0.); var a = vec3f(0.); var n = vec3f(0.); var k = 0u; var open = 0.; var shade = 0.; begin(0u, px);
	let o = (id.y * g.size.x + id.x) * 3u;
	for (var i = 0u; i < BATCH * (g.depth + THROUGH + 1u); i++) {
		if (bounce()) { continue; }
#if CATCHER
		p.cover *= p.share; p.albedo *= p.share; p.normal *= p.share;
		if (all(p.shade < vec3f(1e30)) && all(p.shade >= vec3f(0.))) {
			open += lum(p.open); shade += lum(p.shade);
#if CATCH_AT
			let to = o / 3u * AUX + CATCH_AT; aux_add(to, p.open.x); aux_add(to + 1u, p.open.y); aux_add(to + 2u, p.open.z); aux_add(to + 3u, p.shade.x); aux_add(to + 4u, p.shade.y); aux_add(to + 5u, p.shade.z);
#endif
		}
#endif
#if EMIT
		if (all(abs(p.L) < vec3f(1e30))) { // a colour below zero takes light away
#else
		if (all(p.L < vec3f(1e30)) && all(p.L >= vec3f(0.))) {
#endif
			c += vec4f(p.L, p.cover);
#if SPLIT
			let at = o / 3u * AUX + SPLIT; for (var j = 0u; j < 13u; j++) { let v = split[j]; aux_add(at + j * 3u, v.x); aux_add(at + j * 3u + 1u, v.y); aux_add(at + j * 3u + 2u, v.z); }
#endif
#if GROUPS
			let first = o / 3u * AUX + GROUPS_AT; for (var j = 0u; j < GROUPS; j++) { let v = by_group[j]; aux_add(first + j * 3u, v.x); aux_add(first + j * 3u + 1u, v.y); aux_add(first + j * 3u + 2u, v.z); }
#endif
		}
#if GUIDE
		if (cams[cur].index == 0u) { film[g.size.x * g.size.y * 3u + o / 3u] = mark; }
#endif
		a += p.albedo; n += p.normal; k++;
		if (k == BATCH) { break; }
		begin(k, px);
	}
	film[o] += c; film[o + 1u] += vec4f(a, open); film[o + 2u] += vec4f(n, shade);
}
