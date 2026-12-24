//! The mark and the name of the program as outlines, so that they are sharp at every size: in the title bar, on the
//! start page and as the icon of the window. Traced from `docs/logo`.
use egui::{Color32, ColorImage, Context, Pos2, Rect, TextureHandle, TextureOptions, Ui, Vec2};

/// Colour of the mark.
pub const MINT: Color32 = Color32::from_rgb(89, 244, 203);
type Outline = &'static [(i16, i16)];
/// Tenths of a point.
const MARK: &[Outline] = &[
	&[(2058, 5650), (5672, 5650), (6228, 4602), (6230, 4590), (6222, 4585), (2752, 4588), (2060, 5638)],
	&[(1128, 7362), (1135, 7368), (6395, 7365), (6670, 7345), (6800, 7328), (6960, 7298), (7192, 7238), (7372, 7175), (7532, 7108), (7660, 7045), (7798, 6968), (7992, 6838), (8200, 6668), (8342, 6528), (8518, 6322), (8658, 6122), (8778, 5915), (8888, 5680), (8978, 5435), (9048, 5185), (9098, 4935), (9128, 4682), (9132, 4445), (9128, 4330), (9108, 4165), (9058, 3948), (9018, 3832), (8978, 3740), (8898, 3595), (8788, 3445), (8655, 3310), (8518, 3202), (8370, 3112), (8172, 3022), (8050, 2980), (7942, 2950), (7750, 2910), (7608, 2890), (7362, 2872), (3265, 2870), (3232, 2910), (2532, 3990), (2535, 3995), (6795, 3995), (6938, 4008), (7040, 4028), (7110, 4048), (7208, 4088), (7262, 4118), (7332, 4168), (7412, 4248), (7458, 4310), (7500, 4390), (7528, 4465), (7548, 4545), (7560, 4625), (7565, 4705), (7565, 4805), (7550, 4980), (7530, 5098), (7500, 5210), (7460, 5332), (7400, 5475), (7320, 5625), (7220, 5770), (7158, 5845), (7052, 5950), (6980, 6010), (6850, 6098), (6682, 6180), (6530, 6230), (6378, 6260), (6282, 6270), (6190, 6272), (1835, 6270), (1822, 6275)],
];
const WORD: &[Outline] = &[
	&[(12422, 2220), (11972, 3705), (11942, 3828), (11922, 3980), (11930, 4125), (11960, 4228), (12000, 4298), (12092, 4388), (12162, 4428), (12240, 4458), (12380, 4488), (12498, 4498), (12650, 4498), (12852, 4478), (13002, 4445), (13090, 4418), (13270, 4338), (13432, 4235), (13430, 4260), (13350, 4462), (13355, 4468), (14065, 4468), (14785, 2220), (14038, 2225), (13560, 3748), (13462, 3818), (13332, 3880), (13185, 3920), (13090, 3930), (12998, 3930), (12882, 3910), (12815, 3878), (12770, 3835), (12748, 3798), (12730, 3728), (12730, 3662), (12748, 3565), (13168, 2225)],
	&[(17035, 2250), (16602, 2210), (16250, 2192), (15900, 2190), (15732, 2200), (15542, 2230), (15398, 2272), (15275, 2330), (15160, 2412), (15078, 2500), (15002, 2612), (14952, 2718), (14900, 2878), (14870, 3015), (14858, 3142), (14870, 3260), (14900, 3332), (14930, 3375), (14982, 3425), (15050, 3468), (15142, 3508), (15352, 3565), (15702, 3630), (15862, 3678), (15900, 3698), (15928, 3725), (15928, 3792), (15892, 3858), (15842, 3898), (15775, 3920), (15695, 3930), (15232, 3920), (14612, 3870), (14432, 4438), (14952, 4478), (15325, 4495), (15640, 4498), (15802, 4488), (15982, 4458), (16118, 4418), (16252, 4355), (16368, 4275), (16458, 4185), (16538, 4072), (16588, 3978), (16645, 3822), (16678, 3695), (16695, 3570), (16688, 3440), (16648, 3335), (16605, 3280), (16550, 3232), (16410, 3160), (16212, 3102), (15822, 3030), (15660, 2990), (15620, 2968), (15598, 2940), (15592, 2908), (15600, 2865), (15628, 2810), (15675, 2768), (15760, 2738), (15852, 2728), (16070, 2728), (16408, 2748), (16642, 2778), (16855, 2818)],
	&[(17732, 1650), (17552, 2212), (17545, 2220), (17278, 2225), (17100, 2752), (17365, 2758), (17370, 2768), (17060, 3782), (17022, 3980), (17022, 4135), (17052, 4250), (17102, 4330), (17195, 4408), (17312, 4458), (17460, 4488), (17598, 4498), (17928, 4495), (18170, 4470), (18185, 4450), (18358, 3905), (18338, 3900), (18048, 3930), (17975, 3930), (17905, 3920), (17852, 3900), (17818, 3868), (17800, 3832), (17795, 3790), (17800, 3728), (17820, 3645), (18078, 2788), (18092, 2758), (18685, 2758), (18868, 2225), (18270, 2218), (18445, 1650)],
	&[(21902, 1590), (21002, 4468), (22590, 4468), (22732, 4458), (22890, 4435), (23052, 4398), (23200, 4348), (23372, 4268), (23515, 4178), (23652, 4068), (23760, 3960), (23858, 3842), (23945, 3715), (24028, 3572), (24088, 3450), (24158, 3280), (24218, 3102), (24288, 2842), (24318, 2690), (24338, 2528), (24340, 2345), (24328, 2218), (24298, 2098), (24248, 1982), (24205, 1915), (24155, 1855), (24088, 1792), (24012, 1740), (23842, 1662), (23635, 1612), (23402, 1590)],
	&[(23395, 2290), (23440, 2340), (23468, 2385), (23500, 2480), (23510, 2550), (23510, 2658), (23490, 2802), (23420, 3065), (23330, 3312), (23250, 3472), (23142, 3622), (23068, 3698), (22970, 3768), (22860, 3820), (22752, 3850), (22582, 3870), (21992, 3870), (21988, 3860), (22495, 2195), (22502, 2188), (23128, 2190), (23272, 2220), (23342, 2252)],
	&[(21275, 1768), (21182, 1692), (21100, 1652), (20992, 1620), (20878, 1600), (20735, 1590), (19412, 1590), (19232, 2158), (20360, 2160), (20445, 2178), (20495, 2200), (20540, 2240), (20560, 2275), (20568, 2308), (20560, 2400), (20538, 2470), (20500, 2542), (20408, 2638), (20308, 2690), (20192, 2720), (20100, 2730), (19352, 2730), (19170, 3262), (19965, 3268), (20070, 3288), (20140, 3325), (20178, 3365), (20198, 3408), (20205, 3495), (20178, 3610), (20130, 3702), (20070, 3770), (19975, 3830), (19872, 3860), (19792, 3870), (18632, 3870), (18452, 4468), (19840, 4468), (20005, 4458), (20192, 4428), (20392, 4365), (20545, 4285), (20658, 4198), (20778, 4062), (20828, 3985), (20898, 3840), (20948, 3690), (20978, 3560), (20988, 3480), (20988, 3385), (20975, 3310), (20958, 3258), (20900, 3165), (20845, 3110), (20792, 3072), (20650, 3000), (20665, 2988), (20740, 2965), (20860, 2915), (21015, 2825), (21148, 2705), (21238, 2578), (21288, 2470), (21328, 2345), (21358, 2222), (21375, 2082), (21372, 2005), (21358, 1918), (21325, 1838)],
	&[(9572, 1590), (8672, 4468), (9445, 4468), (9738, 3535), (9752, 3508), (10225, 3508), (10232, 3515), (10592, 4468), (11482, 4468), (11475, 4438), (11040, 3480), (11280, 3408), (11412, 3348), (11530, 3278), (11632, 3198), (11718, 3112), (11785, 3028), (11855, 2915), (11915, 2790), (11958, 2672), (11998, 2525), (12028, 2360), (12035, 2272), (12028, 2092), (11995, 1968), (11948, 1875), (11855, 1770), (11802, 1730), (11710, 1680), (11562, 1630), (11388, 1600), (11250, 1590)],
	&[(9928, 2932), (10158, 2215), (10172, 2188), (10912, 2188), (10990, 2198), (11058, 2218), (11102, 2240), (11150, 2280), (11188, 2338), (11205, 2418), (11200, 2510), (11150, 2680), (11108, 2758), (11060, 2815), (10995, 2868), (10952, 2890), (10870, 2920), (10738, 2940), (9932, 2940)],
];
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Part {
	Mark,
	Word,
}
impl Part {
	fn lines(self) -> &'static [Outline] {
		match self {
			Part::Mark => MARK,
			Part::Word => WORD,
		}
	}
	fn bounds(self) -> Rect {
		let mut r = Rect::NOTHING;
		self.lines().iter().flat_map(|l| l.iter()).for_each(|p| r.extend_with(Pos2::new(p.0 as f32, p.1 as f32)));
		r
	}
	/// Width at a height of one.
	pub fn aspect(self) -> f32 {
		self.bounds().aspect_ratio()
	}
}
/// How much of every pixel lies inside: the part fills `to` in a picture of `w` times `h` pixels.
fn cover(part: Part, w: usize, h: usize, to: Rect) -> Vec<f32> {
	const ROWS: usize = 8;
	let b = part.bounds();
	let k = to.size() / b.size();
	let l: Vec<Vec<Vec2>> = part.lines().iter().map(|l| l.iter().map(|p| to.min.to_vec2() + (Vec2::new(p.0 as f32, p.1 as f32) - b.min.to_vec2()) * k).collect()).collect();
	let mut out = vec![0.0; w * h];
	let mut cuts: Vec<f32> = Vec::new();
	for y in 0..h * ROWS {
		let at = (y as f32 + 0.5) / ROWS as f32;
		cuts.clear();
		for l in &l {
			for (i, a) in l.iter().enumerate() {
				let b = l[(i + 1) % l.len()];
				if (a.y <= at) != (b.y <= at) {
					cuts.push(a.x + (b.x - a.x) * (at - a.y) / (b.y - a.y));
				}
			}
		}
		cuts.sort_by(f32::total_cmp);
		let row = &mut out[y / ROWS * w..][..w];
		for c in cuts.as_chunks::<2>().0 {
			let (a, b) = (c[0].max(0.0), c[1].min(w as f32));
			let mut x = a.floor() as usize;
			while (x as f32) < b {
				row[x] += ((x + 1) as f32).min(b).min(w as f32) - (x as f32).max(a);
				x += 1;
			}
		}
	}
	out.iter_mut().for_each(|v| *v = (*v / ROWS as f32).clamp(0.0, 1.0));
	out
}
/// Draw a part with this height, its left upper corner at `at`. Returns where it is.
pub fn paint(ui: &Ui, part: Part, at: Pos2, height: f32, color: Color32) -> Rect {
	let ppp = ui.ctx().pixels_per_point();
	let (w, h) = ((height * part.aspect() * ppp).round().max(1.0) as usize, (height * ppp).round().max(1.0) as usize);
	let t = texture(ui.ctx(), part, w, h);
	let min = Pos2::new((at.x * ppp).round() / ppp, (at.y * ppp).round() / ppp);
	let r = Rect::from_min_size(min, Vec2::new(w as f32, h as f32) / ppp);
	ui.painter().image(t.id(), r, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), color);
	r
}
fn texture(ctx: &Context, part: Part, w: usize, h: usize) -> TextureHandle {
	let key = egui::Id::unique(("logo", part, w, h));
	if let Some(t) = ctx.data(|d| d.get_temp::<TextureHandle>(key)) {
		return t;
	}
	let a = cover(part, w, h, Rect::from_min_size(Pos2::ZERO, Vec2::new(w as f32, h as f32)));
	let px = a.iter().map(|a| Color32::from_white_alpha((a * 255.0).round() as u8)).collect();
	let t = ctx.load_texture("logo", ColorImage::new([w, h], px), TextureOptions::NEAREST);
	ctx.data_mut(|d| d.insert_temp(key, t.clone()));
	t
}
/// The mark on its dark tile, as straight RGBA: icon of the window and of the program file.
pub fn icon(n: usize) -> Vec<u8> {
	let s = n as f32;
	// small icons need the room more than the margin
	let w = s * if n <= 32 { 0.90 } else { 0.78 };
	let a = cover(Part::Mark, n, n, Rect::from_center_size(Pos2::new(s * 0.5, s * 0.5), Vec2::new(w, w / Part::Mark.aspect())));
	let round = s * 0.21;
	(0..n * n)
		.flat_map(|i| {
			let p = Vec2::new((i % n) as f32 + 0.5 - s * 0.5, (i / n) as f32 + 0.5 - s * 0.5).abs() - Vec2::splat(s * 0.5 - round);
			let tile = (0.5 - (p.max(Vec2::ZERO).length() + p.x.max(p.y).min(0.0) - round)).clamp(0.0, 1.0);
			let c = [(15.0, MINT.r()), (19.0, MINT.g()), (22.0, MINT.b())].map(|(d, m)| (d + (m as f32 - d) * a[i]) as u8);
			[c[0], c[1], c[2], (tile * 255.0) as u8]
		})
		.collect()
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn the_mark_has_its_gaps() {
		let (w, h) = (160, 90);
		let a = cover(Part::Mark, w, h, Rect::from_min_size(Pos2::ZERO, Vec2::new(w as f32, h as f32)));
		let at = |x: f32, y: f32| a[(y * h as f32) as usize * w + (x * w as f32) as usize];
		// upper stroke, bar, lower stroke, the bow; between them nothing
		assert_eq!([at(0.5, 0.12), at(0.4, 0.5), at(0.4, 0.88), at(0.93, 0.4)], [1.0; 4]);
		assert_eq!([at(0.5, 0.31), at(0.4, 0.69), at(0.72, 0.5), at(0.02, 0.1)], [0.0; 4]);
	}
	/// `apps/r3d/icon.ico` is what the program file shows. After a change of the mark: set `R3D_WRITE_ICON` and run this.
	#[test]
	fn the_program_file_has_this_icon() {
		let sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256];
		let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../apps/r3d/icon.ico");
		if std::env::var_os("R3D_WRITE_ICON").is_some() {
			let (mut head, mut body) = (vec![0, 0, 1, 0, sizes.len() as u8, 0], Vec::new());
			for n in sizes {
				let mut png = std::io::Cursor::new(Vec::new());
				image::RgbaImage::from_raw(n as u32, n as u32, icon(n)).unwrap().write_to(&mut png, image::ImageFormat::Png).unwrap();
				head.extend([n as u8, n as u8, 0, 0, 1, 0, 32, 0]);
				head.extend((png.get_ref().len() as u32).to_le_bytes());
				head.extend(((6 + 16 * sizes.len() + body.len()) as u32).to_le_bytes());
				body.extend(png.into_inner());
			}
			std::fs::write(path, [head, body].concat()).unwrap();
		}
		let f = std::fs::read(path).unwrap();
		for (i, n) in sizes.into_iter().enumerate() {
			let at = |k: usize| u32::from_le_bytes(f[6 + 16 * i + k..][..4].try_into().unwrap()) as usize;
			let p = image::load_from_memory(&f[at(12)..][..at(8)]).unwrap().into_rgba8();
			assert!(p.width() as usize == n && p.into_raw() == icon(n), "{n}");
		}
	}
	#[test]
	fn icons_have_a_round_tile() {
		for n in [16, 32, 256] {
			let i = icon(n);
			assert_eq!(i.len(), n * n * 4);
			assert_eq!(i[3], 0, "the corner is empty");
			assert_eq!(i[(n / 2 * n + n / 2) * 4 + 3], 255);
		}
	}
}
