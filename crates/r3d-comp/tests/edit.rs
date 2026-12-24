//! Cutting without a window: what every command does to the strips.
mod common;
use common::*;
use r3d_core::*;
use serde_json::json;

fn three() -> Session {
	let mut s = session();
	color(&mut s, "a", 1, 1, 51);
	color(&mut s, "b", 1, 51, 101);
	color(&mut s, "c", 1, 101, 151);
	s
}
#[test]
fn adds_where_there_is_room() {
	let mut s = three();
	// the channel is taken, so it goes up
	color(&mut s, "d", 1, 40, 60);
	same(&s, &[("a", 1, 1, 51), ("d", 2, 40, 60), ("b", 1, 51, 101), ("c", 1, 101, 151)]);
	assert_eq!(s.doc.active_scene().active_strip, "d");
	// titles go over everything that shows
	run(&mut s, "strip.add", json!({ "kind": "text", "text": "Hello", "frame": 45, "length": 10 }));
	assert_eq!(strip(&s, "Hello").channel, 3);
	assert!(fails(&mut s, "strip.add", json!({ "kind": "txt" })).contains("text"));
	assert!(fails(&mut s, "strip.add", json!({ "kind": "text", "params": { "sizes": 3 } })).contains("size"));
	assert!(fails(&mut s, "strip.add", json!({ "kind": "wipe", "strips": ["a"] })).contains("2 strips"));
	assert!(fails(&mut s, "strip.add", json!({ "kind": "movie" })).contains("strip.add_files"));
	assert!(fails(&mut s, "strip.add_files", json!({ "paths": ["nowhere.mp4"] })).contains("nowhere.mp4"));
}
#[test]
fn moves_and_gives_way() {
	let mut s = three();
	// b cannot lie on c: it goes to the nearest free place
	run(&mut s, "strip.move", json!({ "strips": ["b"], "frames": 20 }));
	same(&s, &[("a", 1, 1, 51), ("b", 1, 51, 101), ("c", 1, 101, 151)]);
	run(&mut s, "strip.move", json!({ "strips": ["b"], "frames": 70 }));
	same(&s, &[("a", 1, 1, 51), ("c", 1, 101, 151), ("b", 1, 151, 201)]);
	run(&mut s, "strip.move", json!({ "strips": ["a"], "frames": 0, "channels": 2 }));
	assert_eq!(strip(&s, "a").channel, 3);
	// down only to the lowest
	run(&mut s, "strip.move", json!({ "strips": ["a"], "channels": -9 }));
	assert_eq!(strip(&s, "a").channel, 1);
	run(&mut s, "strip.move", json!({ "strips": ["*"], "to": 11 }));
	same(&s, &[("a", 1, 11, 61), ("c", 1, 111, 161), ("b", 1, 161, 211)]);
}
#[test]
fn overwrites_and_inserts() {
	let mut s = three();
	color(&mut s, "x", 2, 60, 80);
	let before = s.doc.clone();
	run(&mut s, "strip.move", json!({ "strips": ["x"], "channels": -1, "overlap": "overwrite" }));
	same(&s, &[("a", 1, 1, 51), ("b", 1, 51, 60), ("x", 1, 60, 80), ("b.001", 1, 80, 101), ("c", 1, 101, 151)]);
	assert_eq!(strip(&s, "b.001").offset, 29.0);
	s.doc = before;
	run(&mut s, "strip.move", json!({ "strips": ["x"], "channels": -1, "overlap": "insert" }));
	same(&s, &[("a", 1, 1, 51), ("b", 1, 51, 60), ("x", 1, 60, 80), ("b.001", 1, 80, 121), ("c", 1, 121, 171)]);
	// what is covered completely is gone
	color(&mut s, "y", 5, 55, 130);
	run(&mut s, "strip.move", json!({ "strips": ["y"], "channel": 1, "overlap": "overwrite" }));
	same(&s, &[("a", 1, 1, 51), ("b", 1, 51, 55), ("y", 1, 55, 130), ("c", 1, 130, 171)]);
}
#[test]
fn trims() {
	let mut s = three();
	run(&mut s, "strip.trim", json!({ "strips": ["b"], "edge": "left", "frames": 10 }));
	run(&mut s, "strip.trim", json!({ "strips": ["b"], "frames": -10 }));
	same(&s, &[("a", 1, 1, 51), ("b", 1, 61, 91), ("c", 1, 101, 151)]);
	assert_eq!(strip(&s, "b").offset, 10.0);
	// it stops at its neighbour, and at one frame
	run(&mut s, "strip.trim", json!({ "strips": ["b"], "frames": 500 }));
	assert_eq!(strip(&s, "b").end(), 101.0);
	run(&mut s, "strip.trim", json!({ "strips": ["b"], "edge": "left", "to": 500 }));
	assert_eq!((strip(&s, "b").start, strip(&s, "b").length), (100.0, 1.0));
	// rolling moves only the cut, rippling everything after it
	let mut s = three();
	run(&mut s, "strip.trim", json!({ "strips": ["b"], "edge": "left", "frames": 7, "roll": true }));
	same(&s, &[("a", 1, 1, 58), ("b", 1, 58, 101), ("c", 1, 101, 151)]);
	run(&mut s, "strip.trim", json!({ "strips": ["a"], "frames": -20, "ripple": true }));
	same(&s, &[("a", 1, 1, 38), ("b", 1, 38, 81), ("c", 1, 81, 131)]);
	run(&mut s, "strip.trim", json!({ "strips": ["b"], "edge": "left", "frames": 3, "ripple": true }));
	same(&s, &[("a", 1, 1, 38), ("b", 1, 38, 78), ("c", 1, 78, 128)]);
	assert_eq!(strip(&s, "b").offset, 10.0);
	run(&mut s, "strip.slide", json!({ "strips": ["b"], "frames": 5 }));
	same(&s, &[("a", 1, 1, 43), ("b", 1, 43, 83), ("c", 1, 83, 128)]);
	// selected edges
	run(&mut s, "strip.select", json!({ "strips": ["c"], "part": "left" }));
	run(&mut s, "strip.trim", json!({ "frames": 4 }));
	assert_eq!(strip(&s, "c").start, 87.0);
}
#[test]
fn a_film_cannot_show_more_than_it_has() {
	let p = film("one", [180, 40, 40]);
	let mut s = session();
	run(&mut s, "strip.add_movie", json!({ "path": text(&p), "frame": 1, "skip": 10, "length": 30 }));
	let l = |s: &Session| { let x = strip(s, "one"); (x.start, x.length, x.offset) };
	assert_eq!(l(&s), (1.0, 30.0, 10.0));
	run(&mut s, "strip.trim", json!({ "strips": ["one*"], "frames": 100 }));
	assert_eq!(l(&s), (1.0, 50.0, 10.0));
	assert_eq!(strip(&s, "one Sound").length, 50.0);
	run(&mut s, "strip.trim", json!({ "strips": ["one*"], "edge": "left", "frames": -100 }));
	assert_eq!(l(&s), (-9.0, 60.0, 0.0));
	run(&mut s, "strip.trim", json!({ "strips": ["one"], "frames": 40, "beyond": true }));
	assert_eq!(l(&s).1, 100.0);
	run(&mut s, "strip.trim", json!({ "strips": ["one"], "to": 21 }));
	run(&mut s, "strip.slip", json!({ "strips": ["one"], "frames": 1000 }));
	assert_eq!(l(&s), (-9.0, 30.0, 30.0));
	// the hard half cannot be opened again
	let mut s = session();
	run(&mut s, "strip.add_movie", json!({ "path": text(&p), "frame": 1, "sound": false }));
	run(&mut s, "strip.split", json!({ "frame": 21, "hard": true }));
	run(&mut s, "strip.move", json!({ "strips": ["one.001"], "channels": 1 }));
	run(&mut s, "strip.trim", json!({ "strips": ["one.001"], "edge": "left", "frames": -10 }));
	run(&mut s, "strip.trim", json!({ "strips": ["one"], "frames": 10 }));
	same(&s, &[("one", 1, 1, 21), ("one.001", 2, 21, 61)]);
}
#[test]
fn splits_with_effects_keys_and_links() {
	let mut s = session();
	color(&mut s, "a", 1, 1, 61);
	color(&mut s, "b", 2, 41, 101);
	run(&mut s, "strip.add", json!({ "kind": "cross", "strips": ["a", "b"], "name": "x" }));
	same(&s, &[("a", 1, 1, 61), ("b", 2, 41, 101), ("x", 3, 41, 61)]);
	run(&mut s, "strip.fade", json!({ "strips": ["b"], "fade_in": 5, "fade_out": 6 }));
	key(&mut s, "strips/b/opacity", &[(41.0, 0.0, "linear"), (101.0, 1.0, "linear")]);
	run(&mut s, "strip.split", json!({ "strips": ["a", "b"], "frame": 51 }));
	same(&s, &[("a", 1, 1, 51), ("b", 2, 41, 51), ("x", 3, 41, 51), ("a.001", 1, 51, 61), ("b.001", 2, 51, 101), ("x.001", 3, 51, 61)]);
	assert_eq!(strip(&s, "x").sources, ["a", "b"]);
	assert_eq!(strip(&s, "x.001").sources, ["a.001", "b.001"]);
	assert_eq!((strip(&s, "b").fade_in, strip(&s, "b").fade_out), (5.0, 0.0));
	assert_eq!((strip(&s, "b.001").fade_in, strip(&s, "b.001").fade_out), (0.0, 6.0));
	let sc = s.doc.active_scene();
	let paths: Vec<&str> = s.doc.actions.get(sc.anim.action).unwrap().curves.iter().map(|c| c.path.as_str()).collect();
	for p in ["strips/b/opacity", "strips/b.001/opacity", "strips/x/params/fade", "strips/x.001/params/fade"] {
		assert!(paths.contains(&p), "{p} in {paths:?}");
	}
	// moving takes the keys along, only of what moves
	run(&mut s, "strip.move", json!({ "strips": ["b.001"], "frames": 0, "channels": 3 }));
	run(&mut s, "strip.delete", json!({ "strips": ["a*"] }));
	assert!(!s.doc.active_scene().strips.iter().any(|x| x.name.starts_with('x')), "effects go with what they work on");
	run(&mut s, "strip.move", json!({ "strips": ["b.001"], "frames": 10 }));
	let sc = s.doc.active_scene();
	let c = &s.doc.actions.get(sc.anim.action).unwrap().curves;
	assert_eq!(c.len(), 2);
	assert_eq!(c.iter().find(|c| c.path == "strips/b.001/opacity").unwrap().keys[0].frame, 51.0);
	assert_eq!(c.iter().find(|c| c.path == "strips/b/opacity").unwrap().keys[0].frame, 41.0);
	// films and their sounds stay together, both halves on their own
	let p = film("one", [180, 40, 40]);
	let mut s = session();
	run(&mut s, "strip.add_movie", json!({ "path": text(&p), "frame": 1 }));
	run(&mut s, "strip.split", json!({ "frames": [11, 31] }));
	let links: Vec<i32> = ["one", "one Sound", "one.001", "one Sound.001", "one.002", "one Sound.002"].iter().map(|n| strip(&s, n).link).collect();
	assert!(links[0] == links[1] && links[2] == links[3] && links[4] == links[5] && links[0] != links[2] && links[2] != links[4], "{links:?}");
	assert!(fails(&mut s, "strip.split", json!({ "frame": 11 })).contains("nothing to cut"));
}
#[test]
fn deletes_and_closes_gaps() {
	let mut s = three();
	color(&mut s, "music", 3, 1, 151);
	run(&mut s, "strip.delete", json!({ "strips": ["b"], "ripple": true }));
	same(&s, &[("a", 1, 1, 51), ("music", 3, 1, 151), ("c", 1, 51, 101)]);
	run(&mut s, "strip.delete", json!({ "strips": ["music"] }));
	run(&mut s, "strip.insert_gap", json!({ "frame": 51, "length": 30 }));
	run(&mut s, "strip.move", json!({ "strips": ["a"], "frames": 5 }));
	same(&s, &[("a", 1, 6, 56), ("c", 1, 81, 131)]);
	run(&mut s, "strip.close_gaps", json!({ "frame": 1, "all": true }));
	same(&s, &[("a", 1, 1, 51), ("c", 1, 51, 101)]);
	assert!(fails(&mut s, "strip.close_gaps", json!({ "frame": 1 })).contains("no gap"));
	run(&mut s, "strip.insert_gap", json!({ "frame": 21, "length": 9, "cut": true }));
	same(&s, &[("a", 1, 1, 21), ("a.001", 1, 30, 60), ("c", 1, 60, 110)]);
	// a locked channel stays
	run(&mut s, "strip.channel", json!({ "channel": 1, "lock": true }));
	assert!(fails(&mut s, "strip.move", json!({ "strips": ["a"], "frames": 5 })).contains("locked"));
}
#[test]
fn copies() {
	let mut s = three();
	key(&mut s, "strips/a/opacity", &[(1.0, 0.0, "linear"), (11.0, 1.0, "linear")]);
	run(&mut s, "strip.duplicate", json!({ "strips": ["a", "b"], "frames": 200, "count": 2 }));
	same(&s, &[("a", 1, 1, 51), ("b", 1, 51, 101), ("c", 1, 101, 151), ("a.001", 1, 201, 251), ("b.001", 1, 251, 301), ("a.002", 1, 401, 451), ("b.002", 1, 451, 501)]);
	run(&mut s, "strip.copy", json!({ "strips": ["a"] }));
	run(&mut s, "strip.paste", json!({ "frame": 601 }));
	let c = &s.doc.actions.get(s.doc.active_scene().anim.action).unwrap().curves;
	let first = |n: &str| c.iter().find(|c| c.path == format!("strips/{n}/opacity")).unwrap().keys[0].frame;
	assert_eq!((first("a"), first("a.001"), first("a.002"), first("a.003")), (1.0, 201.0, 401.0, 601.0));
	assert_eq!(strip(&s, "a.003").start, 601.0);
	assert!(strip(&s, "a.003").selected && !strip(&s, "a").selected);
}
#[test]
fn metas() {
	let mut s = three();
	color(&mut s, "t", 2, 41, 61);
	run(&mut s, "strip.meta_make", json!({ "strips": ["b", "t"] }));
	same(&s, &[("a", 1, 1, 51), ("Meta", 2, 41, 101), ("t", 2, 41, 61), ("b", 1, 51, 101), ("c", 1, 101, 151)]);
	// everything inside comes along
	run(&mut s, "strip.move", json!({ "strips": ["Meta"], "frames": 100, "channels": -2 }));
	same(&s, &[("a", 1, 1, 51), ("c", 1, 101, 151), ("Meta", 1, 151, 211), ("t", 2, 151, 171), ("b", 1, 161, 211)]);
	assert_eq!(strip(&s, "Meta").params["origin"].as_f64(), Some(151.0));
	run(&mut s, "strip.meta_open", json!({ "strip": "Meta" }));
	assert_eq!(s.doc.active_scene().open_meta, "Meta");
	color(&mut s, "in", 1, 171, 181);
	assert_eq!((strip(&s, "in").meta.as_str(), strip(&s, "in").channel), ("Meta", 2));
	run(&mut s, "strip.meta_open", json!({ "strip": "-" }));
	run(&mut s, "strip.duplicate", json!({ "strips": ["Meta"] }));
	assert_eq!(s.doc.active_scene().strips.iter().filter(|x| x.meta == "Meta.001").count(), 3);
	run(&mut s, "strip.split", json!({ "strips": ["Meta"], "frame": 181 }));
	assert_eq!(s.doc.active_scene().strips.iter().filter(|x| x.meta == "Meta.002").count(), 3);
	run(&mut s, "strip.speed", json!({ "strips": ["Meta"], "speed": 2 }));
	assert_eq!(strip(&s, "Meta").length, 15.0);
	run(&mut s, "strip.meta_break", json!({ "strips": ["Meta"] }));
	assert_eq!((strip(&s, "t").start, strip(&s, "t").length, strip(&s, "t").speed), (151.0, 10.0, 2.0));
	assert_eq!(strip(&s, "b").start, 156.0);
	run(&mut s, "strip.delete", json!({ "strips": ["Meta.*"] }));
	assert!(!s.doc.active_scene().strips.iter().any(|x| !x.meta.is_empty()));
}
#[test]
fn speeds() {
	let p = film("one", [180, 40, 40]);
	let mut s = session();
	run(&mut s, "strip.add_movie", json!({ "path": text(&p), "frame": 1 }));
	color(&mut s, "next", 2, 61, 81);
	run(&mut s, "strip.speed", json!({ "strips": ["one*"], "speed": 0.5 }));
	// nothing gives way without 'ripple', so it stops at the next one
	assert_eq!((strip(&s, "one").length, strip(&s, "one Sound").length), (60.0, 120.0));
	s.undo();
	run(&mut s, "strip.speed", json!({ "strips": ["one*"], "speed": 0.5, "ripple": true }));
	assert_eq!((strip(&s, "one").length, strip(&s, "next").start), (120.0, 121.0));
	run(&mut s, "strip.speed", json!({ "strips": ["one*"], "speed": -2, "ripple": true }));
	let x = strip(&s, "one");
	assert_eq!((x.length, x.offset, x.speed, strip(&s, "next").start), (30.0, 60.0, -2.0, 31.0));
	run(&mut s, "strip.reverse", json!({ "strips": ["one*"] }));
	let x = strip(&s, "one");
	assert_eq!((x.length, x.offset, x.speed), (30.0, 0.0, 2.0));
	run(&mut s, "strip.speed", json!({ "strips": ["one*"], "speed": 1, "ripple": true }));
	// half as fast from the 21st to the 41st picture, then a picture that stays
	run(&mut s, "strip.retime", json!({ "strips": ["one*"], "from": 21, "to": 41, "speed": 0.5, "ripple": true }));
	let x = strip(&s, "one");
	assert_eq!(x.length, 80.0);
	let t = r3d_comp::seq::time::Timing::new(x);
	assert_eq!([0.0, 20.0, 40.0, 60.0, 80.0].map(|f| t.at(f)), [0.0, 20.0, 30.0, 40.0, 60.0]);
	run(&mut s, "strip.freeze", json!({ "strips": ["one"], "frame": 11, "length": 7, "ripple": true }));
	let t = r3d_comp::seq::time::Timing::new(strip(&s, "one"));
	assert_eq!([9.0, 10.0, 15.0, 17.0, 27.0, 87.0].map(|f| t.at(f)), [9.0, 10.0, 10.0, 10.0, 20.0, 60.0]);
	// trimming keeps what shows
	run(&mut s, "strip.trim", json!({ "strips": ["one"], "edge": "left", "frames": 27 }));
	assert_eq!(r3d_comp::seq::time::Timing::new(strip(&s, "one")).at(40.0), 40.0);
	run(&mut s, "strip.retime_key", json!({ "strips": ["one"], "reset": true }));
	assert!(strip(&s, "one").retime.is_empty());
}
#[test]
fn transitions_follow_the_cut() {
	let mut s = three();
	run(&mut s, "strip.transition", json!({ "strips": ["*"], "kind": "wipe", "length": 10, "params": { "shape": "iris" } }));
	same(&s, &[("a", 1, 1, 51), ("Wipe", 2, 46, 56), ("b", 1, 51, 101), ("Wipe.001", 2, 96, 106), ("c", 1, 101, 151)]);
	run(&mut s, "strip.trim", json!({ "strips": ["b"], "edge": "left", "frames": 6, "roll": true }));
	assert_eq!(strip(&s, "Wipe").start, 52.0);
	run(&mut s, "strip.move", json!({ "strips": ["a", "b", "c", "Wipe*"], "frames": 100 }));
	same(&s, &[("a", 1, 101, 157), ("Wipe", 2, 152, 162), ("b", 1, 157, 201), ("Wipe.001", 2, 196, 206), ("c", 1, 201, 251)]);
	// strips that overlap: the transition is as long as they do
	let mut s = session();
	color(&mut s, "a", 1, 1, 61);
	color(&mut s, "b", 2, 41, 101);
	run(&mut s, "strip.transition", json!({ "strips": ["a", "b"] }));
	run(&mut s, "strip.move", json!({ "strips": ["b"], "frames": 8 }));
	assert_eq!((strip(&s, "Cross Dissolve").start, strip(&s, "Cross Dissolve").end()), (49.0, 61.0));
}
#[test]
fn markers_and_beats() {
	let mut s = session();
	for (n, c) in [("p", 1), ("q", 2), ("r", 3)] {
		color(&mut s, n, c, 1, 31);
	}
	for (i, f) in [1.0, 25.0, 49.0, 61.0, 91.0].into_iter().enumerate() {
		s.doc.active_scene_mut().markers.push(Marker { name: format!("m{i}"), frame: f, ..Default::default() });
	}
	run(&mut s, "strip.to_markers", json!({ "strips": ["r", "p", "q"] }));
	same(&s, &[("r", 3, 1, 25), ("p", 3, 25, 49), ("q", 3, 49, 61)]);
	run(&mut s, "strip.to_markers", json!({ "strips": ["r", "p", "q"], "again": true }));
	same(&s, &[("r", 3, 1, 25), ("p", 3, 25, 49), ("q", 3, 49, 61), ("r.001", 3, 61, 91)]);
	run(&mut s, "strip.split", json!({ "strips": ["*"], "frames": [10, 70] }));
	assert_eq!(s.doc.active_scene().strips.len(), 6);
	run(&mut s, "strip.swap", json!({ "strips": ["p"] }));
	assert_eq!((strip(&s, "p").start, strip(&s, "q").start), (37.0, 25.0));
	run(&mut s, "strip.snap", json!({ "strips": ["q"], "frame": 200 }));
	assert_eq!(strip(&s, "q").start, 200.0);
	run(&mut s, "strip.scene_range", json!({}));
	assert_eq!((s.doc.active_scene().frame_start, s.doc.active_scene().frame_end), (1, 211));
	run(&mut s, "strip.mute", json!({ "strips": ["q"], "others": true }));
	assert!(strip(&s, "p").mute && !strip(&s, "q").mute);
}
#[test]
fn names_find_each_other_again() {
	let mut s = three();
	run(&mut s, "strip.add", json!({ "kind": "glow", "strips": ["b"] }));
	run(&mut s, "strip.add_modifier", json!({ "strips": ["a"], "kind": "mask", "params": { "shape": "strip", "strip": "b" } }));
	key(&mut s, "strips/b/params/angle", &[(1.0, 0.0, "linear")]);
	run(&mut s, "strip.rename", json!({ "strip": "b", "name": "new" }));
	assert_eq!(strip(&s, "Glow").sources, ["new"]);
	assert_eq!(strip(&s, "a").modifiers[0].params["strip"].as_str(), Some("new"));
	assert_eq!(s.doc.actions.get(s.doc.active_scene().anim.action).unwrap().curves[0].path, "strips/new/params/angle");
	let p = format!("scenes/{}/strips/new/opacity", s.doc.active_scene().name);
	run(&mut s, "prop.set", json!({ "path": p, "value": 0.25 }));
	assert_eq!(strip(&s, "new").opacity, 0.25);
	run(&mut s, "strip.set", json!({ "strips": ["a", "new"], "values": { "blend": "screen", "params/color": [1.0, 0.0, 0.0, 1.0] } }));
	assert_eq!((strip(&s, "a").blend, strip(&s, "new").blend), (BlendMode::Screen, BlendMode::Screen));
	assert!(fails(&mut s, "strip.set", json!({ "strips": ["a"], "values": { "start": 3 } })).contains("strip.move"));
	// a saved project opens with everything
	let j = serde_json::to_string(&s.doc.active_scene().strips).unwrap();
	let back: Vec<Strip> = serde_json::from_str(&j).unwrap();
	assert_eq!(back, *s.doc.active_scene().strips);
}
#[test]
fn many_strips_are_quick() {
	let mut s = session();
	let mut l = Vec::new();
	for i in 0..500 {
		l.push(Strip { name: format!("s{i}"), channel: 1 + i % 4, start: (1 + i / 4 * 20) as f64, length: 20.0, ..Default::default() });
	}
	s.doc.active_scene_mut().strips = l.into();
	let t = std::time::Instant::now();
	for _ in 0..20 {
		run(&mut s, "strip.move", json!({ "strips": ["s100"], "frames": 3 }));
	}
	println!("500 strips, moving one: {:.2} ms", t.elapsed().as_secs_f64() * 50.0);
	let t = std::time::Instant::now();
	run(&mut s, "strip.move", json!({ "strips": ["s1*"], "frames": 3 }));
	println!("moving 111: {:.2} ms", t.elapsed().as_secs_f64() * 1000.0);
}
