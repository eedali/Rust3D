//! Names, settings and defaults of the modifiers.
use super::{Fun, LINE_ART, lineart::line_art, ops::*};
use crate::tween::CURVES;
use r3d_core::Value;
use r3d_core::defs::{Def, PropDef};
use r3d_core::glam::{Vec2, Vec3, Vec4};
use r3d_core::value::DataKind;

fn def(id: &str, label: &str, desc: &str, props: Vec<PropDef>) -> Def {
	let common = [
		PropDef::new("layer", "").desc("Only layers with this name (* and ? stand for anything)"),
		PropDef::new("strokes", "").desc("Only strokes with this name"),
		PropDef::new("material", -1).min(-1.0).desc("Only strokes with this material number, -1 = all"),
		PropDef::new("group", "").desc("Weights that limit the effect to some points"),
		PropDef::new("invert", false).desc("Use the other points instead"),
	];
	Def::new(id, label, "drawing").desc(desc).props(props).props(common)
}
fn lines_of_things() -> Def {
	let props = vec![
		p("objects", "", "Only the lines of these objects, by name (* and ? stand for anything, commas between names); empty = all"),
		PropDef::reference("object", DataKind::Object).desc("Only this object and what hangs on it"),
		PropDef::reference("collection", DataKind::Collection).desc("Only the objects of this collection"),
		p("see_through", "", "Objects that hide nothing, by name: glass, guides"),
		p("contour", true, "Outlines: where a surface turns away from the camera or ends"),
		p("crease", true, "Edges where the surface bends sharply"),
		p("angle", 40f64.to_radians(), "Smallest bend of such an edge").unit("angle").range(0.0, std::f64::consts::PI).show_if("crease"),
		p("border", true, "Lines between two materials"),
		p("intersections", true, "Lines where surfaces go through each other"),
		PropDef::choice("marks", &["none", "sharp", "seam"]).desc("Also edges that are marked as sharp or as a seam"),
		PropDef::choice("show", &["visible", "hidden"]).desc("Lines the camera sees, or those behind something. For both use two layers with a modifier each"),
		p("width", 3.0, "Line width in pixels of a picture 1080 pixels high").min(0.0),
		p("outline", 1.6, "Factor for the width of outlines with nothing of the same object beyond them").min(0.0),
		p("inner", 0.6, "Factor for the width of creases, borders, intersections and marked edges").min(0.0),
		PropDef::color("color", Vec4::new(0.0, 0.0, 0.0, 1.0)).desc("Line colour"),
		PropDef::choice("color_from", &["own", "object", "material"]).desc("Colour above, or that of the object or of its first material in the viewport"),
		p("dash", 0.0, "Length of dashes in pixels, 0 = one line").min(0.0),
		p("shortest", 4.0, "Leave out lines shorter than this, in pixels").min(0.0),
		p("layer", "", "Only for layers with this name (* and ? stand for anything)"),
	];
	Def::new(LINE_ART, "Line Art", "drawing").desc("Draws the lines of 3D objects as the camera sees them: outlines, sharp edges, borders of materials, intersections").props(props)
}
fn p(name: &str, v: impl Into<Value>, desc: &str) -> PropDef {
	PropDef::new(name, v).desc(desc)
}
fn share(name: &str, v: f64, desc: &str) -> PropDef {
	p(name, v, desc).range(0.0, 1.0)
}
fn ease(name: &str, first: &str) -> PropDef {
	let mut o = vec![first];
	o.extend(CURVES.iter().filter(|c| **c != first));
	PropDef::choice(name, &o).desc("How the change speeds up and slows down")
}
fn detail(v: f64) -> PropDef {
	p("detail", v, "Points along the longer side, so that straight lines can bend; 0 = leave the points alone").min(0.0)
}
fn seed() -> PropDef {
	p("seed", 0, "Another number, another arrangement").min(0.0)
}

pub fn table() -> Vec<(Def, Fun)> {
	vec![
		(lines_of_things(), line_art),
		(
			def("draw_noise", "Noise", "Shaky hand: moves points, widths and opacity at random, anew every few frames", vec![
				p("amount", 0.02, "Largest shift of a point").unit("length").min(0.0),
				p("thickness", 0.0, "Change of the line width").range(0.0, 1.0),
				p("strength", 0.0, "Change of the opacity").range(0.0, 1.0),
				p("size", 0.2, "Length of a wobble").unit("length").min(0.0),
				p("step", 2, "New shape every so many frames, 0 = never").min(0.0),
				p("phase", 0.0, "Moves the pattern along the line"),
				seed(),
			]),
			noise,
		),
		(
			def("draw_smooth", "Smooth", "Irons out the points", vec![
				share("factor", 0.5, "How far towards the average of the neighbours"),
				p("repeat", 4, "Rounds").range(0.0, 1000.0),
				p("position", true, "Smooth the place of the points"),
				p("thickness", false, "Smooth the line width"),
				p("strength", false, "Smooth the opacity"),
			]),
			smooth,
		),
		(
			def("draw_simplify", "Simplify", "Fewer points", vec![
				PropDef::choice("mode", &["adaptive", "sample", "fixed", "merge", "fit"]).desc("Adaptive: keep the shape to within the distance. Sample: even spacing. Fixed: drop every n-th. Merge: join close points. Fit: Bezier curves"),
				p("distance", 0.005, "Allowed error, spacing or merging distance").unit("length").min(0.0),
				p("steps", 1, "Fixed: how often every second point is dropped").range(0.0, 16.0),
			]),
			simplify,
		),
		(
			def("draw_subdivide", "Subdivide", "More points, rounded or not", vec![p("levels", 1, "Every level doubles the points").range(0.0, 6.0), p("smooth", true, "Round the corners")]),
			subdivide,
		),
		(
			def("draw_thickness", "Thickness", "Line width: factor, sum, uniform width and tapered ends", vec![
				p("factor", 1.0, "Multiplies the width").min(0.0),
				p("add", 0.0, "Added to the width").unit("length"),
				p("uniform", false, "Ignore the pressure of the pen"),
				share("taper_start", 0.0, "Share of the line that swells from nothing"),
				share("taper_end", 0.0, "Share of the line that runs out into a point"),
			]),
			thickness,
		),
		(
			def("draw_opacity", "Opacity", "Opacity and softness", vec![
				p("factor", 1.0, "Multiplies the opacity").min(0.0),
				PropDef::choice("target", &["both", "stroke", "fill"]).desc("What changes"),
				p("hardness", 1.0, "Multiplies the hardness of the edge").range(0.0, 1.0),
			]),
			opacity,
		),
		(
			def("draw_tint", "Tint", "Moves all colours towards one", vec![
				PropDef::color("color", Vec4::new(0.1, 0.4, 1.0, 1.0)),
				share("factor", 0.5, "How far"),
				PropDef::choice("target", &["both", "stroke", "fill"]).desc("What changes"),
				p("keep_light", false, "Change hue and saturation only"),
			]),
			tint,
		),
		(
			def("draw_color", "Hue/Saturation", "Turns hues, changes saturation and brightness evenly to the eye", vec![
				p("hue", 0.0, "Turn on the colour wheel").unit("angle"),
				p("saturation", 1.0, "Factor").min(0.0),
				p("value", 1.0, "Factor for the brightness").min(0.0),
				PropDef::choice("target", &["both", "stroke", "fill"]).desc("What changes"),
			]),
			color,
		),
		(
			def("draw_offset", "Offset", "Moves, turns and scales strokes, also at random", vec![
				p("location", Vec3::ZERO, "Shift").unit("length"),
				p("rotation", 0.0, "Turn").unit("angle"),
				p("scale", Vec2::ONE, "Scale"),
				PropDef::choice("pivot", &["origin", "center"]).desc("Turn and scale about the origin of the layer or the middle of each stroke"),
				p("step", Vec3::ZERO, "Further shift from each stroke to the next").unit("length"),
				p("random_location", Vec3::ZERO, "Random shift").unit("length"),
				p("random_rotation", 0.0, "Random turn").unit("angle"),
				p("random_scale", 0.0, "Random change of size").min(0.0),
				seed(),
			]),
			offset,
		),
		(
			def("draw_repeat", "Repeater", "Copies in a row, a circle or a grid, each a step further", vec![
				PropDef::choice("mode", &["line", "circle", "grid"]),
				p("count", 3, "Copies, the original included").range(0.0, 10000.0),
				p("count_y", 3, "Rows").range(1.0, 1000.0).show_if("mode=grid"),
				p("offset", Vec3::new(1.0, 0.0, 0.0), "From one copy to the next; columns and rows of a grid").unit("length"),
				p("rotation", 0.0, "Turn from one copy to the next").unit("angle"),
				p("scale", Vec2::ONE, "Scale from one copy to the next"),
				p("pivot", Vec3::ZERO, "Point the copies turn and scale about, middle of the circle").unit("length"),
				p("radius", 1.0, "Radius of the circle").unit("length").show_if("mode=circle"),
				p("arc", std::f64::consts::TAU, "Part of the circle").unit("angle").show_if("mode=circle"),
				p("turn", true, "Copies on a circle turn with it").show_if("mode=circle"),
				share("start_opacity", 1.0, "Opacity of the first copy"),
				share("end_opacity", 1.0, "Opacity of the last"),
				p("shift", 0.0, "Starts so many copies later; keyed it lets the row flow"),
				PropDef::color("end_color", Vec4::ONE).desc("Colour of the last copy"),
				share("color_factor", 0.0, "How far the copies change into that colour"),
				p("random_location", Vec3::ZERO, "Random shift of each copy").unit("length"),
				p("random_rotation", 0.0, "Random turn of each copy").unit("angle"),
				p("random_scale", 0.0, "Random change of size of each copy").min(0.0),
				p("below", false, "Later copies lie below"),
				seed(),
			]),
			repeat,
		),
		(
			def("draw_mirror", "Mirror", "Mirrored copies", vec![
				p("x", true, "Left to right"),
				p("y", false, "Top to bottom"),
				p("center", Vec3::ZERO, "Point of the mirror line").unit("length"),
				PropDef::reference("object", DataKind::Object).desc("Mirror at the place of this object"),
			]),
			mirror,
		),
		(
			def("draw_build", "Build", "Strokes draw themselves, or vanish", vec![
				PropDef::choice("mode", &["sequential", "concurrent", "together"]).desc("One after the other, all from the start with the same pen speed, or all in the same time"),
				PropDef::choice("transition", &["grow", "shrink", "vanish"]).desc("Grow; shrink back to the start; vanish from the start"),
				share("progress", 1.0, "How much is done"),
				p("use_time", false, "Progress follows the scene time"),
				p("start", 0.0, "First frame").unit("time").show_if("use_time=true"),
				p("length", 24.0, "Frames until all is done").unit("time").min(1.0).show_if("use_time=true"),
				PropDef::choice("fill", &["after", "with", "at_once"]).desc("When fills appear: at the end of their line, along with it, or right away"),
				share("overlap", 0.0, "Sequential: the next stroke starts before the last is done"),
				ease("ease", "linear"),
			]),
			build,
		),
		(
			def("draw_lattice", "Lattice", "Bends with a lattice object", vec![PropDef::reference("object", DataKind::Object).desc("Lattice"), share("strength", 1.0, "How much"), detail(48.0)]),
			lattice,
		),
		(
			def("draw_armature", "Armature", "Follows the bones of an armature. Points use the weights in groups named like the bones, or the distance to the bones", vec![
				PropDef::reference("object", DataKind::Object).desc("Armature"),
				p("bone", "", "Everything follows this bone alone"),
				p("automatic", false, "Ignore stored weights and use the distance to the bones"),
				p("falloff", 4.0, "How sharply automatic weights change from bone to bone").range(0.5, 32.0),
				p("keep_volume", true, "Bent joints keep their thickness"),
				share("strength", 1.0, "How much"),
				detail(48.0),
			]),
			armature,
		),
		(
			def("draw_hook", "Hook", "Points near a place follow an object", vec![
				PropDef::reference("object", DataKind::Object).desc("Object to follow"),
				p("center", Vec3::ZERO, "Where the object was when it was hooked").unit("length"),
				p("rest", Value::List(Vec::new()), "Matrix of the object when it was hooked, 16 numbers; empty = only its shift from the centre counts"),
				p("radius", 0.0, "Reach, 0 = everything").unit("length").min(0.0),
				share("strength", 1.0, "How much"),
				detail(0.0),
			]),
			hook,
		),
		(
			def("draw_multiple", "Multiple Strokes", "Several lines side by side, like a sketch", vec![
				p("count", 3, "Lines").range(1.0, 100.0),
				p("distance", 0.03, "From line to line").unit("length"),
				p("offset", 0.0, "All to one side (-1) or the other (1)").range(-1.0, 1.0),
				share("fade_thickness", 0.0, "Outer lines get thinner"),
				share("fade_opacity", 0.0, "Outer lines get paler"),
				p("jitter", 0.0, "Random change of the distance").min(0.0),
				seed(),
			]),
			multiple,
		),
		(
			def("draw_dash", "Dot Dash", "Breaks lines into dashes", vec![
				p("dash", 0.1, "Length of a dash").unit("length").min(0.0),
				p("gap", 0.08, "Length of a gap").unit("length").min(0.0),
				p("dash_2", 0.0, "Every second dash, 0 = like the first").unit("length").min(0.0),
				p("gap_2", 0.0, "Every second gap, 0 = like the first").unit("length").min(0.0),
				p("offset", 0.0, "Moves the dashes along").unit("length"),
				p("speed", 0.0, "Moves the dashes by itself, per second").unit("length"),
			]),
			dash,
		),
		(
			def("draw_outline", "Outline", "A border round the strokes, below them", vec![
				p("width", 0.02, "Width of the border").unit("length").min(0.0),
				PropDef::color("color", Vec4::new(0.0, 0.0, 0.0, 1.0)),
				p("only", false, "Border without the strokes themselves"),
				p("separate", false, "Every stroke keeps its border over the strokes below"),
				p("exact", false, "Compute the true outline, for see-through colours"),
			]),
			outline,
		),
		(
			def("draw_length", "Length", "Makes open lines longer or shorter at their ends", vec![
				PropDef::choice("mode", &["relative", "absolute"]).desc("Shares of the length, or units"),
				p("start", 0.0, "Added before the start; negative cuts"),
				p("end", 0.1, "Added after the end; negative cuts"),
				p("curvature", true, "Go on bending as before"),
			]),
			lengthen,
		),
		(
			def("draw_envelope", "Envelope", "Spans threads between points of a line", vec![
				PropDef::choice("mode", &["segments", "fill"]).desc("Lines or a surface"),
				p("spread", 10, "From a point to the one so many further").range(1.0, 100000.0),
				p("skip", 0, "Points left out between threads").min(0.0),
				p("thickness", 1.0, "Width of the threads, as a factor").min(0.0),
			]),
			envelope,
		),
		(
			def("draw_time", "Time Offset", "Shows drawings of another time", vec![
				PropDef::choice("mode", &["normal", "reverse", "loop", "ping_pong", "fixed"]),
				p("offset", 0.0, "Frames later").unit("time"),
				p("scale", 1.0, "Speed").min(0.0),
				p("start", 1.0, "First frame of the range").unit("time"),
				p("end", 48.0, "Last frame of the range").unit("time"),
				p("frame", 1.0, "Frame shown by the fixed mode").unit("time").show_if("mode=fixed"),
			]),
			|_, _| {},
		),
		(
			def("draw_trim", "Trim Paths", "Shows a part of the lines", vec![
				share("start", 0.0, "Where the visible part starts"),
				share("end", 1.0, "Where it ends"),
				p("offset", 0.0, "Moves the part along, in lengths of the line"),
				PropDef::choice("mode", &["each", "together"]).desc("Every line by itself, or all lines as one"),
			]),
			trim,
		),
		(def("draw_round", "Round Corners", "Rounds corners", vec![p("radius", 0.1, "Radius").unit("length").min(0.0)]), round),
		(
			def("draw_zigzag", "Zig Zag", "Lines with teeth or waves", vec![
				p("amplitude", 0.05, "Height of the teeth").unit("length"),
				p("length", 0.1, "Length of a tooth").unit("length").min(1e-5),
				p("smooth", false, "Waves instead of teeth"),
			]),
			zigzag,
		),
		(
			def("draw_wiggle", "Wiggle Paths", "Lines wobble smoothly over time", vec![
				p("amount", 0.05, "Largest shift").unit("length").min(0.0),
				p("size", 0.3, "Distance between the bends").unit("length").min(1e-5),
				p("speed", 2.0, "Changes per second"),
				p("smooth", true, "Curved bends"),
				seed(),
			]),
			wiggle,
		),
		(
			def("draw_offset_path", "Offset Path", "Grows (+) or shrinks (-) shapes evenly; moves open lines sideways", vec![
				p("amount", 0.05, "Distance").unit("length"),
				PropDef::choice("join", &["round", "miter", "bevel"]),
				p("miter_limit", 4.0, "Longest miter").min(1.0),
			]),
			offset_path,
		),
		(
			def("draw_twist", "Twist", "Turns the middle more than the rim", vec![
				p("angle", 1.0, "Turn in the middle").unit("angle"),
				p("center", Vec3::ZERO, "Shift of the middle from that of the strokes").unit("length"),
				p("radius", 0.0, "Reach, 0 = up to the rim").unit("length").min(0.0),
				detail(48.0),
			]),
			twist,
		),
		(def("draw_pucker", "Pucker & Bloat", "Pulls points in and curves out (+), or the other way round (-)", vec![p("amount", 0.3, "How much").range(-2.0, 2.0)]), pucker),
		(
			def("draw_merge", "Merge Paths", "Joins closed shapes into one", vec![
				PropDef::choice("mode", &["union", "subtract", "intersect", "exclude"]),
				p("lines", false, "Lines count as areas too"),
				p("separate", false, "Every stroke on its own: cleans up overlaps"),
			]),
			merge,
		),
		(
			def("draw_pins", "Puppet Pins", "Bends the artwork like rubber between pins", vec![
				p("pins", Value::Map(Default::default()), "Pins by name: { rest: [x, y], at: [x, y], angle: turn or nothing }"),
				p("cells", 30, "Cells of the net along the longer side").range(4.0, 80.0),
				p("rounds", 40, "How long it looks for the best shape").range(1.0, 500.0),
				share("strength", 1.0, "How much"),
				detail(64.0),
			]),
			pins,
		),
		(
			def("draw_cage", "Cage", "A polygon of points bends what is inside and near it", vec![
				p("rest", Value::List(Vec::new()), "Corners at rest: [[x, y], ...]"),
				p("points", Value::List(Vec::new()), "The same corners, moved"),
				share("strength", 1.0, "How much"),
				detail(48.0),
			]),
			cage,
		),
		(
			def("draw_path_deform", "Follow Path", "Bends the artwork along a line", vec![
				p("path", "", "Name of a stroke in this drawing"),
				PropDef::reference("object", DataKind::Object).desc("Or a curve or drawing object"),
				p("offset", 0.0, "Moves the artwork along, in lengths of the path"),
				p("stretch", false, "Fill the whole path"),
				share("strength", 1.0, "How much"),
				detail(96.0),
			]),
			path_deform,
		),
		(
			def("draw_animator", "Animator", "Moves letters, words, lines or strokes one after another. `progress` takes them from the changed state to the normal one", vec![
				PropDef::choice("by", &["letter", "word", "line", "stroke", "all"]).desc("What moves as a unit"),
				PropDef::choice("mode", &["stagger", "range", "wave", "random"]).desc("One after another; a window of units; waves over time; every unit differently"),
				share("progress", 0.0, "0 = all changed, 1 = all normal").show_if("mode=stagger"),
				share("overlap", 0.6, "How much neighbours move at the same time").show_if("mode=stagger"),
				share("start", 0.0, "First unit of the window, as a share").show_if("mode=range"),
				share("end", 1.0, "Last unit of the window").show_if("mode=range"),
				p("shift", 0.0, "Moves the window").show_if("mode=range"),
				share("softness", 0.3, "Soft edge of the window").show_if("mode=range"),
				p("speed", 1.0, "Waves per second").show_if("mode=wave|random"),
				p("spacing", 0.1, "Waves from unit to unit").show_if("mode=wave"),
				PropDef::choice("order", &["forward", "reverse", "center", "edges", "random"]).desc("Who goes first"),
				p("amount", 1.0, "Factor for all of the changes below"),
				p("offset", Vec3::ZERO, "Shift").unit("length"),
				p("rotation", 0.0, "Turn").unit("angle"),
				p("scale", Vec2::ONE, "Size"),
				p("skew", 0.0, "Slant").unit("angle"),
				share("opacity", 1.0, "Opacity"),
				p("blur", 0.0, "Blur").unit("length").min(0.0),
				PropDef::color("color", Vec4::new(1.0, 0.3, 0.1, 1.0)).desc("Colour"),
				share("color_factor", 0.0, "How far towards that colour"),
				p("anchor", Vec2::ZERO, "Point a unit turns and scales about, from the middle of its base line").unit("length"),
				p("random_offset", Vec3::ZERO, "Further shift, different for each").unit("length"),
				p("random_rotation", 0.0, "Further turn, different for each").unit("angle"),
				ease("ease", "ease_out"),
				seed(),
			]),
			animator,
		),
	]
}
