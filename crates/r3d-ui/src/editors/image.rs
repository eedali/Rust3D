//! Pictures: the render as it grows, and the images of the file.
use super::{Editor, brush};
use crate::cx::Cx;
use crate::i18n::{message, messages, tr, trf};
use crate::theme;
use egui::{Align2, Color32, ColorImage, FontId, Pos2, Rect, Sense, TextureHandle, TextureOptions, Ui, Vec2};
use egui_phosphor::regular as icon;
use r3d_core::{DataKind, Id, Image};
use r3d_core::data::Pixels;
use rayon::prelude::*;
use serde_json::{Value as Json, json};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

/// A flat picture that is moved and zoomed: shared by the editors that show one.
#[derive(Clone, Copy, Debug)]
pub struct Canvas {
	/// points on the screen for one unit of the picture
	pub zoom: f32,
	/// middle of the picture from the middle of the area
	pub shift: Vec2,
	/// keep the whole picture in the area
	pub fit: bool,
}
impl Default for Canvas {
	fn default() -> Self {
		Canvas { zoom: 1.0, shift: Vec2::ZERO, fit: true }
	}
}
impl Canvas {
	/// Move with the middle button (and the left one if the editor has no other use for it), zoom with the wheel.
	pub fn navigate(&mut self, cx: &mut Cx, ui: &Ui, resp: &egui::Response, rect: Rect, size: Vec2, left: bool) {
		if self.fit && size.min_elem() > 0.0 {
			self.zoom = (rect.width() / size.x).min(rect.height() / size.y) * if left { 0.97 } else { 0.88 };
			self.shift = Vec2::ZERO;
		}
		if resp.dragged_by(egui::PointerButton::Middle) || left && resp.dragged_by(egui::PointerButton::Primary) {
			self.shift += resp.drag_delta();
			self.fit = false;
		}
		if let Some(m) = resp.hover_pos() {
			let (s, z) = ui.input(|i| (i.smooth_scroll_delta().y, i.zoom_delta()));
			self.zoom_at(m, rect, (s * 0.004).exp() * z, size);
			if cx.press("Home") {
				self.fit = true;
			}
		}
	}
	pub fn zoom_at(&mut self, m: Pos2, rect: Rect, k: f32, size: Vec2) {
		if k != 1.0 {
			let c = rect.center() + self.shift;
			let s = size.max_elem().max(1e-3);
			self.zoom = (self.zoom * k).clamp(10.0 / s, 2e5 / s.min(2000.0));
			self.shift = m + (c - m) * k - rect.center();
			self.fit = false;
		}
	}
	/// Where the picture lies on the screen.
	pub fn rect(&self, rect: Rect, size: Vec2) -> Rect {
		Rect::from_center_size(rect.center() + self.shift, size * self.zoom)
	}
}
/// A picture as a texture of the interface, made anew when it changes; painted pictures in parts.
#[derive(Default)]
pub struct Shown {
	pub tex: Option<TextureHandle>,
	/// what the texture was made from
	seen: Option<Source>,
}
impl Shown {
	/// The texture of an image of the file and its size.
	pub fn image(&mut self, cx: &Cx, name: &str) -> Option<(egui::TextureId, usize, usize)> {
		let s = source(cx, name)?;
		self.upload(&cx.ctx, &s);
		Some((self.tex.as_ref()?.id(), s.w, s.h))
	}
	/// Bring the texture up to date. True if the picture is another one than before.
	fn upload(&mut self, ctx: &egui::Context, s: &Source) -> bool {
		if self.tex.is_some() && self.seen.as_ref().is_some_and(|b| b.key == s.key) {
			return false;
		}
		let o = TextureOptions { magnification: egui::TextureFilter::Nearest, minification: egui::TextureFilter::Linear, mipmap_mode: Some(egui::TextureFilter::Linear), ..Default::default() };
		let was = self.seen.replace(s.clone());
		let Some(t) = &mut self.tex else {
			self.tex = Some(ctx.load_texture("image", s.cut([0, 0, s.w, s.h]), o));
			return true;
		};
		let same = was.filter(|b| t.resolution() == [s.w, s.h] && (b.w, b.h) == (s.w, s.h) && matches!((&b.px, &s.px), (Px::Image(..), Px::Image(..))));
		let rects = same.and_then(|b| r3d_core::buf::painted_since(b.key, s.key)).filter(|l| l.iter().map(|r| r[2] as usize * r[3] as usize).sum::<usize>() < s.w * s.h / 2);
		match rects {
			Some(l) => l.iter().map(|r| r.map(|x| x as usize)).filter(|r| r[0] < s.w && r[1] < s.h).for_each(|[x, y, w, h]| t.set_partial([x, y], s.cut([x, y, w.min(s.w - x), h.min(s.h - y)]), o)),
			None => t.set(s.cut([0, 0, s.w, s.h]), o),
		}
		true
	}
}
/// Name that stands for what the Viewer of the compositor shows.
pub const VIEWER: &str = "@viewer";
/// The Viewer of the compositor, worked out again when the graph or the render changes.
#[derive(Default)]
pub struct Viewer {
	comp: Option<r3d_comp::comp::Comp>,
	seen: u64,
	src: Option<Source>,
	tex: Shown,
	notes: Vec<String>,
}
impl Viewer {
	/// The picture as a texture, and its size.
	pub fn texture(&mut self, cx: &Cx) -> Option<(egui::TextureId, Vec2)> {
		let s = self.show(cx)?;
		self.tex.upload(&cx.ctx, &s);
		Some((self.tex.tex.as_ref()?.id(), Vec2::new(s.w as f32, s.h as f32)))
	}
	fn show(&mut self, cx: &Cx) -> Option<Source> {
		let d = &cx.s.doc;
		let mut h = rustc_hash::FxHasher::default();
		(d.scenes.stamp(), d.node_groups.stamp(), d.images.stamp(), r3d_comp::comp::last().map(|l| Arc::as_ptr(&l) as usize), cx.time().to_bits()).hash(&mut h);
		let key = h.finish().max(1);
		if key != self.seen {
			self.seen = key;
			let c = self.comp.get_or_insert_with(|| r3d_comp::comp::Comp::new(cx.gpu.clone()));
			let root = cx.s.path.as_ref().and_then(|p| p.parent()).map(|p| p.to_path_buf());
			(self.src, self.notes) = match r3d_comp::comp::viewed(c, d, root, cx.time()) {
				Ok((t, n)) => {
					let rgb: Vec<u8> = t.px.as_chunks::<4>().0.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
					(Some(Source { key: key as usize, w: t.width as usize, h: t.height as usize, px: Px::Render(Arc::new(rgb)) }), n.iter().map(|n| format!("{}: {}", n.node, n.text)).collect())
				}
				Err(e) => (None, vec![format!("{e:#}")]),
			};
		}
		self.src.clone()
	}
}
/// The picture to show: an image of the file, or without a name the render.
fn source(cx: &Cx, name: &str) -> Option<Source> {
	if name.is_empty() {
		let p = cx.job.as_ref()?.progress.lock().picture.clone()?;
		return Some(Source { key: Arc::as_ptr(&p) as usize, w: p.width, h: p.height, px: Px::Render(p.rgb.clone()) });
	}
	Source::of(cx.s.doc.images.get(cx.s.doc.find(name)?)?)
}
/// An image as a texture wants it.
pub fn texture_of(i: &Image) -> Option<ColorImage> {
	let s = Source::of(i)?;
	Some(s.cut([0, 0, s.w, s.h]))
}
/// The pixels of an image as the screen wants them.
pub fn rgb(i: &Image) -> Option<Vec<u8>> {
	let s = Source::of(i)?;
	Some((0..s.w * s.h).flat_map(|i| s.at(i)).collect())
}

type Islands = ((usize, usize), r3d_core::Buf<glam::Vec2>, Arc<Vec<[glam::Vec2; 2]>>);
#[derive(Default)]
pub struct ImageEditor {
	/// name of an image; empty = the render
	name: String,
	canvas: Canvas,
	show: Shown,
	film: super::film::Film,
	/// commands seen so far
	log: usize,
	/// the render that is shown, and which one it is
	pixels: Option<Arc<Vec<u8>>>,
	run: usize,
	/// brushes work on the image
	paint: bool,
	uvs: Option<Islands>,
	/// the picture before this one, to compare with
	old: Option<Arc<Vec<u8>>>,
	compare: bool,
}
impl ImageEditor {
	/// A film at the frame of the scene.
	fn reel(&mut self, cx: &mut Cx, ui: &Ui, resp: &egui::Response, i: &Image) {
		let (rect, size) = (resp.rect, Vec2::new(i.width.max(1) as f32, i.height.max(1) as f32));
		let p = ui.painter_at(rect);
		self.canvas.navigate(cx, ui, resp, rect, size, true);
		let r = self.canvas.rect(rect, size);
		if let Some((t, ..)) = self.film.show(cx, i) {
			p.image(t, r, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
		}
		cx.pictures.push((self.name.clone(), r));
		if let Some(e) = &self.film.error {
			super::dopesheet::hint(&p, rect, &message(e));
		}
		let mut t = format!("{} x {}   {} {}/{}", i.width, i.height, tr("Picture"), (cx.time() + 0.5).floor() as i32 - i.frame_start + 1, i.frame_count);
		if let (Some(m), Some(c)) = (resp.hover_pos(), &self.film.image) {
			let q = (m - r.min) / self.canvas.zoom;
			if q.x >= 0.0 && q.y >= 0.0 && (q.x as usize) < c.width() && (q.y as usize) < c.height() {
				let k = c.pixels()[q.y as usize * c.width() + q.x as usize];
				t += &format!("   X {} Y {}   R {} G {} B {}", q.x as i32, q.y as i32, k.r(), k.g(), k.b());
			}
		}
		p.text(rect.left_bottom() + Vec2::new(8.0, -6.0), Align2::LEFT_BOTTOM, t, FontId::proportional(11.5), theme::TEXT);
	}
	fn header(&mut self, cx: &mut Cx, ui: &mut Ui) {
		crate::widgets::bar(ui, |ui| {
			let mut l = cx.s.doc.names(DataKind::Image);
			l.sort();
			crate::widgets::combo("img").width(170.0).selected_text(match self.name.as_str() {
				"" => tr("Render Result").to_string(),
				VIEWER => tr("Viewer").to_string(),
				n => n.to_string(),
			}).show_ui(ui, |ui| {
				if ui.selectable_label(self.name.is_empty(), tr("Render Result")).clicked() {
					self.name.clear();
				}
				if !cx.s.doc.active_scene().compositor.nodes.is_empty() && ui.selectable_label(self.name == VIEWER, tr("Viewer")).clicked() {
					self.name = VIEWER.into();
				}
				for n in l {
					if ui.selectable_label(n == self.name, &n).clicked() {
						self.name = n;
					}
				}
			});
			if crate::widgets::icon_button(ui, icon::CORNERS_OUT, false).on_hover_text(tr("Fit")).clicked() {
				self.canvas.fit = true;
			}
			if ui.button("1:1").clicked() {
				self.canvas = Canvas { zoom: 1.0 / ui.ctx().pixels_per_point(), shift: Vec2::ZERO, fit: false };
			}
			let own = !self.name.is_empty() && self.name != VIEWER;
			if own {
				ui.toggle_value(&mut self.paint, format!("{}  {}", icon::PAINT_BRUSH, tr("Paint"))).on_hover_text(tr("Brushes work on the image"));
			}
			crate::widgets::menu(ui, tr("Image"), |ui| {
				if ui.button(tr("New")).clicked() {
					cx.ask = Some(crate::cx::Ask { id: "image.new", params: json!({}) });
				}
				if ui.button(tr("Open...")).clicked()
					&& let Some(p) = crate::dialog::Files::new(tr("Open Image")).filter("*", &["png", "jpg", "jpeg", "tga", "bmp", "webp", "tif", "tiff", "exr", "hdr"]).open()
					&& let Some(r) = cx.run("image.open", json!({ "path": p }))
				{
					self.name = r["image"].as_str().unwrap_or("").into();
					self.canvas.fit = true;
				}
				if ui.add_enabled(own, egui::Button::new(tr("Save As..."))).clicked()
					&& let Some(p) = crate::dialog::Files::new(tr("Save As...")).filter("PNG", &["png"]).filter("OpenEXR", &["exr"]).filter("*", &["jpg", "tga", "bmp", "webp", "tiff", "hdr"]).name(format!("{}.png", self.name)).save()
				{
					cx.run("image.save", json!({ "image": self.name, "path": p }));
				}
			});
			if self.name == VIEWER && !cx.viewer.notes.is_empty() {
				ui.colored_label(theme::ERROR, format!("{} {}", icon::WARNING, cx.viewer.notes.len())).on_hover_text(messages(&cx.viewer.notes));
			}
			if self.name.is_empty() {
				if ui.add_enabled(self.pixels.is_some(), egui::Button::new(format!("{}  {}", icon::FLOPPY_DISK, tr("Save As...")))).clicked() {
					save(cx);
				}
				crate::widgets::flip(ui, &mut self.compare, icon::SQUARE_SPLIT_HORIZONTAL).on_hover_text(tr("Compare with the previous render"));
				if let Some(j) = cx.job.clone() {
					let p = j.progress.lock();
					if !p.finished {
						let done = p.done.len();
						let part = (done as f32 + p.samples.0 as f32 / p.samples.1.max(1) as f32) / p.total.max(1) as f32;
						let t = if p.total > 1 { format!("{} {}/{}   {}/{}", tr("Frame"), done + 1, p.total, p.samples.0, p.samples.1) } else { format!("{}/{}", p.samples.0, p.samples.1) };
						ui.add(egui::ProgressBar::new(part).desired_width(190.0).text(t));
						if crate::widgets::icon_button(ui, icon::STOP, false).on_hover_text(tr("Stop")).clicked() {
							j.stop();
						}
					} else if let Some(e) = &p.error {
						ui.colored_label(theme::ERROR, message(e));
					} else {
						ui.label(egui::RichText::new(format!("{:.2} s", p.seconds)).color(theme::DIM));
					}
					if !p.problems.is_empty() {
						ui.colored_label(theme::ERROR, format!("{} {}", icon::WARNING, p.problems.len())).on_hover_text(messages(&p.problems));
					}
				}
			}
		});
	}
	/// What the brush works on: a layer of the material the image belongs to, or the image itself.
	fn target(&self, cx: &Cx) -> Json {
		let id: Option<Id<Image>> = cx.s.doc.find(&self.name);
		let m = cx.s.doc.materials.iter().find(|m| m.1.paint.maps.iter().any(|x| Some(x.image) == id));
		match m {
			Some((_, m)) => json!({ "flat": true, "on": "layers", "material": m.name }),
			None => json!({ "flat": true, "on": "image", "image": self.name }),
		}
	}
	/// Edges of the UV islands of the active mesh.
	fn islands(&mut self, cx: &Cx) -> Option<Arc<Vec<[glam::Vec2; 2]>>> {
		let m = cx.s.doc.meshes.get(cx.s.doc.objects.get(cx.active()?)?.data_id::<r3d_core::Mesh>()?)?;
		let uv = m.uvs()?;
		let key = (uv.key(), m.corner_verts.key());
		if self.uvs.as_ref().is_none_or(|u| u.0 != key) {
			let bits = |v: glam::Vec2| ((v.x.to_bits() as u64) << 32) | v.y.to_bits() as u64;
			let mut seen: rustc_hash::FxHashMap<(u64, u64), (u32, [glam::Vec2; 2])> = Default::default();
			let small = m.faces() <= 3000;
			for f in 0..m.faces() {
				let r = m.face_range(f);
				let n = r.len();
				for k in 0..n {
					let (a, b) = (uv[r.start + k], uv[r.start + (k + 1) % n]);
					let (x, y) = (bits(a), bits(b));
					seen.entry((x.min(y), x.max(y))).or_insert((0, [a, b])).0 += 1;
				}
			}
			let l: Vec<_> = seen.into_values().filter(|e| small || e.0 == 1).map(|e| e.1).take(20_000).collect();
			self.uvs = Some((key, uv.clone(), Arc::new(l)));
		}
		self.uvs.as_ref().map(|u| u.2.clone())
	}
}
#[derive(Clone)]
enum Px {
	Render(Arc<Vec<u8>>),
	/// true: numbers or linear colours
	Image(Pixels, bool),
}
#[derive(Clone)]
struct Source {
	/// changes with the picture
	key: usize,
	w: usize,
	h: usize,
	px: Px,
}
impl Source {
	fn of(i: &Image) -> Option<Source> {
		let (w, h) = (i.width.max(0) as usize, i.height.max(0) as usize);
		let (n, key) = match &i.pixels {
			Pixels::U8(b) => (b.len(), b.key()),
			Pixels::F32(b) => (b.len(), b.key()),
			Pixels::None => (0, 0),
		};
		(w * h > 0 && n == w * h * 4).then(|| Source { key, w, h, px: Px::Image(i.pixels.clone(), i.color_space != r3d_core::data::ColorSpace::Srgb) })
	}
	fn at(&self, i: usize) -> [u8; 3] {
		let s = |v: f32| (r3d_render::film::srgb(v.clamp(0.0, 1.0)) * 255.0 + 0.5) as u8;
		match &self.px {
			Px::Render(b) => [b[i * 3], b[i * 3 + 1], b[i * 3 + 2]],
			Px::Image(Pixels::U8(b), _) => [b[i * 4], b[i * 4 + 1], b[i * 4 + 2]],
			Px::Image(Pixels::F32(b), linear) => [0, 1, 2].map(|k| if *linear { s(b[i * 4 + k]) } else { (b[i * 4 + k].clamp(0.0, 1.0) * 255.0) as u8 }),
			_ => [0; 3],
		}
	}
	/// A part of it for the card: x, y, width, height.
	fn cut(&self, [x, y, w, h]: [usize; 4]) -> ColorImage {
		let px = (0..h).into_par_iter().flat_map_iter(|j| (0..w).map(move |i| self.at((y + j) * self.w + x + i))).map(|c| Color32::from_rgb(c[0], c[1], c[2])).collect();
		ColorImage::new([w, h], px)
	}
}
/// The colours one paints on.
fn painted(cx: &Cx) -> Option<String> {
	let o = cx.s.doc.objects.get(cx.active().filter(|_| cx.s.mode == r3d_core::Mode::TexturePaint)?)?;
	let i = (0..64).filter_map(|i| cx.s.doc.material_in(o, i)).find_map(|m| r3d_paint::paint::color_image(&cx.s.doc, m))?;
	Some(cx.s.doc.get(i)?.name.clone())
}
fn save(cx: &mut Cx) {
	let Some(p) = cx.job.as_ref().and_then(|j| j.progress.lock().picture.clone()) else { return };
	let d = crate::dialog::Files::new(tr("Save As...")).filter("PNG", &["png"]).filter("JPEG", &["jpg"]).filter("WebP", &["webp"]).name("render.png");
	let Some(f) = d.save() else { return };
	let kind = match f.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase().as_str() {
		"jpg" | "jpeg" => r3d_core::FileFormat::Jpeg,
		"webp" => r3d_core::FileFormat::Webp,
		_ => r3d_core::FileFormat::Png,
	};
	match r3d_render::studio::save_rgb(&f, p.width, p.height, &p.rgb, kind) {
		Ok(()) => cx.say(trf("Saved {}", &[&f.display()])),
		Err(e) => cx.fail(format!("{e:#}")),
	}
}

impl Editor for ImageEditor {
	fn ui(&mut self, cx: &mut Cx, ui: &mut Ui) {
		// whoever looks at a node wants to see it
		if std::mem::replace(&mut self.log, cx.s.log.len()) != cx.s.log.len() && cx.s.log.last().is_some_and(|l| l.id == "comp.viewer" || l.id == "node.preview" && l.params["tree"].as_str().is_some_and(|t| t.starts_with("scene")) && l.params["off"] != true) {
			(self.name, self.canvas.fit) = (VIEWER.into(), true);
		}
		if let Some(n) = cx.image.take() {
			(self.name, self.canvas.fit) = (n, true);
		} else if self.name.is_empty()
			&& cx.job.is_none()
			&& let Some(n) = painted(cx)
		{
			// nothing rendered yet: what one paints on is of more use
			(self.name, self.canvas.fit) = (n, true);
		}
		self.header(cx, ui);
		let rect = ui.available_rect_before_wrap();
		let resp = ui.interact(rect, ui.scope_id().with("image"), Sense::click_and_drag());
		let p = ui.painter_at(rect);
		p.rect_filled(rect, 0.0, theme::WELL);
		let film = cx.s.doc.find::<Image>(&self.name).and_then(|i| cx.s.doc.get(i)).filter(|i| super::film::is_film(i) && !self.paint && r3d_core::file::reels().is_some()).cloned();
		if let Some(i) = film {
			return self.reel(cx, ui, &resp, &i);
		}
		let src = if self.name == VIEWER {
			// it looks at everything else in here while it works
			let mut v = std::mem::take(&mut cx.viewer);
			let s = v.show(cx);
			cx.viewer = v;
			s
		} else {
			source(cx, &self.name)
		};
		let Some(src) = src else {
			let t = match self.name.as_str() {
				"" => "F12 renders the picture",
				VIEWER => "The Viewer shows nothing yet",
				_ => "The image has no pixels",
			};
			p.text(rect.center(), Align2::CENTER_CENTER, tr(t), FontId::proportional(13.0), theme::DIM);
			return;
		};
		let (w, h) = (src.w, src.h);
		if self.show.upload(ui.ctx(), &src)
			&& self.name.is_empty()
			&& let Px::Render(rgb) = &src.px
		{
			let run = cx.job.as_ref().map_or(0, |j| j.id as usize);
			// a new render, not the same one growing
			if self.pixels.as_ref().is_some_and(|p| p.len() == rgb.len()) && run != self.run {
				self.old = self.pixels.take();
			}
			(self.run, self.pixels) = (run, Some(rgb.clone()));
		}
		let size = Vec2::new(w as f32, h as f32);
		let painting = (self.paint || cx.s.mode == r3d_core::Mode::TexturePaint) && !self.name.is_empty() && self.name != VIEWER;
		self.canvas.navigate(cx, ui, &resp, rect, size, !painting);
		let r = self.canvas.rect(rect, size);
		let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
		p.image(self.show.tex.as_ref().unwrap().id(), r, uv, Color32::WHITE);
		cx.pictures.push((self.name.clone(), r));
		if painting {
			if let Some(l) = self.islands(cx) {
				let at = |v: glam::Vec2| r.min + Vec2::new(v.x, 1.0 - v.y) * r.size();
				p.extend(l.iter().map(|[a, b]| egui::Shape::line_segment([at(*a), at(*b)], egui::Stroke::new(1.0, Color32::from_black_alpha(110)))));
			}
			let t = self.target(cx);
			brush::flat(cx, ui, &resp, r, size, t);
			brush::flat_front(cx, ui, &resp, &p);
			brush::bar(cx, ui, rect, Pos2::new(rect.center().x, rect.bottom() - 8.0), false, resp.id, true);
		}
		if self.compare
			&& let Some(o) = self.old.clone().filter(|o| matches!(src.px, Px::Render(_)) && o.len() == w * h * 3)
		{
			let t = ui.ctx().data(|d| d.get_temp::<(usize, TextureHandle)>(ui.scope_id().with("old")));
			let t = match t {
				Some(t) if t.0 == Arc::as_ptr(&o) as usize => t.1,
				_ => {
					let t = ui.ctx().load_texture("old", ColorImage::from_rgb([w, h], &o), TextureOptions::NEAREST);
					ui.ctx().data_mut(|d| d.insert_temp(ui.scope_id().with("old"), (Arc::as_ptr(&o) as usize, t.clone())));
					t
				}
			};
			let x = resp.hover_pos().map_or(rect.center().x, |m| m.x);
			p.with_clip_rect(Rect::from_min_max(rect.min, Pos2::new(x, rect.bottom())).intersect(rect)).image(t.id(), r, uv, Color32::WHITE);
			p.vline(x, rect.y_range(), egui::Stroke::new(1.0, Color32::from_white_alpha(160)));
		}
		if let Some(m) = resp.hover_pos() {
			let q = (m - r.min) / self.canvas.zoom;
			if q.x >= 0.0 && q.y >= 0.0 && q.x < size.x && q.y < size.y {
				let c = src.at(q.y as usize * w + q.x as usize);
				// brushes have their bar below
				let (at, side) = if painting { (rect.left_top() + Vec2::new(8.0, 6.0), Align2::LEFT_TOP) } else { (rect.left_bottom() + Vec2::new(8.0, -6.0), Align2::LEFT_BOTTOM) };
				p.text(at, side, format!("{} x {}   X {} Y {}   R {} G {} B {}   {:.0} %", w, h, q.x as i32, q.y as i32, c[0], c[1], c[2], self.canvas.zoom * ui.ctx().pixels_per_point() * 100.0), FontId::proportional(11.5), theme::TEXT);
			}
		}
	}
	fn save(&self) -> Json {
		json!([self.name, self.paint])
	}
	fn load(&mut self, j: &Json) {
		self.name = j.as_str().or(j[0].as_str()).unwrap_or("").into();
		self.paint = j[1].as_bool().unwrap_or(false);
	}
}
