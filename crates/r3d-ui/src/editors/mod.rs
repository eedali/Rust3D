//! The editors an area can show.
use crate::cx::Cx;
use egui::Ui;
use egui_phosphor::regular as icon;
use r3d_core::TreeKind;
use serde_json::Value as Json;

pub mod assets;
pub mod bones;
pub mod brush;
pub mod canvas;
pub mod channels;
pub mod clip;
pub mod curves;
pub mod dopesheet;
pub mod drivers;
pub mod edit_menus;
pub mod film;
pub mod graph;
pub mod image;
pub mod info;
pub mod measure;
pub mod modelling;
pub mod modifiers;
pub mod nla;
pub mod nodes;
pub mod object_keys;
pub mod outliner;
pub mod overlays;
pub mod paint_panels;
pub mod physics;
pub mod plot;
pub mod preferences;
pub mod properties;
pub mod preview;
pub mod rig_panels;
pub mod sculpt_panels;
pub mod sequencer;
pub mod strips;
pub mod thumbs;
pub mod timeline;
pub mod uv;
mod uv_draw;
pub mod view3d;
pub mod weights;

/// What the parts for bones, brushes and shapes add to the 3D view and the properties. Safe to call twice.
pub fn register() {
	static ONCE: std::sync::Once = std::sync::Once::new();
	ONCE.call_once(|| {
		bones::register();
		nodes::register();
		brush::register();
		weights::register();
		paint_panels::register();
		brush::register_rest();
		sculpt_panels::register();
		rig_panels::register();
		overlays::register();
		physics::register();
		measure::register();
		modelling::register();
		object_keys::register();
		curves::register();
		uv::register();
		sequencer::register();
		clip::register();
		crate::sketch::register();
	});
}

pub trait Editor {
	fn ui(&mut self, cx: &mut Cx, ui: &mut Ui);
	/// Settings of this editor, kept with the workspace.
	fn save(&self) -> Json {
		Json::Null
	}
	fn load(&mut self, _: &Json) {}
	/// Its workspace went out of sight: what can be made again gives its memory back.
	fn rest(&mut self) {}
}
pub struct EditorDef {
	pub id: &'static str,
	pub label: &'static str,
	pub icon: &'static str,
	pub make: fn() -> Box<dyn Editor>,
}
macro_rules! editors {
	($($id:literal $label:literal $icon:ident $t:expr;)*) => { &[$(EditorDef { id: $id, label: $label, icon: icon::$icon, make: || Box::new($t) }),*] };
}
pub const LIST: &[EditorDef] = editors! {
	"view3d" "3D View" CUBE view3d::View3d::default();
	"image" "Image" IMAGE image::ImageEditor::default();
	"uv" "UV Editor" GRID_NINE uv::UvEditor::default();
	"shader" "Material Nodes" SPHERE nodes::NodeEditor::new(TreeKind::Shader);
	"geometry" "Geometry Nodes" GRAPH nodes::NodeEditor::new(TreeKind::Geometry);
	"compositor" "Compositor" STACK nodes::NodeEditor::new(TreeKind::Compositor);
	"timeline" "Timeline" CLOCK timeline::Timeline::default();
	"dopesheet" "Keyframes" DIAMONDS_FOUR dopesheet::DopeSheet::default();
	"graph" "Motion Curves" CHART_LINE graph::GraphEditor::default();
	"drivers" "Drivers" FUNCTION graph::GraphEditor::drivers();
	"nla" "Action Layers" ROWS nla::NlaEditor::default();
	"sequencer" "Video Timeline" FILM_STRIP sequencer::Sequencer::default();
	"preview" "Video Preview" MONITOR_PLAY preview::Preview::default();
	"clip" "Motion Tracking" CROSSHAIR clip::ClipEditor::default();
	"canvas" "2D Canvas" PENCIL canvas::CanvasEditor::default();
	"assets" "Assets" BOOKS assets::Assets::default();
	"outliner" "Scene" TREE_VIEW outliner::Outliner::default();
	"properties" "Inspector" SLIDERS properties::Properties::default();
	"text" "Script Editor" CODE info::Script::default();
	"info" "Activity Log" INFO info::Info::default();
	"history" "Undo History" CLOCK_COUNTER_CLOCKWISE info::History;
	"shortcuts" "Shortcuts" KEYBOARD preferences::Shortcuts::default();
	"preferences" "Preferences" GEAR preferences::Preferences;
};
/// The editors by what they are for, as menus list them.
pub const GROUPS: &[(&str, &[&str])] = &[
	("Scene", &["view3d", "outliner", "properties", "assets"]),
	("Animation", &["timeline", "dopesheet", "graph", "nla", "drivers"]),
	("Nodes", &["shader", "geometry", "compositor"]),
	("Pictures", &["image", "uv", "canvas"]),
	("Film", &["preview", "sequencer", "clip"]),
	("Program", &["text", "info", "history", "shortcuts", "preferences"]),
];
/// What the mouse does in an editor while nothing special is going on.
pub fn hint(id: &str) -> &'static str {
	match id {
		"view3d" => "Left: select   Middle: turn   Shift+Middle: move   Wheel: zoom   F3: find a command",
		"image" | "uv" | "preview" => "Left: select   Middle: move   Wheel: zoom   F3: find a command",
		"shader" | "geometry" | "compositor" => "Left: select and link   Middle: move   Wheel: zoom   Shift+A: add a node   Ctrl+Right: cut links   F3: find a command",
		"timeline" | "dopesheet" | "graph" => "Left: select and move keys   Middle: move   Wheel: zoom   Shift+Right: playhead   F3: find a command",
		"nla" => "Left: select and move strips   Middle: move   Wheel: zoom   Shift+Right: playhead   F3: find a command",
		"sequencer" => "Left: select, move, at the ends trim   Middle: move   Wheel: zoom   Ctrl+Wheel: height of the channels   Shift+Right: playhead   K: cut   Shift+A: add   F3: find a command",
		"clip" => "Left: select and move points   Ctrl+Left: new point   Middle: move   Wheel: zoom   Ctrl+T: follow   F3: find a command",
		"canvas" => "Left: the tool   Middle: move   Alt+Middle: turn the paper   Wheel: zoom   F3: find a command",
		"carry" => "Shift: float in a window   Esc: leave it where it is",
		_ => "F3: find a command",
	}
}
pub fn def(id: &str) -> &'static EditorDef {
	LIST.iter().find(|d| d.id == id).unwrap_or(&LIST[0])
}
