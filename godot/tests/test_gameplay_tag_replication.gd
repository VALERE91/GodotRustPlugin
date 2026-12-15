extends GdUnitTestSuite
## Two peers in one process (one SceneMultiplayer per branch) replicating a GameplayTagComponent
## through MultiplayerSynchronizer over ENet on localhost.

const PORT := 24601
const TIMEOUT_MS := 5000

var _roots: Array[Node] = []
var _peers: Array[ENetMultiplayerPeer] = []


func after_test() -> void:
	# Nodes leave the tree before their multiplayer is cleared, or the replication interface complains.
	for peer in _peers:
		peer.close()
	for root in _roots:
		var path := root.get_path()
		root.free()
		get_tree().set_multiplayer(null, path)
	_roots.clear()
	_peers.clear()


func _peer(peer_name: String, peer: ENetMultiplayerPeer) -> GameplayTagComponent:
	var root := Node.new()
	root.name = peer_name
	add_child(root)
	_roots.append(root)
	_peers.append(peer)
	var api := SceneMultiplayer.new()
	get_tree().set_multiplayer(api, root.get_path())
	api.multiplayer_peer = peer

	var tags := GameplayTagComponent.new()
	tags.name = "Tags"
	root.add_child(tags)
	var config := SceneReplicationConfig.new()
	var property := NodePath("Tags:net_state")
	config.add_property(property)
	config.property_set_replication_mode(property, SceneReplicationConfig.REPLICATION_MODE_ON_CHANGE)
	var sync := MultiplayerSynchronizer.new()
	sync.name = "Sync"
	sync.replication_config = config
	root.add_child(sync)
	return tags


func _until(condition: Callable) -> bool:
	var start := Time.get_ticks_msec()
	while not condition.call():
		if Time.get_ticks_msec() - start > TIMEOUT_MS:
			return false
		await get_tree().process_frame
	return true


func test_replicates_tags_and_fires_client_events() -> void:
	var server_peer := ENetMultiplayerPeer.new()
	assert_int(server_peer.create_server(PORT)).is_equal(OK)
	var client_peer := ENetMultiplayerPeer.new()
	assert_int(client_peer.create_client("127.0.0.1", PORT)).is_equal(OK)
	var server := _peer("Server", server_peer)
	var client := _peer("Client", client_peer)
	var events: Array[String] = []
	client.tag_added.connect(func(tag: StringName) -> void: events.append("+" + tag))
	client.tag_removed.connect(func(tag: StringName) -> void: events.append("-" + tag))
	assert_bool(await _until(func() -> bool: return server_peer.get_connection_status() == MultiplayerPeer.CONNECTION_CONNECTED and client_peer.get_connection_status() == MultiplayerPeer.CONNECTION_CONNECTED)).is_true()

	server.add_tag(&"Status.Debuff.Stun")
	assert_bool(await _until(func() -> bool: return client.has_tag(&"Status.Debuff.Stun"))).is_true()
	server.remove_tag(&"Status.Debuff.Stun")
	assert_bool(await _until(func() -> bool: return not client.has_tag(&"Status"))).is_true()
	assert_array(events).is_equal([
		"+Status.Debuff.Stun", "+Status.Debuff", "+Status",
		"-Status.Debuff.Stun", "-Status.Debuff", "-Status",
	])
