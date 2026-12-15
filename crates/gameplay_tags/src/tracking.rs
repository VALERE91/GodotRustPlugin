//! Editor only: live containers and queries, so `GameplayTags.reload()` can rebuild their ids.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use godot::prelude::*;

static EDITOR: AtomicBool = AtomicBool::new(false);
// Mutex, not thread-local: resources may be created on loader threads.
static TRACKED: Mutex<Vec<InstanceId>> = Mutex::new(Vec::new());

/// Set once by the registry, on the main thread.
pub fn set_editor(editor: bool) {
    EDITOR.store(editor, Ordering::Relaxed);
}

pub fn is_editor() -> bool {
    EDITOR.load(Ordering::Relaxed)
}

pub fn track<T: GodotClass>(base: &Base<T>) {
    if !is_editor() {
        return;
    }
    let id = base.to_init_gd().instance_id();
    let mut tracked = TRACKED.lock().unwrap();
    // Amortized cleanup of freed objects.
    if tracked.len() >= 256 && tracked.len().is_power_of_two() {
        tracked.retain(|&id| Gd::<Object>::try_from_instance_id(id).is_ok());
    }
    tracked.push(id);
}

/// Live tracked objects of class `T`.
pub fn live<T: GodotClass + Inherits<Object>>() -> Vec<Gd<T>> {
    let mut tracked = TRACKED.lock().unwrap();
    tracked.retain(|&id| Gd::<Object>::try_from_instance_id(id).is_ok());
    tracked
        .iter()
        .filter_map(|&id| Gd::<T>::try_from_instance_id(id).ok())
        .collect()
}
