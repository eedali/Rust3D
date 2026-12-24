// How light is written as a number, in the order of `Curve` in color/mod.rs.
fn spow(x: vec3f, g: f32) -> vec3f { return sign(x) * pow(abs(x), vec3f(g)); }
fn log10v(x: vec3f) -> vec3f { return log2(max(x, vec3f(1e-20))) * .30102999566; }
fn curve_out(k: u32, x: vec3f) -> vec3f {
	switch k {
		case 1u: { return select(sign(x) * (1.055 * pow(abs(x), vec3f(1. / 2.4)) - .055), x * 12.92, abs(x) <= vec3f(.0031308)); }
		case 2u: { return spow(x, 1. / 2.2); }
		case 3u: { return spow(x, 1. / 2.4); }
		case 4u: { return spow(x, 1. / 2.6); }
		case 5u: { return select(1.099296826 * pow(max(x, vec3f(0.)), vec3f(.45)) - .099296826, x * 4.5, x < vec3f(.018053968)); }
		case 6u: { let y = pow(max(x, vec3f(0.)) / 100., vec3f(.1593017578125)); return pow((.8359375 + 18.8515625 * y) / (1. + 18.6875 * y), vec3f(78.84375)); }
		case 7u: { let e = max(x, vec3f(0.)); return select(.17883277 * log(max(e - .28466892, vec3f(1e-9))) + .55991073, .5 * sqrt(e), e <= vec3f(1.)); }
		case 8u: { return (select(log2(max(x, vec3f(1e-12))), log2(1.52587890625e-5 + max(x, vec3f(0.)) * .5), x < vec3f(3.0517578125e-5)) + 9.72) / 17.52; }
		case 9u: { return select((log2(max(x, vec3f(1e-12))) + 9.72) / 17.52, 10.5402377416545 * x + .0729055341958355, x <= vec3f(.0078125)); }
		case 10u: { return select(.247190 * log10v(5.555556 * x + .052272) + .385537, 5.367655 * x + .092809, x <= vec3f(.010591)); }
		case 11u: { return select((log2(max(2231.8263091 * x + 64., vec3f(1e-9))) - 6.) / 14. * .9071358749 + .0928641251, (x + .0180569961) / .1135972086, x < vec3f(-.0180569961)); }
		case 12u: { return select((420. + log10v((x + .01) / .19) * 261.5) / 1023., (x * 6774.2484171 + 95.) / 1023., x < vec3f(.01125)); }
		case 13u: { let y = x + .01; return select(.224282 * log10v(y * 155.975327 + 1.), y * 15.1927, y < vec3f(0.)); }
		case 14u: { return select(.241514 * log10v(x + .00873) + .598206, 5.6 * x + .125, x < vec3f(.01)); }
		case 15u: { return select((log2(max(x + .0075, vec3f(1e-9))) + 7.) * .07329248, x * 10.44426855, x <= vec3f(.00262409)); }
		case 16u: { return select(.0869287606549 * log(max(x + .0054940724323, vec3f(1e-9))) + .530013339229, 8.2836059324 * x + .092465753425, x < vec3f(.005)); }
		case 17u: { return spow(x, 1. / 1.8); }
		case 18u: { return spow(x, 1. / 2.19921875); }
		case 19u: { return (log2(max(x, vec3f(1e-10)) / .18) + 10.) / 16.5; }
		case 20u: { return sign(x) * .24136077 * log10v(abs(x) * 96.7770838444 + 1.) + .092864125; }
		case 21u: { let y = x / .9; return select(select(.36726845 * log10v(14.98325 * y + 1.) + .12240537, 1.9754798 * y + .12512219, y <= vec3f(.014)), .12783901 - .36726845 * log10v(1. - 14.98325 * y), y < vec3f(-.014)); }
		case 22u: { let y = max(x + .05641088, vec3f(0.)); return select(log2(max(x + .00964052, vec3f(1e-9))) * .08550479 + .69336945, 47.28711236 * y * y, x < vec3f(.01)); }
		default: { return x; }
	}
}
// Logarithms end somewhere: numbers no camera writes would be lights without end.
fn curve_in(k: u32, v: vec3f) -> vec3f {
	let x = select(v, min(v, vec3f(2.)), (k >= 6u && k <= 16u) || k >= 19u);
	switch k {
		case 1u: { return select(sign(x) * pow((abs(x) + .055) / 1.055, vec3f(2.4)), x / 12.92, abs(x) <= vec3f(.04045)); }
		case 2u: { return spow(x, 2.2); }
		case 3u: { return spow(x, 2.4); }
		case 4u: { return spow(x, 2.6); }
		case 5u: { return select(pow(max(x + .099296826, vec3f(0.)) / 1.099296826, vec3f(2.2222222222)), x / 4.5, x < vec3f(.081242858)); }
		case 6u: { let y = pow(clamp(x, vec3f(0.), vec3f(1.)), vec3f(.012683313515656)); return pow(max(y - .8359375, vec3f(0.)) / (18.8515625 - 18.6875 * y), vec3f(6.2773946360153)) * 100.; }
		case 7u: { return select(exp((x - .55991073) / .17883277) + .28466892, x * x * 4., x <= vec3f(.5)); }
		case 8u: { let e = exp2(x * 17.52 - 9.72); return select(e, (e - 1.52587890625e-5) * 2., x < vec3f(-.30136986)); }
		case 9u: { return select(exp2(x * 17.52 - 9.72), (x - .0729055341958355) / 10.5402377416545, x <= vec3f(.155251141552511)); }
		case 10u: { return select((exp2((x - .385537) / .247190 * 3.3219280949) - .052272) / 5.555556, (x - .092809) / 5.367655, x <= vec3f(.149657834)); }
		case 11u: { return select((exp2(14. * (x - .0928641251) / .9071358749 + 6.) - 64.) / 2231.8263091, x * .1135972086 - .0180569961, x < vec3f(0.)); }
		case 12u: { return select(exp2((x * 1023. - 420.) / 261.5 * 3.3219280949) * .19 - .01, (x * 1023. - 95.) / 6774.2484171, x < vec3f(.1673609919)); }
		case 13u: { return select((exp2(x / .224282 * 3.3219280949) - 1.) / 155.975327, x / 15.1927, x < vec3f(0.)) - .01; }
		case 14u: { return select(exp2((x - .598206) / .241514 * 3.3219280949) - .00873, (x - .125) / 5.6, x < vec3f(.181)); }
		case 15u: { return select(exp2(x / .07329248 - 7.) - .0075, x / 10.44426855, x <= vec3f(.02740668)); }
		case 16u: { return select(exp((x - .530013339229) / .0869287606549) - .0054940724323, (x - .092465753425) / 8.2836059324, x < vec3f(.1338837831)); }
		case 17u: { return spow(x, 1.8); }
		case 18u: { return spow(x, 2.19921875); }
		case 19u: { return exp2(x * 16.5 - 10.) * .18; }
		case 20u: { let y = x - .092864125; return sign(y) * (exp2(abs(y) / .24136077 * 3.3219280949) - 1.) / 96.7770838444; }
		case 21u: { return select(select((exp2((x - .12240537) / .36726845 * 3.3219280949) - 1.) / 14.98325, (x - .12512219) / 1.9754798, x <= vec3f(.15277891)), (1. - exp2((.12783901 - x) / .36726845 * 3.3219280949)) / 14.98325, x < vec3f(.09746547)) * .9; }
		case 22u: { return select(exp2((x - .69336945) / .08550479) - .00964052, sqrt(max(x, vec3f(0.)) / 47.28711236) - .05641088, x < vec3f(.2085541)); }
		default: { return x; }
	}
}
