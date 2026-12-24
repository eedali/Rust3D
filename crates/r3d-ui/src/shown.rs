//! Pictures the card made, handed to the interface. Their memory comes back when the editor that shows them goes.
use crate::cx::Cx;
use egui::TextureId;
use egui_wgpu::wgpu::{FilterMode, TextureView};
use parking_lot::Mutex;
use std::sync::Arc;

/// What is needless from the next frame on: the present one may still show it.
pub type Gone = Arc<Mutex<Vec<TextureId>>>;

#[derive(Default)]
pub struct Shown {
	/// and which state of the picture it is
	tex: Option<(TextureId, u64)>,
	gone: Option<Gone>,
}
impl Shown {
	/// `epoch` changes whenever the picture is another texture, not when something else is drawn into it.
	pub fn show(&mut self, cx: &Cx, v: &TextureView, epoch: u64, f: FilterMode) -> TextureId {
		let id = match self.tex {
			Some((id, e)) if e == epoch => return id,
			Some((id, _)) => {
				cx.wgpu.renderer.write().update_egui_texture_from_wgpu_texture(&cx.gpu.device, v, f, id);
				id
			}
			None => cx.wgpu.renderer.write().register_native_texture(&cx.gpu.device, v, f),
		};
		self.tex = Some((id, epoch));
		self.gone = Some(cx.gone.clone());
		id
	}
	pub fn id(&self) -> Option<TextureId> {
		self.tex.map(|t| t.0)
	}
}
impl Drop for Shown {
	fn drop(&mut self) {
		if let (Some((id, _)), Some(g)) = (self.tex, &self.gone) {
			g.lock().push(id);
		}
	}
}
/// At the beginning of a frame.
pub fn sweep(cx: &Cx) {
	let l = std::mem::take(&mut *cx.gone.lock());
	if !l.is_empty() {
		let mut r = cx.wgpu.renderer.write();
		l.iter().for_each(|id| r.free_texture(id));
	}
}
