//! What strips and their modifiers can be set to.
use r3d_core::defs::{self, Def, DefKind, PropDef};
use r3d_core::glam::{Vec2, Vec4};
use r3d_core::value::DataKind;
use r3d_core::{Document, Modifier, PropMap, Strip, Value};

fn p(n: &str, v: impl Into<Value>, d: &str) -> PropDef {
	PropDef::new(n, v).desc(d)
}
fn strips() -> Vec<Def> {
	let strength = || p("strength", 1.0, "How much of the effect there is").range(0.0, 1.0);
	// how far a transition has come: by itself along the strip, or as set
	let way = || {
		[
			p("auto", true, "Run from the first picture to the second along the strip"),
			p("fade", 0.0, "How far it has come").range(0.0, 1.0).show_if("auto=false"),
			PropDef::choice("ease", &["linear", "smooth", "in", "out"]).desc("How evenly it runs"),
		]
	};
	let two = |id: &str, l: &str, d: &str| Def::new(id, l, "Transitions").desc(d).props(way());
	let mix = |id: &str, l: &str, d: &str| Def::new(id, l, "Mixing").desc(d).props([strength()]);
	let one = |id: &str, l: &str, d: &str| Def::new(id, l, "Effects").desc(d);
	vec![
		Def::new("movie", "Movie", "Media").desc("Pictures of a film"),
		Def::new("image", "Picture", "Media").desc("A still picture"),
		Def::new("images", "Numbered Pictures", "Media").desc("A picture per frame, name_####.png").props([
			p("first", 1i64, "Number of the first picture"),
			p("fps", 0.0, "Pictures per second; 0 = one per frame").min(0.0),
			PropDef::choice("missing", &["hold", "gap"]).desc("What shows where a picture is missing: the one before, or nothing"),
		]),
		Def::new("sound", "Sound", "Media").desc("Music, speech, the sound of a film"),
		Def::new("scene", "Scene", "Media").desc("A scene of this project, rendered").props([PropDef::choice("input", &["camera", "sequencer"]).desc("What its camera sees, or its own edit with the sound"), p("transparent", false, "Only the objects, without the world")]),
		Def::new("drawing", "Drawing", "Media").desc("A 2D drawing over the whole frame").props([p("paper", false, "With the paper behind it"), p("first", 0.0, "Frame of the drawing it begins with; 0 = drawings run with the timeline")]),
		Def::new("color", "Color", "Made").desc("One colour, or two that run into each other").props([
			PropDef::color("color", Vec4::new(0.0, 0.0, 0.0, 1.0)),
			PropDef::choice("gradient", &["none", "linear", "radial"]),
			PropDef::color("color_to", Vec4::new(1.0, 1.0, 1.0, 1.0)).show_if("gradient=linear|radial"),
			p("angle", 0.0, "0 = upwards").unit("angle").show_if("gradient=linear"),
		]),
		Def::new("text", "Text", "Made").desc("Titles and subtitles").props([
			p("text", "Text", "Numbers come alive in braces: {=frame/fps:.1}"),
			p("font", "", "Family, several with commas, or a font file"),
			p("size", 72.0, "Height of the letters in pixels of the final picture").min(0.0),
			p("weight", 400.0, "100 thin, 400 regular, 700 bold, 900 black").range(1.0, 1000.0),
			p("italic", false, ""),
			PropDef::color("color", Vec4::ONE),
			p("location", Vec2::new(0.5, 0.5), "Place in the frame, from the lower left corner"),
			PropDef::choice("align", &["center", "left", "right", "justify"]),
			PropDef::choice("anchor", &["middle", "top", "bottom", "baseline"]).desc("Which part of the text lies at its place"),
			p("wrap", 0.9, "Width at which lines break, as a share of the frame; 0 = never").min(0.0),
			p("leading", 1.2, "From line to line, as a factor of the size").min(0.0),
			p("tracking", 0.0, "Space between letters, in thousandths of the size"),
			PropDef::choice("case", &["none", "upper", "lower", "title"]),
			p("reveal", 1.0, "Typewriter: share of the letters that show").range(0.0, 1.0),
			p("outline", 0.0, "Width of a line round the letters, in pixels").min(0.0),
			PropDef::color("outline_color", Vec4::new(0.0, 0.0, 0.0, 1.0)),
			p("shadow", 0.0, "Distance of the shadow in pixels").min(0.0),
			p("shadow_angle", -45f64.to_radians(), "").unit("angle"),
			p("shadow_blur", 4.0, "").min(0.0),
			PropDef::color("shadow_color", Vec4::new(0.0, 0.0, 0.0, 0.7)),
			PropDef::choice("background", &["none", "box", "lines"]).desc("Panel behind all of the text or behind every line"),
			PropDef::color("background_color", Vec4::new(0.0, 0.0, 0.0, 0.6)).show_if("background=box|lines"),
			p("padding", Vec2::new(0.4, 0.2), "Space round the text, in sizes").show_if("background=box|lines"),
			p("radius", 0.15, "Corners of the panel, in sizes").min(0.0).show_if("background=box|lines"),
		]),
		Def::new("adjustment", "Adjustment", "Made").desc("Its modifiers change everything below it"),
		Def::new("meta", "Meta", "Made").desc("Several strips that behave like one").props([p("origin", 1.0, "Frame at which what is inside begins")]),
		Def::new("multicam", "Multicam", "Made").desc("Shows one of the channels below, to switch between cameras").props([p("channel", 1i64, "Channel that is shown").min(1.0)]),
		two("cross", "Cross Dissolve", "One picture fades into the other"),
		two("gamma_cross", "Gamma Cross", "The same in light instead of colour values: brightness does not sink on the way"),
		two("wipe", "Wipe", "The second picture is uncovered").props([
			PropDef::choice("shape", &["single", "double", "iris", "clock", "box"]),
			PropDef::choice("direction", &["in", "out"]).show_if("shape=double|iris|box"),
			p("angle", 0.0, "0 = from left to right").unit("angle"),
			p("blur", 0.05, "Softness of the edge").range(0.0, 1.0),
		]),
		two("dip", "Dip to Color", "Through a colour, black by default").props([PropDef::color("color", Vec4::new(0.0, 0.0, 0.0, 1.0))]),
		two("push", "Push", "The second picture moves in").props([PropDef::choice("from", &["right", "left", "top", "bottom"]), p("cover", false, "The first picture stays where it is")]),
		two("zoom", "Zoom", "Into the first picture and out of the second").props([p("amount", 1.5, "").min(1.0)]),
		mix("alpha_over", "Alpha Over", "The second strip over the first"),
		mix("alpha_under", "Alpha Under", "The second strip under the first"),
		mix("add", "Add", "Light of both"),
		mix("subtract", "Subtract", "The first without the second"),
		mix("multiply", "Multiply", "Both multiplied"),
		mix("blend", "Blend", "Any blend mode").props([PropDef::choice("mode", &["screen", "overlay", "soft_light", "hard_light", "darken", "lighten", "color_dodge", "color_burn", "difference", "exclusion", "hue", "saturation", "color", "luminosity"])]),
		one("glow", "Glow", "Light round bright parts").props([p("threshold", 0.75, "Only parts brighter than this glow").range(0.0, 1.0), p("intensity", 1.0, "").min(0.0), p("size", 20.0, "In pixels of the final picture").min(0.0), p("only", false, "Show the glow alone")]),
		one("blur", "Gaussian Blur", "").props([p("size", Vec2::new(10.0, 10.0), "In pixels of the final picture, across and up").min(0.0)]),
		one("transform", "Transform", "Move, scale and turn a strip once more").props([p("position", Vec2::ZERO, "In pixels of the final picture"), p("scale", Vec2::ONE, ""), p("rotation", 0.0, "").unit("angle")]),
		one("speed", "Speed Control", "Another speed for a strip, that can be animated").props([
			PropDef::choice("control", &["stretch", "multiply", "frame", "length"]).desc("Fill this strip with all of the source, go so many times as fast, or show a frame of the source"),
			p("factor", 1.0, "").show_if("control=multiply"),
			p("frame", 0.0, "Frame of the source").show_if("control=frame"),
			p("percent", 0.0, "Place in the source").range(0.0, 100.0).show_if("control=length"),
		]),
	]
}
/// Modifiers of the drawing effects that also make sense here, and how their lengths begin.
const PICTURE: &[&str] = &["blur", "motion_blur", "glow", "shadow", "rim", "outline", "pixelate", "wave", "swirl", "ripple", "turbulence"];
/// Pixels of the final picture for a unit of a drawing.
const UNIT: f64 = 200.0;
fn modifiers() -> Vec<Def> {
	let c = |id: &str, l: &str, d: &str| Def::new(id, l, "Color").desc(d);
	let tone = |n: &str| PropDef::color(n, Vec4::ONE).desc("White changes nothing");
	let curve = |n: &str| r3d_geom::curvemap::prop(n);
	let hue = |n: &str, d: &str| PropDef::new(n, r3d_geom::curvemap::value(&[[0.0, 0.5], [1.0, 0.5]])).desc(d);
	let mut l = vec![
		c("bright_contrast", "Brightness & Contrast", "").props([p("bright", 0.0, "").range(-1.0, 1.0), p("contrast", 0.0, "").range(-1.0, 1.0)]),
		c("exposure", "Exposure", "Stops of light").props([p("stops", 0.0, "").range(-10.0, 10.0)]),
		c("levels", "Levels", "").props([p("black", 0.0, "What becomes black").range(0.0, 1.0), p("white", 1.0, "What becomes white").range(0.0, 4.0), p("gamma", 1.0, "").range(0.05, 10.0), p("out_black", 0.0, "").range(0.0, 1.0), p("out_white", 1.0, "").range(0.0, 1.0)]),
		c("color_balance", "Color Balance", "The three wheels, or offset, power and slope").props([
			PropDef::choice("method", &["lift_gamma_gain", "offset_power_slope"]),
			tone("lift").show_if("method=lift_gamma_gain"),
			tone("gamma").show_if("method=lift_gamma_gain"),
			tone("gain").show_if("method=lift_gamma_gain"),
			PropDef::color("offset", Vec4::new(0.0, 0.0, 0.0, 1.0)).show_if("method=offset_power_slope"),
			tone("power").show_if("method=offset_power_slope"),
			tone("slope").show_if("method=offset_power_slope"),
			p("strength", 1.0, "").range(0.0, 4.0),
		]),
		c("curves", "Curves", "").props([curve("curve"), curve("red_curve"), curve("green_curve"), curve("blue_curve")]),
		c("hue_correct", "Hue Correct", "Other hues, saturation and brightness for single hues, from red through green and blue to red").props([hue("hue_curve", "Turns the hue; the middle changes nothing"), hue("saturation_curve", "The middle changes nothing"), hue("value_curve", "The middle changes nothing")]),
		c("hue_saturation", "Hue & Saturation", "").props([p("hue", 0.0, "").unit("angle"), p("saturation", 1.0, "").min(0.0), p("vibrance", 0.0, "Saturation for what has little of it").range(-1.0, 1.0), p("value", 1.0, "").min(0.0)]),
		c("white_balance", "White Balance", "").props([PropDef::color("white", Vec4::ONE).desc("Something that should be white"), p("temperature", 0.0, "Colder or warmer").range(-1.0, 1.0), p("tint", 0.0, "Greener or more magenta").range(-1.0, 1.0)]),
		c("tone_map", "Tone Map", "Brings bright light into the range of the screen").props([PropDef::choice("curve_kind", &["reinhard", "aces"]).label("Curve"), p("exposure", 0.0, "Stops").range(-10.0, 10.0), p("white", 4.0, "Light that becomes white").min(0.1).show_if("curve_kind=reinhard")]),
		c("lut", "Lookup Table", "A .cube file").props([p("file", "", "//name is next to the project"), p("strength", 1.0, "").range(0.0, 1.0)]),
		c("chroma_key", "Chroma Key", "Makes a colour transparent, for green screens").props([
			PropDef::color("color", Vec4::new(0.0, 0.85, 0.15, 1.0)),
			p("tolerance", 0.15, "Colours this near vanish").range(0.0, 1.0),
			p("softness", 0.1, "").range(0.0, 1.0),
			p("spill", 0.8, "Takes the colour of the screen out of what stays").range(0.0, 1.0),
		]),
		Def::new("vignette", "Vignette", "Picture").props([p("amount", 0.5, "").range(-1.0, 1.0), p("radius", 0.5, "").range(0.0, 2.0), p("softness", 0.6, "").range(0.01, 2.0)]),
		Def::new("mask", "Mask", "Picture").desc("Shows only a part").props([
			PropDef::choice("shape", &["ellipse", "box", "strip"]).desc("strip: the brightness of another strip (mute it)"),
			p("center", Vec2::new(0.5, 0.5), "As a share of the picture").show_if("shape=ellipse|box"),
			p("size", Vec2::new(0.8, 0.8), "").show_if("shape=ellipse|box"),
			p("rotation", 0.0, "").unit("angle").show_if("shape=ellipse|box"),
			p("radius", 0.0, "Round corners").range(0.0, 1.0).show_if("shape=box"),
			p("feather", 0.05, "Softness of the edge").range(0.0, 1.0).show_if("shape=ellipse|box"),
			p("strip", "", "Name of the strip").show_if("shape=strip"),
			p("invert", false, ""),
		]),
		Def::new("sharpen", "Sharpen", "Picture").props([p("amount", 0.5, "").range(0.0, 4.0), p("size", 1.5, "In pixels").min(0.1)]),
	];
	for id in PICTURE {
		let Some(d) = defs::def(DefKind::Effect, id) else { continue };
		let mut d = Def { category: "Picture".into(), ..(*d).clone() };
		for q in d.props.iter_mut().filter(|q| q.unit == "length") {
			if let Value::Float(v) = &mut q.default
				&& *v != -1.0
			{
				*v = (*v * UNIT).round();
			}
			q.unit.clear();
			q.desc = format!("{}{}In pixels of the final picture", q.desc, if q.desc.is_empty() { "" } else { ". " });
		}
		l.push(d);
	}
	for d in &mut l {
		d.props.push(p("mask_strip", "", "Works only where this strip is bright"));
	}
	let s = |id: &str, l: &str, d: &str| Def::new(id, l, "Sound").desc(d);
	let hz = |n: &str, v: f64| p(n, v, "Hertz").range(20.0, 20000.0);
	let db = |n: &str| p(n, 0.0, "Decibels").range(-40.0, 40.0);
	l.extend([
		s("equalizer", "Equalizer", "").props([db("low"), hz("low_frequency", 200.0), db("mid"), hz("mid_frequency", 1000.0), p("mid_width", 1.0, "In octaves, roughly").range(0.1, 8.0), db("high"), hz("high_frequency", 5000.0)]),
		s("sound_filter", "High and Low Pass", "").props([hz("above", 20.0).desc("Lets pass what is higher"), hz("below", 20000.0).desc("Lets pass what is lower")]),
		s("compressor", "Compressor", "Makes loud parts quieter").props([p("threshold", -18.0, "Decibels from which it works").range(-60.0, 0.0), p("ratio", 3.0, "").range(1.0, 100.0), p("attack", 5.0, "Milliseconds").min(0.0), p("release", 120.0, "Milliseconds").min(0.0), p("gain", 0.0, "Decibels added at the end").range(-20.0, 40.0)]),
		s("echo", "Echo", "").props([p("delay", 0.3, "Seconds").range(0.001, 10.0), p("feedback", 0.35, "").range(0.0, 0.95), p("mix", 0.35, "").range(0.0, 2.0)]),
	]);
	l
}
/// Definitions of all strips and modifiers. Safe to call again.
pub fn init() {
	static ONCE: std::sync::Once = std::sync::Once::new();
	ONCE.call_once(|| {
		r3d_2d::init();
		strips().into_iter().for_each(|d| defs::register(DefKind::Strip, d));
		modifiers().into_iter().for_each(|d| defs::register(DefKind::StripModifier, d));
		r3d_core::rename::register_renamer(DataKind::Scene, "strips", renamed);
	});
}
/// Effects and what lies in a meta strip know strips by their names.
fn renamed(d: &mut Document, r: r3d_core::DataRef, old: &str, new: &str) -> bool {
	if let Some(s) = r.id().and_then(|i| d.scenes.get_mut(i)) {
		let list = s.strips.clone();
		let swap = |n: &mut String| if n == old { *n = new.into() };
		if list.iter().any(|s| s.meta == old || s.sources.iter().any(|n| n == old) || s.modifiers.iter().any(|m| m.params.values().any(|v| v.as_str() == Some(old)))) {
			for s in s.strips.iter_mut() {
				swap(&mut s.meta);
				s.sources.iter_mut().for_each(swap);
				for m in &mut s.modifiers {
					for k in ["strip", "mask_strip"] {
						if let Some(Value::Str(n)) = m.params.get_mut(k) {
							swap(n);
						}
					}
				}
			}
		}
		if s.active_strip == old {
			s.active_strip = new.into();
		}
	}
	// the name itself and the paths of its keys are done by the core
	false
}

/// A setting, or its default.
pub fn value(kind: DefKind, id: &str, m: &PropMap, n: &str) -> Value {
	m.get(n).cloned().or_else(|| defs::def(kind, id).map(|d| d.get(m, n))).unwrap_or_default()
}
pub fn number(kind: DefKind, id: &str, m: &PropMap, n: &str) -> f64 {
	let v = value(kind, id, m, n).as_f64().unwrap_or(0.0);
	if v.is_finite() { v } else { 0.0 }
}
/// Settings of a strip.
pub struct Set<'a>(pub &'a Strip);
impl Set<'_> {
	pub fn v(&self, n: &str) -> Value {
		value(DefKind::Strip, &self.0.kind, &self.0.params, n)
	}
	pub fn f(&self, n: &str) -> f64 {
		number(DefKind::Strip, &self.0.kind, &self.0.params, n)
	}
	pub fn b(&self, n: &str) -> bool {
		self.v(n).as_bool().unwrap_or(false)
	}
	pub fn s(&self, n: &str) -> String {
		self.v(n).as_str().unwrap_or_default().to_string()
	}
}
pub struct Of<'a>(pub &'a Modifier);
impl Of<'_> {
	pub fn v(&self, n: &str) -> Value {
		value(DefKind::StripModifier, &self.0.kind, &self.0.params, n)
	}
	pub fn f(&self, n: &str) -> f64 {
		number(DefKind::StripModifier, &self.0.kind, &self.0.params, n)
	}
	pub fn b(&self, n: &str) -> bool {
		self.v(n).as_bool().unwrap_or(false)
	}
	pub fn s(&self, n: &str) -> String {
		self.v(n).as_str().unwrap_or_default().to_string()
	}
}
pub fn choice(s: &Strip, n: &str) -> String {
	Set(s).s(n)
}

/// How many strips an effect works on; None for strips that show something themselves.
pub fn inputs(kind: &str) -> Option<usize> {
	Some(match kind {
		"cross" | "gamma_cross" | "wipe" | "dip" | "push" | "zoom" | "alpha_over" | "alpha_under" | "add" | "subtract" | "multiply" | "blend" => 2,
		"glow" | "blur" | "transform" | "speed" => 1,
		_ => return None,
	})
}
/// Goes from one picture to the next.
pub fn transition(kind: &str) -> bool {
	matches!(kind, "cross" | "gamma_cross" | "wipe" | "dip" | "push" | "zoom")
}
/// Shows something that has a beginning and an end of its own.
pub fn timed(kind: &str) -> bool {
	matches!(kind, "movie" | "images" | "sound" | "scene" | "meta")
}
