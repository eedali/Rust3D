// What every kernel of the compositor has: numbers, brightness, looking at pictures.
fn mp(i: u32) -> f32 { return mats[i]; }
fn mp3(i: u32) -> vec3f { return vec3f(mats[i], mats[i + 1u], mats[i + 2u]); }
fn mp4(i: u32) -> vec4f { return vec4f(mats[i], mats[i + 1u], mats[i + 2u], mats[i + 3u]); }
fn lum(v: vec3f) -> f32 { return dot(v, vec3f(.2126, .7152, .0722)); }
fn safe_div(a: f32, b: f32) -> f32 { return select(0., a / b, b != 0.); }
fn safe_pow(a: f32, b: f32) -> f32 { return select(select(0., pow(-a, b) * select(-1., 1., fract(b * .5) < .25), a < 0. && b == floor(b)), pow(a, b), a > 0.); }
fn euler3(e: vec3f) -> mat3x3f {
	let s = sin(e); let c = cos(e);
	return mat3x3f(vec3f(c.y * c.z, c.y * s.z, -s.y), vec3f(s.x * s.y * c.z - c.x * s.z, s.x * s.y * s.z + c.x * c.z, s.x * c.y), vec3f(c.x * s.y * c.z + s.x * s.z, c.x * s.y * s.z - s.x * c.z, c.x * c.y));
}
const PI = 3.14159265359;
// Pixel positions count from the top left corner, the middle of the first pixel is .5. A picture of one pixel is the same everywhere.
fn tap(t: texture_2d<f32>, p: vec2f) -> vec4f { return textureSampleLevel(t, smp, p / vec2f(textureDimensions(t)), 0.); }
fn dot1(t: texture_2d<f32>, p: vec2i) -> vec4f { return textureLoad(t, clamp(p, vec2i(0), vec2i(textureDimensions(t)) - 1), 0); }
fn dot0(t: texture_2d<f32>, p: vec2i) -> vec4f { let n = vec2i(textureDimensions(t)); if (all(n == vec2i(1))) { return textureLoad(t, vec2i(0), 0); } return select(vec4f(0.), textureLoad(t, clamp(p, vec2i(0), n - 1), 0), all(p >= vec2i(0)) && all(p < n)); }
