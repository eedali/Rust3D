use crate::{Buf, PropMap, datablock};
use r3d_derive::Reflect;
use serde::{Deserialize, Serialize};

/// Notes and scripts kept in the project.
#[derive(Clone, Debug, Default, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct Text {
	pub name: String,
	pub body: String,
	pub path: String,
	pub props: PropMap,
}
datablock!(Text, Text, texts);

/// A font file kept in the project.
#[derive(Clone, Debug, Default, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct Font {
	pub name: String,
	pub path: String,
	#[prop(skip)]
	pub data: Buf<u8>,
	pub props: PropMap,
}
datablock!(Font, Font, fonts);
