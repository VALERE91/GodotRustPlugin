//! Engine-agnostic gameplay tags (Unreal-style), with no Godot dependency.
//!
//! Tags are sorted segment by segment and numbered in depth-first pre-order. A tag's
//! descendants are then the contiguous id range `[id, subtree_end)`, so "is `a` under `b`"
//! is two integer compares, and a container only stores its explicit tags.

mod container;
mod count;
mod net;
mod query;
mod table;

pub use container::TagContainer;
pub use count::{CountChange, TagCountContainer};
pub use net::{FIRST_SEGMENT, NetCodec, NetError};
pub use query::{QueryError, TagQuery};
pub use table::{SourceError, TableError, TagId, TagTable, parse_source};
