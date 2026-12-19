# godot_rust_plugins

Rust GDExtensions for Godot 4.7+ ([godot-rust](https://github.com/godot-rust/gdext)), one addon each.

| Plugin | What it is |
|---|---|
| [`gameplay_tags`](addons/gameplay_tags) | Unreal-style hierarchical gameplay tags: registry, containers, queries, counted tags with events, compact net replication |
| [`quic_peer`](addons/quic_peer) | `QuicPeer`: a `MultiplayerPeer` over QUIC (quinn) tuned for games, a drop-in for `ENetMultiplayerPeer` |
| [`replication`](addons/replication) | `ReplicationApi`: a `MultiplayerAPI` over any `MultiplayerPeer`, with checked RPCs, server relay and clock sync |

## Layout

```
crates/<plugin>_core/   engine-agnostic logic, plain `cargo test` (quic_peer's is quic_transport_core)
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

## quic_peer

A `MultiplayerPeer` over QUIC, so `SceneMultiplayer`, `@rpc`, `MultiplayerSpawner` and
`MultiplayerSynchronizer` run over it unchanged:

```gdscript
# Server
var peer := QuicPeer.new()
peer.create_server(7777)                      # self-signed certificate, see below
print(peer.get_certificate_sha256())          # give this to clients
multiplayer.multiplayer_peer = peer

# Client
var peer := QuicPeer.new()
peer.pinned_certificate_sha256 = "<server's sha256>"
peer.create_client("my.server.example", 7777)
multiplayer.multiplayer_peer = peer
```

Transfer modes map to QUIC as measured in *QUIC vs GNS: CPU and memory in an engine*:

| Godot | QUIC |
|---|---|
| `TRANSFER_MODE_UNRELIABLE` | datagram (if larger than the path allows, sent on the channel's stream) |
| `TRANSFER_MODE_UNRELIABLE_ORDERED` | datagram with a per-channel sequence; older ones are dropped |
| `TRANSFER_MODE_RELIABLE` | one stream per channel (0 to 254): a lost packet delays only its own channel |

- BBR congestion control, 15 ms initial RTT, immediate ACKs, bounded per-connection memory
  (about 54 KiB per connection server-side). Network I/O runs on one background thread.
- Sending never blocks: past `max_reliable_backlog` bytes queued for a peer, a reliable send
  fails with `ERR_OUT_OF_MEMORY` instead of queueing more.
- TLS 1.3 always. Server: PEM `cert_path`/`key_path`, or a self-signed certificate for
  `self_signed_names`. Client: system CAs by default, `trusted_ca_path`, or
  `pinned_certificate_sha256` (fits self-signed servers). `insecure_skip_verify` is for
  development only.
- `get_peer_rtt(id)` and `get_peer_stats(id)` expose quinn's RTT, congestion window and losses.
- Server-client topology, like ENet: client-to-client traffic is relayed by `SceneMultiplayer`.
  `create_server("*")` binds IPv4.
- No Web export yet (browsers would need WebTransport).

## replication

`ReplicationApi` replaces `SceneMultiplayer` as the `MultiplayerAPI`, over any `MultiplayerPeer`
(ENet, `QuicPeer`, WebSocket...). Phase 2 of the addon: RPCs and time sync. Spawning and property
replication come next.

```gdscript
var api := ReplicationApi.new()
get_tree().set_multiplayer(api)               # or set_multiplayer(api, branch_path)
api.multiplayer_peer = peer
await api.time_synced                         # clients only
print(api.get_server_time(), " ", api.get_server_tick(), " rtt ", api.get_rtt(), " ms")
```

- RPCs are declared and called as usual (`@rpc`, `Node.rpc_config`, `rpc()`, `rpc_id()`). The
  receiver enforces the declared mode: an `"authority"` RPC from another peer is dropped, as is
  any RPC to a node outside the API's branch.
- Clients only talk to the server. It relays client-to-client RPCs (setting the real sender) and
  announces clients to each other, so `peer_connected` fires for every peer.
- Time sync: ping bursts at connection, then 1 Hz. The offset follows the lowest-RTT sample of
  the last 16 (least queueing), RTT and jitter are smoothed as TCP's SRTT/RTTVAR. API:
  `get_server_time()`, `get_server_tick()` (`tick_rate`, default 60), `get_rtt(peer)`,
  `get_jitter(peer)`, `get_clock_offset()`, `is_time_synced()`, signal `time_synced`. Samples are
  taken when packets are polled: they include up to a frame of delay on each side.
- Not compatible with `MultiplayerSpawner` / `MultiplayerSynchronizer` (they need `SceneMultiplayer`).
- Wire: one byte of kind, the node path relative to the API root, a method index in the node's
  sorted RPC names, then `var_to_bytes` of the arguments (objects are never decoded).
