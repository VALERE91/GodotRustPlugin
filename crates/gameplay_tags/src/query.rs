use gameplay_tags_core::{TagContainer, TagQuery};
use godot::classes::{IResource, Resource};
use godot::prelude::*;

use crate::container::GameplayTagContainer;
use crate::registry::GameplayTags;

/// A condition on a GameplayTagContainer, written as an expression and compiled once:
///
/// `ALL(Status.Burning, Element.Fire) AND NOT ANY(Status.Immune)`
///
/// Leaves: `ANY`, `ALL`, `NONE` (hierarchical) and `ANY_EXACT`, `ALL_EXACT`, `NONE_EXACT`.
/// Combine with `NOT`, `AND`, `OR` (in that precedence) and parentheses.
/// An empty or invalid query matches nothing, as in Unreal.
#[derive(GodotClass)]
#[class(base = Resource, init, tool)]
pub struct GameplayTagQuery {
    #[var(get = get_expression, set = set_expression)]
    #[export(multiline)]
    expression: PhantomVar<GString>,
    text: GString,
    compiled: Option<TagQuery>,
    error: GString,
    base: Base<Resource>,
}

#[godot_api]
impl IResource for GameplayTagQuery {}

#[godot_api]
impl GameplayTagQuery {
    /// A query compiled from `expression`.
    #[func]
    fn from_expression(expression: GString) -> Gd<Self> {
        let mut query = Self::new_gd();
        query.bind_mut().set_expression(expression);
        query
    }

    #[func]
    fn get_expression(&self) -> GString {
        self.text.clone()
    }

    #[func]
    fn set_expression(&mut self, expression: GString) {
        self.text = expression;
        self.error = GString::new();
        self.compiled = None;
        let text = self.text.to_string();
        if !text.trim().is_empty() {
            let registry = GameplayTags::singleton();
            match TagQuery::parse(&text, registry.bind().table()) {
                Ok(q) => self.compiled = Some(q),
                Err(e) => {
                    self.error = GString::from(e.to_string().as_str());
                    godot_error!("gameplay tag query '{text}': {e}");
                }
            }
        }
        self.base_mut().emit_changed();
    }

    /// The expression compiled; false when empty or invalid.
    #[func]
    fn is_valid(&self) -> bool {
        self.compiled.is_some()
    }

    /// Why the expression didn't compile ("at <offset>: <reason>"), empty if it did.
    #[func]
    fn get_error(&self) -> GString {
        self.error.clone()
    }

    #[func]
    pub fn matches(&self, tags: Gd<GameplayTagContainer>) -> bool {
        self.matches_inner(tags.bind().inner())
    }
}

// Crate-internal API.
impl GameplayTagQuery {
    pub fn matches_inner(&self, tags: &TagContainer) -> bool {
        let Some(query) = &self.compiled else {
            return false;
        };
        let registry = GameplayTags::singleton();
        query.matches(registry.bind().table(), tags)
    }
}
