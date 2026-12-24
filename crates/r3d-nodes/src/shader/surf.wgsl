// What a shader graph sees (Sh) and what it returns (Surf). Shared by the path tracer and the viewport.
struct Sh {
	P: vec3f,    // world position
	N: vec3f,    // smooth normal, on the side of the viewer
	Ng: vec3f,   // face normal, on the side of the viewer
	I: vec3f,    // direction the ray travels
	Po: vec3f,   // object position
	uv: vec2f,
	bary: vec2f,
	inst: u32,   // instance record
	mesh: u32,   // mesh header in the heap
	tri: u32,
	back: bool,  // seen from behind
	t: f32,      // length of the ray
	kind: u32,   // KIND_*: what sort of ray arrived here
	o2w: mat3x3f, // turns object directions into the world
	size: f32,    // object units per world unit
}
const KIND_CAMERA = 1u;
const KIND_DIFFUSE = 2u;
const KIND_GLOSSY = 4u;
const KIND_TRANSMISSION = 8u;
const KIND_SHADOW = 16u;
const KIND_VOLUME = 32u;

struct Surf {
	N: vec3f,
	T: vec3f,          // direction of the grain; roughness r.x along it, r.y across
	base: vec3f,       // diffuse colour, or colour of the metal face on
	tint: vec3f,       // metal: colour at the edge; dielectric: tint of the reflection
	r: vec2f,
	metallic: f32,
	spec: f32,         // reflectance of the dielectric face on
	ior: f32,
	trans: f32,        // share of light that goes through instead of being scattered
	entry: f32,        // strength of the reflection on the way into glass (1 = physical, less = coated)
	absorb: vec3f,     // absorption inside, per unit of length
	coat: f32,
	coat_r: f32,
	coat_spec: f32,
	coat_tint: vec3f,
	coat_N: vec3f,
	sheen: f32,
	sheen_r: f32,
	sheen_tint: vec3f,
	sss: f32,
	sss_r: vec3f,      // mean free path per channel
	emit: vec3f,
	alpha: f32,        // share of the surface that is there at all
	thru: vec3f,       // light let straight through by the rest
	occ: f32,
	fill: f32,         // give back light lost between the facets of rough surfaces
#if EXTRA
	lobe: u32,         // 0 = the layers above; else one surface of its own kind (see lobes.wgsl)
	ex: vec4f,         // its settings
#endif
#if ROUGH
	diff_r: f32,       // roughness of the diffuse part
#endif
#if SSS_G
	sss_g: f32,        // forward scattering under the skin
#endif
#if SSS
	sss_ior: f32,      // bends light on its way under the skin; 0 = by the strength of the reflection
#endif
#if CLOTH
	cloth: u32,        // sheen: 0 Charlie, 1 upright fibres, 2 velvet
#endif
#if FRESNEL
	exact: u32,        // 2 reflects as Fresnel has it: glass-like layers by their index, metals with `tint` just before the edge; 1 only the light between the facets is exact
#endif
#if GLASS_PLUS
	film: vec2f,       // thin film on glass: nanometres, index of refraction
	facets: u32,       // glass: 1 the facets are Beckmann's, 2 light goes on between them, 4 the reflection has the colour too
#endif
}
fn surf_new(N: vec3f) -> Surf {
	var s: Surf;
	s.N = N; s.T = vec3f(0.); s.base = vec3f(0.); s.tint = vec3f(1.); s.r = vec2f(.5); s.metallic = 0.; s.spec = 0.; s.ior = 1.45;
	s.trans = 0.; s.entry = 1.; s.absorb = vec3f(0.); s.coat = 0.; s.coat_r = .03; s.coat_spec = .04; s.coat_tint = vec3f(1.); s.coat_N = N;
	s.sheen = 0.; s.sheen_r = .5; s.sheen_tint = vec3f(1.); s.sss = 0.; s.sss_r = vec3f(0.); s.emit = vec3f(0.); s.alpha = 1.; s.thru = vec3f(1.); s.occ = 1.; s.fill = 0.;
	return s;
}
// One material that looks like a blend of two: used where noise is not an option (viewport).
fn surf_mix(a: Surf, b: Surf, f: f32) -> Surf {
	if (f <= 0.) { return a; }
	if (f >= 1.) { return b; }
	var s: Surf;
	s.N = normalize(mix(a.N, b.N, f)); s.T = mix(a.T, b.T, f); s.base = mix(a.base, b.base, f); s.tint = mix(a.tint, b.tint, f); s.r = mix(a.r, b.r, f);
	s.metallic = mix(a.metallic, b.metallic, f); s.spec = mix(a.spec, b.spec, f); s.ior = mix(a.ior, b.ior, f); s.trans = mix(a.trans, b.trans, f);
	s.entry = mix(a.entry, b.entry, f); s.absorb = mix(a.absorb, b.absorb, f); s.coat = mix(a.coat, b.coat, f); s.coat_r = mix(a.coat_r, b.coat_r, f);
	s.coat_spec = mix(a.coat_spec, b.coat_spec, f); s.coat_tint = mix(a.coat_tint, b.coat_tint, f); s.coat_N = normalize(mix(a.coat_N, b.coat_N, f));
	s.sheen = mix(a.sheen, b.sheen, f); s.sheen_r = mix(a.sheen_r, b.sheen_r, f); s.sheen_tint = mix(a.sheen_tint, b.sheen_tint, f);
	s.sss = mix(a.sss, b.sss, f); s.sss_r = mix(a.sss_r, b.sss_r, f); s.emit = mix(a.emit, b.emit, f); s.alpha = mix(a.alpha, b.alpha, f);
	s.thru = mix(a.thru, b.thru, f); s.occ = mix(a.occ, b.occ, f); s.fill = mix(a.fill, b.fill, f);
#if EXTRA
	s.lobe = select(a.lobe, b.lobe, f >= .5); s.ex = select(a.ex, b.ex, f >= .5);
#endif
#if ROUGH
	s.diff_r = mix(a.diff_r, b.diff_r, f);
#endif
#if SSS_G
	s.sss_g = mix(a.sss_g, b.sss_g, f);
#endif
#if SSS
	s.sss_ior = mix(a.sss_ior, b.sss_ior, f);
#endif
#if CLOTH
	s.cloth = select(a.cloth, b.cloth, f >= .5);
#endif
#if FRESNEL
	s.exact = select(a.exact, b.exact, f >= .5);
#endif
#if GLASS_PLUS
	s.film = select(a.film, b.film, f >= .5); s.facets = select(a.facets, b.facets, f >= .5);
#endif
	return s;
}
