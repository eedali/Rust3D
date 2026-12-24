//! Open Image Denoise, loaded when it is first needed. Runs on the graphics card where it can.
#![allow(unsafe_code)]
use anyhow::{Context, Result, anyhow, bail};
use libloading::Library;
use std::ffi::{CStr, c_char, c_int, c_void};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

type P = *mut c_void;
struct Api {
	new_device: unsafe extern "C" fn(c_int) -> P,
	commit_device: unsafe extern "C" fn(P),
	release_device: unsafe extern "C" fn(P),
	device_error: unsafe extern "C" fn(P, *mut *const c_char) -> c_int,
	device_int: unsafe extern "C" fn(P, *const c_char) -> c_int,
	new_buffer: unsafe extern "C" fn(P, usize) -> P,
	release_buffer: unsafe extern "C" fn(P),
	write_buffer: unsafe extern "C" fn(P, usize, usize, *const c_void),
	read_buffer: unsafe extern "C" fn(P, usize, usize, *mut c_void),
	new_filter: unsafe extern "C" fn(P, *const c_char) -> P,
	release_filter: unsafe extern "C" fn(P),
	set_image: unsafe extern "C" fn(P, *const c_char, P, c_int, usize, usize, usize, usize, usize),
	set_bool: unsafe extern "C" fn(P, *const c_char, bool),
	set_int: unsafe extern "C" fn(P, *const c_char, c_int),
	commit_filter: unsafe extern "C" fn(P),
	execute: unsafe extern "C" fn(P),
}

/// Where the library may be: in a folder named by `R3D_OIDN`, next to the program, in the repository the program was built
/// in (tools/fetch_oidn.py puts it there), or where the system keeps its libraries.
fn places() -> Vec<PathBuf> {
	let mut v = Vec::new();
	v.extend(std::env::var_os("R3D_OIDN").map(PathBuf::from));
	if let Some(d) = std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.to_path_buf())) {
		v.extend([d.join("oidn"), d.clone(), d.join("lib")]);
		v.extend(d.ancestors().find(|a| a.file_name().is_some_and(|n| n == "target")).and_then(|t| t.parent()).map(|r| r.join("oidn")));
	}
	if !cfg!(windows) {
		v.extend(["/usr/lib", "/usr/lib/x86_64-linux-gnu", "/usr/lib64", "/usr/local/lib", "/opt/oidn/lib"].map(PathBuf::from));
	}
	v
}

fn load() -> Result<Api> {
	let names: &[&str] = if cfg!(windows) { &["OpenImageDenoise.dll"] } else if cfg!(target_os = "macos") { &["libOpenImageDenoise.dylib"] } else { &["libOpenImageDenoise.so.2", "libOpenImageDenoise.so"] };
	let file = places().iter().flat_map(|d| names.iter().map(|n| d.join(n))).find(|p| p.is_file()).context("Open Image Denoise was not found; put OpenImageDenoise next to the program or set R3D_OIDN to its folder")?;
	// SAFETY: the library is what its name says; the signatures below are those of its public header (2.x)
	unsafe {
		#[cfg(windows)]
		let lib: Library = libloading::os::windows::Library::load_with_flags(&file, libloading::os::windows::LOAD_WITH_ALTERED_SEARCH_PATH)?.into();
		#[cfg(not(windows))]
		let lib = Library::new(&file)?;
		macro_rules! get {
			($n:literal) => {
				*lib.get(concat!($n, "\0").as_bytes()).with_context(|| format!("{}: no {}", file.display(), $n))?
			};
		}
		let api = Api {
			new_device: get!("oidnNewDevice"),
			commit_device: get!("oidnCommitDevice"),
			release_device: get!("oidnReleaseDevice"),
			device_error: get!("oidnGetDeviceError"),
			device_int: get!("oidnGetDeviceInt"),
			new_buffer: get!("oidnNewBuffer"),
			release_buffer: get!("oidnReleaseBuffer"),
			write_buffer: get!("oidnWriteBuffer"),
			read_buffer: get!("oidnReadBuffer"),
			new_filter: get!("oidnNewFilter"),
			release_filter: get!("oidnReleaseFilter"),
			set_image: get!("oidnSetFilterImage"),
			set_bool: get!("oidnSetFilterBool"),
			set_int: get!("oidnSetFilterInt"),
			commit_filter: get!("oidnCommitFilter"),
			execute: get!("oidnExecuteFilter"),
		};
		// it has threads of its own that outlive its devices: it must never be unloaded
		std::mem::forget(lib);
		Ok(api)
	}
}
/// The library, loaded once. One that is not there is looked for again: somebody may have put it there.
fn api() -> Result<&'static Api> {
	static API: std::sync::OnceLock<Api> = std::sync::OnceLock::new();
	let _one = DOOR.lock();
	match API.get() {
		Some(a) => Ok(a),
		None => {
			let a = load()?;
			Ok(API.get_or_init(|| a))
		}
	}
}
/// Devices are opened and closed one at a time.
static DOOR: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

/// Cleans pictures of one size after another. Belongs to one thread at a time.
pub struct Denoiser {
	api: &'static Api,
	device: P,
	size: (usize, usize),
	/// colour, albedo, normal, output
	buffers: [P; 4],
	filters: Vec<P>,
	pub on_card: bool,
	/// for the viewport: guides as they are, a smaller network
	quick: bool,
	broken: bool,
}
/// A denoiser that goes back to the shelf when it is not needed any more: opening one takes seconds.
pub struct Lent(Option<Denoiser>);
static SHELF: parking_lot::Mutex<Vec<Denoiser>> = parking_lot::Mutex::new(Vec::new());
/// how many are not on the shelf
static OUT: AtomicUsize = AtomicUsize::new(0);
impl std::ops::Deref for Lent {
	type Target = Denoiser;
	fn deref(&self) -> &Denoiser {
		self.0.as_ref().unwrap()
	}
}
impl std::ops::DerefMut for Lent {
	fn deref_mut(&mut self) -> &mut Denoiser {
		self.0.as_mut().unwrap()
	}
}
impl Drop for Lent {
	fn drop(&mut self) {
		if let Some(d) = self.0.as_mut().filter(|d| d.size.0 * d.size.1 > 4 << 20) {
			// setting up a small one takes longer than the work; for large ones the card has better uses for the memory
			d.free();
			d.size = (0, 0);
		}
		let mut l = SHELF.lock();
		if l.len() < 2 && self.0.as_ref().is_some_and(|d| !d.broken) {
			l.extend(self.0.take());
		}
		drop(l);
		self.0 = None;
		OUT.fetch_sub(1, Relaxed);
	}
}
/// Give the denoisers and their memory back before the program ends. When the program ends without that, the driver of the
/// card takes its time for it, half a minute and more after large pictures, and the program stays that long.
pub fn close() {
	let t = std::time::Instant::now();
	fetch();
	// threads that are just ending give theirs back
	while OUT.load(Relaxed) > 0 && t.elapsed().as_secs() < 3 {
		std::thread::sleep(std::time::Duration::from_millis(5));
	}
	SHELF.lock().clear();
}
/// One that is being opened before anybody needs it.
static AHEAD: parking_lot::Mutex<Option<std::thread::JoinHandle<Result<Denoiser>>>> = parking_lot::Mutex::new(None);
/// Open one in the background, for pictures of `size`, so that it is there when the first picture is traced. Best called
/// before the renderer opens the card: the driver takes seconds for each of the two, and they overlap a little.
pub fn ahead(quick: bool, size: Option<(u32, u32)>) {
	let mut a = AHEAD.lock();
	if a.is_none() && OUT.load(Relaxed) == 0 && SHELF.lock().is_empty() {
		*a = std::thread::Builder::new().name("denoiser".into()).spawn(move || {
			let mut d = if quick { Denoiser::quick() } else { Denoiser::new() }?;
			if let Some((w, h)) = size {
				d.setup(w as usize, h as usize)?;
			}
			Ok(d)
		}).ok();
	}
}
/// What was opened ahead goes to the shelf. A failure is told by the next attempt.
fn fetch() {
	let mut a = AHEAD.lock();
	if let Some(Ok(Ok(d))) = a.take().map(|h| h.join()) {
		SHELF.lock().push(d);
	}
}
/// `quick`: for the viewport, see `Denoiser::quick`.
pub fn lend(quick: bool) -> Result<Lent> {
	fetch();
	let kept = {
		let mut l = SHELF.lock();
		l.iter().position(|d| d.quick == quick).map(|i| l.remove(i))
	};
	let d = match kept {
		Some(d) => d,
		None if quick => Denoiser::quick()?,
		None => Denoiser::new()?,
	};
	OUT.fetch_add(1, Relaxed);
	Ok(Lent(Some(d)))
}
// SAFETY: the library may be used from any thread as long as calls do not overlap; `&mut self` makes sure of that
unsafe impl Send for Denoiser {}

impl Denoiser {
	pub fn new() -> Result<Denoiser> {
		let api = api()?;
		let one = DOOR.lock();
		// SAFETY: plain calls into the library, in the order its manual gives
		unsafe {
			let device = (api.new_device)(0);
			if device.is_null() {
				bail!("Open Image Denoise found no device to run on");
			}
			(api.commit_device)(device);
			let kind = (api.device_int)(device, c"type".as_ptr());
			// a device that fails goes through the same door
			drop(one);
			let d = Denoiser { api, device, size: (0, 0), buffers: [std::ptr::null_mut(); 4], filters: Vec::new(), on_card: kind > 1, quick: false, broken: false };
			d.check()?;
			Ok(d)
		}
	}
	/// Several times faster, a little less careful.
	pub fn quick() -> Result<Denoiser> {
		let mut d = Self::new()?;
		d.quick = true;
		Ok(d)
	}
	fn check(&self) -> Result<()> {
		let mut m: *const c_char = std::ptr::null();
		// SAFETY: the message belongs to the device and is copied at once
		unsafe {
			if (self.api.device_error)(self.device, &mut m) != 0 {
				let t = if m.is_null() { "unknown error".into() } else { CStr::from_ptr(m).to_string_lossy().into_owned() };
				return Err(anyhow!("Open Image Denoise: {t}"));
			}
		}
		Ok(())
	}
	fn free(&mut self) {
		// SAFETY: every handle was made by this device and is released once
		unsafe {
			self.filters.drain(..).for_each(|f| (self.api.release_filter)(f));
			for b in &mut self.buffers {
				if !b.is_null() {
					(self.api.release_buffer)(*b);
					*b = std::ptr::null_mut();
				}
			}
		}
	}
	fn setup(&mut self, w: usize, h: usize) -> Result<()> {
		self.free();
		// SAFETY: buffers are as large as the images laid over them
		unsafe {
			let a = self.api;
			for b in &mut self.buffers {
				*b = (a.new_buffer)(self.device, w * h * 12);
			}
			let image = |f: P, n: &CStr, b: P| (a.set_image)(f, n.as_ptr(), b, 3, w, h, 0, 0, 0);
			// clean the guides first, then trust them fully
			for (n, b) in [(c"albedo", self.buffers[1]), (c"normal", self.buffers[2])].into_iter().filter(|_| !self.quick) {
				let f = (a.new_filter)(self.device, c"RT".as_ptr());
				image(f, n, b);
				image(f, c"output", b);
				(a.commit_filter)(f);
				self.filters.push(f);
			}
			let f = (a.new_filter)(self.device, c"RT".as_ptr());
			for (n, b) in [c"color", c"albedo", c"normal", c"output"].iter().zip(self.buffers) {
				image(f, n, b);
			}
			(a.set_bool)(f, c"hdr".as_ptr(), true);
			(a.set_bool)(f, c"cleanAux".as_ptr(), !self.quick);
			if self.quick {
				(a.set_int)(f, c"quality".as_ptr(), 4); // OIDN_QUALITY_FAST
			}
			(a.commit_filter)(f);
			self.filters.push(f);
		}
		self.check()?;
		self.size = (w, h);
		Ok(())
	}
	/// Three floats per pixel each, top row first.
	pub fn run(&mut self, w: usize, h: usize, color: &[f32], albedo: &[f32], normal: &[f32]) -> Result<Vec<f32>> {
		let r = self.work(w, h, color, albedo, normal);
		self.broken |= r.is_err();
		r
	}
	fn work(&mut self, w: usize, h: usize, color: &[f32], albedo: &[f32], normal: &[f32]) -> Result<Vec<f32>> {
		let n = w * h * 3;
		if [color.len(), albedo.len(), normal.len()] != [n; 3] {
			bail!("the layers do not have the size of the picture");
		}
		if self.size != (w, h) {
			self.setup(w, h)?;
		}
		let mut out = vec![0f32; n];
		// SAFETY: all slices hold w * h * 12 bytes, checked above
		unsafe {
			for (b, v) in self.buffers.iter().zip([color, albedo, normal]) {
				(self.api.write_buffer)(*b, 0, n * 4, v.as_ptr().cast());
			}
			for f in &self.filters {
				(self.api.execute)(*f);
			}
			(self.api.read_buffer)(self.buffers[3], 0, n * 4, out.as_mut_ptr().cast());
		}
		self.check()?;
		Ok(out)
	}
}
impl Drop for Denoiser {
	fn drop(&mut self) {
		let _one = DOOR.lock();
		self.free();
		// SAFETY: last use of the device
		unsafe { (self.api.release_device)(self.device) }
	}
}
