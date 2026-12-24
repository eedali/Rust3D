//! Expressions of drivers: numbers, variables, arithmetic, comparisons, `a if c else b`, and the usual functions.
//! They are parsed once and evaluated many times.
use anyhow::{Result, anyhow, bail};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Op {
	Add,
	Sub,
	Mul,
	Div,
	Floor,
	Rem,
	Pow,
	Lt,
	Gt,
	Le,
	Ge,
	Eq,
	Ne,
	And,
	Or,
}
#[derive(Clone, Debug)]
enum N {
	Num(f64),
	Var(u32),
	Neg(Box<N>),
	Not(Box<N>),
	Bin(Op, Box<N>, Box<N>),
	If(Box<N>, Box<N>, Box<N>),
	Call(&'static Func, Vec<N>),
}
/// A parsed expression with the names it reads.
#[derive(Clone, Debug)]
pub struct Expr {
	root: N,
	names: Vec<String>,
}
impl Expr {
	pub fn parse(src: &str) -> Result<Expr> {
		let mut p = P { t: lex(src)?, i: 0, names: Vec::new(), depth: 0 };
		let root = p.ternary()?;
		if p.i < p.t.len() {
			bail!("unexpected '{}' in '{src}'", p.t[p.i]);
		}
		Ok(Expr { root, names: p.names })
	}
	/// Variables in the order `eval` wants their values.
	pub fn names(&self) -> &[String] {
		&self.names
	}
	pub fn eval(&self, vals: &[f64]) -> f64 {
		go(&self.root, vals)
	}
}
/// Parse and evaluate in one go.
pub fn eval(src: &str, vars: &dyn Fn(&str) -> Option<f64>) -> Result<f64> {
	let e = Expr::parse(src)?;
	let v = e.names.iter().map(|n| vars(n).or((n == "e").then_some(std::f64::consts::E)).ok_or_else(|| anyhow!("unknown name '{n}'"))).collect::<Result<Vec<_>>>()?;
	Ok(e.eval(&v))
}

fn go(n: &N, v: &[f64]) -> f64 {
	let b = |x: bool| x as i32 as f64;
	match n {
		N::Num(x) => *x,
		N::Var(i) => v[*i as usize],
		N::Neg(a) => -go(a, v),
		N::Not(a) => b(go(a, v) == 0.0),
		N::If(a, c, e) => go(if go(c, v) != 0.0 { a } else { e }, v),
		N::Bin(op, x, y) => {
			let a = go(x, v);
			match op {
				Op::And => return if a == 0.0 { a } else { go(y, v) },
				Op::Or => return if a != 0.0 { a } else { go(y, v) },
				_ => {}
			}
			let c = go(y, v);
			match op {
				Op::Add => a + c,
				Op::Sub => a - c,
				Op::Mul => a * c,
				Op::Div => a / c,
				Op::Floor => (a / c).floor(),
				Op::Rem => a.rem_euclid(c),
				Op::Pow => a.powf(c),
				Op::Lt => b(a < c),
				Op::Gt => b(a > c),
				Op::Le => b(a <= c),
				Op::Ge => b(a >= c),
				Op::Eq => b(a == c),
				_ => b(a != c),
			}
		}
		N::Call(f, a) => {
			let mut buf = [0.0; 8];
			if a.len() <= 8 {
				for (o, x) in buf.iter_mut().zip(a) {
					*o = go(x, v);
				}
				(f.run)(&buf[..a.len()])
			} else {
				(f.run)(&a.iter().map(|x| go(x, v)).collect::<Vec<_>>())
			}
		}
	}
}

#[derive(Debug)]
struct Func {
	name: &'static str,
	/// fewest and most arguments
	args: (usize, usize),
	run: fn(&[f64]) -> f64,
}
const MANY: usize = usize::MAX;
static FUNCS: &[Func] = &[
	Func { name: "sin", args: (1, 1), run: |a| a[0].sin() },
	Func { name: "cos", args: (1, 1), run: |a| a[0].cos() },
	Func { name: "tan", args: (1, 1), run: |a| a[0].tan() },
	Func { name: "asin", args: (1, 1), run: |a| a[0].clamp(-1.0, 1.0).asin() },
	Func { name: "acos", args: (1, 1), run: |a| a[0].clamp(-1.0, 1.0).acos() },
	Func { name: "atan", args: (1, 1), run: |a| a[0].atan() },
	Func { name: "atan2", args: (2, 2), run: |a| a[0].atan2(a[1]) },
	Func { name: "sinh", args: (1, 1), run: |a| a[0].sinh() },
	Func { name: "cosh", args: (1, 1), run: |a| a[0].cosh() },
	Func { name: "tanh", args: (1, 1), run: |a| a[0].tanh() },
	Func { name: "sqrt", args: (1, 1), run: |a| a[0].max(0.0).sqrt() },
	Func { name: "exp", args: (1, 1), run: |a| a[0].exp() },
	Func { name: "log", args: (1, 2), run: |a| if a.len() > 1 { a[0].log(a[1]) } else { a[0].ln() } },
	Func { name: "log2", args: (1, 1), run: |a| a[0].log2() },
	Func { name: "log10", args: (1, 1), run: |a| a[0].log10() },
	Func { name: "pow", args: (2, 2), run: |a| a[0].powf(a[1]) },
	Func { name: "abs", args: (1, 1), run: |a| a[0].abs() },
	Func { name: "fabs", args: (1, 1), run: |a| a[0].abs() },
	Func { name: "sign", args: (1, 1), run: |a| if a[0] > 0.0 { 1.0 } else if a[0] < 0.0 { -1.0 } else { 0.0 } },
	Func { name: "floor", args: (1, 1), run: |a| a[0].floor() },
	Func { name: "ceil", args: (1, 1), run: |a| a[0].ceil() },
	Func { name: "round", args: (1, 1), run: |a| a[0].round() },
	Func { name: "int", args: (1, 1), run: |a| a[0].trunc() },
	Func { name: "trunc", args: (1, 1), run: |a| a[0].trunc() },
	Func { name: "fract", args: (1, 1), run: |a| a[0] - a[0].floor() },
	Func { name: "fmod", args: (2, 2), run: |a| a[0] % a[1] },
	Func { name: "hypot", args: (2, 2), run: |a| a[0].hypot(a[1]) },
	Func { name: "radians", args: (1, 1), run: |a| a[0].to_radians() },
	Func { name: "degrees", args: (1, 1), run: |a| a[0].to_degrees() },
	Func { name: "min", args: (1, MANY), run: |a| a.iter().copied().fold(f64::INFINITY, f64::min) },
	Func { name: "max", args: (1, MANY), run: |a| a.iter().copied().fold(f64::NEG_INFINITY, f64::max) },
	Func {
		name: "clamp",
		args: (1, 3),
		run: |a| {
			let lo = a.get(1).copied().unwrap_or(0.0);
			a[0].max(lo).min(a.get(2).copied().unwrap_or(1.0).max(lo))
		},
	},
	Func { name: "lerp", args: (3, 3), run: |a| a[0] + (a[1] - a[0]) * a[2] },
	Func { name: "mix", args: (3, 3), run: |a| a[0] + (a[1] - a[0]) * a[2] },
	Func { name: "step", args: (2, 2), run: |a| (a[1] >= a[0]) as i32 as f64 },
	Func {
		name: "smoothstep",
		args: (3, 3),
		run: |a| {
			let t = ((a[2] - a[0]) / (a[1] - a[0])).clamp(0.0, 1.0);
			t * t * (3.0 - 2.0 * t)
		},
	},
	Func {
		name: "remap",
		args: (5, 5),
		run: |a| {
			let t = if a[2] == a[1] { 0.0 } else { ((a[0] - a[1]) / (a[2] - a[1])).clamp(0.0, 1.0) };
			a[3] + (a[4] - a[3]) * t
		},
	},
	Func {
		name: "pingpong",
		args: (2, 2),
		run: |a| {
			let x = a[0].rem_euclid(2.0 * a[1]);
			if x > a[1] { 2.0 * a[1] - x } else { x }
		},
	},
	Func { name: "noise", args: (1, 2), run: |a| crate::curve::noise(a[0] + a.get(1).copied().unwrap_or(0.0) * 101.7) },
	Func { name: "rand", args: (1, 1), run: |a| crate::curve::hash(a[0].to_bits() as i64) * 0.5 + 0.5 },
];

fn lex(s: &str) -> Result<Vec<String>> {
	let c: Vec<char> = s.chars().collect();
	let (mut out, mut i) = (Vec::new(), 0);
	while i < c.len() {
		let a = i;
		if c[i].is_whitespace() {
			i += 1;
			continue;
		}
		if c[i].is_ascii_digit() || (c[i] == '.' && c.get(i + 1).is_some_and(|x| x.is_ascii_digit())) {
			while i < c.len() && (c[i].is_ascii_digit() || c[i] == '.' || ((c[i] == '+' || c[i] == '-') && matches!(c[i - 1], 'e' | 'E')) || (matches!(c[i], 'e' | 'E'))) {
				i += 1;
			}
		} else if c[i].is_alphabetic() || c[i] == '_' {
			while i < c.len() && (c[i].is_alphanumeric() || c[i] == '_') {
				i += 1;
			}
		} else {
			let two: String = c[i..(i + 2).min(c.len())].iter().collect();
			i += if ["**", "<=", ">=", "==", "!=", "//"].contains(&two.as_str()) { 2 } else { 1 };
			if !"+-*/%()<>,=!".contains(c[a]) {
				bail!("'{}' is not allowed in an expression", c[a]);
			}
		}
		out.push(c[a..i].iter().collect());
	}
	Ok(out)
}
struct P {
	t: Vec<String>,
	i: usize,
	names: Vec<String>,
	depth: u32,
}
fn bin(op: Op, a: N, b: N) -> N {
	N::Bin(op, Box::new(a), Box::new(b))
}
impl P {
	fn peek(&self) -> &str {
		self.t.get(self.i).map(String::as_str).unwrap_or("")
	}
	fn eat(&mut self, s: &str) -> bool {
		let y = self.peek() == s;
		self.i += y as usize;
		y
	}
	fn ternary(&mut self) -> Result<N> {
		self.depth += 1;
		if self.depth > 64 {
			bail!("the expression is nested too deeply");
		}
		let a = self.or()?;
		let r = if self.eat("if") {
			let c = self.or()?;
			if !self.eat("else") {
				bail!("'if' without 'else': write  a if condition else b");
			}
			N::If(Box::new(a), Box::new(c), Box::new(self.ternary()?))
		} else {
			a
		};
		self.depth -= 1;
		Ok(r)
	}
	fn or(&mut self) -> Result<N> {
		let mut a = self.and()?;
		while self.eat("or") {
			a = bin(Op::Or, a, self.and()?);
		}
		Ok(a)
	}
	fn and(&mut self) -> Result<N> {
		let mut a = self.cmp()?;
		while self.eat("and") {
			a = bin(Op::And, a, self.cmp()?);
		}
		Ok(a)
	}
	fn cmp(&mut self) -> Result<N> {
		if self.eat("not") {
			self.deeper()?;
			let r = N::Not(Box::new(self.cmp()?));
			self.depth -= 1;
			return Ok(r);
		}
		let a = self.sum()?;
		let op = match self.peek() {
			"<" => Op::Lt,
			">" => Op::Gt,
			"<=" => Op::Le,
			">=" => Op::Ge,
			"==" => Op::Eq,
			"!=" => Op::Ne,
			"=" => bail!("use == to compare"),
			_ => return Ok(a),
		};
		self.i += 1;
		Ok(bin(op, a, self.sum()?))
	}
	fn sum(&mut self) -> Result<N> {
		let mut a = self.term()?;
		loop {
			let op = match self.peek() {
				"+" => Op::Add,
				"-" => Op::Sub,
				_ => return Ok(a),
			};
			self.i += 1;
			a = bin(op, a, self.term()?);
		}
	}
	fn term(&mut self) -> Result<N> {
		let mut a = self.unary()?;
		loop {
			let op = match self.peek() {
				"*" => Op::Mul,
				"/" => Op::Div,
				"//" => Op::Floor,
				"%" => Op::Rem,
				_ => return Ok(a),
			};
			self.i += 1;
			a = bin(op, a, self.unary()?);
		}
	}
	fn deeper(&mut self) -> Result<()> {
		self.depth += 1;
		if self.depth > 64 {
			bail!("the expression is nested too deeply");
		}
		Ok(())
	}
	fn unary(&mut self) -> Result<N> {
		if self.eat("-") {
			self.deeper()?;
			let r = N::Neg(Box::new(self.unary()?));
			self.depth -= 1;
			return Ok(r);
		}
		if self.eat("+") {
			self.deeper()?;
			let r = self.unary();
			self.depth -= 1;
			return r;
		}
		let a = self.atom()?;
		if self.eat("**") { Ok(bin(Op::Pow, a, self.unary()?)) } else { Ok(a) }
	}
	fn atom(&mut self) -> Result<N> {
		let t = self.peek().to_string();
		self.i += 1;
		if t == "(" {
			let v = self.ternary()?;
			if !self.eat(")") {
				bail!("a ')' is missing");
			}
			return Ok(v);
		}
		if t.starts_with(|c: char| c.is_ascii_digit() || c == '.') {
			return Ok(N::Num(t.parse().map_err(|_| anyhow!("'{t}' is not a number"))?));
		}
		if !t.is_empty() && !t.starts_with(|c: char| c.is_alphabetic() || c == '_') {
			bail!("'{t}' is not expected here");
		}
		if self.eat("(") {
			let mut a = Vec::new();
			while !self.eat(")") {
				a.push(self.ternary()?);
				if !self.eat(",") && self.peek() != ")" {
					bail!("a ')' is missing after {t}(");
				}
			}
			let f = FUNCS.iter().find(|f| f.name == t).ok_or_else(|| anyhow!("no function '{t}'; there are {}", FUNCS.iter().map(|f| f.name).collect::<Vec<_>>().join(", ")))?;
			if a.len() < f.args.0 || a.len() > f.args.1 {
				let n = if f.args.0 == f.args.1 { f.args.0.to_string() } else if f.args.1 == MANY { format!("at least {}", f.args.0) } else { format!("{} to {}", f.args.0, f.args.1) };
				bail!("{t} takes {n} value{}, not {}", if f.args == (1, 1) { "" } else { "s" }, a.len());
			}
			return Ok(N::Call(f, a));
		}
		Ok(match t.as_str() {
			"pi" => N::Num(std::f64::consts::PI),
			"tau" => N::Num(std::f64::consts::TAU),
			"True" | "true" => N::Num(1.0),
			"False" | "false" => N::Num(0.0),
			"" => bail!("the expression ends too early"),
			"if" | "else" | "and" | "or" | "not" => bail!("'{t}' is not expected here"),
			_ => {
				let i = self.names.iter().position(|n| *n == t).unwrap_or_else(|| {
					self.names.push(t.clone());
					self.names.len() - 1
				});
				N::Var(i as u32)
			}
		})
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn expressions() {
		let v = |n: &str| match n {
			"a" => Some(2.0),
			"b_1" => Some(-3.0),
			_ => None,
		};
		for (s, want) in [
			("-a + 1", -1.0),
			("a ** 3 * 2", 16.0),
			("-a**2", -4.0),
			("max(a, b_1, 5) - 1e-1", 4.9),
			("1 if a > 1 and b_1 < 0 else 7", 1.0),
			("(a + 4) % 4 // 1", 2.0),
			("sin(pi / 2)", 1.0),
			("not a", 0.0),
			("clamp(5)", 1.0),
			("clamp(a, 3, 9)", 3.0),
			("smoothstep(0, 4, a)", 0.5),
			("lerp(1, 3, 0.25)", 1.5),
			("remap(a, 0, 4, 10, 20)", 15.0),
			("pingpong(7, 3)", 1.0),
			("pow(a, 0.5) ** 2", 2.0),
			("abs(floor(b_1 - 0.5))", 4.0),
			("a == 2 or b_1", 1.0),
			("1 if 0 else 2 if 0 else 3", 3.0),
		] {
			assert!((eval(s, &v).unwrap() - want).abs() < 1e-12, "{s}");
		}
		for s in ["a +", "(a", "foo(1)", "c", "a b", "__import__('os')", "", "1;2", "sin()", "sin(1, 2)", "a = 2", "* 2", "1 if a", ")"] {
			assert!(eval(s, &v).is_err(), "{s}");
		}
		assert!(eval(&"-".repeat(100_000), &v).is_err() && eval(&"(".repeat(100_000), &v).is_err());
		let n: Vec<f64> = (0..200).map(|i| eval(&format!("noise({i} * 0.1)"), &v).unwrap()).collect();
		assert!(n.iter().all(|x| x.abs() <= 1.0) && n.windows(2).all(|w| (w[0] - w[1]).abs() < 0.5) && n.iter().any(|x| x.abs() > 0.1));
	}
	#[test]
	fn errors_say_what_is_wrong() {
		let e = |s: &str| Expr::parse(s).unwrap_err().to_string();
		assert!(e("foo(1)").contains("smoothstep"));
		assert!(e("a = 1").contains("=="));
		assert!(e("lerp(1)").contains("3 values"));
	}
}
