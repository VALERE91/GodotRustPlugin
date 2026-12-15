use std::cell::RefCell;
use std::collections::HashMap;

use gameplay_tags_core::{CountChange, TagCountContainer, TagId};
use godot::classes::{INode, Node};
use godot::prelude::*;

use crate::container::{self, GameplayTagContainer};
use crate::query::GameplayTagQuery;
use crate::registry::GameplayTags;
use crate::tracking;

/// Counted gameplay tags on a node (two stun sources: `Status.Debuff.Stun` stays until both end).
///
/// The count of a tag includes the tags under it: with `Status.Debuff.Stun` x2, `Status` counts 2.
/// `tag_added`/`tag_removed` fire when a count goes 0 -> n / n -> 0, for the tag and each parent.
/// For one tag, prefer `register_tag_event()` to filtering those signals.
///
/// Implements `get_owned_gameplay_tags()`, so `GameplayTags.get_owned(node)` works on it.
#[derive(GodotClass)]
#[class(base = Node, init, tool)]
pub struct GameplayTagComponent {
    /// Tags added once (count 1) when the node is ready.
    #[export]
    initial_tags: Option<Gd<GameplayTagContainer>>,
    /// The tags with a count > 0, compactly encoded for replication: sync this property from the
    /// authority (MultiplayerSynchronizer, or any transport). Applying it on a peer adds the new tags
    /// with count 1 and removes the missing ones, so signals and tag events fire there too.
    /// Counts themselves are not replicated, as in Unreal.
    #[var(get = get_net_state, set = set_net_state)]
    net_state: PhantomVar<PackedByteArray>,
    counts: TagCountContainer,
    net_cache: RefCell<Option<PackedByteArray>>,
    events: HashMap<TagId, Vec<(Callable, i32)>>,
    base: Base<Node>,
}

#[godot_api]
impl INode for GameplayTagComponent {
    fn ready(&mut self) {
        if tracking::is_editor() {
            return; // no live state in the editor
        }
        let Some(initial) = self.initial_tags.clone() else {
            return;
        };
        let tags = initial.bind().inner().clone();
        for &tag in tags.tags() {
            self.update(tag, 1);
        }
    }
}

#[godot_api]
impl GameplayTagComponent {
    /// `register_tag_event()` mode: call when the tag appears or disappears.
    #[constant]
    const NEW_OR_REMOVED: i32 = 0;
    /// `register_tag_event()` mode: call on every count change.
    #[constant]
    const ANY_COUNT_CHANGE: i32 = 1;

    /// The count of `tag` (itself or a tag under it) went from 0 to more.
    #[signal]
    fn tag_added(tag: StringName);

    /// The count of `tag` (itself or a tag under it) went back to 0.
    #[signal]
    fn tag_removed(tag: StringName);

    #[func]
    fn get_net_state(&self) -> PackedByteArray {
        self.net_cache
            .borrow_mut()
            .get_or_insert_with(|| container::encode(self.counts.tags()))
            .clone()
    }

    #[func]
    fn set_net_state(&mut self, state: PackedByteArray) {
        let Some(received) = container::decode(&state) else {
            return;
        };
        let current = self.counts.tags().clone();
        for &tag in current.tags() {
            if !received.has_tag_exact(tag) {
                let count = self.counts.explicit_count(tag);
                self.update(tag, -i64::from(count));
            }
        }
        for &tag in received.tags() {
            if !current.has_tag_exact(tag) {
                self.update(tag, 1);
            }
        }
    }

    /// Adds 1 to the count of `tag`.
    #[func]
    fn add_tag(&mut self, tag: StringName) {
        self.add_count(tag, 1);
    }

    /// Removes 1 from the count of `tag`.
    #[func]
    fn remove_tag(&mut self, tag: StringName) {
        self.add_count(tag, -1);
    }

    /// Adds `delta` (may be negative) to the explicit count of `tag`, which never goes below 0.
    /// Returns the change actually applied.
    #[func]
    fn add_count(&mut self, tag: StringName, delta: i64) -> i64 {
        let id = GameplayTags::singleton().bind().lookup(&tag);
        id.map_or(0, |id| self.update(id, delta))
    }

    /// Count of `tag`, tags under it included.
    #[func]
    fn get_count(&self, tag: StringName) -> i64 {
        let registry = GameplayTags::singleton();
        let registry = registry.bind();
        registry
            .lookup(&tag)
            .map_or(0, |id| i64::from(self.counts.count(registry.table(), id)))
    }

    /// Count of `tag` itself.
    #[func]
    fn get_explicit_count(&self, tag: StringName) -> i64 {
        let id = GameplayTags::singleton().bind().lookup(&tag);
        id.map_or(0, |id| i64::from(self.counts.explicit_count(id)))
    }

    /// Count of `tag` > 0.
    #[func]
    fn has_tag(&self, tag: StringName) -> bool {
        self.get_count(tag) > 0
    }

    /// Explicit count of `tag` > 0.
    #[func]
    fn has_tag_exact(&self, tag: StringName) -> bool {
        self.get_explicit_count(tag) > 0
    }

    #[func]
    fn matches_query(&self, query: Gd<GameplayTagQuery>) -> bool {
        query.bind().matches_inner(self.counts.tags())
    }

    /// A copy of the tags with a count > 0.
    #[func]
    fn get_owned_gameplay_tags(&self) -> Gd<GameplayTagContainer> {
        GameplayTagContainer::wrap(self.counts.tags().clone())
    }

    /// Calls `callback(tag: StringName, count: int)` when the count of `tag` changes, per `mode`
    /// (`NEW_OR_REMOVED` or `ANY_COUNT_CHANGE`). Registering a callback again changes its mode.
    #[func]
    fn register_tag_event(&mut self, tag: StringName, callback: Callable, mode: i32) {
        if mode != Self::NEW_OR_REMOVED && mode != Self::ANY_COUNT_CHANGE {
            godot_error!("register_tag_event: invalid mode {mode}");
            return;
        }
        let Some(id) = GameplayTags::singleton().bind().lookup(&tag) else {
            return;
        };
        let events = self.events.entry(id).or_default();
        match events.iter_mut().find(|(c, _)| *c == callback) {
            Some(event) => event.1 = mode,
            None => events.push((callback, mode)),
        }
    }

    /// Returns false if `callback` wasn't registered for `tag`.
    #[func]
    fn unregister_tag_event(&mut self, tag: StringName, callback: Callable) -> bool {
        let Some(id) = GameplayTags::singleton().bind().lookup(&tag) else {
            return false;
        };
        let Some(events) = self.events.get_mut(&id) else {
            return false;
        };
        let len = events.len();
        events.retain(|(c, _)| *c != callback);
        let removed = events.len() != len;
        if events.is_empty() {
            self.events.remove(&id);
        }
        removed
    }
}

impl GameplayTagComponent {
    /// Applies `delta`, then emits signals and calls events for every count that moved.
    fn update(&mut self, tag: TagId, delta: i64) -> i64 {
        let registry = GameplayTags::singleton();
        let registry = registry.bind();
        let mut changes = Vec::new();
        let applied = self
            .counts
            .update(registry.table(), tag, delta, &mut changes);
        if applied != 0 {
            self.net_cache.take();
        }

        // Gathered first: handlers may call back into this node.
        let mut signals = Vec::new();
        let mut calls = Vec::new();
        for change in &changes {
            let CountChange { tag, new, .. } = *change;
            let name = registry.tag_name(tag).clone();
            if change.is_new_or_removed() {
                let signal = if new > 0 { "tag_added" } else { "tag_removed" };
                signals.push((signal, name.clone()));
            }
            for (callback, mode) in self.events.get(&tag).into_iter().flatten() {
                if *mode == Self::ANY_COUNT_CHANGE || change.is_new_or_removed() {
                    calls.push((callback.clone(), name.clone(), i64::from(new)));
                }
            }
        }
        drop(registry);

        // The guard lets handlers re-enter this object.
        let mut base = self.base_mut();
        for (signal, name) in signals {
            base.emit_signal(signal, &[name.to_variant()]);
        }
        for (callback, name, count) in calls {
            if callback.is_valid() {
                callback.call(&[name.to_variant(), count.to_variant()]);
            }
        }
        applied
    }
}
