use std::collections::HashMap;

use gameplay_tags_core::{NetCodec, TagId, TagTable, parse_source};
use godot::classes::{Engine, FileAccess, IObject, Object, ProjectSettings};
use godot::prelude::*;
use godot::register::info::PropertyHint;

use crate::container::GameplayTagContainer;
use crate::query::GameplayTagQuery;
use crate::tracking;

const SOURCES_SETTING: &str = "gameplay_tags/sources";
const DEFAULT_SOURCE: &str = "res://gameplay_tags.txt";
const COMMON_SETTING: &str = "gameplay_tags/commonly_replicated";
/// Method a node or resource implements to expose its tags (Unreal's IGameplayTagAssetInterface).
const OWNED_TAGS_METHOD: &str = "get_owned_gameplay_tags";

/// The project's gameplay tags, loaded once at startup from the files listed in
/// Project Settings > `gameplay_tags/sources` (one tag per line, `#` starts a comment).
///
/// Tags are hierarchical: `Status.Debuff.Stun` matches `Status.Debuff` and `Status`.
/// Each tag also has an int id, valid for the whole run: use the `_id` methods in hot paths.
#[derive(GodotClass)]
#[class(singleton, base = Object)]
pub struct GameplayTags {
    table: TagTable,
    ids: HashMap<StringName, TagId>,
    names: Vec<StringName>,
    codec: NetCodec,
    base: Base<Object>,
}

#[godot_api]
impl IObject for GameplayTags {
    fn init(base: Base<Object>) -> Self {
        tracking::set_editor(Engine::singleton().is_editor_hint());
        let (table, ids, names) = load_table();
        let codec = load_codec(&table, &ids);
        Self {
            table,
            ids,
            names,
            codec,
            base,
        }
    }
}

#[godot_api]
impl GameplayTags {
    /// Emitted after `reload()`.
    #[signal]
    fn reloaded();

    /// Editor only: re-reads the tag sources. Ids change; live containers keep their tags (by
    /// name, dropping removed ones) and queries recompile. Nodes' counts are not kept.
    #[func]
    fn reload() {
        if !tracking::is_editor() {
            godot_error!("GameplayTags.reload() is editor-only: ids are fixed at runtime");
            return;
        }
        let containers: Vec<_> = tracking::live::<GameplayTagContainer>()
            .into_iter()
            .map(|c| {
                let tags = c.bind().get_tags();
                (c, tags)
            })
            .collect();
        let mut registry = Self::singleton();
        {
            let (table, ids, names) = load_table();
            let codec = load_codec(&table, &ids);
            let mut r = registry.bind_mut();
            (r.table, r.ids, r.names, r.codec) = (table, ids, names, codec);
        }
        for (mut c, tags) in containers {
            c.bind_mut().set_tags(tags);
        }
        for mut q in tracking::live::<GameplayTagQuery>() {
            let text = q.bind().get_expression();
            q.bind_mut().set_expression(text);
        }
        registry.emit_signal("reloaded", &[]);
    }

    /// Paths of the tag source files (Project Settings > `gameplay_tags/sources`).
    #[func]
    fn get_sources(&self) -> PackedStringArray {
        ProjectSettings::singleton()
            .get_setting(SOURCES_SETTING)
            .try_to()
            .unwrap_or_default()
    }

    /// Version of the gameplay_tags extension.
    #[func]
    fn get_version(&self) -> GString {
        env!("CARGO_PKG_VERSION").into()
    }

    /// `tag` is declared in the tag sources.
    #[func]
    fn is_valid(&self, tag: StringName) -> bool {
        self.ids.contains_key(&tag)
    }

    /// Id of `tag`, or -1 (with an error) if it isn't declared.
    #[func]
    fn id(&self, tag: StringName) -> i64 {
        self.lookup(&tag).map_or(-1, i64::from)
    }

    /// Name of the tag `id`, or empty (with an error) if out of range.
    #[func]
    fn name(&self, id: i64) -> StringName {
        self.checked_id(id)
            .map(|id| self.names[usize::from(id)].clone())
            .unwrap_or_default()
    }

    /// `tag` is `parent` or under it (`A.B` matches `A`, not the reverse).
    #[func]
    fn matches(&self, tag: StringName, parent: StringName) -> bool {
        match (self.lookup(&tag), self.lookup(&parent)) {
            (Some(tag), Some(parent)) => self.table.matches(tag, parent),
            _ => false,
        }
    }

    /// `matches()` with ids.
    #[func]
    fn matches_id(&self, tag: i64, parent: i64) -> bool {
        match (self.checked_id(tag), self.checked_id(parent)) {
            (Some(tag), Some(parent)) => self.table.matches(tag, parent),
            _ => false,
        }
    }

    /// Parent of `tag`, empty for a top-level tag.
    #[func]
    fn get_parent(&self, tag: StringName) -> StringName {
        self.lookup(&tag)
            .and_then(|id| self.table.parent(id))
            .map(|id| self.names[usize::from(id)].clone())
            .unwrap_or_default()
    }

    /// Direct children of `tag`.
    #[func]
    fn get_children(&self, tag: StringName) -> Array<StringName> {
        self.lookup(&tag)
            .map(|id| {
                self.table
                    .children(id)
                    .map(|c| self.names[usize::from(c)].clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Top-level tags.
    #[func]
    fn get_roots(&self) -> Array<StringName> {
        self.table
            .roots()
            .map(|id| self.names[usize::from(id)].clone())
            .collect()
    }

    /// Dev comment written after the tag in its source file.
    #[func]
    fn get_comment(&self, tag: StringName) -> GString {
        self.lookup(&tag)
            .map(|id| GString::from(self.table.comment(id)))
            .unwrap_or_default()
    }

    /// Number of tags, implied parents included.
    #[func]
    fn get_tag_count(&self) -> i64 {
        self.table.len() as i64
    }

    /// Hash of the whole table. Peers must agree on it: compare it when a client connects.
    #[func]
    fn get_table_hash(&self) -> i64 {
        self.table.hash() as i64
    }

    /// Tags of `object` through its `get_owned_gameplay_tags() -> GameplayTagContainer` method,
    /// or null if it doesn't have one.
    #[func]
    fn get_owned(&self, mut object: Gd<Object>) -> Option<Gd<GameplayTagContainer>> {
        if !object.has_method(OWNED_TAGS_METHOD) {
            return None;
        }
        object.call(OWNED_TAGS_METHOD, &[]).try_to().ok()
    }
}

// Crate-internal API.
impl GameplayTags {
    pub fn table(&self) -> &TagTable {
        &self.table
    }

    pub fn codec(&self) -> &NetCodec {
        &self.codec
    }

    /// Id of `tag`, reporting unknown tags: using an undeclared tag is a bug, not a miss.
    pub fn lookup(&self, tag: &StringName) -> Option<TagId> {
        let id = self.ids.get(tag).copied();
        if id.is_none() {
            godot_error!("unknown gameplay tag '{tag}' (declare it in a {SOURCES_SETTING} file)");
        }
        id
    }

    pub fn checked_id(&self, id: i64) -> Option<TagId> {
        let checked = TagId::try_from(id)
            .ok()
            .filter(|&id| usize::from(id) < self.table.len());
        if checked.is_none() {
            godot_error!(
                "gameplay tag id {id} out of range (0..{})",
                self.table.len()
            );
        }
        checked
    }

    pub fn tag_name(&self, id: TagId) -> &StringName {
        &self.names[usize::from(id)]
    }
}

/// Net codec, with the `gameplay_tags/commonly_replicated` tags on the shortest net indices.
fn load_codec(table: &TagTable, ids: &HashMap<StringName, TagId>) -> NetCodec {
    let mut settings = ProjectSettings::singleton();
    if !settings.has_setting(COMMON_SETTING) {
        settings.set_setting(COMMON_SETTING, &PackedStringArray::new().to_variant());
    }
    settings.set_initial_value(COMMON_SETTING, &PackedStringArray::new().to_variant());
    let common: PackedStringArray = settings
        .get_setting(COMMON_SETTING)
        .try_to()
        .unwrap_or_default();
    let mut common_ids = Vec::new();
    for tag in common.as_slice() {
        match ids.get(&StringName::from(tag)) {
            Some(&id) => common_ids.push(id),
            None => godot_warn!("gameplay tags: {COMMON_SETTING}: unknown tag '{tag}'"),
        }
    }
    NetCodec::new(table, &common_ids)
}

fn load_table() -> (TagTable, HashMap<StringName, TagId>, Vec<StringName>) {
    let mut settings = ProjectSettings::singleton();
    if !settings.has_setting(SOURCES_SETTING) {
        settings.set_setting(
            SOURCES_SETTING,
            &PackedStringArray::from([GString::from(DEFAULT_SOURCE)]).to_variant(),
        );
    }
    settings.set_initial_value(
        SOURCES_SETTING,
        &PackedStringArray::from([GString::from(DEFAULT_SOURCE)]).to_variant(),
    );
    settings.set_as_basic(SOURCES_SETTING, true);
    let mut info = VarDictionary::new();
    info.set("name", SOURCES_SETTING);
    info.set("type", VariantType::PACKED_STRING_ARRAY);
    info.set("hint", PropertyHint::TYPE_STRING);
    info.set("hint_string", "4/13:*.txt"); // String elements with PROPERTY_HINT_FILE
    settings.add_property_info(&info);

    let sources: PackedStringArray = settings
        .get_setting(SOURCES_SETTING)
        .try_to()
        .unwrap_or_default();
    let mut texts = Vec::new();
    for path in sources.as_slice() {
        if !FileAccess::file_exists(path) {
            // The default file is optional: a project without tags is valid.
            if *path != DEFAULT_SOURCE {
                godot_warn!("gameplay tags: source '{path}' not found");
            }
            continue;
        }
        texts.push((
            path.to_string(),
            FileAccess::get_file_as_string(path).to_string(),
        ));
    }

    let mut entries = Vec::new();
    for (path, text) in &texts {
        let (parsed, errors) = parse_source(text);
        for e in errors {
            godot_warn!("gameplay tags: {path}:{}: {}", e.line, e.error);
        }
        entries.extend(parsed);
    }
    let (table, errors) = TagTable::build(entries);
    for e in errors {
        godot_warn!("gameplay tags: {e}");
    }

    let names: Vec<StringName> = (0..table.len())
        .map(|i| StringName::from(table.name(i as TagId)))
        .collect();
    let ids = names
        .iter()
        .enumerate()
        .map(|(i, n)| (n.clone(), i as TagId))
        .collect();
    (table, ids, names)
}
