//! What is heard, against samples worked out by hand.
mod common;
use common::*;
use r3d_comp::seq;
use r3d_core::*;
use serde_json::json;

const RATE: u32 = 48000;
/// Left channel of some frames.
fn hear(s: &Session, from: f64, to: f64) -> Vec<f32> {
	let (v, problems) = seq::sound(&s.doc, from..to, RATE, None);
	assert!(problems.is_empty(), "{problems:?}");
	assert_eq!(v.len(), ((to - from) * 2000.0) as usize * 2);
	v.as_chunks::<2>().0.iter().map(|p| p[0]).collect()
}
#[track_caller]
fn like(a: &[f32], want: impl Fn(usize) -> f32, tol: f32) {
	for (i, v) in a.iter().enumerate() {
		assert!((v - want(i)).abs() <= tol, "sample {i}: {v} instead of {}", want(i));
	}
}
#[test]
fn volumes_fades_and_places() {
	// 2 seconds: 48 frames of 2000 samples, going from 0 to 0.5
	let n = 96000;
	let p = ramp("ramp", RATE, n);
	let r = |i: usize| i as f32 / n as f32 * 0.5;
	let mut s = session();
	run(&mut s, "strip.add_sound", json!({ "path": text(&p), "frame": 11, "name": "r" }));
	assert_eq!(strip(&s, "r").length, 48.0);
	let v = hear(&s, 1.0, 71.0);
	like(&v, |i| if (20000..116000).contains(&i) { r(i - 20000) } else { 0.0 }, 1e-6);
	// half as loud, on the left only half of that
	run(&mut s, "strip.set", json!({ "strips": ["r"], "values": { "volume": 0.5, "pan": 0.5 } }));
	let (v, _) = seq::sound(&s.doc, 11.0..12.0, RATE, None);
	like(&v, |i| r(i / 2) * if i % 2 == 0 { 0.25 } else { 0.5 }, 1e-6);
	// what begins later in its file
	run(&mut s, "strip.set", json!({ "strips": ["r"], "values": { "volume": 1, "pan": 0 } }));
	run(&mut s, "strip.trim", json!({ "strips": ["r"], "edge": "left", "frames": 5 }));
	like(&hear(&s, 16.0, 20.0), |i| r(i + 10000), 1e-6);
	// linear fades of ten frames, with the channel at a half and the whole at a half
	run(&mut s, "strip.fade", json!({ "strips": ["r"], "fade_in": 10, "fade_out": 10 }));
	run(&mut s, "strip.channel", json!({ "channel": 1, "volume": 0.5 }));
	s.doc.active_scene_mut().volume = 0.5;
	let v = hear(&s, 16.0, 59.0);
	like(&v, |i| r(i + 10000) * 0.25 * (i as f32 / 20000.0).min((86000 - i) as f32 / 20000.0).min(1.0), 2e-5);
	run(&mut s, "strip.mute", json!({ "strips": ["r"] }));
	like(&hear(&s, 16.0, 20.0), |_| 0.0, 0.0);
}
#[test]
fn two_sounds_and_keys() {
	let (a, b) = (dir().join("one.wav"), dir().join("two.wav"));
	r3d_video::write_wav(&a, RATE, 1, &vec![0.25; 96000], 32).unwrap();
	r3d_video::write_wav(&b, RATE, 2, &[0.5, -0.25].repeat(96000), 32).unwrap();
	let mut s = session();
	run(&mut s, "strip.add_sound", json!({ "path": text(&a), "frame": 1 }));
	run(&mut s, "strip.add_sound", json!({ "path": text(&b), "frame": 25 }));
	let (v, _) = seq::sound(&s.doc, 24.0..26.0, RATE, None);
	like(&v, |i| if i < 4000 { 0.25 } else if i % 2 == 0 { 0.75 } else { 0.0 }, 1e-6);
	// a crossfade that keeps the loudness: the squares of both add up to one
	run(&mut s, "strip.sound_crossfade", json!({ "strips": ["one", "two"] }));
	let v = hear(&s, 25.0, 49.0);
	let q = std::f32::consts::FRAC_PI_2;
	like(&v, |i| { let t = i as f32 / 48000.0; 0.25 * ((1.0 - t) * q).sin() + 0.5 * (t * q).sin() }, 1e-4);
	// keys on the volume, between two frames
	let mut s = session();
	run(&mut s, "strip.add_sound", json!({ "path": text(&a), "frame": 1 }));
	key(&mut s, "strips/one/volume", &[(1.0, 0.0, "linear"), (11.0, 1.0, "linear")]);
	like(&hear(&s, 1.0, 21.0), |i| 0.25 * (i as f32 / 20000.0).min(1.0), 1e-3);
	// quieter while somebody speaks
	let mut s = session();
	run(&mut s, "strip.add_sound", json!({ "path": text(&a), "frame": 1, "name": "music" }));
	run(&mut s, "strip.add_sound", json!({ "path": text(&b), "frame": 21, "length": 10, "name": "voice" }));
	run(&mut s, "strip.set", json!({ "strips": ["voice"], "values": { "volume": 0 } }));
	run(&mut s, "strip.duck", json!({ "strips": ["music"], "under": ["voice"], "by": 20, "fade": 4 }));
	let v = hear(&s, 1.0, 41.0);
	like(&v[..31700], |_| 0.25, 1e-5);
	like(&v[40300..59700], |_| 0.025, 1e-5);
	like(&v[68300..], |_| 0.25, 1e-5);
	assert!((v[36000] - 0.1375).abs() < 1e-3);
}
#[test]
fn speeds_and_pitch() {
	// two seconds of a 500 Hz tone at another rate than what is asked for
	let p = dir().join("tone.wav");
	let tone = |i: usize, rate: f32, hz: f32| (i as f32 / rate * hz * std::f32::consts::TAU).sin() * 0.5;
	r3d_video::write_wav(&p, 44100, 1, &(0..88200).map(|i| tone(i, 44100.0, 500.0)).collect::<Vec<_>>(), 32).unwrap();
	let mut s = session();
	run(&mut s, "strip.add_sound", json!({ "path": text(&p), "frame": 1, "name": "t" }));
	let v = hear(&s, 1.0, 40.0);
	like(&v[100..], |i| tone(i + 100, 48000.0, 500.0), 2e-3);
	// crossings of zero tell the pitch
	let pitch = |v: &[f32]| v.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count() as f32 / (v.len() as f32 / 48000.0);
	run(&mut s, "strip.speed", json!({ "strips": ["t"], "speed": 2, "keep_pitch": false }));
	assert_eq!(strip(&s, "t").length, 24.0);
	let v = hear(&s, 1.0, 25.0);
	assert!((pitch(&v[500..47000]) - 1000.0).abs() < 4.0, "{}", pitch(&v));
	run(&mut s, "strip.speed", json!({ "strips": ["t"], "speed": 0.5, "keep_pitch": true }));
	assert_eq!(strip(&s, "t").length, 96.0);
	let v = hear(&s, 1.0, 97.0);
	let mid = &v[4000..180000];
	assert!((pitch(mid) - 500.0).abs() < 5.0, "{}", pitch(mid));
	// no holes and no doubling where pieces meet
	for w in mid.chunks(960) {
		let e = (w.iter().map(|x| x * x).sum::<f32>() / w.len() as f32).sqrt();
		assert!((e - 0.3536).abs() < 0.03, "{e}");
	}
	// backwards: the ramp goes down
	let p = ramp("down", RATE, 96000);
	let mut s = session();
	run(&mut s, "strip.add_sound", json!({ "path": text(&p), "frame": 1, "name": "r" }));
	run(&mut s, "strip.reverse", json!({ "strips": ["r"] }));
	like(&hear(&s, 1.0, 40.0)[10..], |i| (96000 - i - 10) as f32 / 96000.0 * 0.5, 2e-3);
}
#[test]
fn the_same_in_pieces() {
	// what the player asks for in small pieces is what a file gets
	let (a, b) = (film("one", [180, 40, 40]), ramp("pieces", 44100, 60000));
	let mut s = session();
	run(&mut s, "strip.add_movie", json!({ "path": text(&a), "frame": 1 }));
	run(&mut s, "strip.add_sound", json!({ "path": text(&b), "frame": 7, "name": "b" }));
	run(&mut s, "strip.speed", json!({ "strips": ["b"], "speed": 0.8 }));
	run(&mut s, "strip.add_modifier", json!({ "strips": ["one Sound"], "kind": "echo", "params": { "delay": 0.05 } }));
	run(&mut s, "strip.add_modifier", json!({ "strips": ["b"], "kind": "equalizer", "params": { "low": 6, "high": -6 } }));
	let (all, _) = seq::sound(&s.doc, 1.0..41.0, RATE, None);
	let mut m = seq::Mixer::new(&s.doc, s.doc.scene, RATE, None);
	m.seek(1.0);
	let mut got = Vec::new();
	let mut k = 0;
	while got.len() < 80000 {
		let mut v = vec![[0.0f32; 2]; ([480, 1000, 77, 256][k % 4]).min(80000 - got.len())];
		m.fill(&mut v);
		got.extend(v);
		k += 1;
	}
	let off = got.as_flattened().iter().zip(&all).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
	assert!(off < 1e-6, "{off}");
	// a film that has a tone is heard
	assert!(got[20000..30000].iter().any(|p| p[0].abs() > 0.2));
}
#[test]
fn metas_and_scenes() {
	let p = ramp("inside", RATE, 96000);
	let mut s = session();
	run(&mut s, "strip.add_sound", json!({ "path": text(&p), "frame": 1, "name": "r" }));
	run(&mut s, "strip.meta_make", json!({ "strips": ["r"] }));
	run(&mut s, "strip.move", json!({ "strips": ["Meta"], "frames": 10 }));
	run(&mut s, "strip.trim", json!({ "strips": ["Meta"], "edge": "left", "frames": 4 }));
	let v = hear(&s, 11.0, 21.0);
	like(&v, |i| if i < 8000 { 0.0 } else { i as f32 / 96000.0 * 0.5 }, 1e-6);
	// the edit of another scene
	let inner = s.doc.scene;
	let sc = Scene { name: "Outer".into(), fps: 24.0, ..Default::default() };
	let outer = s.doc.add(sc);
	s.doc.scenes.get_mut(inner).unwrap().frame_start = 11;
	s.doc.scene = outer;
	let name = s.doc.get(inner).unwrap().name.clone();
	run(&mut s, "strip.add", json!({ "kind": "scene", "source": name, "frame": 101, "params": { "input": "sequencer" } }));
	let v = hear(&s, 101.0, 111.0);
	like(&v, |i| if i < 8000 { 0.0 } else { i as f32 / 96000.0 * 0.5 }, 1e-6);
}
#[test]
fn loudness_is_set() {
	let p = dir().join("quiet.wav");
	r3d_video::write_wav(&p, RATE, 2, &(0..288000).map(|i| ((i / 2) as f32 / 48000.0 * 997.0 * std::f32::consts::TAU).sin() * 0.1).collect::<Vec<_>>(), 32).unwrap();
	let mut s = session();
	run(&mut s, "strip.add_sound", json!({ "path": text(&p), "frame": 1, "name": "q" }));
	// 0 dBFS in both channels is 0 LUFS, a tenth of it is -20
	let j = run(&mut s, "strip.normalize", json!({ "strips": ["q"], "target": -14 }));
	assert_eq!(j["sounds"][0]["loudness"].as_f64(), Some(-20.0));
	assert!((strip(&s, "q").volume - 1.995).abs() < 0.02, "{}", strip(&s, "q").volume);
}
