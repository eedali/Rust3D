#if FACETS || GLASS_PLUS
// Facets after Beckmann, with the shadows of Smith (Walter et al. 2007) and the ones that are seen picked as they are seen (Heitz
// and d'Eon 2014): the slope towards the eye is looked up in its running sum, the other one is a plain bell.
fn erfc_up(x: f32) -> f32 { let t = 1. / (1. + .3275911 * x); return t * (.254829592 + t * (-.284496736 + t * (1.421413741 + t * (-1.453152027 + t * 1.061405429)))); } // erfc(x) exp(x²) for x >= 0 (Abramowitz and Stegun 7.1.26)
fn beck_lambda(w: vec3f, a: vec2f) -> f32 { let x = abs(w.z) / max(length(w.xy * a), 1e-9); if (x > 4.) { return 0.; } return max(.5 * exp(-x * x) * (.56418958 / max(x, 1e-6) - erfc_up(x)), 0.); }
fn beck_d(m: vec3f, a: vec2f) -> f32 { let z = m.z * m.z; let k = m.xy / a; return exp(-dot(k, k) / z) / max(PI * a.x * a.y * z * z, 1e-20); }
fn beck_pick(u: vec2f, v: f32, w: vec3f, a: vec2f) -> vec3f {
	let q = normalize(vec3f(w.xy * a, max(w.z, 1e-5))); let s = max(length(q.xy), 1e-9); let e = select(vec2f(1., 0.), q.xy / s, s > 1e-8); var lo = -4.; var hi = min(q.z / s, 4.);
	let all = v * q.z * (1. + beck_lambda(vec3f(s, 0., q.z), vec2f(1.)));
	for (var i = 0; i < 22; i++) {
		let x = (lo + hi) * .5; let g = exp(-x * x); let t = erfc_up(abs(x)) * g; let up = select(.5 * t, 1. - .5 * t, x > 0.);
		if (q.z * up + s * g * .28209479 < all) { lo = x; } else { hi = x; }
	}
	let x = (lo + hi) * .5; let y = sqrt(-log(max(1. - u.x, 1e-9))) * cos(2. * PI * u.y); let k = (e * x + vec2f(-e.y, e.x) * y) * a; return normalize(vec3f(-k, 1.));
}
fn facet(beck: bool, w: vec3f, a: vec2f) -> vec3f { let u = rnd(); if (beck) { return beck_pick(u, rnd1(), w, a); } return vndf(u, w, a); }
fn facet_lambda(beck: bool, w: vec3f, a: vec2f) -> f32 { if (beck) { return beck_lambda(w, a); } return lambda(w, a); }
#endif
#if FACETS
// The brushed surfaces of Ashikhmin and Shirley (2000): density of the facet `h`, over the solid angle of `h`.
fn ashikhmin_d(h: vec3f, n: vec2f) -> f32 {
	let q = dot(h.xy, h.xy); let L = select(log(max(1. - q, 1e-12)), -q * (1. + .5 * q), q < 1e-3) * .5; return sqrt((n.x + 1.) * (n.y + 1.)) / (2. * PI) * exp(L * dot(n, h.xy * h.xy) / max(q, 1e-12));
}
#endif
#if GLASS_PLUS
// Glass with a thin film, with Beckmann's facets, with light that goes on between them, or whose reflection has its colour too.
fn glass_plus(sh: ptr<function, Sh>, s: Surf, e: f32) -> bool {
	let enter = !(*sh).back; let m = (*sh).Ng; var n = s.N; if (dot(n, p.d) >= -1e-3) { n = m; }
	let X = any_tangent(n); let Y = cross(n, X); let w = vec3f(-dot(p.d, X), -dot(p.d, Y), -dot(p.d, n)); let a = max(alpha_of(s.r), vec2f(select(0., g.regular, p.soft > 0u)));
	let rough = s.r.x > 0.; let beck = (s.facets & 1u) != 0u; let many = rough && (s.facets & 2u) != 0u; let shine = select(vec3f(1.), s.base, (s.facets & 4u) != 0u); let lo = facet_lambda(beck, w, a);
	first_hit(s.base * exp(-s.absorb * (1.39 / max((s.absorb.x + s.absorb.y + s.absorb.z) / 3., 1e-9))), n);
	let eta = select(s.ior, 1. / s.ior, enter); var W = vec3f(1.); var go = false; var nd = p.d; var done = false;
	for (var i = 0u; i < select(1u, 16u, many) && !done; i++) {
		var h = n; if (rough) { let k = facet(beck, w, a); h = X * k.x + Y * k.y + n * k.z; }
		let c = -dot(p.d, h); let k = 1. - eta * eta * (1. - c * c); var F = vec3f(1.);
		if (k > 0.) {
			// (from inside, the reference makes the way through the film shorter by the index of the glass: so do we, or the colours differ)
			if (s.film.x > 0.) { F = film_glass(c, s.film.x * select(1. / s.ior, 1., enter), select(s.ior, 1., enter), s.film.y, select(1., s.ior, enter)); }
			else { let ct = sqrt(k); let rs = (eta * c - ct) / (eta * c + ct); let rp = (c - eta * ct) / (c + eta * ct); F = vec3f(.5 * (rs * rs + rp * rp)); if (enter) { F *= s.entry; } }
		}
		let q = (F.x + F.y + F.z) / 3.; go = k > 0. && rnd1() >= q;
		if (go) { nd = normalize(eta * p.d + (eta * c - sqrt(k)) * h); W *= s.base * ((1. - F) / max(1. - q, 1e-6)); } else { nd = normalize(reflect(p.d, h)); W *= shine * (F / max(q, 1e-6)); }
		if (!rough) { done = true; break; }
		// the way out may be blocked by other facets: then the light tries again, or is lost
		let l = vec3f(dot(nd, X), dot(nd, Y), dot(nd, n)); let free = (l.z > 0.) != go; var open = 0.; if (free) { open = (1. + lo) / (1. + lo + facet_lambda(beck, l, a)); }
		if (many) { done = free && rnd1() < open; } else { W *= open; done = free; }
	}
	if (!done) { return false; }
#if SPLIT
	if (go) { tint(2u, s.base); turn_off(2u); } else { tint(1u, shine); turn_off(1u); }
#endif
	p.T *= W; p.inside = select(!enter, enter, go); if (p.inside) { p.sigma = s.absorb; }
	p.o = (*sh).P + select(m, -m, go) * e; p.d = nd; p.near = g.eps * .05; p.pdf = -1.; p.kind = select(KIND_GLOSSY, KIND_TRANSMISSION, go); p.depth++; p.trans++;
	return on() && (p.trans < g.trans || !enough());
}
#endif
#if PORTAL
// The path goes on from another place as if it had come from there. Lights are met with full weight, as nobody could ask for them.
var<private> portals: u32;
#if EXTRA
fn portal(s: Surf) -> bool {
#if VOLUMES
	gate.on = false;
#endif
	p.T *= s.base; p.o = s.T + s.ex.xyz * offset(s.T); p.d = s.ex.xyz; p.near = g.eps * .05; p.pdf = -1.; p.through++; portals++;
	return max3(p.T) > 1e-5 && p.through < THROUGH;
}
#else
fn portal(s: Surf) -> bool { return false; }
#endif
#endif
#if RAYCAST
// What a ray from a shader meets: `s` = the place, `t` in lengths of `D`. The surface it starts on does not count.
struct Cast { hit: bool, t: f32, s: Sh }
fn shader_ray(s: ptr<function, Sh>, P: vec3f, D: vec3f, len: f32, only_local: bool) -> Cast {
	var r: Cast; r.t = max(len, 0.); let k = length(D); if (k <= 0. || len <= 0.) { return r; }
	let d = D / k; let far = min(len * k, FAR); let e = offset(P); let here = distance(P, (*s).P) < e * 2.; var at = 0.;
	for (var i = 0; i < 64; i++) {
		let h = trace(P + d * at, d, g.eps * .05, far - at, 255u); if (h.t < 0.) { break; }
		let own = here && h.inst == (*s).inst && h.tri == (*s).tri;
		if (!own && (!only_local || h.inst == (*s).inst)) { r.hit = true; r.t = (at + h.t) / k; r.s = surface_at(h, d, KIND_SHADOW); return r; }
		at += h.t + e; if (at >= far) { break; }
	}
	return r;
}
#endif
#if EXTRA
// Surfaces of their own kind (Surf.lobe, numbers in r3d-nodes surface.rs): each takes over the bounce from the layers.
#if NEE
fn light_on(f: vec3f, pdf: f32, r: Shine, o: vec3f, how: u32) { // f = light sent to the eye, cosine included
	var c = r.L * f / abs(r.pdf); if (r.pdf > 0.) { c *= mis(r.pdf, pdf); }
	if (max3(c) <= 0.) { return; }
	if (r.shadow) { c *= clear_path(o, r.d, r.dist); }
	lit(p.T * min(c, vec3f(select(g.clamp_i, g.clamp_d, p.depth == 0u))), how);
}
#endif
fn toon(c: f32, size: f32, soft: f32) -> f32 { // even inside a cone, fading over the soft rim; integrates to at most 1
	let a = acos(clamp(c, -1., 1.)); let full = clamp(size, 0., 1.) * PI * .5; let w = clamp(soft, 0., 1.) * PI * .5; let end = min(full + w, PI * .5);
	if (a >= end) { return 0.; }
	return select(1. - (a - full) / max(w, 1e-6), 1., a <= full) / (2. * PI * max(1. - cos(end), 1e-6));
}
#if HAIR
// A strand is a thin tube of triangles: what goes through leaves on its far side.
fn strand_exit(s: ptr<function, Sh>, d: vec3f, e: f32) -> vec3f {
	if (dot(d, (*s).Ng) >= 0.) { return (*s).P + (*s).Ng * e; }
	let o = (*s).P - (*s).Ng * e; let h = trace(o, d, g.eps * .05, FAR, KIND_SHADOW);
	if (h.t < 0. || h.inst != (*s).inst) { return o; }
	let q = o + d * h.t; return q + d * offset(q);
}
#endif
#if FACETS
fn edge(s: Surf, c: f32) -> vec3f { return s.base + (s.tint - s.base) * pow5(1. - clamp(c, 0., 1.)); } // colour of a metal towards its rim
#endif
fn extra_bounce(sh: ptr<function, Sh>, s: Surf, e: f32) -> bool {
	if (s.lobe == 6u) { return false; } // holdout: nothing, not even an alpha
	var N = s.N; if (dot(N, p.d) > -.02) { N = normalize(N - p.d * (dot(N, p.d) + .03)); }
	let Ng = (*sh).Ng; let P = (*sh).P; let X = any_tangent(N); let Y = cross(N, X); var kind = KIND_DIFFUSE; var nd: vec3f; var o = P + Ng * e;
	first_hit(s.base, N);
	switch (s.lobe) {
		case 1u: { // translucent: Lambert on the other side
			o = P - Ng * e;
#if NEE
			let k = rnd1(); let r = shine(P, rnd(), k); let c = -dot(r.d, N);
			if (c > 0. && dot(r.d, Ng) < 0.) { light_on(s.base * (c / PI * r.diffuse), c / PI, r, o, 0u); }
#endif
			let l = cosine(rnd()); nd = X * l.x + Y * l.y - N * l.z; if (dot(nd, Ng) >= 0.) { return false; }
			p.T *= s.base; p.pdf = l.z / PI;
		}
		case 2u: { // refraction alone
			let enter = !(*sh).back; var mn = N; var W = 1.; var ga = vec2f(0.); var wv = vec3f(0.);
			if (s.r.x > 0.) {
				ga = max(alpha_of(s.r), vec2f(select(0., g.regular, p.soft > 0u))); wv = vec3f(-dot(p.d, X), -dot(p.d, Y), -dot(p.d, N));
#if FACETS
				let k = facet(s.ex.x > 0., wv, ga);
#else
				let k = vndf(rnd(), wv, ga);
#endif
				mn = X * k.x + Y * k.y + N * k.z;
			}
			let eta = select(s.ior, 1. / s.ior, enter); let c = -dot(p.d, mn); let k = 1. - eta * eta * (1. - c * c); if (k <= 0.) { return false; }
			nd = normalize(eta * p.d + (eta * c - sqrt(k)) * mn);
			if (s.r.x > 0.) { let l = vec3f(dot(nd, X), dot(nd, Y), dot(nd, N)); if (l.z >= 0.) { return false; }
#if FACETS
				let lo = facet_lambda(s.ex.x > 0., wv, ga); W = (1. + lo) / (1. + lo + facet_lambda(s.ex.x > 0., l, ga));
#else
				let lo = lambda(wv, ga); W = (1. + lo) / (1. + lo + lambda(l, ga));
#endif
			}
			p.T *= s.base * W; p.inside = enter; if (enter) { p.sigma = s.absorb; }
			o = P - Ng * e; p.pdf = -1.; kind = KIND_TRANSMISSION;
		}
		case 3u, 4u: { // toon, round the normal or the mirror direction
			let glossy = s.lobe == 4u; let A = select(N, reflect(p.d, N), glossy); let ax = any_tangent(A); let ay = cross(A, ax);
			let end = min((clamp(s.ex.x, 0., 1.) + clamp(s.ex.y, 0., 1.)) * PI * .5, PI * .5); let pdf = 1. / (2. * PI * max(1. - cos(end), 1e-6));
#if NEE
			let k = rnd1(); let r = shine(P, rnd(), k);
			if (dot(r.d, Ng) > 0. && dot(r.d, N) > 0.) { let f = toon(dot(r.d, A), s.ex.x, s.ex.y); if (f > 0.) { light_on(s.base * (f * select(r.diffuse, r.specular, glossy)), pdf, r, o, u32(glossy)); } }
#endif
			let u = rnd(); let c = 1. - u.x * (1. - cos(end)); let q = sqrt(max(1. - c * c, 0.)); nd = ax * (q * cos(2. * PI * u.y)) + ay * (q * sin(2. * PI * u.y)) + A * c;
			if (dot(nd, Ng) <= 0. || dot(nd, N) <= 0.) { return false; }
			p.T *= s.base * (toon(c, s.ex.x, s.ex.y) / pdf); p.pdf = pdf; if (glossy) { kind = KIND_GLOSSY; }
		}
#if HAIR
		case 5u: {
			let T = frame_x(s.T, N); let hx = T; let hy = normalize(cross(T, any_tangent(T))); let hz = cross(hx, hy); let w = -p.d;
			var b = hair_new(vec3f(dot(w, hx), dot(w, hy), dot(w, hz)), s.ex.x, s.ior, s.absorb, s.r.x, s.r.y, s.ex.y, s.ex.z);
#if NEE
			let k = rnd1(); let r = shine(P, rnd(), k); let f = hair_eval(&b, vec3f(dot(r.d, hx), dot(r.d, hy), dot(r.d, hz)));
			if (max3(f.xyz) > 0. && max3(r.L) > 0.) { light_on(f.xyz * r.specular, f.w, r, strand_exit(sh, r.d, e), 1u); }
#endif
			let l = hair_pick(&b, rnd(), rnd()); let q = hair_eval(&b, l); if (q.w <= 1e-9) { return false; }
			nd = normalize(hx * l.x + hy * l.y + hz * l.z); p.T *= q.xyz / q.w; p.pdf = q.w; o = strand_exit(sh, nd, e);
			kind = select(KIND_GLOSSY, KIND_TRANSMISSION, dot(nd, Ng) < 0.);
		}
#endif
#if FACETS
		case 7u: { // metal with the facets of Beckmann
			let x = frame_x(s.T, N); let y = cross(N, x); let a = max(alpha_of(s.r), vec2f(select(0., g.regular, p.soft > 0u))); let w = vec3f(-dot(p.d, x), -dot(p.d, y), -dot(p.d, N)); let lo = beck_lambda(w, a); kind = KIND_GLOSSY;
#if NEE
			let k = rnd1(); let r = shine(P, rnd(), k); let q = vec3f(dot(r.d, x), dot(r.d, y), dot(r.d, N));
			if (q.z > 0. && dot(r.d, Ng) > 0.) { let h = normalize(w + q); let D = beck_d(h, a) / (4. * w.z); light_on(edge(s, dot(w, h)) * (D / (1. + lo + beck_lambda(q, a)) * r.specular), D / (1. + lo), r, o, 1u); }
#endif
			let m = beck_pick(rnd(), rnd1(), w, a); let l = reflect(-w, m); nd = x * l.x + y * l.y + N * l.z; if (l.z <= 0. || dot(nd, Ng) <= 0.) { return false; }
			p.T *= edge(s, dot(w, m)) * ((1. + lo) / (1. + lo + beck_lambda(l, a))); p.pdf = beck_d(m, a) / (4. * w.z * (1. + lo));
		}
		case 8u: { // brushed metal of Ashikhmin and Shirley
			let x = frame_x(s.T, N); let y = cross(N, x); let a = max(alpha_of(s.r), vec2f(select(0., g.regular, p.soft > 0u))); let n = max(2. / (a * a) - 2., vec2f(0.)); let w = vec3f(-dot(p.d, x), -dot(p.d, y), -dot(p.d, N)); kind = KIND_GLOSSY;
#if NEE
			let k = rnd1(); let r = shine(P, rnd(), k); let q = vec3f(dot(r.d, x), dot(r.d, y), dot(r.d, N));
			if (q.z > 0. && dot(r.d, Ng) > 0.) { let h = normalize(w + q); let D = ashikhmin_d(h, n) / (4. * max(dot(w, h), 1e-6)); light_on(edge(s, dot(w, h)) * (D * q.z / max(w.z, q.z) * r.specular), D, r, o, 1u); }
#endif
			let u = rnd(); let f = 2. * PI * u.x; let c = normalize(vec2f(sqrt(n.y + 1.) * cos(f), sqrt(n.x + 1.) * sin(f))); let L = log(max(1. - u.y, 1e-9)) / (dot(n, c * c) + 1.);
			let h = vec3f(c * sqrt(max(1. - exp(2. * L), 0.)), exp(L)); let v = dot(w, h); let l = reflect(-w, h); nd = x * l.x + y * l.y + N * l.z; if (v <= 0. || l.z <= 0. || dot(nd, Ng) <= 0.) { return false; }
			p.T *= edge(s, v) * (l.z / max(w.z, l.z)); p.pdf = ashikhmin_d(h, n) / (4. * v);
		}
#endif
		default: { return false; }
	}
#if !NEE
	p.pdf = -1.;
#endif
#if SPLIT
	let how = select(select(2u, 1u, kind == KIND_GLOSSY), 0u, kind == KIND_DIFFUSE); tint(how, s.base); turn_off(how);
#endif
	p.soft++; p.kind = kind;
	if (kind == KIND_DIFFUSE) { p.diffuse++; if (p.diffuse >= g.diffuse && enough()) { return false; } }
	else if (kind == KIND_GLOSSY) { p.glossy++; if (p.glossy >= g.glossy && enough()) { return false; } }
	else { p.trans++; if (p.trans >= g.trans && enough()) { return false; } }
	if (p.depth > 2u) { let q = clamp(max3(p.T), .05, .97); if (rnd1() > q) { return false; } p.T /= q; }
	p.o = o; p.d = nd; p.near = g.eps * .05; p.depth++;
	return on();
}
#endif
#if ROUGH
// Dusty surfaces, against the plain Lambert law: the energy-preserving Oren-Nayar of Portsmouth, Kutz and Hill (2024).
fn eon_e(c: f32, r: f32) -> f32 { let m = 1. - c; return (1. + r * m * (.0571085289 + m * (.491881867 + m * (-.332181442 + m * .0714429953)))) / (1. + .28779342 * r); }
fn rough_diffuse(rho: vec3f, r: f32, w: vec3f, l: vec3f) -> vec3f {
	if (r <= 0.) { return vec3f(1.); }
	let A = 1. / (1. + .28779342 * r); let s = dot(w, l) - w.z * l.z; let t = select(s, s / max(max(w.z, l.z), 1e-6), s > 0.); let avg = A * (1. + .07248821 * r);
	let ms = rho * avg / (vec3f(1.) - rho * (1. - avg)); return vec3f(A * (1. + r * t)) + ms * (max(1. - eon_e(w.z, r), 0.) * max(1. - eon_e(l.z, r), 0.) / max(1. - avg, 1e-6));
}
#endif
#if SSS_G
fn turned(d: vec3f, k: f32, u: vec2f) -> vec3f { // Henyey-Greenstein
	var c = 1. - 2. * u.x; if (k > 1e-3) { let q = (1. - k * k) / (1. + k - 2. * k * u.x); c = (1. + k * k - q * q) / (2. * k); }
	let s = sqrt(max(1. - c * c, 0.)); let x = any_tangent(d); return x * (s * cos(2. * PI * u.y)) + cross(d, x) * (s * sin(2. * PI * u.y)) + d * c;
}
#endif
#if AO
// Share of open sky over a place, from 8 rays.
fn occlusion(s: ptr<function, Sh>, N: vec3f, dist: f32, inside: bool, only_local: bool) -> f32 {
	let n = select(N, -N, inside); let ng = select((*s).Ng, -(*s).Ng, inside); let x = any_tangent(n); let y = cross(n, x); let e = offset((*s).P); var open = 0.; let far = select(dist, FAR, dist <= 0.);
	for (var i = 0; i < 8; i++) {
		let l = cosine(rnd()); let d = x * l.x + y * l.y + n * l.z; var o = (*s).P + ng * e; var left = far; var hit = false;
		if (dot(d, ng) <= 0.) { continue; }
		for (var k = 0; k < 4; k++) {
			let h = trace(o, d, g.eps * .05, left, KIND_SHADOW); if (h.t < 0.) { break; }
			if (!only_local || insts[h.inst].object == insts[(*s).inst].object) { hit = true; break; }
			let q = h.t + e; o += d * q; left -= q; if (left <= 0.) { break; }
		}
		if (!hit) { open += .125; }
	}
	return open;
}
#endif
#if PATH
var<private> sharp: bool; // the surface the ray comes from is a perfect mirror
fn path_count(k: u32) -> f32 {
	switch (k) { case 6u: { return select(0., 1., sharp); } case 1u: { return f32(p.diffuse); } case 2u: { return f32(p.glossy); } case 3u: { return f32(p.trans); } case 4u: { return f32(p.through); }
#if PORTAL
		case 5u: { return f32(portals); }
#else
		case 5u: { return 0.; }
#endif
		default: { return f32(p.depth); } }
}
#endif
