// One pixel of a picture graph: the same view of a place that surfaces have.
struct Sh {
	P: vec3f,    // pixels from the top left corner of the canvas
	N: vec3f,
	Ng: vec3f,
	I: vec3f,
	Po: vec3f,   // from the middle of the camera's frame, 1 at its left and right edge, y up
	uv: vec2f,   // 0 to 1 in the camera's frame, y up
	bary: vec2f,
	inst: u32,
	mesh: u32,
	tri: u32,
	back: bool,
	t: f32,
	kind: u32,
	o2w: mat3x3f,
	size: f32,
}
fn sh_at(p: vec2f) -> Sh {
	var s: Sh; s.P = vec3f(p, 0.); let q = (p - vec2f(mats[2], mats[3])) / vec2f(mats[4], mats[5]); s.uv = vec2f(q.x, 1. - q.y);
	s.Po = vec3f(q.x * 2. - 1., (1. - 2. * q.y) / mats[10], 0.); s.N = vec3f(0., 0., 1.); s.Ng = s.N; s.I = -s.N; s.kind = 1u; s.size = 1.; s.o2w = mat3x3f(1., 0., 0., 0., 1., 0., 0., 0., 1.); return s;
}
fn sh_move(s: ptr<function, Sh>, d: vec3f) -> Sh { var r = *s; r.Po += d; return r; }
fn bump_step(s: ptr<function, Sh>) -> f32 { return 2. / mats[4]; }
fn any_tangent(n: vec3f) -> vec3f { return vec3f(1., 0., 0.); }
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
	if (any(id.xy >= textureDimensions(dst))) { return; }
	var s = sh_at(vec2f(id.xy) + .5);
	textureStore(dst, id.xy, px_0(&s, 16u));
}
