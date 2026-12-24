//! A thing that stands on a large face with rounded normals throws its shadow, and nothing more.
mod common;
use common::*;

#[test]
fn a_ball_on_a_table_with_soft_edges() {
	// the light comes from the left; the ball stands in the middle of one big quad
	let picture = |tilted: bool, ball: bool| {
		let mut d = Document::new();
		let grey = material(&mut d, "bsdf_diffuse", &[("Color", Value::from(glam::Vec4::new(0.6, 0.6, 0.6, 1.0)))]);
		let mut slab = prim::plane(2.0);
		if tilted {
			// as a bevel leaves them: every corner looks outwards
			let n: Vec<Vec3> = slab.corner_verts.iter().map(|v| (slab.positions[*v as usize] * 0.3 + Vec3::Z).normalize()).collect();
			slab.set_attr(attr::NORMAL, Domain::Corner, AttrData::Vec3(n.into()));
		}
		place(&mut d, slab, grey, Mat4::IDENTITY);
		if ball {
			place(&mut d, prim::uv_sphere(0.1, 48, 24), grey, Mat4::from_translation(Vec3::Z * 0.1));
		}
		let l = d.add(Light { kind: LightKind::Sun, power: 3.0, angle: 0.01, ..Default::default() });
		let mut o = Object::new("Sun", Some(l.into()));
		o.set_basis(commands::look_at(Vec3::new(-3.0, 0.0, 3.0), Vec3::ZERO));
		d.spawn(o, None);
		camera(&mut d, Vec3::new(0.0, -0.001, 2.0), Vec3::ZERO, 200.0);
		render(&d, 96, 96, 32).color
	};
	let (flat, soft, bare) = (picture(false, true), picture(true, true), picture(true, false));
	// on the side of the light the table is lit right up to the ball; the camera sees 0.36 across
	let at = |l: &[f32], x: f32| { let c = ((x / 0.36 + 0.5) * 96.0) as usize; mean(l, 96, c - 1..c + 1, 47..49).x };
	for x in [-0.115, -0.13, -0.16] {
		let (a, b, c) = (at(&flat, x), at(&soft, x), at(&bare, x));
		assert!(b > 0.8 * c && (a - b).abs() < 0.25 * a, "{x}: {a} {b} {c}");
	}
	// and behind it there is shadow
	assert!(at(&soft, 0.13) < 0.2 * at(&bare, 0.13), "{} {}", at(&soft, 0.13), at(&bare, 0.13));
}
