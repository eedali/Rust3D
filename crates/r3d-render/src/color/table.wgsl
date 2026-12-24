fn show_table(light: vec3f) -> vec3f {
	let p = clamp((log2(max(light, vec3f(0.)) + LOW_) + ZERO_) / SPAN_, vec3f(0.), vec3f(1.)) * f32(N_ - 1u);
	let i = min(vec3u(p), vec3u(N_ - 2u)); let f = p - vec3f(i); let b = i.x + i.y * N_ + i.z * Z_;
	let hi = max(f.x, max(f.y, f.z)); let lo = min(f.x, min(f.y, f.z)); let mid = f.x + f.y + f.z - hi - lo;
	// along the edges of the tetrahedron the colour lies in
	var one = 1u; var two = 1u + N_;
	if (f.x >= f.y) {
		if (f.y < f.z) { if (f.x >= f.z) { two = 1u + Z_; } else { one = Z_; two = Z_ + 1u; } }
	} else if (f.z >= f.y) { one = Z_; two = Z_ + N_; } else { one = N_; two = select(N_ + 1u, N_ + Z_, f.z >= f.x); }
	let v = show_at(b) * (1. - hi) + show_at(b + one) * (hi - mid) + show_at(b + two) * (mid - lo) + show_at(b + 1u + N_ + Z_) * lo;
	// light without a view keeps its digits better as powers of two
	return select(v.rgb, exp2(v.rgb) - LOW_, v.a > 1.5);
}
