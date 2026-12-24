//! Reading and writing OpenEXR files with many layers.
use anyhow::{Context, Result, bail};
use exr::prelude::*;
use parking_lot::Mutex;
use rayon::prelude::*;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use std::time::SystemTime;

/// One picture of a file: channels side by side, top row first.
#[derive(Clone, Debug)]
pub struct Layer {
	/// `Depth`, `Combined`; empty for the picture itself
	pub name: String,
	pub channels: Vec<String>,
	pub width: usize,
	pub height: usize,
	pub data: Arc<Vec<f32>>,
}
impl Layer {
	pub fn color(&self) -> bool {
		self.channels.len() >= 3 && self.channels[0].eq_ignore_ascii_case("r")
	}
}
type Kept = Vec<(PathBuf, SystemTime, Arc<Vec<Layer>>)>;

/// Order of channels in a picture: RGBA, XYZW, UVA, the rest by name.
fn rank(c: &str) -> (usize, String) {
	("RGBXYZWUVA".find(&c.to_uppercase()).filter(|_| c.len() == 1).unwrap_or(99), c.to_string())
}
/// Everything in a file; the last few files are kept.
pub fn layers(p: &Path) -> Result<Arc<Vec<Layer>>> {
	static KEPT: LazyLock<Mutex<Kept>> = LazyLock::new(Default::default);
	let time = std::fs::metadata(p).and_then(|m| m.modified()).with_context(|| p.display().to_string())?;
	if let Some(k) = KEPT.lock().iter().find(|k| k.0 == p && k.1 == time) {
		return Ok(k.2.clone());
	}
	let im = read_all_flat_layers_from_file(p).with_context(|| p.display().to_string())?;
	let mut out: Vec<Layer> = Vec::new();
	for l in &im.layer_data {
		let (w, h) = (l.size.width(), l.size.height());
		let own = l.attributes.layer_name.as_ref().map(|n| n.to_string()).unwrap_or_default();
		// channels may carry the names of their layer and pass: `Main.Depth.Z`
		let mut groups: Vec<(String, Vec<(String, &FlatSamples)>)> = Vec::new();
		for c in &l.channel_data.list {
			let full = c.name.to_string();
			let (group, chan) = full.rsplit_once('.').map_or((String::new(), full.as_str()), |(a, b)| (a.to_string(), b));
			let name = if group.is_empty() { own.clone() } else { group };
			match groups.iter_mut().find(|g| g.0 == name) {
				Some(g) => g.1.push((chan.to_string(), &c.sample_data)),
				None => groups.push((name, vec![(chan.to_string(), &c.sample_data)])),
			}
		}
		for (name, mut chans) in groups {
			chans.sort_by_key(|c| rank(&c.0));
			chans.truncate(4);
			let n = chans.len();
			let mut data = vec![0.0f32; w * h * n];
			let planes: Vec<Vec<f32>> = chans.iter().map(|c| c.1.values_as_f32().collect()).collect();
			data.par_chunks_exact_mut(n).enumerate().for_each(|(i, p)| p.iter_mut().zip(&planes).for_each(|(v, c)| *v = c[i]));
			out.push(Layer { name, channels: chans.into_iter().map(|c| c.0).collect(), width: w, height: h, data: Arc::new(data) });
		}
	}
	if out.is_empty() {
		bail!("{} holds no picture", p.display());
	}
	let out = Arc::new(out);
	let mut k = KEPT.lock();
	k.retain(|k| k.0 != p);
	k.insert(0, (p.into(), time, out.clone()));
	k.truncate(4);
	Ok(out)
}

/// Write pictures as layers of one file; a single one without a name becomes an ordinary picture.
pub fn write(p: &Path, w: usize, h: usize, list: &[(String, Vec<&'static str>, Vec<f32>)], full: bool) -> Result<()> {
	let make = |(name, chans, data): &(String, Vec<&'static str>, Vec<f32>)| {
		let n = chans.len();
		let l: SmallVec<[AnyChannel<FlatSamples>; 4]> = chans
			.iter()
			.enumerate()
			.map(|(i, c)| {
				let v = data.par_iter().skip(i).step_by(n);
				let exact = full || !matches!(*c, "R" | "G" | "B" | "A");
				AnyChannel::new(*c, if exact { FlatSamples::F32(v.copied().collect()) } else { FlatSamples::F16(v.map(|v| f16::from_f32(*v)).collect()) })
			})
			.collect();
		let a = LayerAttributes { layer_name: (!name.is_empty()).then(|| Text::from(name.as_str())), ..Default::default() };
		exr::image::Layer::new((w, h), a, Encoding::SMALL_LOSSLESS, AnyChannels::sort(l))
	};
	let layers: Vec<_> = list.iter().map(make).collect();
	r3d_render::picture::whole(p, |p| {
		if let [one] = layers.as_slice() {
			Image::from_layer(one.clone()).write().to_file(p)?;
		} else {
			Image::from_layers(ImageAttributes::new(IntegerBounds::from_dimensions((w, h))), layers.clone()).write().to_file(p)?;
		}
		Ok(())
	})
}
