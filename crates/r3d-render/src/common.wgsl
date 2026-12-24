// Data shared by every kernel that looks at the scene: heap, instances, camera, lights.
struct Inst {
	tex: mat4x3f,     // object to pattern space
	local: mat4x3f,   // object to the group that moves as one
	color: vec4f,
	opacity: f32,
	random: f32,
	pass_id: u32,
	flags: u32,       // 1 = no shadow terminator fix needed, 2 = shadow catcher, 4 = holdout, 8 = has glass, 16 = given rays look for it, from 256 on the light group
	mesh: u32,        // header in the heap
	mats: u32,        // table of (program, parameters) by slot, in the heap
	object: u32,
	light: f32,       // density of light sampling on emissive triangles, 0 = not sampled
}
struct Cam {
	pos: vec3f, tan: f32,
	x: vec3f, focus: f32,
	y: vec3f, aperture: f32,
	z: vec3f, ratio: f32,   // looks along z
	shift: vec2f, kind: u32, blades: u32,
	turn: f32, near: f32, slice: u32, index: u32,
}
struct Light {
	pos: vec3f, kind: u32,
	u: vec3f, a: f32,        // u, v: axis / half size²; a, b: feather and core of a card, cone of a spot
	v: vec3f, b: f32,
	n: vec3f, area: f32,
	color: vec3f, pick: f32, // chance of being picked
	diffuse: f32, specular: f32, volume: f32, flags: u32, // 1 = seen by the lens, 2 = casts shadows, 4 = soft, 8 = cone out of round, from 256 on the light group
	hu: vec3f, cdf: f32,     // half size vectors
	hv: vec3f, radius: f32,
}
const LIGHT_CARD = 0u;
const LIGHT_SPHERE = 1u;
const LIGHT_SPOT = 2u;
const LIGHT_RECT = 3u;
const LIGHT_DISK = 4u;
const LIGHT_SUN = 5u;
struct Globals {
	res: vec2u, origin: vec2u,
	size: vec2u, seed: u32, depth: u32,
	glossy: u32, diffuse: u32, trans: u32, lights: u32,
	clamp_d: f32, clamp_i: f32, regular: f32, fill: f32,
	eps: f32, filter_r: f32, filter_kind: u32, filter_table: u32,
	top: vec3f, tilt: f32,
	side: vec3f, halo: f32,
	low: vec3f, env_pick: f32,
	back: vec3f, env_turn: f32,
	env: vec3f, env_tex: u32,
	lut: u32, env_cdf: u32, env_w: u32, env_h: u32,
	fog: vec3f, fog_g: f32,
	emitters: u32, emitter_count: u32, emit_pick: f32, transparent: u32,
	vol_start: u32, vol_world: u32, vol_far: f32, world_m: u32, // volumes round the lens, of the world, how far that goes; world nodes
	light_nodes: u32, middle: u32, reach: f32, lift: u32,      // (program + 1, parameters) per light; the sample in the middle of the shutter
	mist: vec4f,                                                // start, 1 / depth, kind; reach of the open sky pass
	volume: u32, blur: f32, more1: u32, more2: u32,             // blur: 1 / filter glossy
}
const PI = 3.14159265;
const FAR = 1e9;

@group(0) @binding(0) var<uniform> g: Globals;
@group(0) @binding(1) var<uniform> cams: array<Cam, BATCH>;
@group(0) @binding(2) var<storage, read> heap: array<u32>;
@group(0) @binding(3) var<storage, read> insts: array<Inst>;
@group(0) @binding(4) var<storage, read> lights: array<Light>;
#if TEXTURES
@group(1) @binding(0) var tex_linear: sampler;
@group(1) @binding(1) var tex_near: sampler;
@group(1) @binding(2) var textures: binding_array<texture_2d<f32>>;
#endif

var<private> cur: u32; // which camera of the batch

fn hf(i: u32) -> f32 { return bitcast<f32>(heap[i]); }
fn mp(i: u32) -> f32 { return bitcast<f32>(heap[i]); }
fn mp3(i: u32) -> vec3f { return vec3f(bitcast<f32>(heap[i]), bitcast<f32>(heap[i + 1u]), bitcast<f32>(heap[i + 2u])); }
fn slice_of(h: u32) -> u32 { return cams[cur].slice; }
fn pos_at(po: u32, v: u32) -> vec3f { let i = po + v * 3u; return vec3f(bitcast<f32>(heap[i]), bitcast<f32>(heap[i + 1u]), bitcast<f32>(heap[i + 2u])); }
fn unpack_normal(p: u32) -> vec3f {
	let v = unpack2x16snorm(p); var n = vec3f(v, 1. - abs(v.x) - abs(v.y)); let t = max(-n.z, 0.);
	return vec3f(n.xy - select(vec2f(-t), vec2f(t), n.xy >= vec2f(0.)), n.z);
}
fn max3(v: vec3f) -> f32 { return max(v.x, max(v.y, v.z)); }
fn lum(v: vec3f) -> f32 { return dot(v, vec3f(.2126, .7152, .0722)); }
fn safe_div(a: f32, b: f32) -> f32 { return select(0., a / b, b != 0.); }
fn safe_pow(a: f32, b: f32) -> f32 { return select(select(0., pow(-a, b) * select(-1., 1., fract(b * .5) < .25), a < 0. && b == floor(b)), pow(a, b), a > 0.); }
fn safe_log(a: f32, b: f32) -> f32 { return select(0., safe_div(log(a), log(b)), a > 0. && b > 0.); }
fn smooth_min(a: f32, b: f32, k: f32) -> f32 { if (k <= 0.) { return min(a, b); } let h = max(k - abs(a - b), 0.) / k; return min(a, b) - h * h * h * k * (1. / 6.); }
fn euler3(e: vec3f) -> mat3x3f {
	let c = cos(e); let s = sin(e);
	return mat3x3f(c.y * c.z, c.y * s.z, -s.y, s.x * s.y * c.z - c.x * s.z, s.x * s.y * s.z + c.x * c.z, s.x * c.y, c.x * s.y * c.z + s.x * s.z, c.x * s.y * s.z - s.x * c.z, c.x * c.y);
}
fn any_tangent(n: vec3f) -> vec3f {
	let s = select(-1., 1., n.z >= 0.); let a = -1. / (s + n.z);
	return vec3f(1. + s * n.x * n.x * a, s * n.x * n.y * a, -s * n.x);
}
fn to_camera(p: vec3f) -> vec3f { let c = cams[cur]; let q = p - c.pos; return vec3f(dot(q, c.x), dot(q, c.y), dot(q, c.z)); }
fn to_window(p: vec3f) -> vec3f { let c = cams[cur]; let q = to_camera(p); let k = select(q.z, 1., c.kind == 1u) * c.tan; return vec3f(q.x / k * .5 + .5, q.y / k * .5 * f32(g.res.x) / f32(g.res.y) + .5, 0.); }
// Place in the box round the mesh, 0 to 1.
fn generated(s: ptr<function, Sh>) -> vec3f { let h = (*s).mesh; return ((*s).Po - mp3(h + 12u)) * mp3(h + 15u); }
fn bump_step(s: ptr<function, Sh>) -> f32 { return max((*s).t * cams[cur].tan / f32(g.res.x), 1e-6); }
// The same surface a little to the side: for slopes of procedural textures.
fn sh_move(s: ptr<function, Sh>, d: vec3f) -> Sh {
	var q = *s; q.P += d; q.Po += (d * (*s).o2w) * (*s).size;
	let h = q.mesh; let uo = heap[h + 3u];
	if (uo != 0u) {
		let io = heap[h] + q.tri * 3u; let po = heap[h + 1u] + slice_of(h) * heap[h + 8u];
		let a = pos_at(po, heap[io]); let e1 = pos_at(po, heap[io + 1u]) - a; let e2 = pos_at(po, heap[io + 2u]) - a; let v = q.Po - a;
		let d11 = dot(e1, e1); let d12 = dot(e1, e2); let d22 = dot(e2, e2); let v1 = dot(v, e1); let v2 = dot(v, e2); let k = d11 * d22 - d12 * d12;
		if (k > 0.) { q.bary = vec2f(d22 * v1 - d12 * v2, d11 * v2 - d12 * v1) / k; q.uv = uv_at(h, q.tri, q.bary); }
	}
	return q;
}
fn uv_at(h: u32, tri: u32, b: vec2f) -> vec2f {
	let uo = heap[h + 3u]; if (uo == 0u) { return b; }
	let i = uo + tri * 6u;
	return vec2f(hf(i), hf(i + 1u)) * (1. - b.x - b.y) + vec2f(hf(i + 2u), hf(i + 3u)) * b.x + vec2f(hf(i + 4u), hf(i + 5u)) * b.y;
}
#if TEXTURES
fn image_at(t: u32, q: vec2f, mode: u32) -> vec4f {
	var uv = vec2f(q.x, 1. - q.y); let e = mode >> 1u;
	if (t >= TEXTURES) { return vec4f(1., 0., 1., 1.); }
	if (e == 1u) { let h = .5 / vec2f(textureDimensions(textures[t])); uv = clamp(uv, h, 1. - h); }
	else if (e == 2u) { if (any(uv < vec2f(0.)) || any(uv > vec2f(1.))) { return vec4f(0.); } }
	else if (e == 3u) { uv = 1. - abs(1. - 2. * fract(uv * .5)); }
	if ((mode & 1u) == 1u) { return textureSampleLevel(textures[t], tex_near, uv, 0.); }
	return textureSampleLevel(textures[t], tex_linear, uv, 0.);
}
fn image_box(t: u32, p: vec3f, n: vec3f, blend: f32, mode: u32) -> vec4f {
	var w = pow(abs(n), vec3f(1. / max(blend, .01))); w /= w.x + w.y + w.z; var c = vec4f(0.);
	if (w.x > .001) { c += w.x * image_at(t, select(vec2f(-p.y, p.z), p.yz, n.x >= 0.), mode); }
	if (w.y > .001) { c += w.y * image_at(t, select(p.xz, vec2f(-p.x, p.z), n.y >= 0.), mode); }
	if (w.z > .001) { c += w.z * image_at(t, select(p.yx, vec2f(1. - p.y, p.x), n.z >= 0.), mode); }
	return c;
}
#endif

#if FRESNEL
// How far a smooth layer of index `n` is on its way from its reflection face on (0) to that at the edge (1).
fn rise(c: f32, n: f32) -> f32 {
	if (n < 1.0001) { return pow(1. - c, 5.); }
	let g = sqrt(max(n * n - 1. + c * c, 0.)); let a = (g - c) / (g + c); let b = (c * (g + c) - 1.) / (c * (g - c) + 1.); let f = .5 * a * a * (1. + b * b); let r = (n - 1.) / (n + 1.);
	return clamp((f - r * r) / (1. - r * r), 0., 1.);
}
// The share of light a rough layer returns in the white of its edge, with `rise` instead of Schlick's fifth power. `q`: root of the reflection face on.
fn rise_table(c: f32, r: f32, q: f32) -> f32 {
	let p = clamp(vec3f(c * 31., r * 15., q * 15.), vec3f(0.), vec3f(31., 15., 15.)); let i = min(vec3u(p), vec3u(30u, 14u, 14u)); let f = p - vec3f(i); let o = g.lut + 2048u + (i.z * 16u + i.y) * 32u + i.x;
	let a = mix(mix(hf(o), hf(o + 1u), f.x), mix(hf(o + 32u), hf(o + 33u), f.x), f.y); let b = mix(mix(hf(o + 512u), hf(o + 513u), f.x), mix(hf(o + 544u), hf(o + 545u), f.x), f.y);
	return mix(a, b, f.z);
}
// The colour that light has when it leaves the facets after more bounces than one, over what came out after the first (Kulla
// and Conty 2017). `mean`: what a smooth surface returns on the average.
fn between(mean: vec3f, e: f32, r: f32) -> vec3f {
	let q = clamp(r, 0., 1.) * 31.; let i = min(u32(q), 30u); let o = g.lut + 10240u + i; let E = mix(hf(o), hf(o + 1u), q - f32(i)); return mean * E / (1. - mean * (1. - E)) * (1. / max(e, .05) - 1.);
}
fn rise_mean(q: f32) -> f32 { let k = clamp(q, 0., 1.) * 15.; let i = min(u32(k), 14u); let o = g.lut + 10272u + i; return mix(hf(o), hf(o + 1u), k - f32(i)); }
// Metal with a colour of its own just before the edge, at 82 degrees (Kutz, Hasan and Edmondson 2021): what Schlick's curve has to lose, times c (1 - c)^6.
fn dip(face: vec3f, edge: vec3f) -> vec3f { return (face + (1. - face) * .46266436) * (1. - edge) * 17.651385; }
#endif

// Share of light a rough surface returns: x for a colour face on, y for the white rim. Made once on the processor.
fn lobe_table(c: f32, r: f32) -> vec2f {
	let q = clamp(vec2f(c, r), vec2f(0.), vec2f(1.)) * 31.; let i = min(vec2u(q), vec2u(30u)); let f = q - vec2f(i); let o = g.lut + (i.y * 32u + i.x) * 2u;
	return mix(mix(vec2f(hf(o), hf(o + 1u)), vec2f(hf(o + 2u), hf(o + 3u)), f.x), mix(vec2f(hf(o + 64u), hf(o + 65u)), vec2f(hf(o + 66u), hf(o + 67u)), f.x), f.y);
}
