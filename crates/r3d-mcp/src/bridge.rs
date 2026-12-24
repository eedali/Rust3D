//! Requests to a window that is open: one line of JSON each way over a socket only this computer can reach. A random key
//! in the user's own folder keeps other users and web pages out.
use anyhow::{Context, Result, bail};
use serde_json::{Value as Json, json};
use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel, sync_channel};

/// A request waiting for the thread that owns the session.
pub struct Pending {
	pub request: Json,
	pub reply: std::sync::mpsc::SyncSender<Option<Json>>,
}
pub struct Bridge {
	pub port: u16,
	pub requests: Receiver<Pending>,
	file: PathBuf,
}
fn folder() -> PathBuf {
	std::env::var_os("LOCALAPPDATA").or_else(|| std::env::var_os("XDG_RUNTIME_DIR")).map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("Rust3D").join("bridge")
}
fn key() -> String {
	use std::hash::{BuildHasher, Hasher};
	// the standard library seeds its hash maps from the system's random source
	(0..4).map(|i| { let mut h = std::collections::hash_map::RandomState::new().build_hasher(); h.write_u32(i); format!("{:016x}", h.finish()) }).collect()
}
impl Bridge {
	/// Listen; `wake` is called whenever a request came in.
	pub fn open(wake: impl Fn() + Send + Sync + 'static) -> Result<Bridge> {
		let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).context("local socket")?;
		let port = l.local_addr()?.port();
		let key = key();
		let dir = folder();
		std::fs::create_dir_all(&dir)?;
		let file = dir.join(format!("{port}.json"));
		std::fs::write(&file, json!({ "port": port, "key": key, "pid": std::process::id() }).to_string())?;
		let (tx, requests) = channel();
		let wake = std::sync::Arc::new(wake);
		std::thread::Builder::new().name("bridge".into()).spawn(move || {
			for c in l.incoming().flatten() {
				let (tx, key, wake) = (tx.clone(), key.clone(), wake.clone());
				std::thread::spawn(move || {
					if let Err(e) = talk(c, &key, &tx, &*wake) {
						log::debug!("bridge: {e:#}");
					}
				});
			}
		})?;
		Ok(Bridge { port, requests, file })
	}
}
impl Drop for Bridge {
	fn drop(&mut self) {
		let _ = std::fs::remove_file(&self.file);
	}
}
fn talk(c: TcpStream, key: &str, tx: &Sender<Pending>, wake: &(dyn Fn() + Send + Sync)) -> Result<()> {
	let mut out = c.try_clone()?;
	let mut lines = BufReader::new(c).lines();
	// the key comes first; a browser would send "GET / HTTP/1.1"
	let first = lines.next().context("closed")??;
	if first.trim() != key {
		bail!("wrong key");
	}
	for l in lines {
		let q: Json = serde_json::from_str(&l?)?;
		let (reply, wait) = sync_channel(1);
		tx.send(Pending { request: q, reply })?;
		wake();
		let a = wait.recv().context("the window closed")?;
		writeln!(out, "{}", a.unwrap_or(Json::Null))?;
		out.flush()?;
	}
	Ok(())
}
/// Windows that are open: port and key.
pub fn ports() -> Vec<(u16, String)> {
	let mut l: Vec<(std::time::SystemTime, u16, String)> = std::fs::read_dir(folder())
		.into_iter()
		.flatten()
		.flatten()
		.filter_map(|f| {
			let j: Json = serde_json::from_str(&std::fs::read_to_string(f.path()).ok()?).ok()?;
			Some((f.metadata().ok()?.modified().ok()?, j["port"].as_u64()? as u16, j["key"].as_str()?.to_string()))
		})
		.collect();
	l.sort_by_key(|x| std::cmp::Reverse(x.0));
	l.into_iter().map(|x| (x.1, x.2)).collect()
}
pub struct Client {
	out: TcpStream,
	lines: std::io::Lines<BufReader<TcpStream>>,
}
/// Connect to an open window: the given port, or the one opened last.
pub fn client(port: Option<u16>) -> Result<Client> {
	for (p, key) in ports().into_iter().filter(|x| port.is_none_or(|p| p == x.0)) {
		if let Ok(mut c) = TcpStream::connect((Ipv4Addr::LOCALHOST, p)) {
			writeln!(c, "{key}")?;
			return Ok(Client { out: c.try_clone()?, lines: BufReader::new(c).lines() });
		}
	}
	bail!("no open window found; start the program first")
}
impl Client {
	pub fn ask(&mut self, q: &Json) -> Result<Option<Json>> {
		writeln!(self.out, "{q}")?;
		self.out.flush()?;
		let l = self.lines.next().context("the window closed")??;
		let a: Json = serde_json::from_str(&l)?;
		Ok((!a.is_null()).then_some(a))
	}
}
