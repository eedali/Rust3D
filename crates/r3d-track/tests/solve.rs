//! Cameras that never were: points in space are put on pictures by a known camera, and the solver has to find it again.
use glam::{DMat3, DVec2, DVec3};
use r3d_track::solve::{Ask, Eye, Found, Free, Glass, camera};

struct Dice(u64);
impl Dice {
	fn one(&mut self) -> f64 {
		self.0 = self.0.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(0x1405_7b7e_f767_814f);
		(self.0 >> 11) as f64 / (1u64 << 53) as f64
	}
	fn both(&mut self) -> f64 {
		self.one() * 2.0 - 1.0
	}
	fn normal(&mut self) -> f64 {
		(0..12).map(|_| self.one()).sum::<f64>() - 6.0
	}
}
const SIZE: DVec2 = DVec2::new(1920.0, 1080.0);
fn look(from: DVec3, to: DVec3) -> Eye {
	let z = (to - from).normalize();
	let x = z.cross(DVec3::Z).normalize();
	let r = DMat3::from_cols(x, z.cross(x), z).transpose();
	Eye { r, t: -(r * from) }
}
struct Film {
	ask: Ask,
	eyes: Vec<Eye>,
	points: Vec<DVec3>,
}
/// Tracks as a film would give them: noise, points that leave the picture, points that get lost and never come back.
fn film(true_glass: Glass, eyes: Vec<Eye>, points: Vec<DVec3>, noise: f64, life: usize) -> Film {
	let mut dice = Dice(11);
	let tracks = points.iter().map(|p| {
		let begin = if life >= eyes.len() { 0 } else { (dice.one() * eyes.len() as f64) as usize };
		let begin = begin.saturating_sub(life / 2);
		let v: Vec<(usize, DVec2)> = (begin..(begin + life).min(eyes.len())).filter_map(|f| {
			let q = eyes[f].see(*p);
			let u = true_glass.pixel(q.truncate() / q.z) + DVec2::new(dice.normal(), dice.normal()) * noise;
			(q.z > 0.1 && u.x > 0.0 && u.y > 0.0 && u.x < SIZE.x && u.y < SIZE.y).then_some((f, u))
		}).collect();
		(v, 1.0)
	}).collect();
	let ask = Ask { tracks, frames: eyes.len(), glass: true_glass, free: Free { focal: false, center: false, bend: 0 }, tripod: false, any_lens: false, begin: None, drop: true };
	Film { ask, eyes, points }
}
/// Place and turn of all cameras against the true ones after the first is put on its place and the size is made equal:
/// largest distance as a share of the way, largest angle in degrees.
fn compare(f: &Film, g: &Found) -> (f64, f64) {
	let on: Vec<usize> = (0..f.eyes.len()).filter(|i| g.eyes[*i].is_some()).collect();
	assert!(on.len() * 10 >= f.eyes.len() * 9, "{} of {} frames", on.len(), f.eyes.len());
	let (a, b) = (on[0], *on.iter().max_by(|a, b| f.eyes[**a].place().distance(f.eyes[on[0]].place()).total_cmp(&f.eyes[**b].place().distance(f.eyes[on[0]].place()))).unwrap());
	let eye = |i: usize| g.eyes[i].unwrap();
	let way = f.eyes[a].place().distance(f.eyes[b].place());
	let k = way / eye(a).place().distance(eye(b).place());
	// solution to world
	let r = f.eyes[a].r.transpose() * eye(a).r;
	let to = |p: DVec3| f.eyes[a].place() + r * (p - eye(a).place()) * k;
	let far = on.iter().map(|i| to(eye(*i).place()).distance(f.eyes[*i].place())).fold(0.0, f64::max) / way;
	let angle = on.iter().map(|i| { let d = (eye(*i).r * r.transpose()) * f.eyes[*i].r.transpose(); ((d.x_axis.x + d.y_axis.y + d.z_axis.z - 1.0) * 0.5).clamp(-1.0, 1.0).acos().to_degrees() }).fold(0.0, f64::max);
	let p: Vec<f64> = g.points.iter().zip(&f.points).filter_map(|(a, b)| Some(to((*a)?).distance(*b))).collect();
	assert!(p.len() * 10 >= f.points.len() * 7, "{} of {} points", p.len(), f.points.len());
	(far, angle)
}
fn cloud(n: usize, size: DVec3) -> Vec<DVec3> {
	let mut d = Dice(5);
	(0..n).map(|_| DVec3::new(d.both(), d.both(), d.both()) * size).collect()
}
fn walk(n: usize) -> Vec<Eye> {
	(0..n).map(|i| { let t = i as f64 / (n - 1) as f64; look(DVec3::new(-2.0 + 4.0 * t, -9.0 + t, 1.5 + (t * 5.0).sin() * 0.3), DVec3::new(0.3 * t, 0.0, 0.2)) }).collect()
}
const GLASS: Glass = Glass { f: 1500.0, c: DVec2::new(960.0, 540.0), k: DVec3::ZERO };
fn show(name: &str, t: std::time::Instant, g: &Found) {
	println!("{name}: {:.0} ms, error {:.3} px, f {:.1}, c {:.1}, k {:.4}, begin {:?}, {} cameras, {} points", t.elapsed().as_secs_f64() * 1e3, g.error, g.glass.f, g.glass.c, g.glass.k, g.begin, g.eyes.iter().flatten().count(), g.points.iter().flatten().count());
}

#[test]
fn a_walk_round_things_with_a_known_lens() {
	let f = film(GLASS, walk(60), cloud(80, DVec3::new(3.0, 2.0, 2.0)), 0.2, 40);
	let t = std::time::Instant::now();
	let g = camera(&f.ask, &|_| {}).unwrap();
	show("known lens", t, &g);
	let (far, angle) = compare(&f, &g);
	println!("  off by {:.3} % of the way, {angle:.4} degrees", far * 100.0);
	assert!(g.error < 0.35 && far < 0.01 && angle < 0.15);
	// without noise it is exact
	let f = film(GLASS, walk(30), cloud(40, DVec3::new(3.0, 2.0, 2.0)), 0.0, 100);
	let g = camera(&f.ask, &|_| {}).unwrap();
	let (far, angle) = compare(&f, &g);
	assert!(g.error < 1e-3 && far < 1e-4 && angle < 1e-2, "{} {far} {angle}", g.error);
}
#[test]
fn the_lens_is_found_too() {
	let real = Glass { f: 1240.0, k: DVec3::new(-0.09, 0.02, 0.0), ..GLASS };
	let mut f = film(real, walk(80), cloud(120, DVec3::new(4.0, 3.0, 2.5)), 0.15, 50);
	f.ask.glass = Glass { f: 1866.0, ..GLASS };
	f.ask.any_lens = true;
	f.ask.free = Free { focal: true, center: false, bend: 2 };
	let t = std::time::Instant::now();
	let g = camera(&f.ask, &|_| {}).unwrap();
	show("unknown lens", t, &g);
	let (far, angle) = compare(&f, &g);
	println!("  off by {:.3} % of the way, {angle:.4} degrees", far * 100.0);
	assert!(g.error < 0.3 && (g.glass.f / 1240.0 - 1.0).abs() < 0.01 && far < 0.02 && angle < 0.3);
}
#[test]
fn a_flat_wall() {
	let f = film(GLASS, walk(40), cloud(50, DVec3::new(3.0, 0.0, 2.0)), 0.1, 100);
	let t = std::time::Instant::now();
	let g = camera(&f.ask, &|_| {}).unwrap();
	show("flat", t, &g);
	let (far, angle) = compare(&f, &g);
	println!("  off by {:.3} % of the way, {angle:.4} degrees", far * 100.0);
	assert!(g.error < 0.2 && far < 0.02 && angle < 0.3);
}
#[test]
fn a_camera_on_a_tripod() {
	let real = Glass { f: 1100.0, ..GLASS };
	let eyes: Vec<Eye> = (0..70).map(|i| { let t = i as f64 / 69.0; let a = -0.5 + t; look(DVec3::ZERO, DVec3::new(a.sin(), a.cos(), 0.15 * (t * 6.0).sin())) }).collect();
	let mut points = cloud(200, DVec3::splat(8.0));
	points.retain(|p| p.y > 2.0 && p.x.abs() < p.y * 1.5);
	let mut f = film(real, eyes, points, 0.15, 100);
	f.ask.glass.f = 1866.0;
	(f.ask.tripod, f.ask.any_lens, f.ask.free.focal) = (true, true, true);
	let t = std::time::Instant::now();
	let g = camera(&f.ask, &|_| {}).unwrap();
	show("tripod", t, &g);
	assert!(g.error < 0.3 && (g.glass.f / 1100.0 - 1.0).abs() < 0.01, "{}", g.glass.f);
	let e = |i: usize| g.eyes[i].unwrap().r;
	let r = f.eyes[0].r.transpose() * e(0);
	for i in 0..70 {
		let d = (e(i) * r.transpose()) * f.eyes[i].r.transpose();
		let a = ((d.x_axis.x + d.y_axis.y + d.z_axis.z - 1.0) * 0.5).clamp(-1.0, 1.0).acos().to_degrees();
		assert!(a < 0.3, "frame {i} is off by {a} degrees");
	}
}
#[test]
fn tracks_that_slide_are_left_out() {
	let mut f = film(GLASS, walk(50), cloud(80, DVec3::new(3.0, 2.0, 2.0)), 0.2, 100);
	let mut d = Dice(3);
	// one in eight sticks to something that moves by itself
	for t in f.ask.tracks.iter_mut().step_by(8) {
		let v = DVec2::new(d.both(), d.both()) * 4.0;
		t.0.iter_mut().for_each(|s| s.1 += v * s.0 as f64);
	}
	let t = std::time::Instant::now();
	let g = camera(&f.ask, &|_| {}).unwrap();
	show("with sliding ones", t, &g);
	let (far, angle) = compare(&f, &g);
	println!("  off by {:.3} % of the way, {angle:.4} degrees; left out {:?}", far * 100.0, (0..80).filter(|i| g.points[*i].is_none()).collect::<Vec<_>>());
	assert!(g.error < 0.4 && far < 0.01 && angle < 0.15);
	assert!((0..80).step_by(8).filter(|i| g.points[*i].is_some()).count() <= 1);
}
#[test]
fn a_long_film() {
	let eyes: Vec<Eye> = (0..900).map(|i| { let a = i as f64 / 900.0 * 5.0; look(DVec3::new(a.sin() * 9.0, -a.cos() * 9.0, 2.0 + (a * 3.0).sin()), DVec3::new(0.0, 0.0, 0.5)) }).collect();
	let f = film(GLASS, eyes, cloud(500, DVec3::new(3.0, 3.0, 2.0)), 0.2, 160);
	let t = std::time::Instant::now();
	let g = camera(&f.ask, &|_| {}).unwrap();
	show("900 frames, 500 tracks", t, &g);
	let (far, angle) = compare(&f, &g);
	println!("  off by {:.3} % of the way, {angle:.4} degrees", far * 100.0);
	assert!(g.error < 0.4 && far < 0.02 && angle < 0.5);
}
#[test]
fn too_little_says_so() {
	let mut f = film(GLASS, walk(20), cloud(5, DVec3::splat(2.0)), 0.1, 100);
	assert!(camera(&f.ask, &|_| {}).unwrap_err().contains("too few"));
	f.ask.tripod = true;
	let _ = camera(&f.ask, &|_| {});
}
