//! Gameplay tags GDExtension: Godot-facing bindings over `gameplay_tags_core`.

mod component;
mod container;
mod query;
mod registry;
mod tracking;

use godot::prelude::*;

struct GameplayTagsExtension;

#[gdextension]
unsafe impl ExtensionLibrary for GameplayTagsExtension {}
