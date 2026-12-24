//! What can be heard in a sound: beats, loudness.
use super::sound::{Pair, Track, biquad};
use std::ops::Range;

/// Sums of energy in four bands, 100 times a second, and how much each rises.
fn onsets(t: &Track, range: &Range<f64>) -> Vec<f32> {
	let rate = t.rate as f64;
	let hop = (rate / 100.0).round() as usize;
	let n = ((range.end - range.start).max(0.0) * 100.0) as usize;
	let mut low = [biquad("low_pass", t.rate, 150.0), biquad("high_pass", t.rate, 150.0), biquad("high_pass", t.rate, 800.0), biquad("high_pass", t.rate, 4000.0)];
	let mut last = [0.0f32; 4];
	let mut buf = vec![[0.0; 2]; hop];
	let mut out = Vec::with_capacity(n);
	// from a moment before: a sound that begins at once begins with a beat, one that goes on does not
	for i in -4..n as i64 {
		t.read(((range.start + i as f64 / 100.0) * rate) as i64, &mut buf, true);
		let mut sum = 0.0;
		for (b, l) in low.iter_mut().zip(&mut last) {
			let mut v = buf.clone();
			b.run(&mut v);
			let e: f32 = v.iter().map(|p| (p[0] + p[1]).powi(2)).sum::<f32>() / hop as f32;
			// loudness as it is felt; nothing below -60 dB counts
			let e = (e + 1e-6).ln() - 1e-6f32.ln();
			sum += (e - *l).max(0.0);
			*l = e;
		}
		if i >= 0 {
			out.push(sum);
		}
	}
	out
}
/// Seconds of the beats between two times of a sound, and beats per minute (D. Ellis, "Beat Tracking by Dynamic
/// Programming", 2007).
pub fn beats(t: &Track, range: Range<f64>) -> (Vec<f64>, f64) {
	let mut v = onsets(t, &range);
	let n = v.len();
	if n < 100 {
		return (Vec::new(), 0.0);
	}
	// a little smoothing, then the same strength everywhere
	let s: Vec<f32> = (0..n).map(|i| (0..5).map(|k| v.get((i + k).wrapping_sub(2)).copied().unwrap_or(0.0) * [0.1, 0.25, 0.3, 0.25, 0.1][k]).sum()).collect();
	let mean = s.iter().sum::<f32>() / n as f32;
	let dev = (s.iter().map(|x| (x - mean).powi(2)).sum::<f32>() / n as f32).sqrt();
	if dev < 1e-3 {
		return (Vec::new(), 0.0);
	}
	v = s.iter().map(|x| (x - mean) / dev).collect();
	// how like itself it is after so many hundredths of a second; people hear about two beats a second
	let like = |l: usize| v[l..].iter().zip(&v).map(|(a, b)| a * b).sum::<f32>() / (n - l) as f32;
	let score = |l: usize| like(l) * (-0.5 * ((l as f32 / 50.0).log2() / 0.9).powi(2)).exp();
	let top = 200.min(n / 2);
	let Some(l) = (25..top).max_by(|a, b| score(*a).total_cmp(&score(*b))) else { return (Vec::new(), 0.0) };
	// between the steps, over many beats
	let mut period = l as f64;
	for k in 2..=8usize {
		let c = (period * k as f64).round() as usize;
		if c + k >= n / 2 {
			break;
		}
		if let Some(b) = (c - 2..=c + 2).max_by(|a, b| like(*a).total_cmp(&like(*b))) {
			let (x, y, z) = (like(b - 1) as f64, like(b) as f64, like(b + 1) as f64);
			let d = x - 2.0 * y + z;
			let peak = b as f64 + if d.abs() > 1e-9 { (0.5 * (x - z) / d).clamp(-0.5, 0.5) } else { 0.0 };
			period = peak / k as f64;
		}
	}
	let (mut sum, mut back) = (vec![0.0f32; n], vec![usize::MAX; n]);
	for i in 0..n {
		let (a, b) = ((i as f64 - period * 2.0).max(0.0) as usize, (i as f64 - period * 0.5).max(0.0) as usize);
		let mut best = (0.0, usize::MAX);
		for j in a..b {
			let r = ((i - j) as f64 / period).ln() as f32;
			let x = sum[j] - 100.0 * r * r;
			if x > best.0 {
				best = (x, j);
			}
		}
		sum[i] = v[i] + best.0;
		back[i] = best.1;
	}
	let from = n.saturating_sub(period.ceil() as usize + 1);
	let mut i = (from..n).max_by(|a, b| sum[*a].total_cmp(&sum[*b])).unwrap_or(n - 1);
	let mut l = Vec::new();
	loop {
		l.push(range.start + i as f64 / 100.0);
		if back[i] == usize::MAX {
			break;
		}
		i = back[i];
	}
	l.reverse();
	(l, 6000.0 / period)
}
/// Loudness in LUFS, or nothing for silence (ITU-R BS.1770-4: K weighting, blocks of 400 ms, two gates).
pub fn loudness(rate: u32, get: &mut dyn FnMut(&mut [Pair]) -> bool) -> Option<f64> {
	let mut k = [biquad("k_shelf", rate, 0.0), biquad("k_high", rate, 0.0)];
	let step = rate as usize / 10;
	let mut e: Vec<f64> = Vec::new();
	let mut v = vec![[0.0; 2]; step];
	while get(&mut v) {
		k.iter_mut().for_each(|k| k.run(&mut v));
		e.push(v.iter().map(|p| (p[0] as f64).powi(2) + (p[1] as f64).powi(2)).sum::<f64>() / step as f64);
	}
	let blocks: Vec<f64> = e.windows(4).map(|w| w.iter().sum::<f64>() / 4.0).collect();
	let loud = |e: f64| -0.691 + 10.0 * e.max(1e-12).log10();
	let mean = |l: &[f64]| (!l.is_empty()).then(|| l.iter().sum::<f64>() / l.len() as f64);
	let l: Vec<f64> = blocks.into_iter().filter(|e| loud(*e) > -70.0).collect();
	let gate = loud(mean(&l)?) - 10.0;
	mean(&l.into_iter().filter(|e| loud(*e) > gate).collect::<Vec<_>>()).map(loud)
}
#[cfg(test)]
mod tests {
	use super::*;
	use std::f32::consts::TAU;
	#[test]
	fn a_full_sine_is_as_loud_as_the_norm_says() {
		// 997 Hz at 0 dBFS in one channel measures -3.01 LUFS
		for rate in [48000u32, 44100] {
			let mut i = 0;
			let mut get = |v: &mut [Pair]| {
				for p in v.iter_mut() {
					*p = [(i as f32 / rate as f32 * 997.0 * TAU).sin(), 0.0];
					i += 1;
				}
				i < rate as usize * 5
			};
			let l = loudness(rate, &mut get).unwrap();
			assert!((l + 3.01).abs() < 0.05, "{rate}: {l}");
		}
		assert_eq!(loudness(48000, &mut { let mut n = 0; move |v: &mut [Pair]| { v.fill([0.0; 2]); n += 1; n < 40 } }), None);
	}
	#[test]
	fn finds_the_beats_of_a_drum() {
		let _alone = super::super::sound::ALONE.lock();
		let dir = std::env::temp_dir().join(format!("r3d-beats-{}", std::process::id()));
		std::fs::create_dir_all(&dir).unwrap();
		let p = dir.join("drum.wav");
		let rate = 22050u32;
		let bpm = 132.0;
		let gap = 60.0 / bpm;
		let v: Vec<f32> = (0..rate as usize * 16)
			.map(|i| {
				let t = i as f64 / rate as f64 - 0.3;
				let x = t.rem_euclid(gap);
				// a drum on every beat, a quieter one in between
				let y = (t + gap / 2.0).rem_euclid(gap);
				if t < 0.0 { 0.0 } else { ((-x * 30.0).exp() * (x * 90.0 * std::f64::consts::TAU).sin() * 0.8 + (-y * 60.0).exp() * (y * 3000.0).sin() * 0.15) as f32 }
			})
			.collect();
		r3d_video::write_wav(&p, rate, 1, &v, 16).unwrap();
		let t = super::super::sound::track(&p).unwrap();
		let (l, found) = beats(&t, 0.0..16.0);
		assert!((found - bpm).abs() < 0.7, "{found}");
		assert!(l.len() > 30, "{}", l.len());
		for b in &l[1..] {
			let off = (b - 0.3 + gap / 2.0).rem_euclid(gap) - gap / 2.0;
			assert!(off.abs() < 0.025, "beat at {b} is {off} off");
		}
		drop(t);
		super::super::sound::close();
		let _ = std::fs::remove_dir_all(dir);
	}
}
