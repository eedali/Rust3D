//! Menus of the edit modes and the Add menu, in the order people know them. What is not listed here still shows up
//! where its command is filed (`Rest`).
use crate::menus::{Entry, Entry::*, register_menus};

type Menus = &'static [(&'static str, &'static [Entry])];

const MESH: Menus = &[
	("Select", &[
		Do("", "mesh.select_all", ""), Do("", "mesh.select_none", ""), Do("", "mesh.select_invert", ""), Line,
		Key("Box Select", "B"), Key("Circle Select", "C"), Line,
		Sub("Select/Mode"), Sub("Select/Linked"), Sub("Select/Loops"), Sub("Select/Similar"), Sub("Select/All by Trait"), Sub("Select/More or Less"), Line,
		Do("", "mesh.select_random", ""), Do("", "mesh.select_checker", ""), Do("", "mesh.select_mirror", ""), Do("", "mesh.select_facing", ""), Rest("Select"),
	]),
	("Select/Mode", &[Do("", "mesh.vertex_mode", ""), Do("", "mesh.edge_mode", ""), Do("", "mesh.face_mode", ""), Line, Key("Vertices as Well", "Shift+1"), Key("Edges as Well", "Shift+2"), Key("Faces as Well", "Shift+3"), Rest("Select/Mode")]),
	("Select/Linked", &[Do("Linked", "mesh.select_linked", ""), Key("Under the Mouse", "L"), Do("Within Seams", "mesh.select_linked", r#"{"delimit":["seam"]}"#), Do("Within Sharp Edges", "mesh.select_linked", r#"{"delimit":["sharp"]}"#), Do("Of One Material", "mesh.select_linked", r#"{"delimit":["material"]}"#), Do("Of One UV Island", "mesh.select_linked", r#"{"delimit":["uv"]}"#), Do("", "mesh.select_flat", ""), Rest("Select/Linked")]),
	("Select/Loops", &[Do("", "mesh.select_loop", ""), Do("", "mesh.select_ring", ""), Line, Do("", "mesh.select_inside", ""), Do("", "mesh.select_boundary", ""), Rest("Select/Loops")]),
	("Select/Similar", &[Sub("Vertex/Similar"), Sub("Edge/Similar"), Sub("Face/Similar")]),
	("Vertex/Similar", &[
		Do("Normal", "mesh.select_similar", r#"{"kind":"normal","threshold":0.05}"#), Do("Amount of Adjacent Faces", "mesh.select_similar", r#"{"kind":"faces"}"#), Do("Amount of Connecting Edges", "mesh.select_similar", r#"{"kind":"edges"}"#),
		Do("Vertex Groups", "mesh.select_similar", r#"{"kind":"group"}"#),
	]),
	("Edge/Similar", &[
		Do("Length", "mesh.select_similar", r#"{"kind":"length"}"#), Do("Direction", "mesh.select_similar", r#"{"kind":"direction"}"#), Do("Amount of Faces Around", "mesh.select_similar", r#"{"kind":"faces"}"#), Do("Face Angles", "mesh.select_similar", r#"{"kind":"angle"}"#),
		Do("Crease", "mesh.select_similar", r#"{"kind":"crease"}"#), Do("Bevel", "mesh.select_similar", r#"{"kind":"bevel"}"#), Do("Seam", "mesh.select_similar", r#"{"kind":"seam"}"#), Do("Sharpness", "mesh.select_similar", r#"{"kind":"sharp"}"#),
	]),
	("Face/Similar", &[
		Do("Material", "mesh.select_similar", r#"{"kind":"material"}"#), Do("Area", "mesh.select_similar", r#"{"kind":"area"}"#), Do("Polygon Sides", "mesh.select_similar", r#"{"kind":"sides"}"#), Do("Perimeter", "mesh.select_similar", r#"{"kind":"perimeter"}"#),
		Do("Normal", "mesh.select_similar", r#"{"kind":"normal"}"#), Do("Coplanar", "mesh.select_similar", r#"{"kind":"coplanar"}"#), Do("Flat/Smooth", "mesh.select_similar", r#"{"kind":"smooth"}"#),
	]),
	("Select/All by Trait", &[Do("", "mesh.select_non_manifold", ""), Do("", "mesh.select_loose", ""), Do("", "mesh.select_interior", ""), Do("", "mesh.select_by_sides", ""), Do("", "mesh.select_sharp", ""), Do("", "mesh.select_material", ""), Do("", "mesh.select_group", ""), Rest("Select/All by Trait")]),
	("Select/More or Less", &[Do("", "mesh.select_more", ""), Do("", "mesh.select_less", ""), Rest("Select/More or Less")]),
	("Mesh", &[
		Sub("Mesh/Transform"), Sub("Mesh/Mirror"), Line,
		Do("", "mesh.duplicate", ""), Sub("Extrude"), Line,
		Sub("Merge"), Sub("Split"), Sub("Separate"), Line,
		Do("", "mesh.bisect", ""), Do("", "mesh.knife", ""), Do("", "mesh.convex_hull", ""), Line,
		Do("", "mesh.symmetrize", ""), Line,
		Sub("Normals"), Sub("Mesh/Shading"), Sub("Mesh/Weights"), Sub("Mesh/Vertex Groups"), Line,
		Sub("Mesh/Show"), Sub("Mesh/Clean Up"), Line,
		Sub("Delete"), Rest("Mesh"),
	]),
	("Mesh/Transform", &[
		Key("Move", "G"), Key("Rotate", "R"), Key("Scale", "S"), Line,
		Do("", "mesh.to_sphere", ""), Do("", "mesh.shear", ""), Do("", "mesh.bend", ""), Do("", "mesh.push_pull", ""), Do("", "mesh.shrink_fatten", ""), Do("", "mesh.warp", ""), Line,
		Do("", "mesh.randomize", ""), Do("", "mesh.flatten", ""), Do("", "mesh.to_circle", ""), Do("", "mesh.space_evenly", ""), Do("", "mesh.straighten", ""), Rest("Mesh/Transform"),
	]),
	("Mesh/Mirror", &[Do("X", "mesh.mirror", r#"{"axis":"x"}"#), Do("Y", "mesh.mirror", r#"{"axis":"y"}"#), Do("Z", "mesh.mirror", r#"{"axis":"z"}"#), Line, Do("X Local", "mesh.mirror", r#"{"axis":"x","orientation":"local"}"#), Do("Y Local", "mesh.mirror", r#"{"axis":"y","orientation":"local"}"#), Do("Z Local", "mesh.mirror", r#"{"axis":"z","orientation":"local"}"#)]),
	("Extrude", &[
		Do("Extrude Faces", "mesh.extrude", r#"{"kind":"faces"}"#), Do("Extrude Faces Along Normals", "mesh.extrude_normals", ""), Do("Extrude Individual Faces", "mesh.extrude_faces", ""), Do("", "mesh.extrude_edges", ""), Do("", "mesh.extrude_verts", ""), Line,
		Do("", "mesh.spin", ""), Do("", "mesh.screw", ""), Rest("Mesh/Extrude"),
	]),
	("Merge", &[
		Do("At Center", "mesh.merge", r#"{"kind":"center"}"#), Do("At Cursor", "mesh.merge", r#"{"kind":"cursor"}"#), Do("Collapse", "mesh.merge", r#"{"kind":"collapse"}"#), Do("At First", "mesh.merge", r#"{"kind":"first"}"#), Do("At Last", "mesh.merge", r#"{"kind":"last"}"#), Line,
		Do("By Distance", "mesh.merge_by_distance", ""), Rest("Mesh/Merge"),
	]),
	("Split", &[Do("Selection", "mesh.split", ""), Line, Do("Faces by Edges", "mesh.edge_split", r#"{"kind":"edges"}"#), Do("Faces & Edges by Vertices", "mesh.edge_split", r#"{"kind":"verts"}"#), Line, Do("", "mesh.rip", ""), Do("", "mesh.rip_fill", ""), Rest("Mesh/Split")]),
	("Separate", &[Do("Selection", "mesh.separate", r#"{"by":"selected"}"#), Do("By Material", "mesh.separate", r#"{"by":"material"}"#), Do("By Loose Parts", "mesh.separate", r#"{"by":"loose"}"#)]),
	("Normals", &[
		Do("", "mesh.flip_normals", ""), Do("Recalculate Outside", "mesh.recalc_normals", ""), Do("Recalculate Inside", "mesh.recalc_normals", r#"{"inside":true}"#), Line,
		Do("Set from Faces", "mesh.set_normals", r#"{"kind":"faces"}"#), Do("Average", "mesh.set_normals", r#"{"kind":"average"}"#), Do("Weighted Average", "mesh.set_normals", r#"{"kind":"weighted"}"#), Do("Smooth Vectors", "mesh.set_normals", r#"{"kind":"smooth"}"#), Do("Point to Target", "mesh.set_normals", r#"{"kind":"point"}"#), Line,
		Do("Reset Vectors", "mesh.set_normals", r#"{"kind":"clear"}"#), Rest("Mesh/Normals"),
	]),
	("Mesh/Shading", &[
		Do("Smooth Faces", "mesh.shade_smooth", ""), Do("Flat Faces", "mesh.shade_flat", ""), Line,
		Do("Smooth Edges", "mesh.mark_sharp", r#"{"clear":true}"#), Do("Sharp Edges", "mesh.mark_sharp", ""), Rest("Mesh/Shading"),
	]),
	("Mesh/Weights", &[Do("", "mesh.weights_smooth", ""), Rest("Mesh/Weights")]),
	("Mesh/Vertex Groups", &[
		Do("Assign to New Group", "weights.add_group", r#"{"weight":1.0}"#), Line,
		Do("Assign to Active Group", "mesh.group_assign", ""), Do("Remove from Active Group", "mesh.group_remove", ""), Do("Remove from All", "weights.unassign", r#"{"groups":["*"]}"#), Line,
		Do("Select Group", "weights.select", ""), Do("Deselect Group", "weights.select", r#"{"deselect":true}"#), Line,
		Do("Remove Active Group", "weights.remove_group", ""), Do("Remove All Groups", "weights.remove_group", r#"{"groups":["*"]}"#),
	]),
	("Mesh/Show", &[Do("", "mesh.reveal", ""), Do("", "mesh.hide", ""), Do("Hide Unselected", "mesh.hide", r#"{"unselected":true}"#)]),
	("Mesh/Clean Up", &[
		Do("", "mesh.decimate", ""), Line, Do("", "mesh.fill_holes", ""), Do("", "mesh.make_planar", ""), Do("", "mesh.split_nonplanar", ""), Do("", "mesh.split_concave", ""), Line,
		Do("", "mesh.delete_loose", ""), Do("", "mesh.dissolve_degenerate", ""), Do("", "mesh.dissolve_limited", ""), Do("", "mesh.merge_by_distance", ""), Rest("Mesh/Clean Up"),
	]),
	("Delete", &[
		Do("Vertices", "mesh.delete", r#"{"kind":"verts"}"#), Do("Edges", "mesh.delete", r#"{"kind":"edges"}"#), Do("Faces", "mesh.delete", r#"{"kind":"faces"}"#), Do("Only Edges & Faces", "mesh.delete", r#"{"kind":"edges_faces"}"#), Do("Only Faces", "mesh.delete", r#"{"kind":"only_faces"}"#), Line,
		Do("", "mesh.dissolve_verts", ""), Do("", "mesh.dissolve_edges", ""), Do("", "mesh.dissolve_faces", ""), Do("", "mesh.dissolve_limited", ""), Line,
		Do("", "mesh.collapse", ""), Do("Edge Loops", "mesh.dissolve_edges", r#"{"use_verts":true}"#), Rest("Mesh/Delete"),
	]),
	("Vertex", &[
		Do("", "mesh.extrude_verts", ""), Do("", "mesh.bevel_verts", ""), Line,
		Do("New Edge/Face from Vertices", "mesh.make_face", ""), Do("", "mesh.connect", ""), Line,
		Do("", "mesh.rip", ""), Do("", "mesh.rip_fill", ""), Line,
		Do("", "mesh.vert_slide", ""), Do("", "mesh.smooth", ""), Do("", "mesh.laplacian_smooth", ""), Line,
		Do("", "mesh.vert_crease", ""), Do("", "mesh.vert_bevel_weight", ""), Line,
		Sub("Merge"), Sub("Mesh/Vertex Groups"), Do("", "mesh.hook", ""), Rest("Mesh/Vertex"),
	]),
	("Edge", &[
		Do("", "mesh.extrude_edges", ""), Do("", "mesh.bevel", ""), Do("", "mesh.bridge", ""), Do("", "mesh.screw", ""), Line,
		Do("", "mesh.subdivide", ""), Do("", "mesh.unsubdivide", ""), Line,
		Do("Rotate Edge CW", "mesh.edge_rotate", ""), Do("Rotate Edge CCW", "mesh.edge_rotate", r#"{"ccw":true}"#), Line,
		Do("", "mesh.edge_slide", ""), Do("", "mesh.loop_cut", ""), Do("", "mesh.offset_edge_loops", ""), Line,
		Do("", "mesh.crease", ""), Do("", "mesh.bevel_weight", ""), Line,
		Do("", "mesh.mark_seam", ""), Do("Clear Seam", "mesh.mark_seam", r#"{"clear":true}"#), Line,
		Do("", "mesh.mark_sharp", ""), Do("Clear Sharp", "mesh.mark_sharp", r#"{"clear":true}"#), Rest("Mesh/Edge"),
	]),
	("Face", &[
		Do("Extrude Faces", "mesh.extrude", r#"{"kind":"faces"}"#), Do("", "mesh.extrude_normals", ""), Do("", "mesh.extrude_faces", ""), Line,
		Do("", "mesh.inset", ""), Do("", "mesh.poke", ""), Do("", "mesh.triangulate", ""), Do("", "mesh.tris_to_quads", ""), Do("", "mesh.solidify", ""), Do("", "mesh.wireframe", ""), Line,
		Do("", "mesh.fill", ""), Do("", "mesh.grid_fill", ""), Do("", "mesh.beautify", ""), Line,
		Do("", "mesh.intersect", ""), Do("", "mesh.intersect_boolean", ""), Line,
		Do("", "mesh.shade_smooth", ""), Do("", "mesh.shade_flat", ""), Do("", "mesh.assign_material", ""), Rest("Mesh/Face"),
	]),
	("UV", &[
		Do("", "uv.unwrap", ""), Line,
		Do("", "uv.smart_project", ""), Do("", "uv.lightmap_pack", ""), Do("", "uv.follow_active_quads", ""), Line,
		Do("", "uv.cube_project", ""), Do("", "uv.cylinder_project", ""), Do("", "uv.sphere_project", ""), Line,
		Do("", "uv.project_from_view", ""), Do("Project from View (Bounds)", "uv.project_from_view", r#"{"scale_to_bounds":true}"#), Line,
		Do("", "mesh.mark_seam", ""), Do("Clear Seam", "mesh.mark_seam", r#"{"clear":true}"#), Do("", "uv.auto_seams", ""), Line,
		Do("", "uv.reset", ""), Sub("UV/Maps"), Do("", "uv.export_layout", ""),
	]),
	("Context/Vertex", &[
		Do("", "mesh.subdivide", ""), Line, Do("", "mesh.extrude_verts", ""), Do("", "mesh.bevel_verts", ""), Line,
		Do("New Edge/Face from Vertices", "mesh.make_face", ""), Do("", "mesh.connect", ""), Line,
		Sub("Mesh/Mirror"), Sub("Mesh/Transform"), Line, Do("", "mesh.vert_slide", ""), Do("", "mesh.smooth", ""), Do("", "mesh.laplacian_smooth", ""), Line,
		Sub("Merge"), Sub("Split"), Do("", "mesh.separate", ""), Line, Do("Delete Vertices", "mesh.delete", r#"{"kind":"verts"}"#), Do("", "mesh.dissolve_verts", ""),
	]),
	("Context/Edge", &[
		Do("", "mesh.subdivide", ""), Do("", "mesh.unsubdivide", ""), Line, Do("", "mesh.extrude_edges", ""), Do("", "mesh.bevel", ""), Do("", "mesh.bridge", ""), Do("", "mesh.make_face", ""), Line,
		Do("", "mesh.loop_cut", ""), Do("", "mesh.offset_edge_loops", ""), Do("", "mesh.edge_slide", ""), Do("Rotate Edge CW", "mesh.edge_rotate", ""), Line,
		Do("", "mesh.crease", ""), Do("", "mesh.bevel_weight", ""), Do("", "mesh.mark_seam", ""), Do("Clear Seam", "mesh.mark_seam", r#"{"clear":true}"#), Do("", "mesh.mark_sharp", ""), Do("Clear Sharp", "mesh.mark_sharp", r#"{"clear":true}"#), Line,
		Sub("Split"), Line, Do("Delete Edges", "mesh.delete", r#"{"kind":"edges"}"#), Do("", "mesh.dissolve_edges", ""),
	]),
	("Context/Face", &[
		Do("", "mesh.subdivide", ""), Line, Do("Extrude Faces", "mesh.extrude", r#"{"kind":"faces"}"#), Do("", "mesh.extrude_normals", ""), Do("", "mesh.extrude_faces", ""), Do("", "mesh.inset", ""), Do("", "mesh.poke", ""), Do("", "mesh.solidify", ""), Line,
		Do("", "mesh.triangulate", ""), Do("", "mesh.tris_to_quads", ""), Do("", "mesh.bridge", ""), Line,
		Do("", "mesh.shade_smooth", ""), Do("", "mesh.shade_flat", ""), Do("", "mesh.assign_material", ""), Sub("Normals"), Line,
		Sub("UV"), Sub("Split"), Do("", "mesh.separate", ""), Line, Do("Delete Faces", "mesh.delete", r#"{"kind":"faces"}"#), Do("", "mesh.dissolve_faces", ""),
	]),
	("Add", MESHES),
];

const CURVE: Menus = &[
	("Select", &[
		Do("", "curve.select_all", ""), Do("", "curve.select_none", ""), Do("", "curve.select_invert", ""), Line, Key("Box Select", "B"), Key("Circle Select", "C"), Line,
		Do("", "curve.select_linked", ""), Key("Under the Mouse", "L"), Do("", "curve.select_more", ""), Do("", "curve.select_less", ""), Line, Do("", "curve.select_first", ""), Do("", "curve.select_last", ""), Do("", "curve.select_random", ""), Do("", "curve.select_nth", ""), Rest("Select"),
	]),
	("Curve", &[
		Sub("Curve/Transform"), Line,
		Do("", "curve.duplicate", ""), Do("", "curve.extrude", ""), Do("", "curve.split", ""), Do("", "curve.separate", ""), Line,
		Do("", "curve.subdivide", ""), Do("", "curve.cyclic_toggle", ""), Do("", "curve.switch_direction", ""), Do("", "curve.make_segment", ""), Line,
		Sub("Handle Type"), Sub("Spline Type"), Do("", "curve.normals_make_consistent", ""), Line,
		Sub("Curve/Control Points"), Do("", "curve.shade_smooth", ""), Do("", "curve.decimate", ""), Line,
		Sub("Curve/Show"), Sub("Delete"), Rest("Curve"),
	]),
	("Curve/Transform", &[Key("Move", "G"), Key("Rotate", "R"), Key("Scale", "S"), Line, Do("", "curve.tilt", ""), Do("", "curve.radius", "")]),
	("Curve/Control Points", &[
		Do("", "curve.tilt", ""), Do("", "curve.tilt_clear", ""), Do("", "curve.radius", ""), Do("", "curve.weight", ""), Line,
		Do("Smooth", "curve.smooth", ""), Do("Smooth Tilt", "curve.smooth", r#"{"position":false,"tilt":true}"#), Do("Smooth Radius", "curve.smooth", r#"{"position":false,"radius":true}"#), Rest("Curve/Control Points"),
	]),
	("Handle Type", &[Do("Automatic", "curve.handle_type_set", r#"{"kind":"auto"}"#), Do("Vector", "curve.handle_type_set", r#"{"kind":"vector"}"#), Do("Aligned", "curve.handle_type_set", r#"{"kind":"aligned"}"#), Do("Free", "curve.handle_type_set", r#"{"kind":"free"}"#)]),
	("Spline Type", &[Do("Poly", "curve.spline_type_set", r#"{"kind":"poly"}"#), Do("Bezier", "curve.spline_type_set", r#"{"kind":"bezier"}"#), Do("NURBS", "curve.spline_type_set", r#"{"kind":"nurbs"}"#), Do("Catmull-Rom", "curve.spline_type_set", r#"{"kind":"catmull_rom"}"#)]),
	("Curve/Show", &[Do("", "curve.reveal", ""), Do("", "curve.hide", ""), Do("Hide Unselected", "curve.hide", r#"{"value":false}"#)]),
	("Delete", &[Do("Vertices", "curve.delete", r#"{"kind":"points"}"#), Do("Segment", "curve.delete", r#"{"kind":"segments"}"#), Line, Do("", "curve.dissolve", ""), Rest("Curve/Delete")]),
	("Context/Curve", &[
		Do("", "curve.subdivide", ""), Do("", "curve.extrude", ""), Do("", "curve.make_segment", ""), Do("", "curve.cyclic_toggle", ""), Do("", "curve.duplicate", ""), Line,
		Do("", "curve.split", ""), Do("", "curve.separate", ""), Do("", "curve.decimate", ""), Line,
		Do("", "curve.radius", ""), Do("", "curve.tilt", ""), Do("", "curve.tilt_clear", ""), Do("Smooth", "curve.smooth", ""), Line,
		Sub("Handle Type"), Sub("Spline Type"), Do("", "curve.normals_make_consistent", ""), Do("", "curve.switch_direction", ""), Line,
		Do("Delete Vertices", "curve.delete", r#"{"kind":"points"}"#), Do("Delete Segment", "curve.delete", r#"{"kind":"segments"}"#), Do("", "curve.dissolve", ""),
	]),
	("Add", CURVES),
];

const LATTICE: Menus = &[
	("Select", &[Do("", "lattice.select_all", ""), Do("", "lattice.select_none", ""), Do("", "lattice.select_invert", ""), Line, Key("Box Select", "B"), Key("Circle Select", "C")]),
	("Lattice", &[Key("Move", "G"), Key("Rotate", "R"), Key("Scale", "S"), Line, Do("", "lattice.make_regular", ""), Rest("Lattice")]),
];

/// The same for bones being built and bones being posed.
const BONES: &[Entry] = &[
	Do("Select All", "bone.select", ""), Do("", "bone.select_none", ""), Do("", "bone.select_invert", ""), Line,
	Key("Box Select", "B"), Key("Circle Select", "C"), Do("", "bone.select_mirror", ""), Line,
	Do("Select Linked", "bone.select_related", ""), Do("", "bone.select_parent", ""), Do("", "bone.select_child", ""), Line,
	Do("Select Similar", "bone.select_similar", ""),
];
const ARMATURE: Menus = &[
	("Select", BONES),
	("Armature", &[
		Sub("Armature/Transform"), Sub("Armature/Bone Roll"), Line,
		Do("", "bone.extrude", ""), Do("", "bone.extrude_mirrored", ""), Do("", "bone.duplicate", ""), Line,
		Do("", "bone.split", ""), Do("", "armature.separate", ""), Do("", "bone.subdivide", ""), Do("", "bone.fill", ""), Do("", "armature.symmetrize", ""), Line,
		Do("", "bone.align", ""), Do("", "bone.switch_direction", ""), Sub("Armature/Names"), Line,
		Sub("Armature/Parent"), Sub("Armature/Bone Collections"), Sub("Armature/Show"), Rest("Armature"), Line,
		Sub("Armature/Delete"),
	]),
	("Armature/Transform", &[Key("Move", "G"), Key("Rotate", "R"), Key("Scale", "S"), Line, Rest("Armature/Transform")]),
	("Armature/Names", &[
		Do("Auto-Name Left/Right", "bone.names", r#"{"side":"x"}"#), Do("Auto-Name Front/Back", "bone.names", r#"{"side":"y"}"#), Do("Auto-Name Top/Bottom", "bone.names", r#"{"side":"z"}"#), Do("", "bone.flip_names", ""), Rest("Armature/Names"),
	]),
	("Armature/Parent", &[
		Do("Connected", "bone.parent", r#"{"connected":true}"#), Do("Keep Offset", "bone.parent", ""), Line, Do("Clear Parent", "bone.unparent", ""), Do("Disconnect Bone", "bone.unparent", r#"{"disconnect_only":true}"#), Rest("Armature/Parent"),
	]),
	("Armature/Show", &[Do("", "bone.show", ""), Do("Hide Selected", "bone.hide", ""), Do("Hide Unselected", "bone.hide", r#"{"unselected":true}"#), Rest("Armature/Show")]),
];
const POSE: Menus = &[
	("Select", BONES),
	("Pose", &[
		Sub("Pose/Transform"), Sub("Pose/Clear"), Sub("Pose/Apply"), Line,
		Key("Insert Keyframe", "I"), Sub("Pose/In-Betweens"), Do("", "pose.propagate", ""), Sub("Pose/Animation"), Line,
		Do("", "pose.copy", ""), Do("", "pose.paste", ""), Do("", "pose.paste_flipped", ""), Do("", "pose.flip", ""), Sub("Pose/Library"), Line,
		Sub("Pose/Inverse Kinematics"), Do("", "pose.set_rotation_mode", ""), Rest("Pose"),
	]),
	("Pose/Transform", &[Key("Move", "G"), Key("Rotate", "R"), Key("Scale", "S"), Line, Rest("Pose/Transform")]),
	("Pose/Clear", &[Do("All", "pose.clear", ""), Line, Do("Location", "pose.clear_location", ""), Do("Rotation", "pose.clear_rotation", ""), Do("Scale", "pose.clear_scale", ""), Rest("Pose/Clear")]),
];
const WEIGHTS: Menus = &[
	("Weights", &[
		Do("", "weights.set", ""), Do("", "weights.gradient", ""), Line,
		Do("", "weights.normalize_all", ""), Do("", "weights.normalize", ""), Line,
		Do("", "weights.mirror", ""), Do("", "weights.invert", ""), Do("", "weights.clean", ""), Do("", "weights.quantize", ""), Do("", "weights.levels", ""), Do("", "weights.smooth", ""), Do("", "weights.limit_total", ""), Line,
		Do("", "weights.transfer", ""), Sub("Weights/Vertex Groups"), Rest("Weights"),
	]),
];

const TEXT: Menus = &[
	("Text", &[Key("Select All", "Ctrl+A"), Line, Sub("Text/Align"), Do("Convert to Curve", "object.convert", r#"{"target":"curve"}"#), Do("Convert to Mesh", "object.convert", r#"{"target":"mesh"}"#), Rest("Text")]),
	("Text/Align", &[Do("Left", "text3d.set", r#"{"align":"left"}"#), Do("Center", "text3d.set", r#"{"align":"center"}"#), Do("Right", "text3d.set", r#"{"align":"right"}"#), Do("Justify", "text3d.set", r#"{"align":"justify"}"#)]),
];

const MESHES: &[Entry] = &[
	Do("Plane", "object.add_mesh", r#"{"kind":"plane"}"#), Do("Cube", "object.add_mesh", r#"{"kind":"cube"}"#), Do("Circle", "object.add_mesh", r#"{"kind":"circle"}"#), Do("UV Sphere", "object.add_mesh", r#"{"kind":"uv_sphere"}"#), Do("Ico Sphere", "object.add_mesh", r#"{"kind":"ico_sphere"}"#),
	Do("Cylinder", "object.add_mesh", r#"{"kind":"cylinder"}"#), Do("Cone", "object.add_mesh", r#"{"kind":"cone"}"#), Do("Torus", "object.add_mesh", r#"{"kind":"torus"}"#), Line,
	Do("Grid", "object.add_mesh", r#"{"kind":"grid"}"#), Do("Rounded Cube", "object.add_mesh", r#"{"kind":"rounded_cube"}"#), Do("Capsule", "object.add_mesh", r#"{"kind":"capsule"}"#), Do("Tube", "object.add_mesh", r#"{"kind":"tube"}"#), Do("Gear", "object.add_mesh", r#"{"kind":"gear"}"#),
	Do("Star", "object.add_mesh", r#"{"kind":"star"}"#), Do("Text as Mesh", "object.add_mesh", r#"{"kind":"text"}"#), Do("Single Vertex", "object.add_mesh", r#"{"kind":"point"}"#),
];
const CURVES: &[Entry] = &[
	Do("Bezier", "object.add_curve", r#"{"kind":"bezier"}"#), Do("Circle", "object.add_curve", r#"{"kind":"circle"}"#), Line,
	Do("NURBS Curve", "object.add_curve", r#"{"kind":"nurbs"}"#), Do("NURBS Circle", "object.add_curve", r#"{"kind":"nurbs_circle"}"#), Do("Path", "object.add_curve", r#"{"kind":"path"}"#), Line,
	Do("Poly Line", "object.add_curve", r#"{"kind":"poly"}"#), Do("Line", "object.add_curve", r#"{"kind":"line"}"#), Do("Arc", "object.add_curve", r#"{"kind":"arc"}"#), Do("Rectangle", "object.add_curve", r#"{"kind":"rectangle"}"#), Do("Polygon", "object.add_curve", r#"{"kind":"polygon"}"#),
	Do("Star", "object.add_curve", r#"{"kind":"star"}"#), Do("Spiral", "object.add_curve", r#"{"kind":"spiral"}"#), Do("Helix", "object.add_curve", r#"{"kind":"helix"}"#),
];
const EVERYWHERE: Menus = &[
	("Add", &[
		Sub("Add/Mesh"), Sub("Add/Curve"), Do("Text", "object.add_text", ""), Sub("Add/Metaball"), Do("", "drawing.add", ""), Line,
		Sub("Add/Armature"), Do("Lattice", "object.add_lattice", ""), Sub("Add/Empty"), Line,
		Sub("Add/Light"), Do("Camera", "object.add_camera", ""), Do("", "force.add", ""), Rest("Add"),
	]),
	("Add/Armature", &[Do("Single Bone", "armature.create", ""), Rest("Add/Armature")]),
	("File", &[
		Do("", "file.new", ""), Do("", "file.open", ""), Line,
		Do("", "file.save", ""), Key("Save As...", "Ctrl+Shift+S"), Do("", "file.save_copy", ""), Line,
		Do("", "file.append", ""), Sub("File/Import"), Sub("File/Export"), Line,
		Sub("File/Clean Up"), Rest("File"),
	]),
	("File/Import", &[Do("3D File", "file.import", ""), Rest("File/Import")]),
	("File/Export", &[Do("3D File", "file.export", ""), Do("", "file.export_game", ""), Rest("File/Export")]),
	("Edit", &[Do("", "edit.undo", ""), Do("", "edit.redo", ""), Line, Key("Adjust Last Operation", "F9"), Key("Find Command...", "F3"), Line, Rest("Edit"), Key("Preferences...", "Ctrl+,")]),
	("Render", &[
		Do("", "render.still", ""), Do("", "render.animation", ""), Do("", "render.stop", ""), Line,
		Do("", "comp.setup", ""), Do("", "comp.preset", ""), Do("", "comp.render", ""), Do("", "comp.lut", ""), Line,
		Do("", "strip.mixdown", ""), Rest("Render"),
	]),
	("Add/Mesh", MESHES),
	("Add/Curve", CURVES),
	("Add/Metaball", &[Do("Sphere", "object.add_metaball", r#"{"kind":"ball"}"#), Do("Capsule", "object.add_metaball", r#"{"kind":"capsule"}"#), Do("Plane", "object.add_metaball", r#"{"kind":"plane"}"#), Do("Ellipsoid", "object.add_metaball", r#"{"kind":"ellipsoid"}"#), Do("Cube", "object.add_metaball", r#"{"kind":"cube"}"#)]),
	("Add/Light", &[Do("Point", "object.add_light", r#"{"kind":"point"}"#), Do("Sun", "object.add_light", r#"{"kind":"sun"}"#), Do("Spot", "object.add_light", r#"{"kind":"spot"}"#), Do("Area", "object.add_light", r#"{"kind":"area"}"#), Do("Soft Box", "object.add_light", r#"{"kind":"card"}"#)]),
	("Add/Empty", &[
		Do("Plain Axes", "object.add_empty", r#"{"shape":"plain_axes"}"#), Do("Arrows", "object.add_empty", r#"{"shape":"arrows"}"#), Do("Single Arrow", "object.add_empty", r#"{"shape":"single_arrow"}"#), Do("Circle", "object.add_empty", r#"{"shape":"circle"}"#), Do("Cube", "object.add_empty", r#"{"shape":"cube"}"#),
		Do("Sphere", "object.add_empty", r#"{"shape":"sphere"}"#), Do("Cone", "object.add_empty", r#"{"shape":"cone"}"#), Do("Image", "object.add_empty", r#"{"shape":"image"}"#),
	]),
];

pub fn register() {
	register_menus("edit", MESH);
	register_menus("curve", CURVE);
	register_menus("lattice", LATTICE);
	register_menus("armature", ARMATURE);
	register_menus("pose", POSE);
	register_menus("weight", WEIGHTS);
	register_menus("text", TEXT);
	register_menus("", EVERYWHERE);
	crate::menus::register_extra(crate::menus::FAVORITES, crate::menus::favorites);
}
