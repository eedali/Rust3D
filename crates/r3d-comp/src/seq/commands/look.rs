//! How strips look and sound: place, settings, modifiers.
use super::*;
use r3d_core::StripFit;
use r3d_core::command::Drag;
use r3d_core::glam::{Vec2, Vec4};

#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Transform {
	#[serde(flatten)]
	which: Which,
	/// Move by this many pixels of the final picture, to the right and up
	offset: [f64; 2],
	/// Make them so many times larger
	scale: Option<[f64; 2]>,
	/// Turn them counter-clockwise, in radians
	angle: f64,
	/// Put them back in their place first
	reset: bool,
	/// fit, fill, stretch or original: how the picture is put into the frame
	fit: String,
	/// Mirror them
	mirror_x: bool,
	mirror_y: bool,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Crop {
	#[serde(flatten)]
	which: Which,
	/// Pixels of the source cut off in addition, at the left, right, bottom and top
	by: [f64; 4],
	/// The same as whole values
	to: Option<[f64; 4]>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct SetAll {
	#[serde(flatten)]
	which: Which,
	/// Property and value, such as {"opacity": 0.5, "blend": "screen", "params/text": "Hello"}
	values: Settings,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct AddModifier {
	#[serde(flatten)]
	which: Which,
	/// See defs.list {kind: strip_modifier}: curves, color_balance, hue_correct, white_balance, tone_map, lut, chroma_key, mask, vignette, blur, equalizer, compressor ...
	kind: String,
	/// Name in the list; default: that of the kind
	name: String,
	/// Settings by name
	params: Settings,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Item {
	#[serde(flatten)]
	which: Which,
	/// Name of the modifier
	name: String,
	/// Places down in the list, negative = up
	by: i32,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct CopyItems {
	/// Strips that get them; empty = the selected ones
	strips: Vec<String>,
	/// Strip they come from; default: the active one
	from: String,
	/// Only this modifier
	name: String,
	/// Take away what they had
	replace: bool,
}
/// Strips whose picture can be moved.
fn seen(q: &Strip) -> bool {
	q.kind != "sound" && q.kind != "adjustment"
}

pub fn register(r: &mut Registry) {
	r.add::<Transform, _, _>("strip.transform", "Transform Strips", "Move, scale, turn or mirror pictures in the frame, or put them back.", |s, a| {
		let f = match a.fit.as_str() {
			"" => None,
			n => Some(StripFit::from_name(n).ok_or_else(|| anyhow!("'{n}' is not one of fit, fill, stretch, original"))?),
		};
		let (mut b, mut l) = a.which.open(s)?;
		l.retain(|i| seen(&b.list[*i]));
		if l.is_empty() {
			bail!("these strips have no picture");
		}
		for i in &l {
			let q = &mut b.list[*i];
			if a.reset {
				let d = Strip::default();
				(q.position, q.scale, q.rotation, q.pivot, q.crop, q.mirror_x, q.mirror_y) = (d.position, d.scale, d.rotation, d.pivot, d.crop, false, false);
			}
			q.fit = f.unwrap_or(q.fit);
			q.position += Vec2::new(a.offset[0] as f32, a.offset[1] as f32);
			if let Some(k) = a.scale {
				q.scale *= Vec2::new(k[0] as f32, k[1] as f32);
			}
			q.rotation += a.angle as f32;
			q.mirror_x ^= a.mirror_x;
			q.mirror_y ^= a.mirror_y;
		}
		let d = done(&b, &l);
		b.finish(&mut s.doc);
		Ok(d)
	})
	.menu("Sequencer/Strip")
	.drag(Drag::Vector("offset"))
	.poll(has_strips);
	r.add::<Crop, _, _>("strip.crop", "Crop Strips", "Cut the borders of pictures off.", |s, a| {
		let (mut b, mut l) = a.which.open(s)?;
		l.retain(|i| seen(&b.list[*i]));
		for i in &l {
			let q = &mut b.list[*i];
			let c = a.to.map_or(q.crop, |t| Vec4::from_array(t.map(|v| v as f32)));
			q.crop = (c + Vec4::from_array(a.by.map(|v| v as f32))).max(Vec4::ZERO);
		}
		let d = done(&b, &l);
		b.finish(&mut s.doc);
		Ok(d)
	})
	.menu("Sequencer/Strip")
	.poll(has_strips);
	r.add::<SetAll, _, _>("strip.set", "Change Settings", "Give several strips the same values. For one strip prop.set with scenes/<scene>/strips/<strip>/... does the same.", |s, a| {
		if a.values.is_empty() {
			bail!("give properties and their values in 'values'");
		}
		let l = a.which.find(s)?;
		let sc = s.doc.active_scene();
		let names: Vec<String> = l.iter().map(|i| sc.strips[*i].name.clone()).collect();
		let pre = format!("scenes/{}/strips", r3d_core::reflect::seg(&sc.name));
		for n in &names {
			for (k, v) in &a.values {
				if matches!(k.as_str(), "name" | "start" | "length" | "channel" | "meta") {
					bail!("{k} is changed by strip.rename, strip.move, strip.trim and strip.meta_make, which take care of the other strips");
				}
				let mut v = Value::from_json(v);
				if let (Some(p), Value::Str(t)) = (k.strip_prefix("params/"), &v)
					&& p == "text"
				{
					v = t.replace("\\n", "\n").into();
				}
				s.doc.set_value(&format!("{pre}/{}/{k}", r3d_core::reflect::seg(n)), &v).map_err(|e| anyhow!("{n}: {e}"))?;
			}
		}
		Ok(Done { strips: names })
	})
	.menu("Sequencer/Strip")
	.poll(has_strips);
	r.add::<AddModifier, _, _>("strip.add_modifier", "Add Strip Modifier", "Colour correction, masks, blur and more for pictures; equalizer, compressor and echo for sounds.", |s, a| {
		let d = known(DefKind::StripModifier, &a.kind)?;
		let p = given(&s.doc, DefKind::StripModifier, &a.kind, &a.params)?;
		let (mut b, mut l) = a.which.open(s)?;
		let sound = d.category == "Sound";
		l.retain(|i| (b.list[*i].kind == "sound") == sound);
		if l.is_empty() {
			bail!("{} is for {}", d.label, if sound { "sounds" } else { "pictures" });
		}
		let mut out = Vec::new();
		for i in l {
			let q = &mut b.list[i];
			let name = r3d_core::rename::unique(if a.name.is_empty() { &d.label } else { &a.name }, |n| q.modifiers.iter().any(|m| m.name == n));
			q.modifiers.push(Modifier { name: name.clone(), kind: a.kind.clone(), params: p.clone(), ..Default::default() });
			out.push(json!({ "strip": q.name, "name": name }));
		}
		b.finish(&mut s.doc);
		Ok(json!({ "added": out }))
	})
	.menu("Sequencer/Strip")
	.poll(has_strips);
	r.add::<Item, _, _>("strip.remove_modifier", "Remove Strip Modifier", "Take a modifier off strips, with its keys.", |s, a| {
		let (mut b, l) = a.which.open(s)?;
		let mut n = Vec::new();
		for i in l {
			let q = &mut b.list[i];
			let was = q.modifiers.len();
			q.modifiers.retain(|m| m.name != a.name);
			if q.modifiers.len() < was {
				n.push(q.name.clone());
			}
		}
		if n.is_empty() {
			bail!("there is no modifier '{}'", a.name);
		}
		b.finish(&mut s.doc);
		let act = s.doc.active_scene().anim.action;
		let gone = |p: &str| { let p = r3d_core::reflect::split(p); p.len() > 3 && p[0] == "strips" && n.contains(&p[1]) && p[2] == "modifiers" && p[3] == a.name };
		if s.doc.actions.get(act).is_some_and(|x| x.curves.iter().any(|c| gone(&c.path))) {
			s.doc.actions.get_mut(act).unwrap().curves.retain(|c| !gone(&c.path));
		}
		Ok(Done { strips: n })
	})
	.menu("Sequencer/Strip")
	.poll(has_strips);
	r.add::<Item, _, _>("strip.move_modifier", "Move Strip Modifier", "Change the place of a modifier; they work from the top down.", |s, a| {
		let (mut b, l) = a.which.open(s)?;
		let mut n = Vec::new();
		for i in l {
			let m = &mut b.list[i].modifiers;
			if let Some(k) = m.iter().position(|m| m.name == a.name) {
				let x = m.remove(k);
				let to = (k as i64 + a.by as i64).clamp(0, m.len() as i64) as usize;
				m.insert(to, x);
				n.push(i);
			}
		}
		if n.is_empty() {
			bail!("there is no modifier '{}'", a.name);
		}
		let d = done(&b, &n);
		b.finish(&mut s.doc);
		Ok(d)
	})
	.menu("Sequencer/Strip")
	.poll(has_strips);
	r.add::<CopyItems, _, _>("strip.copy_modifiers", "Copy Strip Modifiers", "Give strips the modifiers of the active strip.", |s, a| {
		let from = if a.from.is_empty() { s.doc.active_scene().active_strip.clone() } else { a.from.clone() };
		let (mut b, mut l) = Which { strips: a.strips }.open(s)?;
		let i = b.find(&from).ok_or_else(|| anyhow!("there is no strip '{from}'"))?;
		let m: Vec<Modifier> = b.list[i].modifiers.iter().filter(|m| a.name.is_empty() || m.name == a.name).cloned().collect();
		if m.is_empty() {
			bail!("{from} has no such modifier");
		}
		let sound = b.list[i].kind == "sound";
		l.retain(|j| *j != i && (b.list[*j].kind == "sound") == sound);
		if l.is_empty() {
			bail!("select other strips that get the modifiers of {from}");
		}
		for j in &l {
			let q = &mut b.list[*j];
			if a.replace {
				q.modifiers.clear();
			}
			for m in &m {
				let name = r3d_core::rename::unique(&m.name, |n| q.modifiers.iter().any(|m| m.name == n));
				q.modifiers.push(Modifier { name, ..m.clone() });
			}
		}
		let d = done(&b, &l);
		b.finish(&mut s.doc);
		Ok(d)
	})
	.menu("Sequencer/Strip")
	.poll(has_strips);
}
