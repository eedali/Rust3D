//! Clear daylight after Preetham, Shirley and Smits (1999): colour of the sky by direction, and of the sun.
use glam::Vec3;
use parking_lot::Mutex;
use r3d_core::{ColorSpace, Image, Pixels, World};
use rayon::prelude::*;
use std::f32::consts::{PI, TAU};
use std::sync::Arc;

/// Direction to the sun and its light on a surface that faces it.
pub fn sun(w: &World) -> (Vec3, Vec3) {
	let (e, a) = (w.sun_elevation, w.sun_rotation);
	let d = Vec3::new(e.cos() * a.sin(), e.cos() * a.cos(), e.sin());
	// light lost on the way: molecules and haze, by wavelength (650, 550, 450 nm)
	let deg = (PI * 0.5 - e).to_degrees().min(93.0);
	let m = 1.0 / (e.max(0.0).sin() + 0.15 * (93.885 - deg).max(0.1).powf(-1.253));
	let beta = 0.04608 * w.turbidity - 0.04586;
	let t = |l: f32| (-0.008735 * l.powf(-4.08) * m).exp() * (-beta * l.powf(-1.3) * m).exp();
	(d, Vec3::new(t(0.65), t(0.55), t(0.45)) * Vec3::new(1.0, 0.98, 0.95) * 3.2 * (e * 40.0).clamp(0.0, 1.0))
}
fn perez(c: [f32; 5], th: f32, g: f32) -> f32 {
	(1.0 + c[0] * (c[1] / th.cos().max(0.01)).exp()) * (1.0 + c[2] * (c[3] * g).exp() + c[4] * g.cos().powi(2))
}
/// Latitude-longitude picture of the sky, without the sun itself.
pub fn image(w: &World) -> Arc<Image> {
	type Key = [u32; 3];
	static LAST: Mutex<Option<(Key, Arc<Image>)>> = Mutex::new(None);
	let key = [w.sun_elevation, w.sun_rotation, w.turbidity].map(f32::to_bits);
	if let Some((k, i)) = &*LAST.lock()
		&& *k == key
	{
		return i.clone();
	}
	let t = w.turbidity;
	let (s, _) = sun(w);
	let ts = (PI * 0.5 - w.sun_elevation).clamp(0.0, PI * 0.5 - 0.005);
	let cl = [0.1787 * t - 1.4630, -0.3554 * t + 0.4275, -0.0227 * t + 5.3251, 0.1206 * t - 2.5771, -0.0670 * t + 0.3703];
	let cx = [-0.0193 * t - 0.2592, -0.0665 * t + 0.0008, -0.0004 * t + 0.2125, -0.0641 * t - 0.8989, -0.0033 * t + 0.0452];
	let cy = [-0.0167 * t - 0.2608, -0.0950 * t + 0.0092, -0.0079 * t + 0.2102, -0.0441 * t - 1.6537, -0.0109 * t + 0.0529];
	let chi = (4.0 / 9.0 - t / 120.0) * (PI - 2.0 * ts);
	let yz = ((4.0453 * t - 4.9710) * chi.tan() - 0.2155 * t + 2.4192).max(0.1);
	let (a, b, c) = (ts * ts * ts, ts * ts, ts);
	let xz = t * t * (0.00166 * a - 0.00375 * b + 0.00209 * c) + t * (-0.02903 * a + 0.06377 * b - 0.03202 * c + 0.00394) + (0.11693 * a - 0.21196 * b + 0.06052 * c + 0.25886);
	let yy = t * t * (0.00275 * a - 0.00610 * b + 0.00317 * c) + t * (-0.04214 * a + 0.08970 * b - 0.04153 * c + 0.00516) + (0.15346 * a - 0.26756 * b + 0.06670 * c + 0.26688);
	let night = ((w.sun_elevation + 0.1) / 0.1).clamp(0.0, 1.0);
	let (iw, ih) = (512usize, 256usize);
	let px: Vec<f32> = (0..iw * ih)
		.into_par_iter()
		.flat_map_iter(|i| {
			let ph = PI - ((i % iw) as f32 + 0.5) / iw as f32 * TAU;
			let th0 = ((i / iw) as f32 + 0.5) / ih as f32 * PI;
			let th = th0.min(PI * 0.5 - 0.01);
			let d = Vec3::new(th.sin() * ph.cos(), th.sin() * ph.sin(), th.cos());
			let g = d.dot(s).clamp(-1.0, 1.0).acos();
			let f = |c: [f32; 5], z: f32| z * perez(c, th, g) / perez(c, 0.0, ts);
			let (y, cx, cy) = (f(cl, yz).max(0.0), f(cx, xz), f(cy, yy));
			let (x, z) = (cx / cy * y, (1.0 - cx - cy) / cy * y);
			let rgb = Vec3::new(3.2405 * x - 1.5371 * y - 0.4985 * z, -0.9693 * x + 1.8760 * y + 0.0416 * z, 0.0556 * x - 0.2040 * y + 1.0572 * z).max(Vec3::ZERO);
			// kcd/m2 to the scale of the sun above; the ground is a dim mirror of the horizon
			let k = 0.045 * night * if th0 > PI * 0.5 { 0.3 * (1.0 - (th0 / PI - 0.5) * 1.2) } else { 1.0 };
			let c = rgb * k;
			[c.x, c.y, c.z, 1.0]
		})
		.collect();
	let img = Arc::new(Image { name: "sky".into(), width: iw as i32, height: ih as i32, color_space: ColorSpace::Linear, pixels: Pixels::F32(px.into()), ..Default::default() });
	*LAST.lock() = Some((key, img.clone()));
	img
}
