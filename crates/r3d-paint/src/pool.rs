//! Arrays that are handed out again and again while a small part of them changes. A copy nobody looks at any more is
//! brought up to date and given out anew, so a brush stroke does not copy a million vertices for every picture.
use r3d_core::Buf;
use rayon::prelude::*;

const CHUNK: usize = 1024;

pub struct Pool<T> {
	/// arrays given out, and which of their parts are out of date
	out: Vec<(Buf<T>, Vec<u64>)>,
	/// parts written since the last time
	fresh: Vec<u64>,
	any: bool,
}
impl<T> Default for Pool<T> {
	fn default() -> Self {
		Pool { out: Vec::new(), fresh: Vec::new(), any: false }
	}
}
impl<T: Copy + Send + Sync> Pool<T> {
	/// Element `i` was written.
	#[inline]
	pub fn touch(&mut self, i: usize) {
		let k = i / CHUNK;
		if k / 64 >= self.fresh.len() {
			self.fresh.resize(k / 64 + 1, 0);
		}
		self.fresh[k / 64] |= 1 << (k % 64);
		self.any = true;
	}
	pub fn touch_all(&mut self) {
		self.out.clear();
		self.any = true;
	}
	pub fn changed(&self) -> bool {
		self.any
	}
	/// The array the document has already.
	pub fn adopt(&mut self, b: &Buf<T>) {
		self.out = vec![(b.clone(), Vec::new())];
		self.fresh.clear();
		self.any = false;
	}
	/// The array given out last.
	pub fn last(&self) -> Option<&Buf<T>> {
		self.out.last().map(|x| &x.0)
	}
	/// The array as it is now: `n` elements that `get` knows.
	pub fn publish(&mut self, n: usize, get: impl Fn(usize) -> T + Sync) -> Buf<T> {
		if !self.any && let Some(b) = self.out.last().filter(|b| b.0.len() == n) {
			return b.0.clone();
		}
		for (_, stale) in &mut self.out {
			if stale.len() < self.fresh.len() {
				stale.resize(self.fresh.len(), 0);
			}
			stale.iter_mut().zip(&self.fresh).for_each(|(a, b)| *a |= b);
		}
		self.fresh.iter_mut().for_each(|x| *x = 0);
		self.any = false;
		let free = self.out.iter_mut().position(|b| b.0.own().is_some());
		let b = match free.map(|i| self.out.remove(i)) {
			Some((mut b, stale)) => {
				let v = b.own().unwrap();
				let old = v.len().min(n);
				v.truncate(n);
				v.par_chunks_mut(CHUNK).enumerate().with_min_len(16).filter(|(k, _)| stale.get(k / 64).is_some_and(|s| s >> (k % 64) & 1 == 1)).for_each(|(k, c)| c.iter_mut().enumerate().for_each(|(i, x)| *x = get(k * CHUNK + i)));
				v.extend((old..n).map(&get));
				b
			}
			None => (0..n).into_par_iter().with_min_len(1 << 14).map(&get).collect::<Vec<T>>().into(),
		};
		self.out.push((b.clone(), Vec::new()));
		// the document, the picture before it, an undo step: more are never in use
		if self.out.len() > 4 {
			self.out.remove(0);
		}
		b
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn arrays_are_used_again() {
		let mut src: Vec<u32> = (0..10_000).collect();
		let mut p = Pool::default();
		let a = p.publish(src.len(), |i| src[i]);
		assert_eq!(a[..], src[..]);
		assert!(p.publish(src.len(), |i| src[i]).same(&a));
		let old = a.key();
		src[5000] = 1;
		p.touch(5000);
		let b = p.publish(src.len(), |i| src[i]);
		assert!(b[..] == src[..] && a[5000] == 5000 && !b.same(&a));
		drop(a);
		src[9999] = 2;
		p.touch(9999);
		src.push(77);
		let c = p.publish(src.len(), |i| src[i]);
		assert_eq!(c.key(), old, "the first array comes back");
		assert_eq!(c[..], src[..]);
		drop(b);
		src.truncate(6000);
		assert_eq!(p.publish(src.len(), |i| src[i])[..], src[..]);
	}
}
