//! From scene light to the numbers a screen wants, for every view, look and screen that is not the plain old way of
//! `film`: that one stays as it is, to the bit.
use super::{Curve, Gamut, Space, aces, lut, matrix, narrow, space};
use glam::{Mat3, Vec3};
use r3d_core::{DisplaySpace, Grade, GradeLook, ViewTransform};
use rayon::prelude::*;
use std::path::Path;
use std::sync::Arc;

/// White of ordinary pictures on a screen that can do more, in units of 100 nits (ITU-R BT.2408).
const WHITE: f32 = 2.03;
const LUMA: Vec3 = Vec3::new(0.2126, 0.7152, 0.0722);

pub fn gamut(d: DisplaySpace) -> Gamut {
	match d {
		DisplaySpace::Srgb | DisplaySpace::Rec1886 => Gamut::Rec709,
		DisplaySpace::DisplayP3 | DisplaySpace::P3D65 => Gamut::P3,
		DisplaySpace::Rec2020 | DisplaySpace::Rec2100Pq | DisplaySpace::Rec2100Hlg => Gamut::Rec2020,
	}
}
pub fn bright(d: DisplaySpace) -> bool {
	matches!(d, DisplaySpace::Rec2100Pq | DisplaySpace::Rec2100Hlg)
}
/// Contrast round middle grey and strength of the colours.
pub fn look(l: GradeLook) -> (f32, f32) {
	match l {
		GradeLook::None => (1.0, 1.0),
		GradeLook::VeryLowContrast => (0.72, 0.94),
		GradeLook::LowContrast => (0.82, 0.96),
		GradeLook::MediumLowContrast => (0.91, 0.98),
		GradeLook::MediumHighContrast => (1.1, 1.0),
		GradeLook::HighContrast => (1.22, 1.0),
		GradeLook::VeryHighContrast => (1.4, 1.0),
		GradeLook::Punchy => (1.18, 1.25),
		GradeLook::Greyscale => (1.0, 0.0),
	}
}
fn adjust(c: Vec3, (k, s): (f32, f32)) -> Vec3 {
	let c = if k == 1.0 { c } else { c.map(|v| 0.18 * (v.max(0.0) / 0.18).powf(k)) };
	if s == 1.0 { c } else { Vec3::splat(c.dot(LUMA)).lerp(c, s) }
}
/// Stops over and under middle grey as colours: blue is black, green is grey, red is burnt out.
pub fn false_color(c: Vec3) -> Vec3 {
	const T: [(f32, [f32; 3]); 11] = [
		(-9.0, [0.0, 0.0, 0.0]), (-7.0, [0.10, 0.02, 0.35]), (-5.0, [0.05, 0.15, 0.80]), (-3.0, [0.05, 0.50, 0.85]), (-1.5, [0.10, 0.70, 0.65]), (-0.4, [0.25, 0.65, 0.25]), (0.4, [0.25, 0.65, 0.25]),
		(1.5, [0.85, 0.85, 0.20]), (2.7, [0.95, 0.55, 0.10]), (4.2, [0.90, 0.10, 0.05]), (6.0, [1.0, 1.0, 1.0]),
	];
	let s = (c.dot(LUMA).max(1e-9) / 0.18).log2();
	let i = T.partition_point(|t| t.0 <= s);
	if i == 0 {
		return T[0].1.into();
	}
	if i == T.len() {
		return T[i - 1].1.into();
	}
	let (a, b) = (T[i - 1], T[i]);
	Vec3::from(a.1).lerp(b.1.into(), (s - a.0) / (b.0 - a.0))
}

type Table = (Arc<lut::Lut>, Option<&'static Space>, f32);
pub struct Show {
	view: ViewTransform,
	look: (f32, f32),
	display: DisplaySpace,
	/// in units of 100 nits
	peak: f32,
	screen: Option<Arc<aces::Screen>>,
	lut: Option<Table>,
	to: Mat3,
}
impl Show {
	/// None: the plain way is enough.
	pub fn new(g: &Grade) -> Option<Show> {
		let lut = if g.lut.is_empty() || g.lut_strength <= 0.0 { None } else {
			match lut::load(Path::new(&g.lut)) {
				Ok(l) => Some((l, space(&g.lut_space), g.lut_strength.min(1.0))),
				Err(e) => {
					log::warn!("{e:#}");
					None
				}
			}
		};
		let new = matches!(g.view, ViewTransform::Aces13 | ViewTransform::Aces2 | ViewTransform::FalseColor);
		if !new && g.look == GradeLook::None && g.display == DisplaySpace::Srgb && lut.is_none() {
			return None;
		}
		let peak = if bright(g.display) { g.peak.clamp(100.0, 10000.0) } else { 100.0 };
		Some(Show {
			view: g.view,
			// (these two know their looks themselves)
			look: match (g.view, g.look) {
				(ViewTransform::Agx, _) => (1.0, 1.0),
				(ViewTransform::Filmic, l) if !matches!(l, GradeLook::Punchy | GradeLook::Greyscale) => (1.0, 1.0),
				(_, l) => look(l),
			},
			display: g.display,
			peak: peak / 100.0,
			screen: (g.view == ViewTransform::Aces2).then(|| aces::screen(peak, gamut(g.display))),
			lut,
			to: narrow(matrix(Gamut::Rec709, gamut(g.display))),
		})
	}
	/// `plain`: the view as `film` does it, scene light to sRGB numbers.
	pub fn run(&self, c: Vec3, plain: impl Fn(Vec3) -> Vec3) -> Vec3 {
		let c = adjust(c, self.look);
		let through = |v: Vec3, l: &Table| v.lerp(l.0.at(v), l.2);
		match &self.lut {
			// the table is the view: it takes camera numbers and gives those of the screen
			Some(l) if l.1.is_some() => {
				let v = l.0.at(l.1.unwrap().numbers(c));
				if l.2 >= 1.0 { v } else { self.view(c, plain).lerp(v, l.2) }
			}
			Some(l) => through(self.view(c, plain), l),
			None => self.view(c, plain),
		}
	}
	fn view(&self, c: Vec3, plain: impl Fn(Vec3) -> Vec3) -> Vec3 {
		let hdr = bright(self.display);
		let light = match self.view {
			ViewTransform::Raw => return c,
			ViewTransform::Aces2 => return self.encode(self.screen.as_ref().unwrap().run(c)),
			ViewTransform::Aces13 => aces::version1(c),
			ViewTransform::FalseColor => false_color(c),
			ViewTransform::Standard if hdr || self.display != DisplaySpace::Srgb => c.max(Vec3::ZERO),
			_ => plain(c).map(|v| Curve::Srgb.decode(v)),
		};
		self.encode(self.to * light * if hdr { WHITE } else { 1.0 })
	}
	/// Light in the primaries of the screen, 1 = 100 nits, to its numbers.
	fn encode(&self, l: Vec3) -> Vec3 {
		let l = l.clamp(Vec3::ZERO, Vec3::splat(self.peak));
		match self.display {
			DisplaySpace::Srgb | DisplaySpace::DisplayP3 => l.map(|v| Curve::Srgb.encode(v)),
			DisplaySpace::Rec1886 | DisplaySpace::Rec2020 => l.map(|v| Curve::Gamma24.encode(v)),
			DisplaySpace::P3D65 => l.map(|v| Curve::Gamma26.encode(v)),
			DisplaySpace::Rec2100Pq => l.map(|v| Curve::Pq.encode(v)),
			DisplaySpace::Rec2100Hlg => {
				// back through the system gamma of a 1000 nit screen (BT.2100)
				let d = l / self.peak;
				let g = 1.2 + 0.42 * (self.peak / 10.0).log10();
				let y = d.dot(Vec3::new(0.2627, 0.6780, 0.0593)).max(1e-7);
				(d * y.powf((1.0 - g) / g) * 12.0).map(|v| Curve::Hlg.encode(v).min(1.0))
			}
		}
	}
}

/// Points per side of `table`.
pub const N: usize = 49;
/// Shape of its axes: light `c` lies at `(log2(c + LOW) - log2(LOW)) / SPAN`.
pub const LOW: f32 = 1.0 / 4096.0;
pub const SPAN: f32 = 20.0;
/// The whole way to the screen as a cube for the card; the light comes with the exposure already in it.
pub fn table(g: &Grade) -> Vec<[f32; 4]> {
	let g = Grade { exposure: 0.0, iris: 0.0, ..g.clone() };
	let axis: Vec<f32> = (0..N).map(|i| (i as f32 / (N - 1) as f32 * SPAN + LOW.log2()).exp2() - LOW).collect();
	let t = crate::film::Tone::new(&g);
	let raw = g.view == ViewTransform::Raw;
	(0..N * N * N)
		.into_par_iter()
		.map(|i| {
			let v = t.run(Vec3::new(axis[i % N], axis[i / N % N], axis[i / N / N]));
			if raw { v.map(|v| (v.max(0.0) + LOW).log2()).extend(2.0) } else { v.extend(1.0) }.to_array()
		})
		.collect()
}
/// Looks a colour up in the cube: `show_table(light) -> numbers`; needs `fn show_at(i: u32) -> vec4f`.
pub fn wgsl() -> String {
	include_str!("table.wgsl").replace("LOW_", &format!("{LOW:?}")).replace("ZERO_", &format!("{:?}", -LOW.log2())).replace("SPAN_", &format!("{SPAN:?}")).replace("N_", &format!("{N}u")).replace("Z_", &format!("{}u", N * N))
}

#[cfg(test)]
mod tests {
	use super::*;
	/// The views that were there before go the way they always went, bit for bit.
	#[test]
	fn old_views_are_left_alone() {
		for view in [ViewTransform::Film, ViewTransform::Agx, ViewTransform::Aces, ViewTransform::Filmic, ViewTransform::Standard, ViewTransform::Neutral, ViewTransform::Raw] {
			assert!(Show::new(&Grade { view, exposure: 0.7, saturation: 1.2, tone: 0.3, ..Default::default() }).is_none(), "{view:?}");
		}
	}
	/// What the reference shows of these colours, measured from outside.
	#[test]
	fn film_as_in_the_reference() {
		let c = [[1.61049f32; 3], [0.17678; 3], [14.67206; 3], [3.36359, 0.17678, 0.04053], [0.04053, 1.61049, 7.02501], [0.36921, 3.36359, 0.08464], [30.6433, 0.77111, 0.00929], [7.02501, 7.02501, 0.36921], [0.0194, 0.00445, 0.17678]];
		for (view, look, want, near) in [
			(ViewTransform::Agx, GradeLook::None, [[0.829, 0.829, 0.829], [0.457, 0.457, 0.457], [0.994, 0.994, 0.994], [0.982, 0.608, 0.534], [0.738, 0.841, 0.979], [0.735, 0.902, 0.658], [1.0, 0.886, 0.858], [0.959, 0.947, 0.821], [0.074, 0.13, 0.452]], 0.03),
			(ViewTransform::Agx, GradeLook::HighContrast, [[0.911, 0.911, 0.911], [0.456, 0.456, 0.456], [1.0, 1.0, 1.0], [1.0, 0.696, 0.642], [0.83, 0.919, 1.0], [0.812, 0.983, 0.746], [1.0, 0.985, 0.972], [1.0, 1.0, 0.914], [0.014, 0.075, 0.392]], 0.05),
			(ViewTransform::Agx, GradeLook::LowContrast, [[0.776, 0.776, 0.776], [0.458, 0.458, 0.458], [0.944, 0.944, 0.944], [0.933, 0.571, 0.495], [0.676, 0.791, 0.934], [0.68, 0.849, 0.595], [1.0, 0.826, 0.793], [0.907, 0.894, 0.751], [0.149, 0.174, 0.492]], 0.02),
			(ViewTransform::Filmic, GradeLook::None, [[0.869, 0.869, 0.869], [0.497, 0.497, 0.497], [0.998, 0.998, 0.998], [0.938, 0.497, 0.243], [0.243, 0.869, 0.978], [0.639, 0.938, 0.359], [1.0, 0.78, 0.313], [0.978, 0.978, 0.639], [0.156, 0.057, 0.497]], 0.006),
			(ViewTransform::Filmic, GradeLook::VeryHighContrast, [[0.936, 0.936, 0.936], [0.495, 0.495, 0.495], [0.999, 0.999, 0.999], [0.975, 0.495, 0.143], [0.149, 0.936, 0.992], [0.705, 0.975, 0.288], [1.0, 0.866, 0.251], [0.992, 0.992, 0.705], [0.064, 0.011, 0.495]], 0.03),
			(ViewTransform::Filmic, GradeLook::LowContrast, [[0.817, 0.817, 0.817], [0.497, 0.497, 0.497], [0.996, 0.996, 0.996], [0.898, 0.497, 0.29], [0.29, 0.817, 0.958], [0.609, 0.898, 0.387], [1.0, 0.731, 0.364], [0.958, 0.958, 0.609], [0.21, 0.099, 0.497]], 0.02),
		] {
			let g = Grade { view, look, ..Default::default() };
			for (c, w) in c.iter().zip(want) {
				let v = crate::film::tone(Vec3::from(*c), &g);
				assert!((v - Vec3::from(w)).abs().max_element() < near, "{view:?} {look:?} {c:?}: {v} instead of {w:?}");
			}
		}
	}
	#[test]
	fn screens() {
		let plain = |g: &Grade, c: Vec3| crate::film::tone(c, g);
		let c = Vec3::new(0.3, 0.12, 0.05);
		let srgb = Grade { view: ViewTransform::Standard, ..Default::default() };
		assert!(Show::new(&srgb).is_none());
		// the same light looks the same on every screen
		for (d, k) in [(DisplaySpace::DisplayP3, "display_p3"), (DisplaySpace::Rec1886, "rec1886"), (DisplaySpace::Rec2020, "rec2020")] {
			let v = plain(&Grade { display: d, ..srgb.clone() }, c);
			assert!((space(k).unwrap().light(v) - c).abs().max_element() < 1e-4, "{d:?} {v}");
		}
		// paper white of an ordinary picture is 203 nits
		let v = plain(&Grade { display: DisplaySpace::Rec2100Pq, ..srgb.clone() }, Vec3::ONE);
		assert!((v - 0.5806).abs().max_element() < 1e-3, "{v}");
		// and 75 % of the signal of a hybrid log gamma screen
		let v = plain(&Grade { display: DisplaySpace::Rec2100Hlg, ..srgb.clone() }, Vec3::ONE);
		assert!((v - 0.75).abs().max_element() < 2e-3, "{v}");
		// looks turn round middle grey
		for l in [GradeLook::HighContrast, GradeLook::LowContrast, GradeLook::Greyscale] {
			let g = Grade { look: l, ..srgb.clone() };
			assert!((plain(&g, Vec3::splat(0.18)) - plain(&srgb, Vec3::splat(0.18))).length() < 1e-5);
		}
		assert!(plain(&Grade { look: GradeLook::HighContrast, ..srgb.clone() }, Vec3::splat(0.5)).x > plain(&srgb, Vec3::splat(0.5)).x);
	}
	#[test]
	fn cube_for_the_card() {
		for view in [ViewTransform::Aces2, ViewTransform::Agx, ViewTransform::Filmic, ViewTransform::Neutral] {
			let g = Grade { view, look: GradeLook::MediumHighContrast, ..Default::default() };
			let t: Vec<Vec3> = table(&g).iter().map(|v| Vec3::new(v[0], v[1], v[2])).collect();
			for c in [Vec3::splat(0.18), Vec3::new(0.6, 0.2, 0.05), Vec3::new(0.02, 0.05, 0.1), Vec3::new(3.0, 2.0, 1.0), Vec3::splat(0.0)] {
				let p = ((c + LOW).map(f32::log2) - LOW.log2()) / SPAN;
				let (a, b) = (lut::cube(&t, N, p.clamp(Vec3::ZERO, Vec3::ONE)), crate::film::tone(c, &g));
				assert!((a - b).abs().max_element() < 0.012, "{view:?} {c}: {a} {b}");
			}
		}
	}
	#[test]
	fn tables_as_look_and_as_view() {
		let d = std::env::temp_dir().join(format!("r3d-lut-{}", std::process::id()));
		std::fs::create_dir_all(&d).unwrap();
		let f = d.join("a.cube");
		// swaps red and blue
		std::fs::write(&f, "LUT_3D_SIZE 2\n0 0 0\n0 0 1\n0 1 0\n0 1 1\n1 0 0\n1 0 1\n1 1 0\n1 1 1\n").unwrap();
		let base = Grade { view: ViewTransform::Standard, ..Default::default() };
		let g = Grade { lut: f.to_string_lossy().into(), ..base.clone() };
		let c = Vec3::new(0.5, 0.2, 0.1);
		let (a, b) = (crate::film::tone(c, &base), crate::film::tone(c, &g));
		assert!((a - Vec3::new(b.z, b.y, b.x)).length() < 1e-5, "{a} {b}");
		let half = crate::film::tone(c, &Grade { lut_strength: 0.5, ..g.clone() });
		assert!((half - (a + b) * 0.5).length() < 1e-5);
		// a camera table takes the place of the view
		let v = crate::film::tone(c, &Grade { lut_space: "acescct".into(), ..g });
		let n = space("acescct").unwrap().numbers(c);
		assert!((v - Vec3::new(n.z, n.y, n.x)).length() < 1e-5);
		std::fs::remove_dir_all(&d).unwrap();
	}
}
