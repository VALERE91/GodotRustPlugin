# godot_rust_plugins

Rust GDExtensions for Godot 4.7+ ([godot-rust](https://github.com/godot-rust/gdext)), one addon each.

| Plugin | What it is |
|---|---|
| [`gameplay_tags`](addons/gameplay_tags) | Unreal-style hierarchical gameplay tags: registry, containers, queries, counted tags with events (net replication to come) |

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

Any object exposing `get_owned_gameplay_tags() -> GameplayTagContainer` works with `GameplayTags.get_owned(obj)`.
