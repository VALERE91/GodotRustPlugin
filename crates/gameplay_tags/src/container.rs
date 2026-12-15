use gameplay_tags_core::TagContainer;
use godot::classes::{IResource, Resource};
use godot::prelude::*;

use crate::query::GameplayTagQuery;
use crate::registry::GameplayTags;

/// A set of gameplay tags. Queries are hierarchical unless suffixed `_exact`: a container
/// holding `Status.Debuff.Stun` has `Status.Debuff` and `Status`.
///
/// Saved as tag names, so it survives tags being added to or reordered in the sources.
/// Emits `changed` when its tags change.
#[derive(GodotClass)]
#[class(base = Resource, init, tool)]
pub struct GameplayTagContainer {
    /// The tags, by name. Unknown names are dropped with an error.
    #[var(get = get_tags, set = set_tags)]
    #[export]
    tags: PhantomVar<PackedStringArray>,
    inner: TagContainer,
    base: Base<Resource>,
}

#[godot_api]
impl IResource for GameplayTagContainer {}

#[godot_api]
impl GameplayTagContainer {
    /// A container holding `tags`.
    #[func]
    fn from_array(tags: PackedStringArray) -> Gd<Self> {
        let mut container = Self::new_gd();
        container.bind_mut().set_tags(tags);
        container
    }

    #[func]
    fn get_tags(&self) -> PackedStringArray {
        let registry = GameplayTags::singleton();
        let registry = registry.bind();
        self.inner
            .tags()
            .iter()
            .map(|&id| GString::from(registry.tag_name(id)))
            .collect()
    }

    #[func]
    fn set_tags(&mut self, tags: PackedStringArray) {
        let registry = GameplayTags::singleton();
        let inner = {
            let registry = registry.bind();
            tags.as_slice()
                .iter()
                .filter_map(|t| registry.lookup(&StringName::from(t)))
                .collect()
        };
        self.replace(inner);
    }

    /// Adds `tag`; false if it was already there or is unknown.
    #[func]
    fn add(&mut self, tag: StringName) -> bool {
        let id = GameplayTags::singleton().bind().lookup(&tag);
        id.is_some_and(|id| self.mutate(|c| c.add(id)))
    }

    #[func]
    fn add_id(&mut self, id: i64) -> bool {
        let id = GameplayTags::singleton().bind().checked_id(id);
        id.is_some_and(|id| self.mutate(|c| c.add(id)))
    }

    /// Removes `tag` itself (removing `A` keeps `A.B`); false if it wasn't there.
    #[func]
    fn remove(&mut self, tag: StringName) -> bool {
        let id = GameplayTags::singleton().bind().lookup(&tag);
        id.is_some_and(|id| self.mutate(|c| c.remove(id)))
    }

    #[func]
    fn remove_id(&mut self, id: i64) -> bool {
        let id = GameplayTags::singleton().bind().checked_id(id);
        id.is_some_and(|id| self.mutate(|c| c.remove(id)))
    }

    #[func]
    fn clear(&mut self) {
        self.replace(TagContainer::new());
    }

    /// Adds every tag of `other`.
    #[func]
    fn append(&mut self, other: Gd<GameplayTagContainer>) {
        let other = other.bind().inner.clone();
        let mut inner = self.inner.clone();
        inner.append(&other);
        self.replace(inner);
    }

    #[func]
    fn size(&self) -> i64 {
        self.inner.len() as i64
    }

    #[func]
    fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }

    /// Holds `tag` or a tag under it.
    #[func]
    fn has_tag(&self, tag: StringName) -> bool {
        let registry = GameplayTags::singleton();
        let registry = registry.bind();
        registry
            .lookup(&tag)
            .is_some_and(|id| self.inner.has_tag(registry.table(), id))
    }

    #[func]
    fn has_tag_id(&self, id: i64) -> bool {
        let registry = GameplayTags::singleton();
        let registry = registry.bind();
        registry
            .checked_id(id)
            .is_some_and(|id| self.inner.has_tag(registry.table(), id))
    }

    /// Holds `tag` itself.
    #[func]
    fn has_tag_exact(&self, tag: StringName) -> bool {
        let id = GameplayTags::singleton().bind().lookup(&tag);
        id.is_some_and(|id| self.inner.has_tag_exact(id))
    }

    #[func]
    fn has_tag_exact_id(&self, id: i64) -> bool {
        let id = GameplayTags::singleton().bind().checked_id(id);
        id.is_some_and(|id| self.inner.has_tag_exact(id))
    }

    /// `has_tag()` for at least one tag of `other`; false if `other` is empty.
    #[func]
    fn has_any(&self, other: Gd<GameplayTagContainer>) -> bool {
        let registry = GameplayTags::singleton();
        self.inner
            .has_any(registry.bind().table(), &other.bind().inner)
    }

    /// `has_tag()` for every tag of `other`; true if `other` is empty.
    #[func]
    fn has_all(&self, other: Gd<GameplayTagContainer>) -> bool {
        let registry = GameplayTags::singleton();
        self.inner
            .has_all(registry.bind().table(), &other.bind().inner)
    }

    /// `has_tag_exact()` for at least one tag of `other`; false if `other` is empty.
    #[func]
    fn has_any_exact(&self, other: Gd<GameplayTagContainer>) -> bool {
        self.inner.has_any_exact(&other.bind().inner)
    }

    /// `has_tag_exact()` for every tag of `other`; true if `other` is empty.
    #[func]
    fn has_all_exact(&self, other: Gd<GameplayTagContainer>) -> bool {
        self.inner.has_all_exact(&other.bind().inner)
    }

    /// A new container with this one's tags that are, or are under, a tag of `other`.
    #[func]
    fn filter(&self, other: Gd<GameplayTagContainer>) -> Gd<GameplayTagContainer> {
        let registry = GameplayTags::singleton();
        Self::wrap(
            self.inner
                .filter(registry.bind().table(), &other.bind().inner),
        )
    }

    /// `query` holds for this container (same as `query.matches(self)`).
    #[func]
    fn matches_query(&self, query: Gd<GameplayTagQuery>) -> bool {
        query.bind().matches(self.to_gd())
    }

    /// A new container with the tags in both.
    #[func]
    fn filter_exact(&self, other: Gd<GameplayTagContainer>) -> Gd<GameplayTagContainer> {
        Self::wrap(self.inner.filter_exact(&other.bind().inner))
    }
}

// Crate-internal API.
impl GameplayTagContainer {
    pub fn inner(&self) -> &TagContainer {
        &self.inner
    }

    pub fn wrap(inner: TagContainer) -> Gd<Self> {
        Gd::from_init_fn(|base| Self {
            tags: PhantomVar::default(),
            inner,
            base,
        })
    }

    /// Runs `f`; emits `changed` if it reports a change.
    fn mutate(&mut self, f: impl FnOnce(&mut TagContainer) -> bool) -> bool {
        let changed = f(&mut self.inner);
        if changed {
            self.base_mut().emit_changed();
        }
        changed
    }

    fn replace(&mut self, inner: TagContainer) {
        if inner != self.inner {
            self.inner = inner;
            self.base_mut().emit_changed();
        }
    }
}
