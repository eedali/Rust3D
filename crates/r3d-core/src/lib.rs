//! Rust3D core: the document, property access, commands, undo and files. Everything else builds on this crate.
extern crate self as r3d_core;

pub mod assets;
pub mod buf;
pub mod command;
pub mod commands;
pub mod data;
pub mod defs;
pub mod doc;
pub mod file;
pub mod id;
pub mod keys;
pub mod library;
pub mod merge;
pub mod progress;
pub mod random;
pub mod reflect;
pub mod relations;
pub mod rename;
pub mod session;
pub mod transform;
mod undo;
pub mod value;

pub use buf::{Buf, Shared};
pub use command::{Command, Drag, NoParams, Registry, Undo, lasting};
pub use data::*;
pub use defs::{Def, DefKind, PropDef, SocketDef, SocketKind};
pub use doc::Document;
pub use id::{Arena, Datablock, Id};
pub use r3d_derive::{Reflect, ReflectEnum};
pub use reflect::{PropInfo, PropKind, Reflect};
pub use session::{Mode, Session, data_dir, program};
pub use transform::Delta;
pub use value::{DataKind, DataRef, PropError, PropMap, Value};

pub use glam;

/// Product name in one place.
pub const APP_NAME: &str = "Rust3D";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
