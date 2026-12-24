// Vertices moved by a weighted mean of matrices, then the normals of the surface: the same sums as r3d_geom::skin and
// r3d_geom::normals, so that a mesh looks the same whoever worked it out.
struct P {
	verts: u32, faces: u32, joins: u32, corners: u32,
	// where things go in the memory of the scene
	pos: u32, nrm: u32, idx: u32,
	// normals per vertex, not per triangle corner
	soft: u32,
	// where things are in the part that stays
	pairs: u32, rest: u32, face: u32, vert: u32, start: u32, list: u32, owner: u32, joint: u32,
}
@group(0) @binding(0) var<uniform> p: P;
@group(0) @binding(1) var<storage, read> d: array<u32>;
@group(0) @binding(2) var<storage, read> m: array<mat4x4f>;
@group(0) @binding(3) var<storage, read_write> o: array<u32>;
@group(0) @binding(4) var<storage, read_write> s: array<u32>;

const ROW = 65535u * 64u;
fn moved(v: u32) -> vec3f {
	let a = p.pos + v * 3u;
	return bitcast<vec3f>(vec3u(o[a], o[a + 1u], o[a + 2u]));
}
@compute @workgroup_size(64) fn place(@builtin(global_invocation_id) id: vec3u) {
	let v = id.x + id.y * ROW;
	if (v >= p.verts) { return; }
	let r = p.rest + v * 3u;
	var q = bitcast<vec3f>(vec3u(d[r], d[r + 1u], d[r + 2u]));
	let first = d[v];
	let end = d[v + 1u];
	if (first < end) {
		var a = mat4x4f();
		for (var i = first; i < end; i++) {
			a += m[d[p.pairs + i * 2u]] * bitcast<f32>(d[p.pairs + i * 2u + 1u]);
		}
		q = (a * vec4f(q, 1.)).xyz;
	}
	let w = bitcast<vec3u>(q);
	let to = p.pos + v * 3u;
	o[to] = w.x;
	o[to + 1u] = w.y;
	o[to + 2u] = w.z;
}
@compute @workgroup_size(64) fn face(@builtin(global_invocation_id) id: vec3u) {
	let f = id.x + id.y * ROW;
	if (f >= p.faces) { return; }
	let first = d[p.face + f];
	let end = d[p.face + f + 1u];
	let c = moved(d[p.vert + first]);
	var n = vec3f();
	var a = vec3f();
	for (var i = first + 1u; i < end; i++) {
		let b = moved(d[p.vert + i]) - c;
		n += cross(a, b);
		a = b;
	}
	let l = dot(n, n);
	n = select(vec3f(), n * inverseSqrt(l), l > 0.);
	let w = bitcast<vec3u>(n);
	s[f * 3u] = w.x;
	s[f * 3u + 1u] = w.y;
	s[f * 3u + 2u] = w.z;
}
// The built-in one may be rough. Minimax polynomial of DirectXMath (MIT), right to six digits.
fn angle(a: vec3f, b: vec3f) -> f32 {
	let l = dot(a, a) * dot(b, b);
	if (!(l > 0.)) { return 0.; }
	let v = dot(a, b) * inverseSqrt(l);
	let x = min(abs(v), 1.);
	let r = sqrt(1. - x) * ((((((-0.0012624911 * x + 0.00667009) * x - 0.017088126) * x + 0.03089188) * x - 0.050174303) * x + 0.08897899) * x - 0.2145988) * x + sqrt(1. - x) * 1.5707963;
	return select(3.1415927 - r, r, v >= 0.);
}
fn oct(n: vec3f) -> u32 {
	var q = n.xy / (abs(n.x) + abs(n.y) + abs(n.z));
	if (n.z < 0.) { q = (1. - abs(q.yx)) * select(vec2f(-1.), vec2f(1.), q >= vec2f()); }
	let k = vec2u(vec2i(round(clamp(q, vec2f(-1.), vec2f(1.)) * 32767.))) & vec2u(0xffffu);
	return k.x | k.y << 16u;
}
@compute @workgroup_size(64) fn join(@builtin(global_invocation_id) id: vec3u) {
	let j = id.x + id.y * ROW;
	if (j >= p.joins) { return; }
	let c = moved(d[p.owner + j]);
	var n = vec3f();
	for (var i = d[p.start + j]; i < d[p.start + j + 1u]; i++) {
		let l = p.list + i * 3u;
		let f = d[l] * 3u;
		n += bitcast<vec3f>(vec3u(s[f], s[f + 1u], s[f + 2u])) * angle(moved(d[l + 1u]) - c, moved(d[l + 2u]) - c);
	}
	let l = dot(n, n);
	let w = oct(select(vec3f(0., 0., 1.), n * inverseSqrt(l), l > 0.));
	if (p.soft != 0u) { o[p.nrm + j] = w; } else { s[p.faces * 3u + j] = w; }
}
@compute @workgroup_size(64) fn corner(@builtin(global_invocation_id) id: vec3u) {
	let c = id.x + id.y * ROW;
	if (c >= p.corners) { return; }
	var j: u32;
	if (p.joint != 0u) { j = d[p.joint + c]; } else { j = o[p.idx + c]; }
	o[p.nrm + c] = s[p.faces * 3u + j];
}
