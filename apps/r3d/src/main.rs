//! One program: the editor, the renderer, the tools for agents.
mod args;
mod bench;
#[cfg(test)]
mod calls;
mod cli;
#[cfg(test)]
mod texts;
#[cfg(test)]
mod tried;

use anyhow::{Result, bail};

/// Every frame of a film makes new lists of many megabytes. The system hands out such memory page by page, from many
/// threads one after the other; this one keeps what was given back for the next frame.
#[global_allocator]
static HEAP: mimalloc::MiMalloc = mimalloc::MiMalloc;

struct Log;
impl log::Log for Log {
	fn enabled(&self, m: &log::Metadata) -> bool {
		m.level() <= log::max_level() && (m.target().starts_with("r3d") || m.level() <= log::Level::Error)
	}
	fn log(&self, r: &log::Record) {
		if self.enabled(r.metadata()) {
			eprintln!("{}: {}", r.level().as_str().to_lowercase(), r.args());
		}
	}
	fn flush(&self) {}
}

const HELP: &str = "\
r3d [file.r3d]                       open the window
r3d render <file.r3d> [options]      render frames (r3d render help)
r3d run <command> [json] [options]   run one command, or a script of commands (r3d run help)
r3d commands [words]                 find commands and their parameters
r3d picture <out.png> [options]      picture of the window itself (r3d picture help)
r3d mcp [--bridge [port]]            tools for agents on standard input and output
r3d bench [options]                  how fast this machine is (r3d bench help)";

fn run(a: &[String]) -> Result<()> {
	match a.first().map(|s| s.as_str()) {
		Some("render") => cli::render(&a[1..]),
		Some("run") => cli::run(&a[1..]),
		Some("bench") => bench::run(&a[1..]),
		Some("commands") => cli::commands(&a[1..]),
		Some("mcp") => cli::mcp(&a[1..]),
		None => window(None),
		Some(f) if f.to_lowercase().ends_with(".r3d") => window(Some(f.into())),
		Some("picture") => cli::picture(&a[1..]),
		Some("help" | "--help" | "-h") => {
			println!("{HELP}");
			Ok(())
		}
		Some(c) => bail!("no command '{c}'\n\n{HELP}"),
	}
}

fn window(open: Option<std::path::PathBuf>) -> Result<()> {
	#[cfg(windows)]
	leave_console();
	r3d_ui::run(cli::registry(), open)
}

/// The same program is a command line tool and a window. Opened by a double click or by a launcher (`R3D_WINDOW`), it
/// gives its console back, so that no black box stays beside the window.
#[cfg(windows)]
#[allow(unsafe_code)]
fn leave_console() {
	#[link(name = "kernel32")]
	unsafe extern "system" {
		fn FreeConsole() -> i32;
		fn GetConsoleProcessList(list: *mut u32, count: u32) -> u32;
	}
	let mut list = [0u32; 4];
	// SAFETY: plain system calls; the list is as long as it is said to be
	unsafe {
		if std::env::var_os("R3D_WINDOW").is_some() || GetConsoleProcessList(list.as_mut_ptr(), 4) == 1 {
			FreeConsole();
		}
	}
}

fn main() -> std::process::ExitCode {
	let _ = log::set_logger(&Log);
	log::set_max_level(std::env::var("R3D_LOG").ok().and_then(|l| l.parse().ok()).unwrap_or(log::LevelFilter::Warn));
	let mut a: Vec<String> = std::env::args().skip(1).collect();
	// `r3d bench --help` is `r3d bench help`, whatever stands beside it
	if a.len() > 1 && a[1..].iter().any(|x| x == "--help" || x == "-h") {
		a.truncate(1);
		// these two take no options worth a page of their own
		if matches!(a[0].as_str(), "mcp" | "commands") { a.clear() }
		a.push("help".into());
	}
	let end = run(&a);
	r3d_render::denoise::close();
	match end {
		Ok(()) => std::process::ExitCode::SUCCESS,
		Err(e) => {
			eprintln!("error: {e:#}");
			std::process::ExitCode::FAILURE
		}
	}
}
