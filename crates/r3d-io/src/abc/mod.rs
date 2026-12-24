//! Alembic: baked movement of whole scenes. Read by telling a USD stage what is in the file, so that both formats share
//! one way into the document; written from the evaluated scene, frame by frame.
mod ogawa;
mod read;
mod write;

pub use read::read;
pub use write::write;
