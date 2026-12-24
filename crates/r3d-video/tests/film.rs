#![cfg(windows)]
//! A film with sound, written and read again.
use r3d_video::{Codec, Options, Reader, Writer};

fn picture(i: usize, w: usize, h: usize) -> Vec<u8> {
	(0..w * h)
		.flat_map(|p| {
			let (x, y) = ((p % w) as f32 / w as f32, (p / w) as f32 / h as f32);
			let t = i as f32 / 60.0;
			let d = ((x - 0.2 - 0.6 * t).powi(2) + (y - 0.5).powi(2)).sqrt();
			let k = ((0.15 - d) * 60.0).clamp(0.0, 1.0);
			[(x * 220.0 * (1.0 - k) + 240.0 * k) as u8, (y * 200.0 * (1.0 - k) + 60.0 * k) as u8, (90.0 + 100.0 * t) as u8]
		})
		.collect()
}
fn psnr(a: &[u8], b: &[u8]) -> f64 {
	let e = a.iter().zip(b).map(|(a, b)| (*a as f64 - *b as f64).powi(2)).sum::<f64>() / a.len() as f64;
	10.0 * (255.0f64 * 255.0 / e.max(1e-9)).log10()
}
fn film(codec: Codec, hardware: bool, (w, h): (usize, usize)) {
	let dir = std::env::temp_dir().join(format!("r3d-video-{}", std::process::id()));
	let p = dir.join(format!("a{codec:?}{hardware}{w}.mp4"));
	let o = Options { codec, hardware, sound: Some((48000, 2)), ..Default::default() };
	let mut f = Writer::create(&p, w, h, 30.0, &o).unwrap();
	for i in 0..60 {
		f.frame(&picture(i, w, h)).unwrap();
	}
	let tone: Vec<f32> = (0..48000 * 2).flat_map(|i| { let s = (i as f32 * 440.0 * std::f32::consts::TAU / 48000.0).sin() * 0.5; [s, s] }).collect();
	f.sound(&tone).unwrap();
	f.finish().unwrap();
	let mut r = Reader::open(&p).unwrap();
	assert_eq!((r.info.width, r.info.height), (w, h));
	assert!((r.info.fps - 30.0).abs() < 1e-6 && (r.info.duration - 2.0).abs() < 0.1, "{:?}", r.info);
	let mut n = 0;
	let mut worst = f64::MAX;
	while let Some((t, v)) = r.next().unwrap() {
		assert!((t - n as f64 / 30.0).abs() < 0.002, "frame {n} at {t}");
		worst = worst.min(psnr(&v, &picture(n, w, h)));
		n += 1;
	}
	assert_eq!(n, 60);
	assert!(worst > 36.0, "{worst:.1} dB");
	for i in [40usize, 41, 7, 59, 0] {
		let (_, v) = r.at(i as f64 / 30.0 + 0.001).unwrap().unwrap();
		let q = psnr(&v, &picture(i, w, h));
		assert!(q > 36.0 && q > psnr(&v, &picture((i + 3) % 60, w, h)), "frame {i}: {q:.1} dB");
	}
	let (rate, ch, s) = Reader::sound(&p).unwrap().unwrap();
	assert_eq!((rate, ch), (48000, 2));
	assert!((s.len() as f64 / 96000.0 - 2.0).abs() < 0.1);
	let m = &s[96000..96000 + 9600];
	let rms = (m.iter().map(|v| v * v).sum::<f32>() / m.len() as f32).sqrt();
	assert!((rms - 0.3535).abs() < 0.02, "{rms}");
	println!("{codec:?} hardware {hardware}: {worst:.1} dB, {} kB", std::fs::metadata(&p).unwrap().len() / 1024);
	drop(r);
	let _ = std::fs::remove_file(&p);
	let _ = std::fs::remove_dir(&dir);
}
#[test]
fn h264_on_the_card() {
	film(Codec::H264, true, (640, 362));
}
#[test]
fn h264_on_the_processor() {
	film(Codec::H264, false, (1366, 768));
}
