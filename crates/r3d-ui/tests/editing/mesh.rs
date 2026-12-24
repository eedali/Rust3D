use super::*;

/// A cube from -1 to 1 being edited, seen from the front, nothing selected.
fn cube() -> Headless {
	let mut h = window();
	run(&mut h, "object.add_mesh", json!({ "kind": "cube", "size": 2.0 }));
	run(&mut h, "mode.set", json!({ "mode": "edit" }));
	run(&mut h, "mesh.select_none", json!({}));
	h.frames(2);
	look(&mut h, "1");
	h
}
fn mesh(h: &mut Headless) -> Mesh {
	h.session().doc.meshes.iter().next().unwrap().1.clone()
}
fn sel(h: &mut Headless, a: &str) -> usize {
	mesh(h).bools(a).map_or(0, |b| b.iter().filter(|x| **x != 0).count())
}
/// Vertices that are in a place.
fn there(m: &Mesh, f: impl Fn(Vec3) -> bool) -> usize {
	m.positions.iter().filter(|p| f(**p)).count()
}
/// From above, with the top face selected.
fn top() -> Headless {
	let mut h = cube();
	look(&mut h, "7");
	h.key("3");
	let p = at(&h, 0.3, 0.2, 1.0);
	click(&mut h, p);
	assert_eq!(sel(&mut h, attr::SEL_FACE), 1);
	assert!(there(&mesh(&mut h), |p| p.z > 0.0) == 4);
	h
}

#[test]
fn clicks_select_what_they_hit() {
	let mut h = cube();
	h.key("1");
	let p = at(&h, 1.0, -1.0, 1.0);
	click(&mut h, p + vec2(3.0, 3.0));
	assert_eq!(sel(&mut h, attr::SEL_VERT), 1);
	let p = at(&h, -1.0, -1.0, 1.0);
	click_with(&mut h, p, Modifiers::SHIFT, LEFT);
	assert_eq!((sel(&mut h, attr::SEL_VERT), sel(&mut h, attr::SEL_EDGE)), (2, 1), "Shift adds, the edge between them follows");
	// the way between two vertices
	let p = at(&h, 0.0, 0.0, 0.0) + vec2(300.0, 200.0);
	click(&mut h, p);
	assert_eq!(sel(&mut h, attr::SEL_VERT), 0, "beside the mesh nothing is left");
	let (a, b) = (at(&h, -1.0, -1.0, 1.0), at(&h, 1.0, -1.0, -1.0));
	click(&mut h, a);
	click_with(&mut h, b, Modifiers::COMMAND | Modifiers::CTRL, LEFT);
	assert_eq!(sel(&mut h, attr::SEL_VERT), 3, "Ctrl takes the shortest path");
	// a loop
	let m = mesh(&mut h);
	let along_x = m.edges.iter().position(|e| m.positions[e[0] as usize].x != m.positions[e[1] as usize].x);
	run(&mut h, "mesh.loop_cut", json!({ "edge": along_x }));
	run(&mut h, "mesh.select_none", json!({}));
	h.frames(1);
	let l: Vec<Vec3> = { let m = mesh(&mut h); m.edges.iter().map(|e| (m.positions[e[0] as usize] + m.positions[e[1] as usize]) * 0.5).collect() };
	let new = l.iter().find(|p| p.y < -0.9 && p.x.abs() < 0.9 && p.z.abs() < 0.9).copied().expect("an edge over the front");
	h.key("2");
	let p = h.see(new).unwrap();
	click_with(&mut h, p, Modifiers::ALT, LEFT);
	assert_eq!(sel(&mut h, attr::SEL_EDGE), 4, "the loop round the cube");
	h.key("3");
	h.key("Alt+A");
	let p = at(&h, 0.2, -1.0, 0.2);
	click(&mut h, p);
	assert_eq!((sel(&mut h, attr::SEL_FACE), sel(&mut h, attr::SEL_VERT)), (1, 4));
	clean(&mut h);
}
#[test]
fn linked_parts_and_the_circle() {
	let mut h = cube();
	run(&mut h, "object.add_mesh", json!({ "kind": "cube", "size": 1.0, "location": [4, 0, 0] }));
	run(&mut h, "mesh.select_none", json!({}));
	assert_eq!(mesh(&mut h).verts(), 16, "added to the mesh being edited");
	look(&mut h, "1");
	h.key("1");
	let p = at(&h, 3.5, -0.5, 0.5);
	point(&mut h, p);
	h.key("L");
	assert_eq!(sel(&mut h, attr::SEL_VERT), 8, "L takes the part under the mouse");
	assert!(there(&mesh(&mut h), |p| p.x > 3.0) == 8);
	let p = at(&h, -1.0, -1.0, 1.0);
	click_with(&mut h, p, Modifiers::SHIFT, LEFT);
	h.key("Ctrl+L");
	assert_eq!(sel(&mut h, attr::SEL_VERT), 16);
	h.key("Alt+A");
	// painting a selection
	let (a, b) = (at(&h, -1.0, -1.0, 1.0), at(&h, 1.0, -1.0, 1.0));
	point(&mut h, a);
	h.key("C");
	h.button(LEFT, true);
	for i in 0..=30 {
		let p = a + (b - a) * (i as f32 / 30.0);
		point(&mut h, p);
	}
	h.button(LEFT, false);
	h.key("Esc");
	assert!((2..=4).contains(&sel(&mut h, attr::SEL_VERT)), "both ends of the edge: {}", sel(&mut h, attr::SEL_VERT));
	h.key("Alt+A");
	h.key("B");
	let (a, b) = (at(&h, -1.4, 0.0, 1.4), at(&h, -0.6, 0.0, -1.4));
	h.drag(a, b, LEFT);
	assert!(sel(&mut h, attr::SEL_VERT) >= 2, "a box");
	clean(&mut h);
}
#[test]
fn extrudes_along_the_normal_and_the_mouse() {
	let mut h = top();
	look(&mut h, "1");
	let n = steps(&mut h);
	h.keys(&["E", "1", "Period", "5", "Enter"]);
	let m = mesh(&mut h);
	assert_eq!((m.verts(), m.faces()), (12, 10));
	assert_eq!(there(&m, |p| (p.z - 2.5).abs() < 1e-4), 4, "{:?}", m.positions.to_vec());
	assert_eq!(steps(&mut h), n + 1, "one undo step");
	// with the mouse
	look(&mut h, "1");
	let c = at(&h, 0.0, 0.0, 2.5);
	let up = at(&h, 0.0, 0.0, 3.5);
	point(&mut h, c);
	h.key("E");
	point(&mut h, c + (up - c) * 0.5);
	point(&mut h, up);
	click(&mut h, up);
	let m = mesh(&mut h);
	assert_eq!(m.verts(), 16);
	assert_eq!(there(&m, |p| (p.z - 3.5).abs() < 0.05), 4, "{:?}", m.positions.to_vec());
	// put back
	h.keys(&["E", "2"]);
	h.key("Esc");
	assert_eq!((steps(&mut h), mesh(&mut h).verts()), (n + 2, 16), "Esc: as if nothing had been");
	h.keys(&["Ctrl+Z", "Ctrl+Z"]);
	assert_eq!(mesh(&mut h).verts(), 8);
	clean(&mut h);
}
#[test]
fn ctrl_right_click_extrudes_to_the_mouse() {
	let mut h = top();
	look(&mut h, "1");
	let p = at(&h, 0.0, 0.0, 2.0);
	click_with(&mut h, p, Modifiers::COMMAND | Modifiers::CTRL, RIGHT);
	let m = mesh(&mut h);
	assert_eq!(m.verts(), 12);
	assert_eq!(there(&m, |p| (p.z - 2.0).abs() < 0.02), 4, "{:?}", m.positions.to_vec());
	h.key("Alt+A");
	let p = at(&h, 3.0, 0.0, 0.0);
	click_with(&mut h, p, Modifiers::COMMAND | Modifiers::CTRL, RIGHT);
	let m = mesh(&mut h);
	assert_eq!(m.verts(), 13, "nothing selected: a vertex of its own");
	assert!(m.positions[12].distance(Vec3::new(3.0, 0.0, 0.0)) < 0.02);
	clean(&mut h);
}
#[test]
fn insets_and_bevels() {
	let mut h = top();
	h.keys(&["I", "Period", "2", "5", "Enter"]);
	let m = mesh(&mut h);
	assert_eq!(m.verts(), 12);
	assert_eq!(there(&m, |p| p.z == 1.0 && (p.x.abs() - 0.75).abs() < 1e-4), 4, "{:?}", m.positions.to_vec());
	h.key("Ctrl+Z");
	h.key("2");
	h.key("Alt+A");
	look(&mut h, "1");
	let p = at(&h, 0.0, -1.0, 1.0);
	click(&mut h, p);
	assert_eq!(sel(&mut h, attr::SEL_EDGE), 1);
	h.key("Ctrl+B");
	wheel(&mut h, 1.0);
	wheel(&mut h, 1.0);
	h.keys(&["Period", "5", "Enter"]);
	let m = mesh(&mut h);
	assert_eq!(m.verts(), 6 + 2 * 4, "three segments");
	assert_eq!(there(&m, |p| (p.y + 0.5).abs() < 1e-4 && p.z == 1.0), 2, "{:?}", m.positions.to_vec());
	h.key("Ctrl+Z");
	// corners
	h.keys(&["Ctrl+B", "V", "Period", "2", "Enter"]);
	let m = mesh(&mut h);
	assert_eq!(m.verts(), 6 + 6, "V cuts off the corners instead");
	clean(&mut h);
}
#[test]
fn cuts_loops_and_slides_them() {
	let mut h = cube();
	h.key("2");
	// over an upright edge the loop lies flat
	let p = at(&h, 1.0, -1.0, 0.3);
	point(&mut h, p);
	h.key("Ctrl+R");
	h.frames(2);
	wheel(&mut h, 1.0);
	point(&mut h, p + vec2(-2.0, 0.0));
	click(&mut h, p + vec2(-2.0, 0.0));
	h.key("Enter");
	let m = mesh(&mut h);
	assert_eq!((m.verts(), m.faces()), (16, 14), "two cuts all round");
	assert_eq!(there(&m, |p| (p.z - 1.0 / 3.0).abs() < 1e-4), 4, "{:?}", m.positions.to_vec());
	h.key("Ctrl+Z");
	assert_eq!(mesh(&mut h).verts(), 8);
	// slid by numbers
	point(&mut h, p);
	h.key("Ctrl+R");
	h.frames(2);
	click(&mut h, p);
	h.keys(&["Period", "5", "Enter"]);
	let m = mesh(&mut h);
	assert_eq!(m.verts(), 12);
	assert_eq!(there(&m, |p| (p.z.abs() - 0.5).abs() < 1e-4), 4, "{:?} {:?}", m.positions.to_vec(), h.last());
	// slide the edges that are there
	h.keys(&["G", "G", "Minus", "1", "Enter"]);
	assert_eq!(there(&mesh(&mut h), |p| (p.z.abs() - 1.0).abs() < 1e-4), 12);
	clean(&mut h);
}
#[test]
fn the_knife_cuts_where_it_is_drawn() {
	let mut h = cube();
	let (a, b) = (at(&h, 0.0, -1.0, 1.0), at(&h, 0.0, -1.0, -1.0));
	point(&mut h, a);
	h.key("K");
	h.frames(2);
	click(&mut h, a);
	click(&mut h, b);
	// one point too many
	let c = at(&h, 0.6, -1.0, -0.4);
	click(&mut h, c);
	h.key("Ctrl+Z");
	h.key("Enter");
	let m = mesh(&mut h);
	assert_eq!((m.verts(), m.faces()), (10, 7), "the front is cut in two {:?} {:?} {:?}", m.positions.to_vec(), h.session().history().0, h.errors());
	assert_eq!(there(&m, |p| p.x.abs() < 0.02 && (p.y + 1.0).abs() < 1e-4), 2, "{:?}", m.positions.to_vec());
	h.key("Ctrl+Z");
	// right through
	h.key("K");
	h.frames(2);
	h.key("C");
	let (a, b) = (at(&h, -1.6, 0.0, 0.0), at(&h, 1.6, 0.0, 0.0));
	click(&mut h, a);
	click(&mut h, b);
	h.key("Enter");
	let m = mesh(&mut h);
	assert_eq!((m.verts(), m.faces()), (12, 10), "{:?}", m.positions.to_vec());
	h.key("Ctrl+Z");
	h.key("K");
	h.frames(2);
	click(&mut h, a);
	h.keys(&["Esc"]);
	assert_eq!(mesh(&mut h).verts(), 8);
	clean(&mut h);
}
#[test]
fn a_line_bisects() {
	let mut h = cube();
	h.key("A");
	run(&mut h, "mesh.select_all", json!({}));
	h.frames(1);
	let c = h.view().unwrap();
	point(&mut h, c);
	// from the menu, by name
	h.key("F3");
	h.type_text("bisect");
	h.frames(2);
	h.key("Enter");
	h.frames(2);
	let (a, b) = (at(&h, 0.5, 0.0, 1.8), at(&h, 0.5, 0.0, -1.8));
	h.drag(a, b, LEFT);
	let m = mesh(&mut h);
	assert_eq!((m.verts(), m.faces()), (12, 10));
	assert_eq!(there(&m, |p| (p.x - 0.5).abs() < 0.02), 4, "{:?}", m.positions.to_vec());
	clean(&mut h);
}
#[test]
fn shapes_are_bent_and_blown_up() {
	let mut h = cube();
	h.key("A");
	let size = |h: &mut Headless| mesh(h).positions.iter().map(|p| p.length()).fold(0.0, f32::max);
	h.keys(&["Alt+S", "Period", "5", "Enter"]);
	assert!((size(&mut h) - (3.0f32.sqrt() + 0.5)).abs() < 0.4, "{}", size(&mut h));
	h.key("Ctrl+Z");
	h.keys(&["Shift+Alt+S", "1", "Enter"]);
	let r: Vec<f32> = mesh(&mut h).positions.iter().map(|p| p.length()).collect();
	assert!(r.iter().all(|x| (x - r[0]).abs() < 1e-4));
	h.key("Ctrl+Z");
	h.key("2");
	h.key("Alt+A");
	h.key("A");
	h.keys(&["Shift+Ctrl+Alt+S", "4", "5", "Enter"]);
	let m = mesh(&mut h);
	assert_eq!(there(&m, |p| p.x.abs() > 1.5), 4, "leans to the side: {:?}", m.positions.to_vec());
	assert_eq!(there(&m, |p| p.z.abs() == 1.0), 8);
	h.key("Ctrl+Z");
	h.keys(&["Alt+E"]);
	h.key("Esc");
	clean(&mut h);
}
#[test]
fn what_is_near_follows() {
	let mut h = window();
	run(&mut h, "object.add_mesh", json!({ "kind": "grid", "size": 4.0, "segments": 20, "rings": 20 }));
	run(&mut h, "mode.set", json!({ "mode": "edit" }));
	run(&mut h, "mesh.select_none", json!({}));
	look(&mut h, "7");
	h.key("1");
	let p = at(&h, 0.0, 0.0, 0.0);
	click(&mut h, p);
	assert_eq!(sel(&mut h, attr::SEL_VERT), 1);
	h.key("O");
	h.key("G");
	h.keys(&["Z", "1"]);
	let near = |h: &mut Headless| there(&mesh(h), |p| p.z > 1e-4);
	h.frames(2);
	let few = near(&mut h);
	(0..4).for_each(|_| wheel(&mut h, -1.0));
	h.frames(2);
	let more = near(&mut h);
	assert!(few > 1 && few != more, "the wheel sizes the circle: {few}, {more}");
	h.key("Enter");
	assert_eq!(there(&mesh(&mut h), |p| (p.z - 1.0).abs() < 1e-5), 1);
	h.key("O");
	clean(&mut h);
}
#[test]
fn new_shapes_are_selected_whole() {
	let mut h = window();
	let p = h.view().unwrap();
	point(&mut h, p);
	h.key("Shift+A");
	h.frames(2);
	h.key("M");
	h.frames(2);
	h.key("U");
	h.frames(2);
	let n = mesh(&mut h).faces();
	assert!(n > 1);
	h.key("Tab");
	assert_eq!(sel(&mut h, attr::SEL_FACE), n);
	assert!(!h.focused(), "no button gets the next Enter");
	h.keys(&["Alt+A", "Tab", "Tab"]);
	assert_eq!(sel(&mut h, attr::SEL_FACE), 0, "only the first time");
	clean(&mut h);
}
#[test]
fn letters_choose_in_menus() {
	let mut h = top();
	h.key("X");
	h.frames(2);
	h.key("F");
	h.frames(2);
	assert_eq!(mesh(&mut h).faces(), 5, "X, F: delete faces");
	h.key("Ctrl+Z");
	h.key("1");
	h.key("A");
	h.key("M");
	h.frames(2);
	h.key("C");
	h.frames(2);
	let m = mesh(&mut h);
	assert_eq!(m.verts(), 1, "M, C: merge at the center");
	h.key("Ctrl+Z");
	h.key("3");
	h.key("Alt+E");
	h.frames(2);
	h.key("Esc");
	h.frames(2);
	assert_eq!(mesh(&mut h).faces(), 6);
	clean(&mut h);
}
#[test]
fn the_last_operation_can_be_adjusted() {
	let mut h = top();
	h.keys(&["I", "Period", "2", "Enter"]);
	let p = h.spot("adjust").expect("the panel of the last operation");
	click(&mut h, p);
	h.frames(20);
	let p = h.field("thickness").expect("its parameters");
	h.click(p.x, p.y);
	h.frames(2);
	h.key("Ctrl+A");
	h.type_text("0.6");
	h.key("Enter");
	h.frames(2);
	let m = mesh(&mut h);
	assert_eq!(m.verts(), 12, "it ran again instead of once more");
	assert_eq!(there(&m, |p| p.z == 1.0 && (p.x.abs() - 0.4).abs() < 1e-4), 4, "{:?}", m.positions.to_vec());
	clean(&mut h);
}
#[test]
fn everything_can_be_shown() {
	let mut h = top();
	run(&mut h, "mesh.mark_seam", json!({}));
	run(&mut h, "mesh.crease", json!({ "value": 1.0 }));
	run(&mut h, "mesh.bevel_weight", json!({ "value": 1.0 }));
	h.frames(1);
	let before = h.picture().unwrap().2;
	h.overlays(&json!({ "vert_normals": true, "split_normals": true, "face_normals": true, "edge_length": true, "edge_angle": true, "face_area": true, "face_angle": true, "indices": true, "retopology": true }));
	h.frames(2);
	let p = h.picture().unwrap().2;
	let n = p.iter().zip(&before).filter(|x| x.0.abs_diff(*x.1) > 20).count();
	assert!(n > 3000, "{n}");
	clean(&mut h);
}
