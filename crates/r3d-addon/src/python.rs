//! The Python process: found, started, spoken to in lines of JSON.
use anyhow::{Context, Result, anyhow, bail};
use parking_lot::Mutex;
use serde_json::{Value as Json, json};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

/// Oldest version the package `r3d` works with.
const OLDEST: [u64; 2] = [3, 9];
const MISSING: &str = "Add-ons need Python 3.9 or newer, and there is none. Install it from python.org, or name the program under Preferences, Add-ons (or in R3D_PYTHON)";

pub struct Process {
	child: Mutex<Child>,
	to: Mutex<ChildStdin>,
	from: Mutex<Receiver<Json>>,
	n: AtomicU64,
	/// hashes of the add-ons it has read
	pub loaded: Mutex<HashMap<String, String>>,
	/// the end of what it said on its error output
	words: Arc<Mutex<String>>,
	pub about: String,
	/// why it was ended, for those who still wait for it
	why: Mutex<String>,
}
impl Drop for Process {
	fn drop(&mut self) {
		let mut c = self.child.lock();
		let _ = c.kill();
		let _ = c.wait();
	}
}

/// Programs to try, the first that works is used.
fn candidates(wanted: &str) -> Vec<(PathBuf, Vec<&'static str>)> {
	let one = std::env::var_os("R3D_PYTHON").filter(|p| !p.is_empty()).map(PathBuf::from).or_else(|| (!wanted.trim().is_empty()).then(|| wanted.trim().into()));
	if let Some(p) = one {
		return vec![(p, vec![])];
	}
	let mut l = vec![("python3".into(), vec![]), ("python".into(), vec![])];
	if cfg!(windows) {
		l.insert(0, ("py".into(), vec!["-3"]));
	}
	l
}
/// Start the first Python that fits. `stop`: whoever waits does not want to any more.
pub fn start(home: &Path, wanted: &str, stop: &dyn Fn() -> bool) -> Result<Process> {
	let l = candidates(wanted);
	let named = l.len() == 1;
	for (program, args) in l {
		match Process::new(&program, &args, home, stop) {
			Ok(p) => return Ok(p),
			Err(e) if named => return Err(e.context(format!("{} does not work as Python for add-ons", program.display()))),
			Err(e) => log::debug!("{}: {e:#}", program.display()),
		}
		if stop() {
			bail!("stopped");
		}
	}
	bail!(MISSING)
}
impl Process {
	fn new(program: &Path, args: &[&str], home: &Path, stop: &dyn Fn() -> bool) -> Result<Process> {
		let mut c = Command::new(program);
		c.args(args).args(["-X", "utf8", "-u"]).arg(home.join("r3d").join("_host.py")).current_dir(home);
		c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).env("PYTHONDONTWRITEBYTECODE", "1");
		if let Ok(e) = std::env::current_exe() {
			// for add-ons that start another one of this program
			c.env("R3D", e);
		}
		#[cfg(windows)]
		{
			use std::os::windows::process::CommandExt;
			// no black box beside the window
			c.creation_flags(0x0800_0000);
		}
		let mut child = c.spawn()?;
		let (to, from, err) = (child.stdin.take().context("no input")?, child.stdout.take().context("no output")?, child.stderr.take().context("no output")?);
		let (tx, rx) = channel();
		std::thread::Builder::new().name("add-ons read".into()).spawn(move || {
			for l in BufReader::new(from).split(b'\n').map_while(Result::ok) {
				let Ok(j) = serde_json::from_slice::<Json>(&l) else {
					log::debug!("add-ons: {}", String::from_utf8_lossy(&l));
					continue;
				};
				if tx.send(j).is_err() {
					break;
				}
			}
		})?;
		let words = Arc::new(Mutex::new(String::new()));
		let kept = words.clone();
		std::thread::Builder::new().name("add-ons errors".into()).spawn(move || {
			let (mut err, mut b) = (err, [0u8; 1024]);
			while let Ok(n) = err.read(&mut b).map(|n| n.min(1024)) {
				if n == 0 {
					break;
				}
				let mut k = kept.lock();
				k.push_str(&String::from_utf8_lossy(&b[..n]));
				let cut = k.len().saturating_sub(3000);
				let cut = (cut..k.len()).find(|i| k.is_char_boundary(*i)).unwrap_or(0);
				k.drain(..cut);
			}
		})?;
		let mut p = Process { child: Mutex::new(child), to: Mutex::new(to), from: Mutex::new(rx), n: AtomicU64::new(0), loaded: Default::default(), words, about: String::new(), why: Default::default() };
		let begin = Instant::now();
		let hello = loop {
			match p.next(Duration::from_millis(50))? {
				Some(m) if m.get("hello").is_some() => break m,
				_ if stop() => bail!("stopped"),
				_ if begin.elapsed().as_secs() > 30 => bail!("it does not begin"),
				_ => {}
			}
		};
		let v: Vec<u64> = hello["hello"].as_array().into_iter().flatten().filter_map(Json::as_u64).collect();
		let name = v.iter().map(u64::to_string).collect::<Vec<_>>().join(".");
		if v.get(..2).is_none_or(|v| v < &OLDEST[..]) {
			bail!("it is Python {name}; add-ons need {}.{} or newer", OLDEST[0], OLDEST[1]);
		}
		p.about = format!("Python {name}, {}", hello["program"].as_str().unwrap_or(""));
		Ok(p)
	}
	pub fn number(&self) -> u64 {
		self.n.fetch_add(1, Relaxed) + 1
	}
	pub fn send(&self, j: &Json) -> Result<()> {
		let mut o = self.to.lock();
		o.write_all(format!("{j}\n").as_bytes()).and_then(|()| o.flush()).map_err(|_| self.gone())
	}
	/// The next line; None when nothing came in this time.
	pub fn next(&self, wait: Duration) -> Result<Option<Json>> {
		match self.from.lock().recv_timeout(wait) {
			Ok(j) => Ok(Some(j)),
			Err(RecvTimeoutError::Timeout) => Ok(None),
			Err(RecvTimeoutError::Disconnected) => Err(self.gone()),
		}
	}
	pub fn kill(&self, why: &str) {
		*self.why.lock() = why.into();
		let _ = self.child.lock().kill();
	}
	fn gone(&self) -> anyhow::Error {
		let why = self.why.lock();
		if !why.is_empty() {
			return anyhow!("{why}");
		}
		// its last words may still be on their way
		std::thread::sleep(Duration::from_millis(30));
		let w = self.words.lock();
		let last = w.lines().rev().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
		anyhow!("Python has ended{}{last}", if last.is_empty() { "" } else { ": " })
	}
	pub fn stop(&self, n: u64) {
		let _ = self.send(&json!({ "stop": n }));
	}
}
