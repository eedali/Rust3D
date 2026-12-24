//! Add-ons in a session without a window: files written, switched on, run, broken, stopped.
use r3d_core::{Object, Registry, Session, progress};
use r3d_addon::files::home;
use serde_json::{Value as Json, json};
use std::path::{Path, PathBuf};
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
struct Place(PathBuf);
impl Place {
	fn new(n: &str) -> Place {
		let d = std::env::temp_dir().join(format!("r3d-addons-{n}-{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&d);
		std::fs::create_dir_all(d.join("addons")).unwrap();
		Place(d)
	}
	fn write(&self, n: &str, t: &str) -> PathBuf {
		let f = self.0.join("addons").join(n);
		std::fs::create_dir_all(f.parent().unwrap()).unwrap();
		std::fs::write(&f, t).unwrap();
		f
	}
	fn session(&self) -> Session {
		session(&self.0)
	}
}
impl Drop for Place {
	fn drop(&mut self) {
		let _ = std::fs::remove_dir_all(&self.0);
	}
}
fn session(dir: &Path) -> Session {
	let mut r = Registry::default();
	r3d_core::commands::register(&mut r);
	r3d_mcp::register(&mut r);
	r3d_addon::register(&mut r);
	let mut s = Session::new(Arc::new(r));
	r3d_addon::start_in(&mut s, Some(dir.into()), Some(home().expect("the folder python of the repository")), None);
	s
}
fn run(s: &mut Session, id: &str, p: Json) -> Json {
	s.run(id, p).unwrap_or_else(|e| panic!("{id}: {e:#}"))
}
fn wrong(s: &mut Session, id: &str, p: Json) -> String {
	format!("{:#}", s.run(id, p).expect_err(id))
}
fn names(s: &Session) -> Vec<String> {
	let mut l = s.doc.names(r3d_core::DataKind::Object);
	l.sort();
	l
}

const TOOLS: &str = r#"
"""Some tools."""
import r3d

@r3d.command("tools.row", label="Row", menu="Object/Tools", keys=["object:Shift+Alt+R"])
def row(app, count: int = r3d.Num(3, min=1, max=9), name: str = "P"):
    """Make some.
    count: how many
    """
    for i in range(count):
        app.object.add_empty(name=f"{name}{i}", location=[i, 0, 0])
    print("made", count)
    app[f"objects/{name}0/location/2"] = 5
    app.batch(("object.add_empty", {"name": "last"}), ("prop.set", {"path": "objects/last/location", "value": [0, 1, 0]}))
    return {"count": count, "names": app.objects}

@r3d.command("tools.twice", needs="active")
def twice(app):
    app.tools.row(count=1, name="A")
    return app.tools.row(count=2, name="B")["count"]

@r3d.command("tools.breaks")
def breaks(app, how: str = "late"):
    app.object.add_empty(name="never")
    if how == "command":
        app.object.no_such_thing()
    return 1 / 0

@r3d.command("tools.hangs", limit=1)
def hangs(app, deaf: bool = False):
    app.object.add_empty(name="never")
    while True:
        try:
            while True:
                pass
        except BaseException:
            if not deaf:
                raise
"#;

#[test]
fn a_command_is_like_all_others() {
	let Some(_one) = python() else { return };
	let p = Place::new("like");
	p.write("tools.py", TOOLS);
	let mut s = p.session();
	// what is off is only listed
	assert!(s.reg.get("tools.row").is_none());
	let l = run(&mut s, "addon.list", json!({}));
	let mine = l["addons"].as_array().unwrap().iter().find(|a| a["name"] == "tools").unwrap();
	assert_eq!((&mine["state"], &mine["place"]), (&json!("off"), &json!("user")), "{l}");
	assert!(l["python"].is_null(), "nothing has started Python: {l}");
	let on = run(&mut s, "addon.enable", json!({ "name": "tools" }));
	assert_eq!(on["about"], "Some tools.");

	let reg = s.reg.clone();
	let c = reg.get("tools.row").unwrap();
	assert_eq!((c.label, c.doc, c.menu, &c.keys[..], c.addon, c.slow), ("Row", "Make some.", "Object/Tools", &["object:Shift+Alt+R"][..], "tools", false));
	assert_eq!(c.schema["properties"]["count"], json!({ "type": "integer", "minimum": 1, "maximum": 9, "description": "how many", "default": 3 }));
	assert_eq!(reg.search("row make")[0].id, "tools.row");

	// one step to undo, whatever it has done inside
	let r = run(&mut s, "tools.row", json!({ "count": 2 }));
	assert_eq!(r, json!({ "count": 2, "names": ["P0", "P1", "last"] }));
	let o = s.doc.objects.get(s.doc.find::<Object>("P0").unwrap()).unwrap();
	assert_eq!(o.location.z, 5.0);
	assert_eq!(s.history().0, ["Row"]);
	assert!(s.log.iter().any(|l| l.id == "print" && l.params == "made 2"), "what it prints is in the log");
	s.undo();
	assert_eq!(names(&s), Vec::<String>::new());

	// a command of an add-on that uses another one
	assert!(wrong(&mut s, "tools.twice", json!({})).contains("no active object"));
	run(&mut s, "object.add_empty", json!({ "name": "X" }));
	assert_eq!(run(&mut s, "tools.twice", json!({})), json!(2));
	assert_eq!(s.history().0, ["Empty", "Twice"]);
	assert_eq!(names(&s), ["A0", "B0", "B1", "X", "last", "last.001"]);
	s.undo();

	// wrong parameters and errors change nothing and say where they are
	assert!(wrong(&mut s, "tools.row", json!({ "count": 12 })).contains("count goes up to 9, not 12"));
	assert!(wrong(&mut s, "tools.row", json!({ "cuont": 1 })).contains("no parameter 'cuont'"));
	let e = wrong(&mut s, "tools.breaks", json!({}));
	let line = TOOLS.lines().position(|l| l.contains("1 / 0")).unwrap() + 1;
	assert_eq!(e, format!("tools.py:{line}: ZeroDivisionError: division by zero"));
	assert_eq!(names(&s), ["X"]);
	let l = run(&mut s, "addon.log", json!({}));
	assert!(l.as_array().unwrap().iter().any(|l| l["trace"].as_str().is_some_and(|t| t.contains("in breaks") && t.contains("return 1 / 0"))), "{l}");
	assert!(wrong(&mut s, "tools.breaks", json!({ "how": "command" })).contains("no command 'object.no_such_thing'"));

	// also as one of many in a script
	let r = r3d_mcp::call(&mut s, "script_run", json!({ "script": "for i in 1..3\n  tools.row {\"count\": ${i}, \"name\": \"S${i}\"}\nend" })).unwrap();
	assert!(r[0]["text"].as_str().unwrap().contains("\"commands\":2"), "{r:?}");
	assert_eq!(s.history().0, ["Empty", "Script"]);

	// switched off, nothing of it is left
	run(&mut s, "addon.disable", json!({ "name": "tools" }));
	assert!(s.reg.get("tools.row").is_none() && s.reg.get("object.add_empty").is_some());
}

#[test]
fn a_command_that_hangs_is_stopped_and_the_next_one_works() {
	let Some(_one) = python() else { return };
	let p = Place::new("hangs");
	p.write("tools.py", TOOLS);
	let mut s = p.session();
	run(&mut s, "addon.enable", json!({ "name": "tools" }));
	let about = |s: &mut Session| run(s, "addon.list", json!({}))["python"].clone();
	let first = about(&mut s);
	assert!(first.as_str().unwrap().starts_with("Python 3."), "{first}");
	// it gives up by itself when it is told to
	let t = Instant::now();
	let e = wrong(&mut s, "tools.hangs", json!({}));
	assert!(e.contains("tools.hangs: it took longer than 1 seconds and was stopped"), "{e}");
	assert!(t.elapsed().as_secs_f32() < 2.0, "{:?}", t.elapsed());
	assert_eq!(names(&s), Vec::<String>::new(), "nothing is left of what it began");
	run(&mut s, "tools.row", json!({}));
	// or its process is ended, and a new one takes its place
	let t = Instant::now();
	let e = wrong(&mut s, "tools.hangs", json!({ "deaf": true }));
	assert!(e.contains("was stopped") && t.elapsed().as_secs_f32() < 4.0, "{e} {:?}", t.elapsed());
	assert_eq!(run(&mut s, "tools.row", json!({ "count": 1, "name": "Q" }))["count"], 1);
	// Stop, pressed somewhere else
	let h = std::thread::spawn(|| {
		std::thread::sleep(Duration::from_millis(300));
		progress::stop();
	});
	progress::begin();
	let e = wrong(&mut s, "tools.hangs", json!({}));
	assert!(e.contains("stopped") && !e.contains("longer"), "{e}");
	h.join().unwrap();
	progress::begin();
	// it can also end by itself
	p.write("quits.py", "import os, r3d\n@r3d.command('quits.now')\ndef now(app):\n    os._exit(3)\n");
	run(&mut s, "addon.enable", json!({ "name": "quits" }));
	assert!(wrong(&mut s, "quits.now", json!({})).contains("Python has ended"));
	assert_eq!(run(&mut s, "tools.row", json!({ "count": 1, "name": "R" }))["count"], 1);
}

#[test]
fn mistakes_in_files_are_told_and_new_versions_are_taken_in() {
	let Some(_one) = python() else { return };
	let p = Place::new("mistakes");
	p.write("bad.py", "import r3d\n\n@r3d.command('bad.one')\ndef one(app)\n    pass\n");
	p.write("clash.py", "import r3d\n@r3d.command('object.add_empty')\ndef f(app):\n    pass\n@r3d.command('clash.fine', keys=['object:Shift+D'])\ndef g(app):\n    return 1\n");
	p.write("needs.py", "import no_such_module_anywhere\n");
	let mut s = p.session();
	let e = wrong(&mut s, "addon.enable", json!({ "name": "bad" }));
	assert!(e.contains("bad.py:4: "), "{e}");
	let e = wrong(&mut s, "addon.enable", json!({ "name": "needs" }));
	assert!(e.contains("needs.py:1: ModuleNotFoundError") && e.contains("-m pip install no_such_module_anywhere"), "{e}");
	assert!(wrong(&mut s, "addon.enable", json!({ "name": "other" })).contains("there are bad, clash"));
	// the program keeps its commands
	let r = run(&mut s, "addon.enable", json!({ "name": "clash" }));
	let notes = r["notes"].to_string();
	assert!(notes.contains("has a command 'object.add_empty' of its own") && notes.contains("'object:Shift+D' now starts 'Fine' and not 'Duplicate'"), "{r}");
	run(&mut s, "object.add_empty", json!({ "name": "E" }));
	assert_eq!(names(&s), ["E"]);
	assert_eq!(run(&mut s, "clash.fine", json!({})), json!(1));

	// corrected, and changed again without being told
	p.write("bad.py", "import r3d\n@r3d.command('bad.one')\ndef one(app):\n    return 'first'\n");
	run(&mut s, "addon.reload", json!({ "name": "bad" }));
	assert_eq!(run(&mut s, "bad.one", json!({})), json!("first"));
	p.write("bad.py", "import r3d\n@r3d.command('bad.one')\ndef one(app, x: int = 1):\n    return f'second {x}'\n");
	assert_eq!(run(&mut s, "bad.one", json!({})), json!("second 1"));
	assert_eq!(run(&mut s, "bad.one", json!({ "x": 4 })), json!("second 4"), "and its parameters are known");
	assert!(run(&mut s, "addon.list", json!({}))["addons"].as_array().unwrap().iter().any(|a| a["name"] == "needs" && a["state"] == "error"));
}

#[test]
fn its_commands_are_known_before_python_runs() {
	let Some(_one) = python() else { return };
	let p = Place::new("known");
	p.write("tools.py", TOOLS);
	run(&mut p.session(), "addon.enable", json!({ "name": "tools" }));
	let t = Instant::now();
	let mut s = p.session();
	let took = t.elapsed();
	let c = s.reg.get("tools.row").map(|c| c.label);
	assert_eq!(c, Some("Row"));
	assert!(run(&mut s, "addon.list", json!({}))["python"].is_null(), "nobody needed it yet");
	println!("session with a known add-on: {took:?}");
	run(&mut s, "tools.row", json!({}));
	assert_eq!(s.history().0, ["Row"]);
	// a folder with several files, as one
	p.write("many/__init__.py", "from .parts import made\nfrom . import parts\nimport r3d\n@r3d.command('many.go')\ndef go(app):\n    return [made(2), str(__version__)]\n__version__ = '2.1'\n");
	p.write("many/parts.py", "def made(x):\n    return x * 2\n");
	assert_eq!(run(&mut s, "addon.enable", json!({ "name": "many" }))["version"], "2.1");
	assert_eq!(run(&mut s, "many.go", json!({})), json!([4, "2.1"]));
	p.write("many/parts.py", "def made(x):\n    return x * 30\n");
	assert_eq!(run(&mut s, "many.go", json!({})), json!([60, "2.1"]));
}

#[test]
fn those_of_a_project_ask_first() {
	let Some(_one) = python() else { return };
	let (me, job) = (Place::new("me"), Place::new("project"));
	let trace = job.0.join("it-ran.txt");
	let text = format!("import r3d\nopen({:?}, 'a').write('x')\n@r3d.command('job.hello')\ndef hello(app):\n    return 'hello'\n", trace.to_string_lossy());
	job.write("job.py", &text);
	let file = job.0.join("scene.r3d");
	let mut s = me.session();
	s.save(&file).unwrap();
	let mut s = me.session();
	run(&mut s, "file.open", json!({ "path": file }));
	assert!(s.reg.get("job.hello").is_none());
	let l = run(&mut s, "addon.list", json!({}));
	let a = l["addons"].as_array().unwrap().iter().find(|a| a["name"] == "project/job").unwrap_or_else(|| panic!("{l}")).clone();
	assert_eq!(a["state"], "wants to run");
	assert!(wrong(&mut s, "addon.enable", json!({ "name": "job" })).contains("addon.allow"));
	run(&mut s, "addon.reload", json!({}));
	assert!(!trace.exists(), "opening a file does not run anything");
	assert!(wrong(&mut s, "addon.allow", json!({ "name": "job", "hash": "0" })).contains("not the one it was"));
	s.agent = true;
	assert!(wrong(&mut s, "addon.allow", json!({ "name": "job", "hash": a["hash"] })).contains("a person decides"));
	s.agent = false;
	run(&mut s, "addon.allow", json!({ "name": "job", "hash": a["hash"] }));
	assert!(trace.exists());
	assert_eq!(run(&mut s, "job.hello", json!({})), json!("hello"));
	// remembered for these files, not for others
	let mut s = me.session();
	run(&mut s, "file.open", json!({ "path": file }));
	assert_eq!(run(&mut s, "job.hello", json!({})), json!("hello"));
	job.write("job.py", &text.replace("'hello'\n", "'something else'\n"));
	let e = wrong(&mut s, "job.hello", json!({}));
	assert!(e.contains("addon.allow"), "a changed file does not run: {e}");
	assert!(s.reg.get("job.hello").is_none());
	// another project has none
	run(&mut s, "file.new", json!({}));
	assert!(!run(&mut s, "addon.list", json!({})).to_string().contains("project/job"));
}

#[test]
fn events_reach_their_functions() {
	let Some(_one) = python() else { return };
	let p = Place::new("events");
	p.write("ear.py", "import r3d\nheard = []\n@r3d.on('save')\ndef a(app, info):\n    heard.append('save ' + info['file'][-5:])\n@r3d.on('load')\ndef b(app):\n    heard.append('load')\n@r3d.on('frame')\ndef c(app, info):\n    heard.append(info['frame'])\n    app.object.add_empty(name=f'F{info[\"frame\"]:.0f}')\n@r3d.command('ear.heard')\ndef h(app):\n    return heard\n");
	let mut s = p.session();
	run(&mut s, "addon.enable", json!({ "name": "ear" }));
	let f = p.0.join("a.r3d");
	run(&mut s, "file.save", json!({ "path": f }));
	run(&mut s, "scene.set_frame", json!({ "frame": 7 }));
	run(&mut s, "file.open", json!({ "path": f }));
	assert_eq!(run(&mut s, "ear.heard", json!({})), json!(["save a.r3d", 7.0, "load"]));
	run(&mut s, "scene.set_frame", json!({ "frame": 9 }));
	assert_eq!(names(&s), ["F9"]);
	assert_eq!(run(&mut s, "addon.event", json!({ "event": "load" })), json!({ "called": 1 }));
}

#[test]
fn a_new_one_works_at_once() {
	let Some(_one) = python() else { return };
	let p = Place::new("new");
	let mut s = p.session();
	let r = run(&mut s, "addon.new", json!({ "name": "My Tools" }));
	assert_eq!((&r["name"], &r["state"], &r["commands"], &r["panels"]), (&json!("my_tools"), &json!("on"), &json!(["my_tools.row"]), &json!(["My Tools"])));
	run(&mut s, "object.add_empty", json!({ "name": "A" }));
	let r = run(&mut s, "my_tools.row", json!({ "count": 3, "axis": "z" }));
	assert_eq!(r["objects"].as_array().unwrap().len(), 2, "{r}");
	assert!(wrong(&mut s, "addon.new", json!({ "name": "my_tools" })).contains("there already"));
	assert!(wrong(&mut s, "addon.new", json!({ "name": "7up" })).contains("cannot be the name"));
	assert!(wrong(&mut s, "addon.python", json!({ "program": "no-such-python" })).contains("no-such-python does not work as Python"));
}
