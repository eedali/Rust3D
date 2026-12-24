// Rays without ray tracing hardware: soft.rs lays the trees out.
@group(2) @binding(0) var<storage, read> moments: array<u32>;	// the tree of every sample
fn heap3(i: u32) -> vec3f { return vec3f(bitcast<f32>(heap[i]), bitcast<f32>(heap[i + 1u]), bitcast<f32>(heap[i + 2u])); }
fn heap43(i: u32) -> mat4x3f { return mat4x3f(heap3(i), heap3(i + 3u), heap3(i + 6u), heap3(i + 9u)); }
var<private> w_high: array<u32, 56>;
var<private> w_deep: array<u32, 56>;
var<private> w_lim: f32;		// nothing beyond this counts
var<private> w_aim: u32;		// 0 the nearest, 1 any, 2 all of them, to choose by `weigh`
var<private> w_uv: vec2f;
var<private> w_tri: u32;
var<private> w_part: u32;
var<private> w_rec: u32;
var<private> w_got: bool;
// Where a ray enters the two boxes of a node.
fn two_boxes(n: u32, o: vec3f, inv: vec3f, near: f32) -> vec2f {
	let a0 = (heap3(n) - o) * inv; let b0 = (heap3(n + 3u) - o) * inv; let a1 = (heap3(n + 6u) - o) * inv; let b1 = (heap3(n + 9u) - o) * inv;
	let l0 = min(a0, b0); let h0 = max(a0, b0); let l1 = min(a1, b1); let h1 = max(a1, b1);
	let e = vec2f(max(max(l0.x, l0.y), max(l0.z, near)), max(max(l1.x, l1.y), max(l1.z, near)));
	let x = vec2f(min(min(h0.x, h0.y), min(h0.z, w_lim)), min(min(h1.x, h1.y), min(h1.z, w_lim)));
	return select(vec2f(1e38), e, e <= x * 1.0000005);
}
fn over(d: vec3f) -> vec3f { return 1. / select(d, vec3f(1e-20), abs(d) < vec3f(1e-20)); }
// The triangles of one group, in its own space. True: seen enough.
fn walk_group(root: u32, o: vec3f, d: vec3f, near: f32, rec: u32) -> bool {
	let inv = over(d); let things = root + heap[root]; var sp = 0u; var at = heap[root + 1u];
	for (var turns = 0u; turns < 100000u; turns++) {
		if ((at & 0x80000000u) != 0u) {
			let end = (at & 0x7ffffffu) + ((at >> 27u) & 15u) + 1u;
			for (var k = at & 0x7ffffffu; k < end; k++) {
				let i = things + k * 12u; let e1 = heap3(i + 3u); let e2 = heap3(i + 6u);
				let p = cross(d, e2); let det = dot(e1, p); if (det == 0.) { continue; }
				let r = 1. / det; let s = o - heap3(i); let u = dot(s, p) * r; if (u < -2e-7 || u > 1.0000002) { continue; }
				let q = cross(s, e1); let v = dot(d, q) * r; if (v < -2e-7 || u + v > 1.0000002) { continue; }
				let t = dot(e2, q) * r; if (!(t >= near && t < w_lim)) { continue; }
#if GLASS
				if (w_aim == 2u) { weigh(rec, heap[i + 9u], heap[i + 10u], vec2f(u, v), t); continue; }
#endif
				w_lim = t; w_got = true; w_uv = vec2f(u, v); w_part = heap[i + 9u]; w_tri = heap[i + 10u]; w_rec = rec;
				if (w_aim == 1u) { return true; }
			}
		} else {
			let n = root + 2u + at * 16u; let e = two_boxes(n, o, inv, near); let a = heap[n + 12u]; let b = heap[n + 13u];
			if (e.x < 1e38 && e.y < 1e38) { let turn = e.y < e.x; if (sp < 56u) { w_deep[sp] = select(b, a, turn); sp++; } at = select(a, b, turn); continue; }
			if (e.x < 1e38) { at = a; continue; }
			if (e.y < 1e38) { at = b; continue; }
		}
		if (sp == 0u) { break; }
		sp--; at = w_deep[sp];
	}
	return false;
}
fn walk_all(o: vec3f, d: vec3f, near: f32, far: f32, mask: u32) {
	w_lim = far; w_got = false; let inv = over(d);
	let root = moments[cams[cur].index]; let things = root + heap[root]; var sp = 0u; var at = heap[root + 1u];
	for (var turns = 0u; turns < 100000u; turns++) {
		if ((at & 0x80000000u) != 0u) {
			let rec = things + (at & 0x7ffffffu) * 28u;
			if ((heap[rec + 26u] & mask) != 0u) { let m = heap43(rec); if (walk_group(heap[rec + 24u], m * vec4f(o, 1.), m * vec4f(d, 0.), near, rec)) { return; } }
		} else {
			let n = root + 2u + at * 16u; let e = two_boxes(n, o, inv, near); let a = heap[n + 12u]; let b = heap[n + 13u];
			if (e.x < 1e38 && e.y < 1e38) { let turn = e.y < e.x; if (sp < 56u) { w_high[sp] = select(b, a, turn); sp++; } at = select(a, b, turn); continue; }
			if (e.x < 1e38) { at = a; continue; }
			if (e.y < 1e38) { at = b; continue; }
		}
		if (sp == 0u) { break; }
		sp--; at = w_high[sp];
	}
}
fn trace(o: vec3f, d: vec3f, near: f32, far: f32, mask: u32) -> Hit {
	var h: Hit; h.t = -1.; w_aim = 0u; walk_all(o, d, near, far, mask);
	if (!w_got) { return h; }
	h.t = w_lim; h.tri = w_tri; h.inst = heap[w_rec + 25u] + w_part; h.b = w_uv; h.m = heap43(w_rec + 12u);
	return h;
}
fn blocked(o: vec3f, d: vec3f, near: f32, far: f32) -> bool { w_aim = 1u; walk_all(o, d, near, far, KIND_SHADOW); return w_got; }
#if GLASS
var<private> tie_h: Hit;
var<private> tie_t: f32;
var<private> tie_n: u32;
var<private> tie_r: u32;
var<private> tie_o: vec3f;
var<private> tie_d: vec3f;
fn weigh(rec: u32, part: u32, tri: u32, b: vec2f, near: f32) {
	let me = heap[rec + 25u] + part; let mesh = insts[me].mesh; let out = heap43(rec + 12u); let m = out * m4(insts[me].local);
	let io = heap[mesh] + tri * 3u; let po = heap[mesh + 1u] + cams[cur].slice * heap[mesh + 8u]; let o = tie_o; let d = tie_d;
	let a = m * vec4f(pos_at(po, heap[io]), 1.); let e1 = m * vec4f(pos_at(po, heap[io + 1u]), 1.) - a; let e2 = m * vec4f(pos_at(po, heap[io + 2u]), 1.) - a;
	let t = dot(e2, cross(o - a, e1)) * (1. / dot(e1, cross(d, e2)));
	if (t > tie_t) { return; }
	if (t == tie_t) { tie_n++; tie_r = mixh(tie_r + 0x9e3779b9u); if ((tie_r >> 4u) % tie_n != 0u) { return; } } else { tie_n = 1u; tie_t = t; }
	tie_h.t = near; tie_h.tri = tri; tie_h.inst = me; tie_h.b = b; tie_h.m = out;
}
fn tied(h: Hit, o: vec3f, d: vec3f, near: f32, mask: u32) -> Hit {
	let w = 1e-6 * (1. + max3(abs(o + d * h.t)) + h.t);
	tie_h = h; tie_t = FAR; tie_n = 1u; tie_r = mixh(r_seed ^ mixh(r_index * 31u + r_dim)); tie_o = o; tie_d = d;
	w_aim = 2u; walk_all(o, d, max(h.t - w, near), h.t + w, mask);
	return tie_h;
}
#endif
