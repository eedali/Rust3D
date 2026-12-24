//! Work that many materials share is done once for all of them.
//!
//! A graphics card runs 32 rays in step. When their materials are different branches of one `switch`, every branch waits
//! for all the others, even if each of them does nothing but the same rounding of edges or the same noise. So before the
//! programs are joined, their expensive calls are pulled out: first every ray collects the arguments its own material wants
//! (cheap), then all of them make the call together.
use rustc_hash::{FxHashMap, FxHashSet};
use std::fmt::Write;

/// Text of one function: what it takes, what it gives, and all it does.
struct Func {
	/// names and types of what it takes
	names: Vec<String>,
	args: Vec<String>,
	gives: String,
	body: String,
}

fn word(c: char) -> bool {
	c.is_ascii_alphanumeric() || c == '_'
}
/// Names used in a text, without fields (`a.b` gives only `a`).
fn names(s: &str) -> impl Iterator<Item = &str> {
	let b = s.as_bytes();
	let mut i = 0;
	std::iter::from_fn(move || {
		while i < b.len() {
			if word(b[i] as char) {
				let a = i;
				while i < b.len() && word(b[i] as char) {
					i += 1;
				}
				let field = a > 0 && b[a - 1] == b'.' && !(a > 1 && (b[a - 2] as char).is_ascii_digit());
				if !b[a].is_ascii_digit() && !field {
					return Some(&s[a..i]);
				}
			} else {
				i += 1;
			}
		}
		None
	})
}
/// Index just behind the bracket that closes the one at `at`.
fn close(s: &str, at: usize) -> Option<usize> {
	let mut n = 0i32;
	for (i, c) in s.as_bytes().iter().enumerate().skip(at) {
		match c {
			b'(' | b'[' | b'{' => n += 1,
			b')' | b']' | b'}' => {
				n -= 1;
				if n == 0 {
					return Some(i + 1);
				}
			}
			_ => {}
		}
	}
	None
}
fn commas(s: &str) -> Vec<String> {
	let (mut n, mut from, mut out) = (0i32, 0, Vec::new());
	for (i, c) in s.bytes().enumerate() {
		match c {
			b'(' | b'[' | b'{' | b'<' => n += 1,
			b')' | b']' | b'}' | b'>' => n -= 1,
			b',' if n == 0 => {
				out.push(s[from..i].trim().to_string());
				from = i + 1;
			}
			_ => {}
		}
	}
	if !s[from..].trim().is_empty() {
		out.push(s[from..].trim().to_string());
	}
	out
}
fn plain(src: &str) -> String {
	src.lines().map(|l| l.split("//").next().unwrap()).collect::<Vec<_>>().join("\n")
}
fn functions(src: &str) -> FxHashMap<String, Func> {
	let mut out = FxHashMap::default();
	let mut at = 0;
	while let Some(i) = src[at..].find("fn ").map(|i| i + at) {
		at = i + 3;
		if i > 0 && word(src.as_bytes()[i - 1] as char) {
			continue;
		}
		let Some(p) = src[at..].find('(').map(|p| p + at) else { break };
		let name = src[at..p].trim();
		let (Some(q), true) = (close(src, p), name.chars().all(word)) else { continue };
		let Some(b) = src[q..].find('{').map(|b| b + q) else { break };
		let Some(e) = close(src, b) else { break };
		let (names, args) = commas(&src[p + 1..q - 1]).iter().map(|a| a.split_once(':').unwrap_or((a, ""))).map(|(n, t)| (n.trim().to_string(), t.trim().to_string())).unzip();
		let gives = src[q..b].split_once("->").map_or("", |g| g.1).trim().to_string();
		out.insert(name.to_string(), Func { names, args, gives, body: src[b..e].to_string() });
		at = e;
	}
	out
}

/// One piece of a program at its outermost level.
#[derive(Clone, Debug)]
struct Step {
	/// name it gives a value to; empty for anything but `let`
	name: String,
	/// the value, or the whole text of any other statement
	text: String,
	call: Option<Call>,
}
#[derive(Clone, Debug)]
struct Call {
	func: String,
	args: Vec<String>,
	/// steps whose values it needs, in order; None: it hangs on things that change
	needs: Option<Vec<usize>>,
	stage: Option<usize>,
}

fn steps(body: &str) -> Vec<Step> {
	let b = body.as_bytes();
	let (mut out, mut from, mut i) = (Vec::new(), 0, 0);
	let mut put = |t: &str| {
		let t = t.trim();
		if t.is_empty() {
			return;
		}
		let l = t.strip_prefix("let ").and_then(|l| l.strip_suffix(';')).and_then(|l| l.split_once('='));
		out.push(match l {
			Some((n, v)) if n.trim().chars().all(word) => Step { name: n.trim().into(), text: v.trim().into(), call: None },
			_ => Step { name: String::new(), text: t.into(), call: None },
		});
	};
	while i < b.len() {
		match b[i] {
			b'(' | b'[' => i = close(body, i).unwrap_or(b.len()),
			b'{' => {
				i = close(body, i).unwrap_or(b.len());
				if !body[i..].trim_start().starts_with("else") && !body[i..].trim_start().starts_with(';') {
					put(&body[from..i]);
					from = i;
				}
			}
			b';' => {
				i += 1;
				put(&body[from..i]);
				from = i;
			}
			_ => i += 1,
		}
	}
	put(&body[from..]);
	out
}

struct Lib {
	funcs: FxHashMap<String, Func>,
	/// calls worth sharing
	heavy: FxHashSet<String>,
}
impl Lib {
	fn new(src: &str) -> Lib {
		let funcs = functions(&plain(src));
		let mut size: FxHashMap<&str, Option<usize>> = FxHashMap::default();
		// length of all the text behind a call; None: it does more than compute a value
		fn measure<'a>(n: &'a str, f: &'a FxHashMap<String, Func>, size: &mut FxHashMap<&'a str, Option<usize>>) -> Option<usize> {
			if let Some(s) = size.get(n) {
				return *s;
			}
			size.insert(n, None);
			let body = &f[n].body;
			let mut sum = Some(body.len());
			for w in names(body) {
				if ["rnd", "rnd1", "p", "gate", "split", "film", "aux", "vs", "vn", "rayQueryProceed"].contains(&w) && !f[n].names.iter().any(|a| a == w) && !["let", "var"].iter().any(|v| body.contains(&format!("{v} {w} ")) || body.contains(&format!("{v} {w}:"))) {
					sum = None;
				}
				if let Some((k, _)) = f.get_key_value(w) {
					let s = measure(k, f, size);
					sum = sum.zip(s).map(|(a, b)| a + b);
				}
			}
			size.insert(n, sum);
			sum
		}
		let ok = |t: &String| t == "f32" || t == "u32" || t == "i32" || t == "bool" || t.starts_with("vec") || t.starts_with("mat");
		let heavy = funcs.iter().filter(|(n, f)| measure(n, &funcs, &mut size).is_some_and(|s| s > HEAVY) && !f.gives.is_empty() && !f.gives.starts_with("Surf") && f.args.iter().all(|a| ok(a) || a.starts_with("ptr<function, Sh>"))).map(|(n, _)| n.clone()).collect();
		Lib { funcs, heavy }
	}
}
/// Letters of code behind a call that make it worth the trouble.
const HEAVY: usize = 300;
/// Values kept at the same time, at most.
const STAGES: usize = 48;

struct Prog {
	head: String,
	steps: Vec<Step>,
}
impl Prog {
	/// Cut a program into steps; None when it is not simple enough.
	fn read(code: &str, entry: &str, lib: &Lib) -> Option<Prog> {
		let code = plain(code);
		let at = code.find(&format!("fn {entry}("))?;
		let open = close(&code, at + 3 + entry.len())?;
		let open = open + code[open..].find('{')?;
		let end = close(&code, open)?;
		if !code[end..].trim().is_empty() || code[at..].contains("(*s).") && code[at..].split("(*s).").skip(1).any(|t| t.trim_start_matches(word).trim_start().starts_with("= ")) {
			return None;
		}
		let mut n = 0;
		let mut list: Vec<Step> = Vec::new();
		for mut s in steps(&code[open + 1..end - 1]) {
			if !s.name.is_empty() || !s.text.contains('{') {
				s.text = pull(&s.text, !s.name.is_empty(), lib, &mut n, &mut list);
			}
			if !s.name.is_empty() {
				s.call = whole(&s.text, lib);
			}
			list.push(s);
		}
		let mut p = Prog { head: code[..=open].to_string(), steps: list };
		let place: FxHashMap<String, usize> = p.steps.iter().enumerate().filter(|s| !s.1.name.is_empty()).map(|(i, s)| (s.name.clone(), i)).collect();
		let vars: FxHashSet<String> = p.steps.iter().filter(|s| s.name.is_empty()).flat_map(|s| s.text.split("var ").skip(1).map(|v| v.trim_start().chars().take_while(|c| word(*c)).collect::<String>())).collect();
		for i in 0..p.steps.len() {
			let Some(c) = &p.steps[i].call else { continue };
			let (mut need, mut stack, mut ok) = (FxHashSet::default(), c.args.clone(), true);
			while let Some(t) = stack.pop() {
				for w in names(&t) {
					ok &= !vars.contains(w) && !UNSTEADY.contains(&w);
					if let Some(k) = place.get(w).filter(|k| **k < i)
						&& need.insert(*k)
						&& p.steps[*k].call.is_none()
					{
						stack.push(p.steps[*k].text.clone());
					}
				}
			}
			let mut need: Vec<usize> = need.into_iter().collect();
			need.sort_unstable();
			p.steps[i].call.as_mut().unwrap().needs = ok.then_some(need);
		}
		Some(p)
	}
	fn put(&self, i: usize) -> String {
		let s = &self.steps[i];
		match s.call.as_ref().and_then(|c| c.stage) {
			Some(k) => format!("let {} = z{k};", s.name),
			None if s.name.is_empty() => s.text.clone(),
			None => format!("let {} = {};", s.name, s.text),
		}
	}
	fn text(&self) -> String {
		let mut t = self.head.clone();
		for i in 0..self.steps.len() {
			let _ = write!(t, "\n\t{}", self.put(i));
		}
		t + "\n}\n"
	}
}
/// Things that give another value at every call or follow the path.
const UNSTEADY: &[&str] = &["rnd", "rnd1", "occlusion", "path_count", "shader_ray", "p"];

fn whole(t: &str, lib: &Lib) -> Option<Call> {
	let p = t.find('(')?;
	(lib.heavy.contains(&t[..p]) && close(t, p) == Some(t.len())).then(|| Call { func: t[..p].into(), args: commas(&t[p + 1..t.len() - 1]), needs: None, stage: None })
}
/// Give every heavy call inside an expression a line of its own.
fn pull(t: &str, value: bool, lib: &Lib, n: &mut usize, out: &mut Vec<Step>) -> String {
	let mut t = t.to_string();
	let mut from = 0;
	loop {
		let b = t.as_bytes();
		let mut i = from;
		let mut found = None;
		while i < b.len() {
			if word(b[i] as char) {
				let a = i;
				while i < b.len() && word(b[i] as char) {
					i += 1;
				}
				if i < b.len() && b[i] == b'(' && lib.heavy.contains(&t[a..i]) && (a == 0 || b[a - 1] != b'.') {
					found = close(&t, i).map(|e| (a, i, e));
					break;
				}
			} else {
				i += 1;
			}
		}
		let Some((a, p, e)) = found else { return t };
		let inner = pull(&t[p + 1..e - 1], false, lib, n, out);
		let call = format!("{}({inner})", &t[a..p]);
		if value && a == 0 && e == t.len() {
			return call;
		}
		*n += 1;
		let name = format!("h{n}");
		out.push(Step { name: name.clone(), call: whole(&call, lib), text: call });
		from = a + name.len();
		t = format!("{}{name}{}", &t[..a], &t[e..]);
	}
}

/// Declarations, the stages before the `switch`, and the programs without what the stages do. `src` is all the code the
/// programs can call; `programs` are (number, text of `mat_number`). The stages know `k` (program), `m` (parameters), `s`.
pub fn fuse(src: &str, programs: &[(usize, String)]) -> (String, String, Vec<String>) {
	let lib = Lib::new(src);
	let mut all: Vec<Option<Prog>> = programs.iter().map(|(i, c)| Prog::read(c, &format!("mat_{i}"), &lib)).collect();
	let (mut declare, mut before) = (String::new(), String::new());
	let mut stage = 0;
	while stage < STAGES {
		// calls whose arguments are known by now, by function: programs that can go, programs that must wait
		let mut ready: FxHashMap<&str, (usize, usize)> = FxHashMap::default();
		for p in all.iter().flatten() {
			let mut seen: FxHashMap<&str, bool> = FxHashMap::default();
			for c in p.steps.iter().filter_map(|s| s.call.as_ref()).filter(|c| c.stage.is_none()) {
				let Some(need) = &c.needs else { continue };
				let go = need.iter().all(|k| p.steps[*k].call.as_ref().is_none_or(|c| c.stage.is_some()));
				*seen.entry(&c.func).or_default() |= go;
			}
			for (f, go) in seen {
				let e = ready.entry(f).or_default();
				if go { e.0 += 1 } else { e.1 += 1 }
			}
		}
		let Some((f, _)) = ready.into_iter().filter(|r| r.1.0 > 0).max_by(|a, b| (a.1.0 > 1, a.1.1 == 0, a.1.0, b.0).cmp(&(b.1.0 > 1, b.1.1 == 0, b.1.0, a.0))) else { break };
		let f = f.to_string();
		let types = &lib.funcs[&f].args;
		let mut cases: Vec<(String, Vec<usize>, Vec<String>)> = Vec::new();
		let mut with = 0;
		for (p, (id, _)) in all.iter_mut().zip(programs) {
			let Some(p) = p else { continue };
			let Some(i) = p.steps.iter().position(|s| s.call.as_ref().is_some_and(|c| c.stage.is_none() && c.func == f && c.needs.as_ref().is_some_and(|n| n.iter().all(|k| p.steps[*k].call.as_ref().is_none_or(|c| c.stage.is_some()))))) else { continue };
			let c = p.steps[i].call.as_ref().unwrap();
			let mut lets = String::new();
			for k in c.needs.as_ref().unwrap() {
				let _ = write!(lets, "{} ", p.put(*k));
			}
			let args = c.args.clone();
			p.steps[i].call.as_mut().unwrap().stage = Some(stage);
			with += 1;
			match cases.iter_mut().find(|c| c.0 == lets && c.2 == args) {
				Some(c) => c.1.push(*id),
				None => cases.push((lets, vec![*id], args)),
			}
		}
		// arguments that are the same everywhere stay in the call
		let same = |a: usize| types[a].starts_with("ptr") || cases.iter().all(|c| c.2[a] == cases[0].2[a]) && !names(&cases[0].2[a]).any(|w| cases[0].0.contains(&format!("let {w} ")) || w == "m");
		let vary: Vec<usize> = (0..types.len()).filter(|a| !same(*a)).collect();
		let _ = writeln!(declare, "var<private> z{stage}: {};", lib.funcs[&f].gives);
		before.push_str("\t{\n\t\tvar on = true;");
		for a in &vary {
			let _ = write!(before, " var a{a}: {};", types[*a]);
		}
		before.push_str("\n\t\tswitch (k) {\n");
		let missing = programs.len() > with;
		for (lets, ids, args) in &cases {
			let ids = ids.iter().map(|i| format!("{i}u")).collect::<Vec<_>>().join(", ");
			let set: String = vary.iter().map(|a| format!("a{a} = {}; ", args[*a])).collect();
			let _ = writeln!(before, "\t\t\tcase {ids}: {{ {}{set}}}", if vary.is_empty() { "" } else { lets });
		}
		let _ = writeln!(before, "\t\t\tdefault: {{{}}}\n\t\t}}", if missing { " on = false; " } else { "" });
		let args = (0..types.len()).map(|a| if vary.contains(&a) { format!("a{a}") } else { cases[0].2[a].clone() }).collect::<Vec<_>>().join(", ");
		let _ = writeln!(before, "\t\tif (on) {{ z{stage} = {f}({args}); }}\n\t}}");
		stage += 1;
	}
	(declare, before, all.iter().zip(programs).map(|(p, (_, c))| p.as_ref().map_or_else(|| c.clone(), Prog::text)).collect())
}

#[cfg(test)]
mod tests {
	use super::*;
	const LIB: &str = "
struct Edge { N: vec3f, w: f32 }
fn round(s: ptr<function, Sh>, r: f32) -> Edge { var o: Edge; for (var i = 0u; i < 9u; i++) { o.w += r; } return o; } // rounds
fn noise(p: vec3f, scale: f32) -> f32 { return fract(sin(dot(p * scale, vec3f(12.9898, 78.233, 37.719))) * 43758.5453); }
fn cheap(a: f32) -> f32 { return a; }
fn dice(a: f32) -> f32 { return a + rnd1() + 0. * 1111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111.; }
";
	fn go(p: &[&str]) -> (String, String, Vec<String>) {
		// short texts: count them as heavy
		let pad: String = LIB.lines().map(|l| if l.starts_with("fn cheap") { format!("{l}\n") } else { l.replace("return", &format!("let pad = {}; return", vec!["1."; 120].join("+"))) + "\n" }).collect();
		fuse(&pad, &p.iter().enumerate().map(|(i, b)| (i, format!("fn mat_{i}(s: ptr<function, Sh>, m: u32) -> Surf {{\n{b}\n}}\n"))).collect::<Vec<_>>())
	}
	#[test]
	fn shared_calls_happen_once() {
		let (d, b, p) = go(&[
			"\tlet x1 = round(s, .1);\n\tlet v2 = x1.N;\n\tlet x3 = noise(v2, 4.);\n\tvar s4 = surf_new(v2);\n\ts4.r = x3;\n\treturn s4;",
			"\tvar s1 = surf_new((*s).N);\n\ts1.r = cheap(2. * noise((*s).P, mp(m + 1u)));\n\treturn s1;",
			"\tlet x1 = round(s, .1);\n\tlet x2 = noise(x1.N, 4.);\n\tif (x2 > 0.) { let y = noise(x1.N, 5.); }\n\treturn surf_new(x1.N);",
		]);
		assert_eq!(d, "var<private> z0: Edge;\nvar<private> z1: f32;\n");
		assert!(b.contains("case 0u, 2u: { }") && b.contains("z0 = round(s, .1);"), "{b}");
		assert!(b.contains("case 0u: { let x1 = z0; let v2 = x1.N; a0 = v2; a1 = 4.; }"), "{b}");
		assert!(b.contains("case 1u: { a0 = (*s).P; a1 = mp(m + 1u); }"), "{b}");
		assert!(b.contains("z1 = noise(a0, a1);"), "{b}");
		assert!(p[0].contains("let x3 = z1;") && p[1].contains("s1.r = cheap(2. * h1);") && p[1].contains("let h1 = z1;"), "{p:#?}");
		assert!(p[2].contains("if (x2 > 0.) { let y = noise(x1.N, 5.); }"));
	}
	#[test]
	fn chance_and_changing_things_stay() {
		let (d, _, p) = go(&["\tvar f = 1.;\n\tf = 2.;\n\tlet x = noise((*s).P, f);\n\tlet y = dice(1.);\n\treturn surf_new(x);", "\tlet y = dice(1.);\n\treturn surf_new(y);"]);
		assert_eq!(d, "");
		assert!(p[0].contains("noise((*s).P, f)") && p[0].contains("dice(1.)"));
	}
}
