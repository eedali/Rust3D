// The light of the world's nodes from all directions, as a picture: tells the light sampler where it is bright.
@group(2) @binding(0) var<storage, read_write> out: array<vec4f>;
#if PATH
fn path_count(k: u32) -> f32 { return 0.; }
#endif
fn rnd1() -> f32 { return .5; }
fn world_at(d: vec3f, kind: u32) -> vec3f {
//WORLD
}
@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3u) {
	if (any(id.xy >= g.size)) { return; }
	// small suns of large pictures are between the middles of the cells
	var sum = vec3f(0.);
	for (var k = 0u; k < FINE * FINE; k++) {
		let q = (vec2f(id.xy) + (vec2f(vec2u(k % FINE, k / FINE)) + .5) / f32(FINE)) / vec2f(g.size); let ph = (.5 - q.x) * 2. * PI; let th = q.y * PI;
		sum += world_at(vec3f(cos(ph) * sin(th), sin(ph) * sin(th), cos(th)), KIND_DIFFUSE);
	}
	out[id.y * g.size.x + id.x] = vec4f(sum / f32(FINE * FINE), 1.);
}
