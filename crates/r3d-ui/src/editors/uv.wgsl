struct Params {
	scale: vec2f,
	shift: vec2f,
	// size of the picture in pixels
	size: vec2f,
	line: f32,
	dot: f32,
	// weight of lines that are not selected
	dim: f32,
	// 1: coordinates are being edited, 2: colours show the stretch, 4: edges are selected as a whole
	mode: u32,
	halo: f32,
	pad: f32,
}
@group(0) @binding(0) var<uniform> u: Params;
@group(0) @binding(1) var<storage, read> uv: array<vec2f>;
// 1 selected, 2 pinned, 4 the whole face is selected
@group(0) @binding(2) var<storage, read> flags: array<u32>;
@group(0) @binding(3) var<storage, read> heat: array<f32>;
@group(0) @binding(4) var<storage, read> list: array<u32>;

struct V {
	@builtin(position) p: vec4f,
	@location(0) color: vec4f,
	@location(1) at: vec2f,
	@location(2) @interpolate(flat) half: vec2f,
}
const SELECT = vec3f(0.35, 0.957, 0.796);
const BORDER = 0x80000000u;

fn place(c: u32) -> vec2f {
	return uv[c] * u.scale + u.shift;
}
fn clip(p: vec2f) -> vec4f {
	return vec4f(p / u.size * vec2f(2.0, -2.0) + vec2f(-1.0, 1.0), 0.0, 1.0);
}
fn warmth(h: f32) -> vec3f {
	let t = clamp(h, 0.0, 1.0) * 4.0;
	return clamp(vec3f(t - 1.5, min(t, 4.0 - t), 1.5 - t) + vec3f(0.0, 0.0, 0.35 * f32(t < 1.0)), vec3f(0.0), vec3f(1.0));
}
fn pm(c: vec3f, a: f32) -> vec4f {
	return vec4f(c * a, a);
}

@vertex
fn vs_face(@builtin(vertex_index) i: u32) -> V {
	let c = list[i];
	var o: V;
	o.p = clip(place(c));
	if (u.mode & 2u) != 0u {
		o.color = pm(warmth(heat[c]), 0.75);
		if (flags[c] & 4u) != 0u { o.color = pm(mix(warmth(heat[c]), vec3f(1.0), 0.25), 0.85); }
	} else if (flags[c] & 4u) != 0u {
		o.color = pm(SELECT, 0.28);
	} else {
		o.color = pm(vec3f(0.75), 0.09);
	}
	o.at = vec2f(0.0);
	o.half = vec2f(0.0);
	return o;
}
@fragment
fn fs_face(v: V) -> @location(0) vec4f {
	return v.color;
}

const QUAD = array<vec2f, 6>(vec2f(0.0, -1.0), vec2f(1.0, -1.0), vec2f(1.0, 1.0), vec2f(0.0, -1.0), vec2f(1.0, 1.0), vec2f(0.0, 1.0));
@vertex
fn vs_line(@builtin(vertex_index) i: u32, @builtin(instance_index) n: u32) -> V {
	let a = list[n * 2u];
	let b = list[n * 2u + 1u];
	let ends = array<u32, 2>(a & ~BORDER, b);
	let border = (a & BORDER) != 0u;
	let p = place(ends[0]);
	let q = place(ends[1]);
	var d = q - p;
	let l = length(d);
	d = select(vec2f(1.0, 0.0), d / max(l, 1e-6), l > 1e-6);
	let k = QUAD[i];
	let w = u.line * select(1.0, 1.45, border) * 0.5;
	let r = w + u.halo + 0.75;
	var o: V;
	let along = mix(-r, l + r, k.x);
	o.p = clip(p + d * along + vec2f(-d.y, d.x) * k.y * r);
	let both = flags[ends[0]] & flags[ends[1]] & 1u;
	let me = flags[ends[u32(k.x)]] & 1u;
	let on = (u.mode & 1u) != 0u && select(me, both, (u.mode & 4u) != 0u) != 0u;
	let rest = pm(select(vec3f(0.62), vec3f(0.92), border), u.dim * select(0.85, 1.0, border));
	o.color = select(rest, pm(SELECT * 1.04, 1.0), on);
	o.at = vec2f(0.0, k.y * r);
	o.half = vec2f(w, 0.0);
	return o;
}
@fragment
fn fs_line(v: V) -> @location(0) vec4f {
	let d = abs(v.at.y);
	let inner = clamp(v.half.x + 0.5 - d, 0.0, 1.0);
	let outer = clamp(v.half.x + u.halo + 0.5 - d, 0.0, 1.0) * 0.55 * u.dim;
	let c = v.color * inner;
	return c + vec4f(0.0, 0.0, 0.0, outer) * (1.0 - c.a);
}

@vertex
fn vs_dot(@builtin(vertex_index) i: u32, @builtin(instance_index) n: u32) -> V {
	let c = list[n];
	let f = flags[c];
	let r = u.dot * select(1.0, 1.25, (f & 2u) != 0u);
	let k = QUAD[i] * vec2f(2.0, 1.0) - vec2f(1.0, 0.0);
	var o: V;
	o.p = clip(place(c) + k * (r + 1.0));
	var color = vec3f(0.07);
	if (f & 1u) != 0u { color = SELECT * 1.04; }
	if (f & 2u) != 0u { color = select(vec3f(0.85, 0.1, 0.12), vec3f(1.0, 0.35, 0.5), (f & 1u) != 0u); }
	o.color = vec4f(color, 1.0);
	o.at = k * (r + 1.0);
	o.half = vec2f(r, 0.0);
	return o;
}
@fragment
fn fs_dot(v: V) -> @location(0) vec4f {
	let d = max(abs(v.at.x), abs(v.at.y));
	let inside = clamp(v.half.x - d, 0.0, 1.0);
	let a = clamp(v.half.x + 1.0 - d, 0.0, 1.0);
	// a fine light rim, so that dark points are seen on dark ground
	return vec4f(mix(vec3f(0.72), v.color.rgb, inside) * a, a);
}
