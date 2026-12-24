//! Add-ons in the window: menu, search, key, box of the last operation, panels, one that hangs, one that is broken, a file
//! that changes, and those of a project that ask first.
use r3d_core::Registry;
use r3d_ui::headless::Headless;
use serde_json::{Value as Json, json};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Nothing, with a word about it, where no Python is installed. One test at a time: there is one wish to stop per process.
fn python() -> Option<MutexGuard<'static, ()>> {
	static ONE: Mutex<()> = Mutex::new(());
	let there = [("py", vec!["-3"]), ("python3", vec![]), ("python", vec![])].into_iter().any(|(p, a)| std::process::Command::new(p).args(a).args(["-c", "import sys; sys.exit(sys.version_info < (3, 9))"]).output().is_ok_and(|o| o.status.success()));
	if !there {
		eprintln!("SKIPPED: this test needs Python 3.9 or newer, and none was found");
	}
	there.then(|| ONE.lock().unwrap_or_else(|e| e.into_inner()))
}
struct Folder(PathBuf);
impl Drop for Folder {
	fn drop(&mut self) {
		let _ = std::fs::remove_dir_all(&self.0);
	}
}
impl Folder {
	fn new(n: &str, files: &[(&str, &str)]) -> Folder {
		let d = std::env::temp_dir().join(format!("r3d-addons-ui-{n}-{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&d);
		std::fs::create_dir_all(d.join("addons")).unwrap();
		let f = Folder(d);
		files.iter().for_each(|(n, t)| f.write(n, t));
		f
	}
	fn write(&self, n: &str, t: &str) {
		std::fs::write(self.0.join("addons").join(format!("{n}.py")), t).unwrap();
	}
}
fn window(f: &Folder, on: &[&str]) -> Headless {
	let mut r = Registry::default();
	r3d_core::commands::register(&mut r);
	r3d_geom::register(&mut r);
	r3d_render::register(&mut r);
	r3d_mcp::register(&mut r);
	r3d_addon::register(&mut r);
	std::fs::write(f.0.join("addons.json"), json!({ "enabled": on }).to_string()).unwrap();
	let mut h = Headless::new(Arc::new(r), None, [1400.0, 900.0], 1.0).unwrap();
	// as the real window: long things run beside it
	h.patient(false);
	h.addons(Some(f.0.clone()));
	h
}
fn over(h: &mut Headless) {
	let p = h.view().expect("a 3D view");
	h.point(p.x, p.y);
}
fn names(h: &mut Headless) -> Vec<String> {
	let mut l = h.session().doc.names(r3d_core::DataKind::Object);
	l.sort();
	l
}
fn count(h: &mut Headless) -> usize {
	names(h).len()
}
/// Go on until something holds.
fn until(h: &mut Headless, what: &str, f: impl Fn(&mut Headless) -> bool) {
	let t = Instant::now();
	while !f(h) {
		assert!(t.elapsed().as_secs() < 30, "never: {what}; {:?}", h.errors());
		std::thread::sleep(Duration::from_millis(10));
		h.frame(Vec::new());
	}
}

const DOTS: &str = r#"
import r3d

@r3d.command("dots.row", label="Row of Dots", menu="Object/Dots", keys=["object:Ctrl+Alt+R"])
def row(app, number: int = r3d.Num(3, min=1, max=9), on: r3d.Object = "", loud: bool = False):
    """Make some dots."""
    if number == 7:
        raise ValueError("seven is too many")
    for i in range(number):
        app.object.add_empty(name=f"Dot {i}", location=[i, 0, 0])
    return number

@r3d.command("dots.ask", label="Ask for It")
def ask(app, name: str):
    app.object.add_empty(name=name)

@r3d.command("dots.hang", label="Hang")
def hang(app, deaf: bool = True):
    app.object.add_empty(name="Never")
    while True:
        try:
            while True:
                pass
        except BaseException:
            if not deaf:
                raise

@r3d.panel("Dots", needs="active")
def panel(app, ui):
    ui.label(f"{len(app.objects)} things, active is {app.active}")
    ui.prop(f"objects/{app.active}/location")
    with ui.row():
        ui.button("dots.row", "Two", number=2)
        ui.button("dots.row", "Four", number=4)
    ui.fields("dots.ask", "Name It", name="Nobody")

@r3d.panel("Dots of the Object", editor="properties", tab="object")
def more(app, ui):
    with ui.box("Inside"):
        ui.button("dots.gone")
        ui.label("one of the properties")
"#;

#[test]
fn a_command_in_menus_search_keys_and_the_last_operation() {
	let Some(_one) = python() else { return };
	let f = Folder::new("menu", &[("dots", DOTS)]);
	let mut h = window(&f, &["dots"]);
	over(&mut h);
	// the menu of the 3D view, with the shortcut beside it
	assert!(h.click_text("Object"));
	assert!(h.click_text("Dots"), "{:?}", h.written());
	assert!(h.written().iter().any(|t| t == "Ctrl+Alt+R"));
	assert!(h.click_text("Row of Dots"));
	assert_eq!(names(&mut h), ["Dot 0", "Dot 1", "Dot 2"], "{:?}", h.errors());
	assert_eq!(h.session().history().0, ["Row of Dots"]);
	// its parameters can be changed afterwards
	assert_eq!(h.last().unwrap().0, "dots.row");
	let at = h.spot("adjust").expect("the box of the last operation");
	h.click(at.x, at.y);
	h.frames(20);
	let p = h.field("number").unwrap();
	h.click(p.x, p.y);
	h.type_text("5");
	h.key("Enter");
	h.settle();
	assert_eq!((count(&mut h), h.session().history().0), (5, vec!["Row of Dots".to_string()]));
	// one that does not work leaves what was there
	let p = h.field("number").unwrap();
	h.click(p.x, p.y);
	h.type_text("7");
	h.key("Enter");
	h.settle();
	assert!(h.errors().iter().any(|e| e.contains("dots.py:8: ValueError: seven is too many")));
	assert_eq!((count(&mut h), h.session().history().0.len()), (5, 1));
	over(&mut h);
	h.key("Ctrl+Z");
	assert_eq!(count(&mut h), 0);
	// search
	h.key("F3");
	h.type_text("row of d");
	h.frames(2);
	h.key("Enter");
	h.settle();
	assert_eq!(count(&mut h), 3);
	// key
	over(&mut h);
	h.key("Ctrl+Alt+R");
	h.settle();
	assert_eq!((count(&mut h), h.session().history().0.len()), (6, 2));
	// what it cannot do without is asked for
	h.key("F3");
	h.type_text("ask for it");
	h.frames(2);
	h.key("Enter");
	h.frames(2);
	let p = h.field("name").unwrap_or_else(|| panic!("{:?} {:?}", h.errors(), h.written()));
	h.click(p.x, p.y);
	h.type_text("Zed");
	assert!(h.click_text("OK"), "{:?} {:?}", h.errors(), h.written());
	h.settle();
	assert!(names(&mut h).contains(&"Zed".to_string()), "{:?}", h.errors());
	assert_eq!(h.errors(), Vec::<String>::new());
}

#[test]
fn panels_show_the_project_and_run_commands() {
	let Some(_one) = python() else { return };
	let f = Folder::new("panels", &[("dots", DOTS)]);
	let mut h = window(&f, &["dots"]);
	h.tab(0);
	assert!(h.text("Dots").is_none(), "it needs an active object");
	h.session().run("object.add_empty", json!({ "name": "First" })).unwrap();
	h.settle();
	assert!(h.click_text("Dots"));
	h.settle();
	assert!(h.text("1 things, active is First").is_some(), "{:?}", h.written());
	assert!(h.click_text("Four"));
	h.settle();
	assert_eq!(count(&mut h), 5, "{:?}", h.errors());
	assert!(h.written().iter().any(|t| t.starts_with("5 things, active is Dot")), "{:?}", h.written());
	assert!(h.click_text("Name It"));
	h.settle();
	assert!(names(&mut h).contains(&"Nobody".to_string()));
	assert_eq!(h.errors(), Vec::<String>::new());
	// a file that changes is taken in without being asked
	f.write("dots", &DOTS.replace("Row of Dots", "Line of Dots").replace("things, active", "items, active"));
	until(&mut h, "the new version", |h| h.session().reg.get("dots.row").is_some_and(|c| c.label == "Line of Dots"));
	h.settle();
	assert!(h.written().iter().any(|t| t.contains("items, active is")), "{:?}", h.written());
	over(&mut h);
	h.key("F3");
	h.type_text("line of d");
	h.frames(2);
	assert!(h.written().iter().any(|t| t.contains("Line of Dots")), "the search knows it");
	h.key("Esc");
	// one that cannot be read any more says so at once, and comes back
	f.write("dots", &DOTS.replace("def row(app,", "def row(app"));
	until(&mut h, "the mistake", |h| h.errors().iter().any(|e| e.contains("dots: dots.py:5: ")));
	assert!(h.session().reg.get("dots.row").is_none());
	// a broken panel says so in its place, and the rest goes on
	f.write("dots", &DOTS.replace("len(app.objects)", "len(app.nothing)"));
	until(&mut h, "an error", |h| h.written().iter().any(|t| t.contains("TypeError")));
	assert!(h.session().run("dots.row", json!({})).is_ok());
	// in the properties, where a command that is not there is no accident
	h.only("properties", Json::Null);
	h.properties("object");
	h.settle();
	assert!(h.text("one of the properties").is_some() && h.text("dots.gone").is_some(), "{:?}", h.written());
}

#[test]
fn one_that_hangs_does_not_stop_the_window() {
	let Some(_one) = python() else { return };
	let f = Folder::new("hang", &[("dots", DOTS)]);
	let mut h = window(&f, &["dots"]);
	h.session().run("object.add_empty", json!({ "name": "First" })).unwrap();
	over(&mut h);
	for deaf in [false, true] {
		h.key("F3");
		h.type_text("Hang");
		h.frames(2);
		let t = Instant::now();
		h.key("Enter");
		assert!(t.elapsed().as_millis() < 1500, "the window goes on: {:?}", t.elapsed());
		assert!(h.working());
		std::thread::sleep(Duration::from_millis(300));
		h.frames(3);
		assert!(h.text("Stop").is_some(), "{:?}", h.written());
		h.key("Esc");
		until(&mut h, "the end of it", |h| !h.working());
		// the same words twice in two seconds are one message, but two lines of the log
		let stopped = h.session().log.iter().filter(|l| l.id == "dots.hang" && l.error.as_ref().is_some_and(|e| e.contains("stopped"))).count();
		assert_eq!(stopped, 1 + deaf as usize);
		assert_eq!(names(&mut h), ["First"]);
	}
	// and Python is there again
	h.key("Ctrl+Alt+R");
	h.settle();
	assert_eq!(count(&mut h), 4, "{:?}", h.errors());
}

#[test]
fn agents_and_scripts_run_them_beside_the_window() {
	let Some(_one) = python() else { return };
	let f = Folder::new("agent", &[("dots", DOTS)]);
	let mut h = window(&f, &["dots"]);
	let port = h.agents().unwrap();
	let ask = move |q: Json| std::thread::spawn(move || r3d_mcp::client(Some(port)).unwrap().ask(&q).unwrap().unwrap());
	let call = |id: &str, p: Json| json!({ "id": 1, "method": "tools/call", "params": { "name": "command_run", "arguments": { "id": id, "params": p } } });
	let wait = |h: &mut Headless, t: std::thread::JoinHandle<Json>| {
		let begin = Instant::now();
		while !t.is_finished() {
			assert!(begin.elapsed().as_secs() < 30);
			h.frame(Vec::new());
			std::thread::sleep(Duration::from_millis(3));
		}
		t.join().unwrap()
	};
	let r = wait(&mut h, ask(call("dots.row", json!({ "number": 2 }))));
	assert_eq!(r["result"]["content"][0]["text"], "2", "{r}");
	assert_eq!((count(&mut h), h.session().history().0), (2, vec!["Row of Dots".to_string()]));
	// one that hangs: the person at the window can stop it, and the agent is told
	let t = ask(call("dots.hang", json!({})));
	until(&mut h, "work", |h| h.working());
	std::thread::sleep(Duration::from_millis(100));
	h.key("Esc");
	let r = wait(&mut h, t);
	assert_eq!(r["result"]["isError"], true, "{r}");
	assert!(r.to_string().contains("stopped"));
	assert_eq!(count(&mut h), 2);
}

#[test]
fn the_preferences_switch_them() {
	let Some(_one) = python() else { return };
	let f = Folder::new("prefs", &[("dots", DOTS), ("broken", "import r3d\nx = 1 +\n")]);
	let job = Folder::new("prefs-project", &[("theirs", "\"\"\"From somebody else.\"\"\"\nimport r3d\n@r3d.command('theirs.go')\ndef go(app):\n    return 1\n")]);
	let mut h = window(&f, &[]);
	h.only("preferences", Json::Null);
	h.settle();
	let has = |h: &mut Headless, id: &str| h.session().reg.get(id).is_some();
	assert!(!has(&mut h, "dots.row"));
	let press = |h: &mut Headless, n: &str| {
		let p = h.spot(n).unwrap_or_else(|| panic!("no {n}: {:?}", h.written()));
		h.click(p.x, p.y);
		h.settle();
	};
	press(&mut h, "add-on dots");
	assert!(has(&mut h, "dots.row"), "{:?}", h.errors());
	press(&mut h, "add-on broken");
	assert!(h.errors().iter().any(|e| e.contains("broken.py:2: ")));
	assert!(h.written().iter().any(|t| t.contains("broken.py:2: ")), "it says so where one looks");
	press(&mut h, "add-on dots");
	assert!(!has(&mut h, "dots.row"));
	// a new one, further down the page
	h.wheel(-30.0);
	h.frames(20);
	press(&mut h, "add-on name");
	h.type_text("my own");
	h.frames(1);
	assert!(h.click_text("New Add-on"));
	h.settle();
	assert!(has(&mut h, "my_own.row"), "{:?}", h.errors());
	// those of a project
	let file = job.0.join("a.r3d");
	h.session().run("file.save", json!({ "path": file })).unwrap();
	h.settle();
	assert!(h.written().iter().any(|t| t.contains("want to run: theirs")), "{:?}", h.written());
	assert!(!has(&mut h, "theirs.go"));
	press(&mut h, "allow theirs");
	assert!(has(&mut h, "theirs.go"), "{:?}", h.errors());
	assert!(h.written().iter().any(|t| t == "From somebody else."));
}

#[test]
fn events_are_told_beside_the_window() {
	let Some(_one) = python() else { return };
	let f = Folder::new("events", &[("ear", "import r3d\n@r3d.on('frame')\ndef c(app, info):\n    app.object.add_empty(name=f\"F{info['frame']:.0f}\")\n@r3d.on('save')\ndef a(app):\n    print('heard it')\n")]);
	let mut h = window(&f, &["ear"]);
	h.session().doc.active_scene_mut().frame = 5.0;
	h.settle();
	assert_eq!(names(&mut h), ["F5"], "{:?}", h.errors());
	let p = f.0.join("a.r3d");
	h.session().run("file.save", json!({ "path": p })).unwrap();
	h.settle();
	assert!(h.session().log.iter().any(|l| l.params == "heard it"));
	h.show("info");
	assert!(h.written().iter().any(|t| t == "heard it"));
	assert!(!h.session().dirty());
}
