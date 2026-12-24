//! Made-up pictures that move in a known way.
use glam::{Mat2, Vec2};
use r3d_core::TrackModel;
use r3d_track::follow::{Look, Pose};
use r3d_track::gray::{Gray, Levels, corners};

const W: usize = 960;
const H: usize = 540;
/// Something with structure in every size: soft spots.
fn spots(p: Vec2) -> f32 {
	let mut v = 0.4;
	for (i, size) in [90.0f32, 37.0, 15.0].into_iter().enumerate() {
		let q = p / size;
		let c = q.floor();
		for y in -1..=1 {
			for x in -1..=1 {
				let g = c + Vec2::new(x as f32, y as f32);
				let h = |k: f32| { ((g.x * 127.1 + g.y * 311.7 + k + i as f32 * 53.0).sin() * 43758.547).rem_euclid(1.0) };
				let m = g + Vec2::new(h(0.0), h(17.3));
				v += (h(5.1) - 0.5) * 0.6 * (-(q - m).length_squared() * 7.0).exp();
			}
		}
	}
	v
}
/// The picture after everything has turned, grown and moved about the middle, with noise of its own.
fn picture(p: &dyn Fn(Vec2) -> Vec2, gain: f32, noise: f32, seed: u32) -> Levels {
	let mut v = vec![0.0; W * H];
	for y in 0..H {
		for x in 0..W {
			let mut r = (x as u32).wrapping_mul(0x9e37_79b9) ^ (y as u32).wrapping_mul(0x85eb_ca6b) ^ seed.wrapping_mul(0xc2b2_ae35);
			r = (r ^ (r >> 15)).wrapping_mul(0x2c1b_3c6d);
			r = (r ^ (r >> 12)).wrapping_mul(0x297a_2d39);
			let n = ((r ^ (r >> 15)) >> 8) as f32 / (1 << 24) as f32 - 0.5;
			v[y * W + x] = spots(p(Vec2::new(x as f32, y as f32))) * gain + n * noise;
		}
	}
	Levels::new(Gray { w: W, h: H, v }, 4)
}
#[test]
fn points_are_found_again_to_a_small_part_of_a_pixel() {
	let mid = Vec2::new(W as f32, H as f32) * 0.5;
	let first = picture(&|p| p, 1.0, 0.03, 1);
	let list = corners(&first.0[0], 40, 60.0, 0.02, 60, &[]);
	assert!(list.len() > 40, "{}", list.len());
	for (i, (p, _)) in list.iter().enumerate() {
		assert!(list[..i].iter().all(|q| q.0.distance(*p) > 58.0));
	}
	let (turn, grow, shift) = (0.12f32, 1.08f32, Vec2::new(17.3, -9.6));
	let m = Mat2::from_angle(turn) * grow;
	let second = picture(&move |p| m.inverse() * (p - mid - shift) + mid, 0.8, 0.03, 2);
	let (mut found, mut worst, mut sum) = (0, 0.0f32, 0.0);
	for (p, _) in &list {
		let look = Look::new(&first, &Pose { at: *p, shape: Mat2::IDENTITY }, 14.0, TrackModel::LocationRotationScale).unwrap();
		let want = m * (*p - mid) + mid + shift;
		if want.x < 20.0 || want.y < 20.0 || want.x > W as f32 - 20.0 || want.y > H as f32 - 20.0 {
			continue;
		}
		if let Some((q, s)) = look.find(&second, &Pose { at: want + Vec2::new(11.0, -8.0), shape: Mat2::IDENTITY }, 30.0, 0.95) {
			let d = q.at.distance(want);
			assert!(d < 1.0, "{p} was found {d} pixels off, alike {s}");
			assert!((q.shape.x_axis.length() / grow - 1.0).abs() < 0.03 && (q.shape.x_axis.y.atan2(q.shape.x_axis.x) - turn).abs() < 0.03, "{}", q.shape);
			(found, worst, sum) = (found + 1, worst.max(d), sum + d);
		}
	}
	println!("{found} of {}, mean {:.3} px, worst {worst:.3} px", list.len(), sum / found as f32);
	assert!(found as f32 > list.len() as f32 * 0.7 && sum / (found as f32) < 0.08);
	// something that is not there is not found; soft spots look much like each other, so the likeness has to be high
	let other = picture(&|p| p + Vec2::splat(5000.0), 1.0, 0.03, 3);
	let wrong = list.iter().filter(|(p, _)| Look::new(&first, &Pose { at: *p, shape: Mat2::IDENTITY }, 14.0, TrackModel::Location).unwrap().find(&other, &Pose { at: *p, shape: Mat2::IDENTITY }, 30.0, 0.95).is_some()).count();
	assert!(wrong * 10 <= list.len(), "{wrong}");
}
