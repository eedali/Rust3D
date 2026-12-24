//! Colour spaces: primaries and curves of cameras, films and screens, all from their published formulas. Scene light in
//! the program is linear with the primaries of Rec.709; everything here leads there and back.
pub mod aces;
pub mod lut;
pub mod view;

use glam::{DMat3, DVec3, Mat3, Vec3};
use std::sync::LazyLock;

/// Chromaticities of red, green, blue and white.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Primaries(pub [[f64; 2]; 4]);
const D65: [f64; 2] = [0.3127, 0.3290];
const D60: [f64; 2] = [0.32168, 0.33767];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Gamut {
	Rec709,
	P3,
	P3Dci,
	Rec2020,
	AdobeRgb,
	ProPhoto,
	Ap0,
	Ap1,
	Xyz,
	Arri3,
	Arri4,
	SGamut3,
	SGamut3Cine,
	Red,
	VGamut,
	DaVinci,
	Blackmagic5,
	Canon,
}
impl Gamut {
	pub fn primaries(self) -> Primaries {
		Primaries(match self {
			Gamut::Rec709 | Gamut::Xyz => [[0.64, 0.33], [0.30, 0.60], [0.15, 0.06], D65],
			Gamut::P3 => [[0.680, 0.320], [0.265, 0.690], [0.150, 0.060], D65],
			Gamut::P3Dci => [[0.680, 0.320], [0.265, 0.690], [0.150, 0.060], [0.314, 0.351]],
			Gamut::Rec2020 => [[0.708, 0.292], [0.170, 0.797], [0.131, 0.046], D65],
			Gamut::AdobeRgb => [[0.64, 0.33], [0.21, 0.71], [0.15, 0.06], D65],
			Gamut::ProPhoto => [[0.7347, 0.2653], [0.1596, 0.8404], [0.0366, 0.0001], [0.3457, 0.3585]],
			Gamut::Ap0 => [[0.7347, 0.2653], [0.0, 1.0], [0.0001, -0.0770], D60],
			Gamut::Ap1 => [[0.713, 0.293], [0.165, 0.830], [0.128, 0.044], D60],
			Gamut::Arri3 => [[0.6840, 0.3130], [0.2210, 0.8480], [0.0861, -0.1020], D65],
			Gamut::Arri4 => [[0.7347, 0.2653], [0.1424, 0.8576], [0.0991, -0.0308], D65],
			Gamut::SGamut3 => [[0.730, 0.280], [0.140, 0.855], [0.100, -0.050], D65],
			Gamut::SGamut3Cine => [[0.766, 0.275], [0.225, 0.800], [0.089, -0.087], D65],
			Gamut::Red => [[0.780308, 0.304253], [0.121595, 1.493994], [0.095612, -0.084589], D65],
			Gamut::VGamut => [[0.730, 0.280], [0.165, 0.840], [0.100, -0.030], D65],
			Gamut::DaVinci => [[0.8000, 0.3130], [0.1682, 0.9877], [0.0790, -0.1155], D65],
			Gamut::Canon => [[0.740, 0.270], [0.170, 1.140], [0.080, -0.100], D65],
			Gamut::Blackmagic5 => [[0.7177215, 0.3171181], [0.2280410, 0.8615690], [0.1005841, -0.0820452], [0.3127170, 0.3290312]],
		})
	}
}
fn xyz([x, y]: [f64; 2]) -> DVec3 {
	DVec3::new(x / y, 1.0, (1.0 - x - y) / y)
}
/// Light with these primaries to CIE XYZ, white at Y = 1.
pub fn to_xyz(p: Primaries) -> DMat3 {
	let m = DMat3::from_cols(xyz(p.0[0]), xyz(p.0[1]), xyz(p.0[2]));
	m * DMat3::from_diagonal(m.inverse() * xyz(p.0[3]))
}
const BRADFORD: DMat3 = DMat3::from_cols(DVec3::new(0.8951, -0.7502, 0.0389), DVec3::new(0.2664, 1.7135, -0.0685), DVec3::new(-0.1614, 0.0367, 1.0296));
/// White `a` looks like white `b` afterwards (Bradford; Lam 1985).
pub fn adapt(a: [f64; 2], b: [f64; 2]) -> DMat3 {
	cones(BRADFORD, a, b)
}
fn cones(m: DMat3, a: [f64; 2], b: [f64; 2]) -> DMat3 {
	m.inverse() * DMat3::from_diagonal(m * xyz(b) / (m * xyz(a))) * m
}
/// Linear light from one set of primaries to another; white stays white.
pub fn matrix(from: Gamut, to: Gamut) -> DMat3 {
	if from == to {
		return DMat3::IDENTITY;
	}
	let (a, b) = (from.primaries(), to.primaries());
	// XYZ means the values for a white of D65
	let up = if from == Gamut::Xyz { DMat3::IDENTITY } else { to_xyz(a) };
	let down = if to == Gamut::Xyz { DMat3::IDENTITY } else { to_xyz(b).inverse() };
	down * adapt(a.0[3], b.0[3]) * up
}

/// How light is written as a number. The order is the one of `curve_in` and `curve_out` in curves.wgsl.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum Curve {
	Linear,
	Srgb,
	Gamma22,
	Gamma24,
	Gamma26,
	/// camera curve of BT.709
	Rec709,
	/// SMPTE ST 2084; 1.0 is 100 candela per square metre
	Pq,
	/// ARIB STD-B67, scene light
	Hlg,
	AcesCc,
	AcesCct,
	/// at exposure index 800
	LogC3,
	LogC4,
	SLog3,
	Log3G10,
	VLog,
	DaVinci,
	Film5,
	Gamma18,
	/// the 2.19921875 of Adobe RGB
	Adobe,
	/// stops round middle grey, -10 to 6.5 as 0 to 1
	Log2,
	CanonLog2,
	CanonLog3,
	AppleLog,
}
impl Curve {
	/// Number to light.
	pub fn decode(self, v: f32) -> f32 {
		let x = v as f64;
		let p = |g: f64| if x < 0.0 { -(-x).powf(g) } else { x.powf(g) };
		(match self {
			Curve::Linear => x,
			Curve::Srgb => if x.abs() <= 0.04045 { x / 12.92 } else { ((x.abs() + 0.055) / 1.055).powf(2.4).copysign(x) },
			Curve::Gamma22 => p(2.2),
			Curve::Gamma24 => p(2.4),
			Curve::Gamma26 => p(2.6),
			Curve::Gamma18 => p(1.8),
			Curve::Adobe => p(2.19921875),
			Curve::Rec709 => if x < 0.081242858 { x / 4.5 } else { ((x + 0.099296826) / 1.099296826).powf(1.0 / 0.45) },
			Curve::Pq => pq_light(x),
			Curve::Hlg => (if x <= 0.5 { x * x / 3.0 } else { (((x - HLG[2]) / HLG[0]).exp() + HLG[1]) / 12.0 }) * 12.0,
			Curve::AcesCc => if x < (9.72 - 15.0) / 17.52 { ((x * 17.52 - 9.72).exp2() - 2f64.powi(-16)) * 2.0 } else { (x * 17.52 - 9.72).exp2() },
			Curve::AcesCct => if x <= 0.155251141552511 { (x - 0.0729055341958355) / 10.5402377416545 } else { (x * 17.52 - 9.72).exp2() },
			Curve::LogC3 => if x > 5.367655 * 0.010591 + 0.092809 { (10f64.powf((x - 0.385537) / 0.247190) - 0.052272) / 5.555556 } else { (x - 0.092809) / 5.367655 },
			Curve::LogC4 => {
				let [a, b, c, s, t] = logc4();
				if x >= 0.0 { ((14.0 * (x - c) / b + 6.0).exp2() - 64.0) / a } else { x * s + t }
			}
			Curve::SLog3 => if x >= 171.2102946929 / 1023.0 { 10f64.powf((x * 1023.0 - 420.0) / 261.5) * 0.19 - 0.01 } else { (x * 1023.0 - 95.0) * 0.01125 / (171.2102946929 - 95.0) },
			Curve::Log3G10 => (if x < 0.0 { x / 15.1927 } else { (10f64.powf(x / 0.224282) - 1.0) / 155.975327 }) - 0.01,
			Curve::VLog => if x < 0.181 { (x - 0.125) / 5.6 } else { 10f64.powf((x - 0.598206) / 0.241514) - 0.00873 },
			Curve::DaVinci => if x <= 0.02740668 { x / 10.44426855 } else { (x / 0.07329248 - 7.0).exp2() - 0.0075 },
			Curve::Film5 => if x < 8.283605932402494 * 0.005 + 0.09246575342465753 { (x - 0.09246575342465753) / 8.283605932402494 } else { ((x - 0.5300133392291939) / 0.08692876065491224).exp() - 0.005494072432257808 },
			Curve::Log2 => (x * 16.5 - 10.0).exp2() * 0.18,
			Curve::CanonLog2 => {
				let y = x - 0.092864125;
				(10f64.powf(y.abs() / 0.24136077) - 1.0).copysign(y) / 87.09937546 * 0.9
			}
			Curve::CanonLog3 => (if x < 0.09746547 { (1.0 - 10f64.powf((0.12783901 - x) / 0.36726845)) / 14.98325 } else if x <= 0.15277891 { (x - 0.12512219) / 1.9754798 } else { (10f64.powf((x - 0.12240537) / 0.36726845) - 1.0) / 14.98325 }) * 0.9,
			Curve::AppleLog => if x < APPLE_CUT { (x.max(0.0) / 47.28711236).sqrt() - 0.05641088 } else { ((x - 0.69336945) / 0.08550479).exp2() - 0.00964052 },
		}) as f32
	}
	/// Light to number.
	pub fn encode(self, v: f32) -> f32 {
		let x = v as f64;
		let p = |g: f64| if x < 0.0 { -(-x).powf(1.0 / g) } else { x.powf(1.0 / g) };
		(match self {
			Curve::Linear => x,
			Curve::Srgb => if x.abs() <= 0.0031308 { x * 12.92 } else { (1.055 * x.abs().powf(1.0 / 2.4) - 0.055).copysign(x) },
			Curve::Gamma22 => p(2.2),
			Curve::Gamma24 => p(2.4),
			Curve::Gamma26 => p(2.6),
			Curve::Gamma18 => p(1.8),
			Curve::Adobe => p(2.19921875),
			Curve::Rec709 => if x < 0.018053968 { x * 4.5 } else { 1.099296826 * x.powf(0.45) - 0.099296826 },
			Curve::Pq => pq_number(x),
			Curve::Hlg => {
				let e = (x / 12.0).max(0.0);
				if e <= 1.0 / 12.0 { (3.0 * e).sqrt() } else { HLG[0] * (12.0 * e - HLG[1]).ln() + HLG[2] }
			}
			Curve::AcesCc => if x < 2f64.powi(-15) { ((2f64.powi(-16) + x.max(0.0) * 0.5).log2() + 9.72) / 17.52 } else { (x.log2() + 9.72) / 17.52 },
			Curve::AcesCct => if x <= 0.0078125 { 10.5402377416545 * x + 0.0729055341958355 } else { (x.log2() + 9.72) / 17.52 },
			Curve::LogC3 => if x > 0.010591 { 0.247190 * (5.555556 * x + 0.052272).log10() + 0.385537 } else { 5.367655 * x + 0.092809 },
			Curve::LogC4 => {
				let [a, b, c, s, t] = logc4();
				if x >= t { ((a * x + 64.0).log2() - 6.0) / 14.0 * b + c } else { (x - t) / s }
			}
			Curve::SLog3 => if x >= 0.01125 { (420.0 + ((x + 0.01) / 0.19).log10() * 261.5) / 1023.0 } else { (x * (171.2102946929 - 95.0) / 0.01125 + 95.0) / 1023.0 },
			Curve::Log3G10 => {
				let x = x + 0.01;
				if x < 0.0 { x * 15.1927 } else { 0.224282 * (x * 155.975327 + 1.0).log10() }
			}
			Curve::VLog => if x < 0.01 { 5.6 * x + 0.125 } else { 0.241514 * (x + 0.00873).log10() + 0.598206 },
			Curve::DaVinci => if x <= 0.00262409 { x * 10.44426855 } else { ((x + 0.0075).log2() + 7.0) * 0.07329248 },
			Curve::Film5 => if x < 0.005 { 8.283605932402494 * x + 0.09246575342465753 } else { 0.08692876065491224 * (x + 0.005494072432257808).ln() + 0.5300133392291939 },
			Curve::Log2 => ((x.max(1e-10) / 0.18).log2() + 10.0) / 16.5,
			Curve::CanonLog2 => (0.24136077 * (x.abs() / 0.9 * 87.09937546 + 1.0).log10()).copysign(x) + 0.092864125,
			Curve::CanonLog3 => {
				let x = x / 0.9;
				if x < -0.014 { -0.36726845 * (1.0 - 14.98325 * x).log10() + 0.12783901 } else if x <= 0.014 { 1.9754798 * x + 0.12512219 } else { 0.36726845 * (14.98325 * x + 1.0).log10() + 0.12240537 }
			}
			Curve::AppleLog => if x < 0.01 { 47.28711236 * (x + 0.05641088).max(0.0).powi(2) } else { (x + 0.00964052).log2() * 0.08550479 + 0.69336945 },
		}) as f32
	}
}
const APPLE_CUT: f64 = 47.28711236 * 0.06641088 * 0.06641088;
const HLG: [f64; 3] = [0.17883277, 0.28466892, 0.55991073];
/// ARRI LogC4 (Specification 2022): a, b, c, s, t
fn logc4() -> [f64; 5] {
	let a = (2f64.powi(18) - 16.0) / 117.45;
	let (b, c) = ((1023.0 - 95.0) / 1023.0, 95.0 / 1023.0);
	let k = 14.0 * c / b;
	[a, b, c, 7.0 * 2f64.ln() * (7.0 - k).exp2() / (a * b), ((6.0 - k).exp2() - 64.0) / a]
}
const PQ: [f64; 5] = [2610.0 / 16384.0, 2523.0 / 32.0, 3424.0 / 4096.0, 2413.0 / 128.0, 2392.0 / 128.0];
/// 1.0 = 100 nits
fn pq_number(x: f64) -> f64 {
	let y = (x.max(0.0) / 100.0).powf(PQ[0]);
	((PQ[2] + PQ[3] * y) / (1.0 + PQ[4] * y)).powf(PQ[1])
}
fn pq_light(x: f64) -> f64 {
	let y = x.clamp(0.0, 1.0).powf(1.0 / PQ[1]);
	((y - PQ[2]).max(0.0) / (PQ[3] - PQ[4] * y)).powf(1.0 / PQ[0]) * 100.0
}

/// A way to write colours: name, primaries, curve.
#[derive(Clone, Copy, Debug)]
pub struct Space {
	pub id: &'static str,
	pub label: &'static str,
	pub gamut: Gamut,
	pub curve: Curve,
}
pub const SPACES: &[Space] = &[
	Space { id: "linear", label: "Linear Rec.709", gamut: Gamut::Rec709, curve: Curve::Linear },
	Space { id: "srgb", label: "sRGB", gamut: Gamut::Rec709, curve: Curve::Srgb },
	Space { id: "rec709", label: "Rec.709 Camera", gamut: Gamut::Rec709, curve: Curve::Rec709 },
	Space { id: "rec1886", label: "Rec.1886 Screen", gamut: Gamut::Rec709, curve: Curve::Gamma24 },
	Space { id: "linear_p3", label: "Linear P3-D65", gamut: Gamut::P3, curve: Curve::Linear },
	Space { id: "display_p3", label: "Display P3", gamut: Gamut::P3, curve: Curve::Srgb },
	Space { id: "p3_dci", label: "DCI-P3 Cinema", gamut: Gamut::P3Dci, curve: Curve::Gamma26 },
	Space { id: "linear_rec2020", label: "Linear Rec.2020", gamut: Gamut::Rec2020, curve: Curve::Linear },
	Space { id: "rec2020", label: "Rec.2020 Screen", gamut: Gamut::Rec2020, curve: Curve::Gamma24 },
	Space { id: "rec2100_pq", label: "Rec.2100 PQ", gamut: Gamut::Rec2020, curve: Curve::Pq },
	Space { id: "rec2100_hlg", label: "Rec.2100 HLG", gamut: Gamut::Rec2020, curve: Curve::Hlg },
	Space { id: "adobe_rgb", label: "Adobe RGB (1998)", gamut: Gamut::AdobeRgb, curve: Curve::Adobe },
	Space { id: "prophoto", label: "ProPhoto RGB", gamut: Gamut::ProPhoto, curve: Curve::Gamma18 },
	Space { id: "xyz", label: "CIE XYZ (D65)", gamut: Gamut::Xyz, curve: Curve::Linear },
	Space { id: "aces2065", label: "ACES2065-1", gamut: Gamut::Ap0, curve: Curve::Linear },
	Space { id: "acescg", label: "ACEScg", gamut: Gamut::Ap1, curve: Curve::Linear },
	Space { id: "acescc", label: "ACEScc", gamut: Gamut::Ap1, curve: Curve::AcesCc },
	Space { id: "acescct", label: "ACEScct", gamut: Gamut::Ap1, curve: Curve::AcesCct },
	Space { id: "logc3", label: "ARRI LogC3 (EI 800)", gamut: Gamut::Arri3, curve: Curve::LogC3 },
	Space { id: "logc4", label: "ARRI LogC4", gamut: Gamut::Arri4, curve: Curve::LogC4 },
	Space { id: "slog3", label: "Sony S-Log3 S-Gamut3", gamut: Gamut::SGamut3, curve: Curve::SLog3 },
	Space { id: "slog3_cine", label: "Sony S-Log3 S-Gamut3.Cine", gamut: Gamut::SGamut3Cine, curve: Curve::SLog3 },
	Space { id: "log3g10", label: "RED Log3G10 WideGamut", gamut: Gamut::Red, curve: Curve::Log3G10 },
	Space { id: "vlog", label: "Panasonic V-Log V-Gamut", gamut: Gamut::VGamut, curve: Curve::VLog },
	Space { id: "davinci", label: "DaVinci Intermediate WG", gamut: Gamut::DaVinci, curve: Curve::DaVinci },
	Space { id: "film5", label: "Blackmagic Film Gen 5", gamut: Gamut::Blackmagic5, curve: Curve::Film5 },
	Space { id: "clog2", label: "Canon Log 2 Cinema Gamut", gamut: Gamut::Canon, curve: Curve::CanonLog2 },
	Space { id: "clog3", label: "Canon Log 3 Cinema Gamut", gamut: Gamut::Canon, curve: Curve::CanonLog3 },
	Space { id: "apple_log", label: "Apple Log", gamut: Gamut::Rec2020, curve: Curve::AppleLog },
	Space { id: "log2", label: "Stops round Grey", gamut: Gamut::Rec709, curve: Curve::Log2 },
];
pub fn space(id: &str) -> Option<&'static Space> {
	SPACES.iter().find(|s| s.id == id)
}
impl Space {
	/// Numbers of this space to scene light.
	pub fn light(&self, v: Vec3) -> Vec3 {
		narrow(matrix(self.gamut, Gamut::Rec709)) * v.map(|x| self.curve.decode(x))
	}
	/// Scene light to numbers of this space.
	pub fn numbers(&self, v: Vec3) -> Vec3 {
		(narrow(matrix(Gamut::Rec709, self.gamut)) * v).map(|x| self.curve.encode(x))
	}
}
pub fn narrow(m: DMat3) -> Mat3 {
	m.as_mat3()
}

/// The curves for the card: `curve_out(kind, light) -> numbers`, `curve_in(kind, numbers) -> light`.
pub const WGSL: &str = include_str!("curves.wgsl");
/// Rec.709 light to AP0 and back, used by every ACES view.
pub static TO_AP0: LazyLock<DMat3> = LazyLock::new(|| matrix(Gamut::Rec709, Gamut::Ap0));

#[cfg(test)]
mod tests {
	use super::*;
	const ALL: [Curve; 23] = [
		Curve::Linear, Curve::Srgb, Curve::Gamma22, Curve::Gamma24, Curve::Gamma26, Curve::Rec709, Curve::Pq, Curve::Hlg, Curve::AcesCc, Curve::AcesCct, Curve::LogC3, Curve::LogC4, Curve::SLog3, Curve::Log3G10, Curve::VLog, Curve::DaVinci,
		Curve::Film5, Curve::Gamma18, Curve::Adobe, Curve::Log2, Curve::CanonLog2, Curve::CanonLog3, Curve::AppleLog,
	];
	#[test]
	fn curves_go_there_and_back() {
		for (k, c) in ALL.into_iter().enumerate() {
			assert_eq!(c as usize, k);
			for i in 0..200 {
				let x = 10f32.powf(-4.0 + i as f32 * 0.028);
				let y = c.decode(c.encode(x));
				assert!((x - y).abs() < 2e-4 * x + 4e-6, "{c:?} {x} {y}");
			}
			// no step where two pieces meet
			let mut last = c.encode(1e-5);
			for i in 1..40000 {
				let v = c.encode(1e-5 + i as f32 * 1e-6);
				assert!(v >= last - 1e-6 && v - last < 2e-2, "{c:?} at {i}: {last} {v}");
				last = v;
			}
		}
	}
	#[test]
	fn grey_where_the_makers_say() {
		// middle grey of 18 % as printed in the white papers
		for (c, want) in [(Curve::LogC3, 0.391), (Curve::LogC4, 0.2784), (Curve::SLog3, 420.0 / 1023.0), (Curve::VLog, 0.4233), (Curve::Log3G10, 1.0 / 3.0), (Curve::AcesCct, 0.4135884), (Curve::DaVinci, 0.336043), (Curve::Film5, 0.38356), (Curve::Rec709, 0.409)] {
			assert!((c.encode(0.18) - want).abs() < 6e-4, "{c:?} {}", c.encode(0.18));
		}
		// ST 2084: 100 nits are 0.508078, 10000 nits are 1
		assert!((Curve::Pq.encode(1.0) - 0.508078).abs() < 1e-5 && (Curve::Pq.encode(100.0) - 1.0).abs() < 1e-6);
		assert!((Curve::Hlg.encode(1.0) - 0.5).abs() < 1e-6 && (Curve::Hlg.encode(12.0) - 1.0).abs() < 1e-5);
	}
	#[test]
	fn matrices() {
		// Rec.709 to XYZ as printed in IEC 61966-2-1, ACEScg to Rec.709 with Bradford as used everywhere
		let m = to_xyz(Gamut::Rec709.primaries());
		assert!((m.row(1) - DVec3::new(0.2126, 0.7152, 0.0722)).length() < 1e-4);
		let a = matrix(Gamut::Ap1, Gamut::Rec709);
		assert!((a.row(0) - DVec3::new(1.70505, -0.62179, -0.08326)).length() < 1e-4, "{a}");
		assert!((a.row(2) - DVec3::new(-0.02400, -0.12897, 1.15297)).length() < 1e-4, "{a}");
		for s in SPACES {
			let c = Vec3::new(0.2, 0.5, 0.1);
			assert!((s.light(s.numbers(c)) - c).length() < 1e-4, "{}", s.id);
			if s.gamut != Gamut::Xyz {
				let g = s.numbers(Vec3::splat(0.4));
				assert!(g.max_element() - g.min_element() < 2e-4, "{}: grey is not grey, {g}", s.id);
			}
		}
	}
	/// Numbers of the same transforms from OpenColorIO 2.5.
	fn reference(name: &str) -> Vec<([f32; 3], [f32; 3])> {
		let j: serde_json::Value = serde_json::from_str(include_str!("reference.json")).unwrap();
		serde_json::from_value(j[name].clone()).unwrap()
	}
	#[test]
	fn cameras_like_others_read_them() {
		for (id, name) in [("logc3", "logc3"), ("logc4", "logc4"), ("slog3", "slog3"), ("slog3_cine", "slog3_cine"), ("log3g10", "log3g10"), ("vlog", "vlog"), ("clog2", "clog2"), ("clog3", "clog3"), ("apple_log", "apple"), ("acescct", "acescct")] {
			let s = space(id).unwrap();
			// the reference is in ACES colours; some makers took CAT02 (CIE 159) for the way there. Ours stays at one white.
			let cat02 = DMat3::from_cols(DVec3::new(0.7328, -0.7036, 0.0030), DVec3::new(0.4296, 1.6975, 0.0136), DVec3::new(-0.1624, 0.0061, 0.9834));
			let to = |c| narrow(to_xyz(Gamut::Ap0.primaries()).inverse() * cones(c, D65, D60) * to_xyz(Gamut::Rec709.primaries()));
			let off = [BRADFORD, cat02].map(|c| reference(name).into_iter().map(|(x, want)| (to(c) * s.light(x.into()) - Vec3::from(want)).abs().max_element() / (Vec3::from(want).abs().max_element() + 0.1)).fold(0.0, f32::max));
			assert!(off[0].min(off[1]) < 2e-3, "{id}: {off:?}");
		}
	}
	#[test]
	fn aces() {
		let a2 = aces::screen(100.0, Gamut::Rec709);
		let p3 = aces::screen(100.0, Gamut::P3);
		let hdr = aces::screen(1000.0, Gamut::Rec2020);
		type F<'a> = &'a dyn Fn(Vec3) -> Vec3;
		for (name, f, most, tol) in [("SDR-VIDEO_1.0", &aces::version1 as F, 1.0, 1.5e-3), ("SDR-100nit-REC709_2.0", &|c| a2.run(c), 1.0, 1e-3), ("SDR-100nit-P3-D65_2.0", &|c| p3.run(c), 1.0, 1e-3), ("HDR-1000nit-REC2020_2.0", &|c| hdr.run(c), 10.0, 1e-2)] {
			for (x, want) in reference(name) {
				let clip = |v: Vec3| v.clamp(Vec3::ZERO, Vec3::splat(most));
				let (got, want) = (clip(f(x.into())), clip(want.into()));
				assert!((got - want).abs().max_element() < tol, "{name} {x:?}: {got} {want}");
			}
		}
	}
}
