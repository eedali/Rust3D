#![cfg(not(windows))]
//! Films that come from elsewhere, made with the ffmpeg that reads them.
use r3d_video::{Codec, Options, Reader, SoundReader, Writer};
use std::path::{Path, PathBuf};
use std::process::Command;

const W: usize = 160;
const H: usize = 90;
/// Eight squares tell the number.
fn stamp(n: usize) -> Vec<u8> {
	(0..W * H).flat_map(|i| [if n >> (i % W * 8 / W) & 1 == 1 { 235 } else { 16 }; 3]).collect()
}
fn number(rgb: &[u8], w: usize, h: usize) -> usize {
	(0..8).filter(|b| rgb[(h / 2 * w + (b * 2 + 1) * w / 16) * 3] > 125).map(|b| 1 << b).sum()
}
/// macOS reads and writes films itself; ffmpeg is for what it does not know, and may be missing.
fn installed() -> bool {
	!cfg!(target_os = "macos") || Command::new("ffmpeg").arg("-version").output().is_ok()
}
struct Folder(PathBuf);
impl Folder {
	fn new(name: &str) -> Folder {
		let d = std::env::temp_dir().join(format!("r3d-ffmpeg-{name}-{}", std::process::id()));
		std::fs::create_dir_all(&d).unwrap();
		Folder(d)
	}
	/// 100 pictures, 24 a second, with a tone.
	fn film(&self) -> PathBuf {
		let p = self.0.join("a.mp4");
		let mut w = Writer::create(&p, W, H, 24.0, &Options { hardware: false, sound: Some((48000, 1)), ..Default::default() }).unwrap();
		(0..100).for_each(|n| w.frame(&stamp(n)).unwrap());
		w.sound(&(0..200_000).map(|i| (i as f32 * 440.0 * std::f32::consts::TAU / 48000.0).sin() * 0.5).collect::<Vec<_>>()).unwrap();
		w.finish().unwrap();
		p
	}
	fn made(&self, name: &str, before: &str, from: &Path, after: &str) -> PathBuf {
		let p = self.0.join(name);
		assert!(Command::new("ffmpeg").args(["-v", "error", "-y"]).args(before.split_whitespace()).arg("-i").arg(from).args(after.split_whitespace()).arg(&p).status().unwrap().success());
		p
	}
}
impl Drop for Folder {
	fn drop(&mut self) {
		let _ = std::fs::remove_dir_all(&self.0);
	}
}
fn every_picture_is_found(p: &Path) {
	let mut r = Reader::open(p).unwrap();
	for n in [0, 50, 51, 52, 20, 99, 98, 0, 75] {
		let mut l = Vec::new();
		assert!(r.to(n, n - 3, &mut |i, f| l.push((i, number(&f.to_rgb(), W, H) as i64))).unwrap(), "{n} in {}", p.display());
		assert!(l.iter().all(|x| x.0 == x.1), "{l:?} in {}", p.display());
		assert_eq!((l.last().unwrap().0, r.index()), (n, Some(n)));
		let (_, v) = r.at(n as f64 / 24.0).unwrap().unwrap();
		assert_eq!(number(&v, W, H) as i64, n, "at a time in {}", p.display());
	}
	// behind the end the last one is shown
	for n in [105, 5000] {
		let mut last = None;
		assert!(!r.to(n, n, &mut |i, f| last = Some((i, number(&f.to_rgb(), W, H)))).unwrap());
		assert_eq!(last, Some((99, 99)), "{n} in {}", p.display());
	}
	let near = r.near(3.0).unwrap().unwrap();
	assert!(number(&near.to_rgb(), W, H) <= 72);
	assert!(r.near(900.0).unwrap().is_some());
	let end = Reader::end(p).unwrap();
	assert!((end - 100.0 / 24.0).abs() < 0.003, "{end} in {}", p.display());
}
#[test]
fn pictures_are_found_in_every_kind_of_file() {
	let d = Folder::new("kinds");
	let a = d.film();
	every_picture_is_found(&a);
	let odd = d.0.join("-100% [x]: 'y'.mp4");
	std::fs::copy(&a, &odd).unwrap();
	every_picture_is_found(&odd);
	if !installed() {
		return;
	}
	// pictures that need later ones, far between those that need none
	let b = d.made("b.mkv", "", &a, "-c:v libx264 -bf 3 -g 250 -c:a copy");
	every_picture_is_found(&b);
	// its clock begins somewhere, and with the sound
	every_picture_is_found(&d.made("c.ts", "", &b, "-c copy"));
	// ten bits, and all colours for every pixel
	every_picture_is_found(&d.made("d.mov", "", &a, "-c:v prores_ks -c:a copy"));
}
#[test]
fn hevc_there_and_back() {
	let d = Folder::new("hevc");
	for hardware in [true, false] {
		let p = d.0.join("h.mp4");
		let mut w = Writer::create(&p, 320, 180, 23.976, &Options { codec: Codec::Hevc, hardware, ..Default::default() }).unwrap();
		(0..20).for_each(|i| w.frame(&[(i * 10) as u8; 320 * 180 * 3]).unwrap());
		w.finish().unwrap();
		let mut r = Reader::open(&p).unwrap();
		assert!((r.info.fps - 24000.0 / 1001.0).abs() < 1e-6 && r.info.sound.is_none());
		let (_, v) = r.at(15.0 / r.info.fps).unwrap().unwrap();
		assert!(v.iter().all(|c| c.abs_diff(150) < 4), "{}", v[0]);
	}
}
#[test]
fn lying_pictures_are_turned() {
	if !installed() {
		return;
	}
	let d = Folder::new("turned");
	let a = d.film();
	for (turn, w, h) in [(90, H, W), (180, W, H), (-90, H, W)] {
		let p = d.made(&format!("t{turn}.mp4"), &format!("-display_rotation {turn}"), &a, "-c copy");
		let mut r = Reader::open(&p).unwrap();
		assert_eq!((r.info.width, r.info.height), (w, h));
		let (_, v) = r.at(5.0 / 24.0).unwrap().unwrap();
		let other = std::fs::read(d.made("t.rgb", "-ss 0.2083", &p, "-frames:v 1 -f rawvideo -pix_fmt rgb24")).unwrap();
		assert_eq!(v.len(), other.len());
		let off = v.iter().zip(&other).map(|(a, b)| a.abs_diff(*b) as u64).sum::<u64>() / v.len() as u64;
		assert!(off < 4, "turned by {turn}: {off}");
	}
}
#[test]
fn a_late_sound_begins_late() {
	if !installed() {
		return;
	}
	let d = Folder::new("late");
	let a = d.film();
	let p = d.0.join("l.mp4");
	assert!(Command::new("ffmpeg").args(["-v", "error", "-y", "-i"]).arg(&a).args(["-itsoffset", "0.5", "-i"]).arg(&a).args(["-map", "0:v", "-map", "1:a", "-c", "copy"]).arg(&p).status().unwrap().success());
	for (p, from) in [(&a, 0), (&p, 24000)] {
		let (rate, n, v) = Reader::sound(p).unwrap().unwrap();
		assert_eq!((rate, n), (48000, 1));
		let first = v.iter().position(|s| s.abs() > 0.05).unwrap();
		assert!(first.abs_diff(from) < 100, "begins at {first}, not {from}");
	}
	// MP3 has no reader of its own here
	let mut s = SoundReader::open(&d.made("s.mp3", "", &a, "-vn")).unwrap().unwrap();
	let mut n = 0;
	while let Some(v) = s.next().unwrap() {
		n += v.len();
	}
	assert!(n.abs_diff(200_000) < 3000, "{n}");
}
#[test]
fn what_is_no_film_is_said() {
	let d = Folder::new("no");
	let p = d.0.join("x.mp4");
	std::fs::write(&p, "this is a letter").unwrap();
	let e = format!("{:#}", Reader::open(&p).err().unwrap());
	assert!(e.contains("is no film this computer can read"), "{e}");
	// a list that wants something from the net
	std::fs::write(&p, "#EXTM3U\n#EXT-X-TARGETDURATION:1\n#EXTINF:1,\nhttp://127.0.0.1:9/a.ts\n#EXT-X-ENDLIST\n").unwrap();
	assert!(Reader::open(&p).and_then(|mut r| r.next()).is_err());
	// one that is given up leaves nothing beside it
	let mut w = Writer::create(&d.0.join("g.mp4"), W, H, 24.0, &Options { sound: Some((48000, 1)), ..Default::default() }).unwrap();
	w.frame(&stamp(1)).unwrap();
	w.sound(&[0.0; 4800]).unwrap();
	assert!(w.frame(&[0; 3]).is_err());
	drop(w);
	assert_eq!(std::fs::read_dir(&d.0).unwrap().count(), 1);
	assert!(Writer::create(&d.0.join("no\0name.mp4"), W, H, 24.0, &Options::default()).is_err());
}
