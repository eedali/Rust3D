//! An armature prepared for solving: numbers instead of names, parents before children. Made once per version of the
//! armature.
use glam::{Mat3, Mat4, Vec3};
use parking_lot::Mutex;
use r3d_core::{Armature, Bone, Document, Id};
use rustc_hash::{FxHashMap, FxHasher};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, LazyLock};

pub const NONE: u32 = u32::MAX;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Inherit {
	Full,
	None,
	Average,
	Aligned,
	FixShear,
}
#[derive(Clone, Copy)]
pub struct Flags {
	pub rotation: bool,
	pub scale: Inherit,
	pub local_location: bool,
	/// the plain product of matrices will do
	pub simple: bool,
}
/// How a bone hangs on its parent: its own rotation and scale go through `turn`, its location through `place`, and
/// `after` scales it in its own axes.
#[derive(Clone, Copy, Debug)]
pub struct Mount {
	pub at: Vec3,
	pub turn: Mat3,
	pub place: Mat3,
	pub after: Vec3,
}
impl Mount {
	pub fn matrix(&self) -> Mat4 {
		let mut m = Mat4::from_mat3(self.turn * Mat3::from_diagonal(self.after));
		m.w_axis = self.at.extend(1.0);
		m
	}
	/// Own channels to armature space.
	pub fn put(&self, l: Mat4) -> Mat4 {
		let mut m = Mat4::from_mat3(self.turn * Mat3::from_mat4(l) * Mat3::from_diagonal(self.after));
		m.w_axis = (self.at + self.place * l.w_axis.truncate()).extend(1.0);
		m
	}
	/// Armature space to own channels.
	pub fn take(&self, m: Mat4) -> Mat4 {
		let mut l = Mat4::from_mat3(self.turn.inverse() * Mat3::from_mat4(m) * Mat3::from_diagonal(self.after.recip()));
		l.w_axis = (self.place.inverse() * (m.w_axis.truncate() - self.at)).extend(1.0);
		l
	}
}
/// The rotation closest to a matrix (its polar part), by averaging it with its inverse transpose.
fn closest(m: Mat3) -> Mat3 {
	let mut q = m;
	for _ in 0..24 {
		let d = q.determinant();
		if d.abs() < 1e-18 {
			// flat: no single answer
			return r3d_core::decompose(Mat4::from_mat3(m)).1;
		}
		let t = q.inverse().transpose();
		let k = (t.determinant() / d).abs().powf(1.0 / 6.0);
		let n = (q * k + t * (1.0 / k)) * 0.5;
		let done = n.abs_diff_eq(q, 1e-7);
		q = n;
		if done {
			break;
		}
	}
	if q.determinant() < 0.0 { q * -1.0 } else { q }
}
/// Right angles again: Y stays, X and Z are straightened evenly around it, and the volume is kept.
fn straight(m: Mat3) -> Mat3 {
	let y = m.y_axis.normalize_or(Vec3::Y);
	let side = |v: Vec3, or: Vec3| {
		let v = v - y * y.dot(v);
		(v.length(), v.normalize_or(or))
	};
	let u = y.any_orthonormal_vector();
	let ((a, x), (b, z)) = (side(m.x_axis, u), side(m.z_axis, y.cross(u)));
	let (p, q) = ((x + z).normalize_or(x), (x - z).normalize_or(z));
	let k = (m.determinant().abs() / (m.y_axis.length() * a * b).max(1e-20)).sqrt();
	Mat3::from_cols((p + q) * std::f32::consts::FRAC_1_SQRT_2 * a * k, m.y_axis, (p - q) * std::f32::consts::FRAC_1_SQRT_2 * b * k)
}
/// A bone that bends.
pub struct Bendy {
	pub bone: u32,
	pub segments: usize,
	pub prev: u32,
	pub next: u32,
	/// the neighbour was named: its direction is taken as it is
	pub named: [bool; 2],
	/// turn of the next bone about this one at rest
	pub twist: f32,
	/// joints at rest, inverted
	pub rest_inv: Vec<Mat4>,
}
pub struct Rig {
	pub names: Vec<String>,
	pub index: Arc<FxHashMap<String, u32>>,
	pub parent: Vec<u32>,
	/// parents first
	pub order: Vec<u32>,
	/// number of ancestors
	pub depth: Vec<u32>,
	/// bone numbers by name, the order poses are stored in
	pub by_name: Vec<u32>,
	pub rest: Vec<Mat4>,
	pub inv: Vec<Mat4>,
	/// rest matrix relative to the parent's
	pub local: Vec<Mat4>,
	pub length: Vec<f32>,
	pub flags: Vec<Flags>,
	pub deform: Vec<bool>,
	pub first: Arc<Vec<u32>>,
	pub bendy: Vec<Bendy>,
	/// head and tail radius, distance and weight of the envelopes
	pub envelope: Vec<[f32; 4]>,
	/// changes when a mesh has to be bound again
	pub skin_key: u64,
}

impl Rig {
	pub fn new(a: &Armature) -> Rig {
		let n = a.bones.len();
		let mut index: FxHashMap<String, u32> = FxHashMap::default();
		for (i, b) in a.bones.iter().enumerate() {
			index.entry(b.name.clone()).or_insert(i as u32);
		}
		let mut parent: Vec<u32> = a.bones.iter().enumerate().map(|(i, b)| index.get(&b.parent).copied().filter(|p| *p != i as u32 && !b.parent.is_empty()).unwrap_or(NONE)).collect();
		let mut state = vec![0u8; n];
		let mut order = Vec::with_capacity(n);
		for i in 0..n {
			let mut stack = Vec::new();
			let mut k = i as u32;
			while k != NONE && state[k as usize] == 0 {
				state[k as usize] = 1;
				stack.push(k);
				k = parent[k as usize];
			}
			if k != NONE && state[k as usize] == 1 {
				// a circle in a broken file: cut it
				parent[*stack.last().unwrap() as usize] = NONE;
			}
			while let Some(k) = stack.pop() {
				state[k as usize] = 2;
				order.push(k);
			}
		}
		let mut depth = vec![0; n];
		for &i in &order {
			if parent[i as usize] != NONE {
				depth[i as usize] = depth[parent[i as usize] as usize] + 1;
			}
		}
		let mut by_name: Vec<u32> = (0..n as u32).collect();
		by_name.sort_by(|x, y| a.bones[*x as usize].name.cmp(&a.bones[*y as usize].name));
		let rest: Vec<Mat4> = a.bones.iter().map(Bone::rest).collect();
		let inv: Vec<Mat4> = rest.iter().map(|m| m.inverse()).collect();
		let local = (0..n).map(|i| if parent[i] == NONE { rest[i] } else { inv[parent[i] as usize] * rest[i] }).collect();
		let flags = a
			.bones
			.iter()
			.map(|b| {
				let scale = match b.inherit_scale.as_str() {
					"none" => Inherit::None,
					"average" => Inherit::Average,
					"aligned" => Inherit::Aligned,
					"fix_shear" => Inherit::FixShear,
					_ => Inherit::Full,
				};
				Flags { rotation: b.inherit_rotation, scale, local_location: b.local_location, simple: b.inherit_rotation && scale == Inherit::Full && b.local_location }
			})
			.collect();
		let mut first = Vec::with_capacity(n + 1);
		let mut at = 0;
		let mut bendy = Vec::new();
		for (i, b) in a.bones.iter().enumerate() {
			first.push(at);
			at += 1;
			let segments = b.segments.clamp(1, 32) as usize;
			if segments > 1 {
				at += segments as u32 + 1;
				let name = |s: &str| index.get(s).copied().unwrap_or(NONE);
				let prev = if !b.handle_in.is_empty() { name(&b.handle_in) } else if b.connected { parent[i] } else { NONE };
				let next = if !b.handle_out.is_empty() { name(&b.handle_out) } else { (0..n).find(|c| parent[*c] == i as u32 && a.bones[*c].connected).map_or(NONE, |c| c as u32) };
				bendy.push(Bendy { bone: i as u32, segments, prev, next, named: [!b.handle_in.is_empty(), !b.handle_out.is_empty()], twist: 0.0, rest_inv: Vec::new() });
			}
		}
		first.push(at);
		let mut r = Rig { names: a.bones.iter().map(|b| b.name.clone()).collect(), index: Arc::new(index), parent, order, depth, by_name, rest, inv, local, length: a.bones.iter().map(|b| b.length()).collect(), flags, deform: a.bones.iter().map(|b| b.deform).collect(), first: Arc::new(first), bendy, envelope: a.bones.iter().map(|b| [b.head_radius, b.tail_radius, b.envelope_distance, b.envelope_weight]).collect(), skin_key: 0 };
		let mut done = std::mem::take(&mut r.bendy);
		for b in &mut done {
			let (m, twist) = crate::solve::joints(&r, b, &r.rest, None);
			b.twist = twist;
			b.rest_inv = m.iter().map(|m| m.inverse()).collect();
		}
		r.bendy = done;
		let mut h = FxHasher::default();
		for i in 0..n {
			(&r.names[i], r.deform[i], r.first[i]).hash(&mut h);
			r.rest[i].to_cols_array().iter().chain(&r.envelope[i]).chain(&[r.length[i]]).for_each(|v| v.to_bits().hash(&mut h));
		}
		r.skin_key = h.finish();
		r
	}
	pub fn len(&self) -> usize {
		self.names.len()
	}
	pub fn is_empty(&self) -> bool {
		self.names.is_empty()
	}
	pub fn bone(&self, name: &str) -> Option<usize> {
		self.index.get(name).map(|i| *i as usize)
	}
	/// How a bone hangs on its parent, given where the parent is.
	pub fn mount(&self, pose: &[Mat4], i: usize) -> Mount {
		let p = self.parent[i];
		let f = self.flags[i];
		if p == NONE {
			let r = Mat3::from_mat4(self.rest[i]);
			return Mount { at: self.rest[i].w_axis.truncate(), turn: r, place: if f.local_location { r } else { Mat3::IDENTITY }, after: Vec3::ONE };
		}
		let pm = pose[p as usize];
		let full = pm * self.local[i];
		let (c, up) = (Mat3::from_mat4(full), Mat3::from_mat4(pm));
		let (at, place) = (full.w_axis.truncate(), if f.local_location { c } else { up });
		if f.rotation && f.scale == Inherit::Full {
			return Mount { at, turn: c, place, after: Vec3::ONE };
		}
		// what is inherited is the rotation closest to the full matrix, and a stretch that is told apart from it
		let near = closest(c);
		let stretch = match f.scale {
			Inherit::Full => near.transpose() * c,
			Inherit::None | Inherit::Aligned => Mat3::IDENTITY,
			Inherit::Average => Mat3::from_diagonal(Vec3::splat(up.determinant().abs().cbrt())),
			Inherit::FixShear => near.transpose() * straight(c),
		};
		let after = if f.scale == Inherit::Aligned { Vec3::new(up.x_axis.length(), up.y_axis.length(), up.z_axis.length()) } else { Vec3::ONE };
		Mount { at, turn: if f.rotation { near } else { Mat3::from_mat4(self.rest[i]) } * stretch, place, after }
	}
	/// The space a bone's own channels live in: where the bone would be without a pose of its own.
	pub fn base(&self, pose: &[Mat4], i: usize) -> Mat4 {
		self.mount(pose, i).matrix()
	}
	/// Bones from the one before the root down to `i`, `i` last.
	pub fn chain(&self, i: usize, count: usize) -> Vec<u32> {
		let mut out = vec![i as u32];
		let mut k = self.parent[i];
		while k != NONE && (count == 0 || out.len() < count) {
			out.push(k);
			k = self.parent[k as usize];
		}
		out.reverse();
		out
	}
}
type Kept = FxHashMap<(u32, u64), Arc<Rig>>;
static KEPT: LazyLock<Mutex<Kept>> = LazyLock::new(Default::default);
pub fn rig_of(doc: &Document, id: Id<Armature>) -> Option<Arc<Rig>> {
	let s = doc.armatures.slot(id)?;
	let k = (id.idx, s.stamp);
	if let Some(r) = KEPT.lock().get(&k) {
		return Some(r.clone());
	}
	let r = Arc::new(Rig::new(&s.item));
	let mut c = KEPT.lock();
	if c.len() > 256 {
		c.clear();
	}
	c.insert(k, r.clone());
	Some(r)
}
