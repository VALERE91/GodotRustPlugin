# godot_rust_plugins

Rust GDExtensions for Godot 4.7+ ([godot-rust](https://github.com/godot-rust/gdext)), one addon each.

| Plugin | What it is |
|---|---|
| [`gameplay_tags`](addons/gameplay_tags) | Unreal-style hierarchical gameplay tags: registry, containers, queries, counted tags with events, compact net replication |

## Layout

```
crates/<plugin>_core/   engine-agnostic logic, plain `cargo test`
crates/<plugin>/        GDExtension bindings (cdylib)
addons/<plugin>/        what ships: .gdextension, editor scripts, bin/ (built)
godot/                  test project: gdUnit4 suites, addons symlinked
thirdparty/             git submodules (gdUnit4 v6.2.3, linked into godot/addons/)
tools/build.sh          builds a plugin's binaries into addons/<plugin>/bin/
```

## Build

```bash
git submodule update --init               # thirdparty/gdUnit4 (test project only)
tools/build.sh gameplay_tags macos     # or linux / windows; debug + release
cargo test --workspace
godot --headless --path godot -s res://addons/gdUnit4/bin/GdUnitCmdTool.gd -a res://tests --ignoreHeadlessMode
```

Releases: pushing tag `<plugin>-vX.Y.Z` publishes `<plugin>-vX.Y.Z.zip` (holding `addons/<plugin>/`).

## gameplay_tags

Declare tags in `res://gameplay_tags.txt` (more files in Project Settings > `gameplay_tags/sources`):

```
Status.Debuff.Stun    # text after # is the tag's comment
Element.Fire
```

```gdscript
@export var tags: GameplayTagContainer

func _ready() -> void:
	tags.add(&"Status.Debuff.Stun")
	tags.has_tag(&"Status.Debuff")          # true: hierarchical
	tags.has_tag_exact(&"Status.Debuff")    # false
	var stun := GameplayTags.id(&"Status.Debuff.Stun")  # int ids for hot paths: has_tag_id(stun)
```

Queries (Unreal's FGameplayTagQuery) are resources compiled once from an expression:
`ANY`/`ALL`/`NONE` (hierarchical) and `_EXACT` forms, combined with `NOT` > `AND` > `OR` and parentheses.

```gdscript
@export var can_act: GameplayTagQuery  # e.g. "NONE(Status.Debuff.Stun) AND ANY(State.Alive)"

if tags.matches_query(can_act): ...    # an empty or invalid query matches nothing
```

Counted tags with events live on a `GameplayTagComponent` node (Unreal's count container): a tag's count
includes the tags under it, and `tag_added`/`tag_removed` fire on 0 <-> n for the tag and each parent.

```gdscript
@onready var tags: GameplayTagComponent = $GameplayTagComponent   # initial_tags set in the inspector

tags.add_tag(&"Status.Debuff.Stun")         # two sources stun: count 2, removed when both end
tags.register_tag_event(&"Status.Debuff", _on_debuffed, GameplayTagComponent.NEW_OR_REMOVED)
func _on_debuffed(tag: StringName, count: int) -> void: ...
```

Replication is transport-agnostic: containers and components expose `net_state` (`PackedByteArray`), a
compact encoding as in Unreal's fast replication (6-bit first segment, so the tags listed in
`gameplay_tags/commonly_replicated` cost 7 bits each). Sync it with a `MultiplayerSynchronizer` (mode
*On Change*) or your own transport. A component applying it fires `tag_added`/`tag_removed` and tag events on
the receiving peer; counts are not replicated (present tags arrive with count 1). Malformed data is rejected.
Peers must share the same tag table: compare `GameplayTags.get_table_hash()` when a client connects.

Any object exposing `get_owned_gameplay_tags() -> GameplayTagContainer` works with `GameplayTags.get_owned(obj)`.

Editor (enable the *Gameplay Tags* plugin): a searchable tag picker in the inspector for
`GameplayTagContainer` and for single tags exported as
`@export_custom(PROPERTY_HINT_NONE, "gameplay_tag") var tag: StringName`; it can add a tag to the first source
file. Edits to the sources (e.g. in the script editor) are picked up the next time the picker opens.
Query parse errors show under the `GameplayTagQuery` expression. Exports include the source `.txt` files
automatically (they are skipped by default).

### Performance

Apple M4 Max, release build, 1110-tags table, containers of 8 tags.
`cargo bench -p gameplay_tags_core` (core, ns):

| has_tag (hierarchical) | has_tag_exact | has_all (4) | query | count +1/-1 | net encode / decode (8 tags) | table build (startup) |
|---|---|---|---|---|---|---|
| 1.6 | 1.3 | 6.4 | 10 | 28 | 98 / 55 | 0.44 ms |

`tools/bench_godot.sh` (from GDScript, ns per call; the GDScript baseline is a `Dictionary` holding every tag
and its parents):

| | extension | plain GDScript |
|---|---|---|
| has_tag | 55 (StringName), 38 (id) | 20 (`dict.has`) |
| query `ALL(A0.B1, A3) AND NOT ANY(A9.B9.C9, A8)` | 80 | 134 (4x `dict.has`) |
| counted add + remove (with parents) | 377 | 1059 |

A single `has_tag` is dominated by the GDScript-to-extension call (~33 ns) and the registry access, so it is
slower than a bare `dict.has`. Anything doing several checks per call (queries, `has_any`/`has_all`, counts,
replication) is faster, and memory stays at a few bytes per tag. In hot GDScript loops, prefer one query over
several `has_tag` calls.
