extends GdUnitTestSuite
## QuicPeer under Godot's stock SceneMultiplayer: two peers in one process (one SceneMultiplayer per
## branch) over QUIC on localhost, with RPCs and a MultiplayerSynchronizer.

const PORT := 24611
const TIMEOUT_MS := 5000

var _roots: Array[Node] = []
var _peers: Array[QuicPeer] = []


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


func _branch(branch_name: String, peer: QuicPeer) -> Node:
	var root := Node.new()
	root.name = branch_name
	add_child(root)
	_roots.append(root)
	_peers.append(peer)
	var api := SceneMultiplayer.new()
	get_tree().set_multiplayer(api, root.get_path())
	api.multiplayer_peer = peer

	var probe := QuicRpcProbe.new()
	probe.name = "Probe"
	root.add_child(probe)
	var thing := Node2D.new()
	thing.name = "Thing"
	root.add_child(thing)
	var config := SceneReplicationConfig.new()
	var always := NodePath("Thing:position")
	config.add_property(always)
	config.property_set_replication_mode(always, SceneReplicationConfig.REPLICATION_MODE_ALWAYS)
	var on_change := NodePath("Thing:rotation")
	config.add_property(on_change)
	config.property_set_replication_mode(on_change, SceneReplicationConfig.REPLICATION_MODE_ON_CHANGE)
	var sync := MultiplayerSynchronizer.new()
	sync.name = "Sync"
	sync.replication_config = config
	root.add_child(sync)
	return root


func _server() -> QuicPeer:
	var peer := QuicPeer.new()
	assert_int(peer.create_server(PORT, "127.0.0.1")).is_equal(OK)
	return peer


func _client(pin: String) -> QuicPeer:
	var peer := QuicPeer.new()
	peer.pinned_certificate_sha256 = pin
	assert_int(peer.create_client("127.0.0.1", PORT)).is_equal(OK)
	return peer


func _until(condition: Callable) -> bool:
	var start := Time.get_ticks_msec()
	while not condition.call():
		if Time.get_ticks_msec() - start > TIMEOUT_MS:
			return false
		await get_tree().process_frame
	return true


func test_rpc_round_trip_and_synchronizer() -> void:
	var server_peer := _server()
	var client_peer := _client(server_peer.get_certificate_sha256())
	var server := _branch("Server", server_peer)
	var client := _branch("Client", client_peer)
	var connected: Array[int] = []
	server.multiplayer.peer_connected.connect(func(id: int) -> void: connected.append(id))
	var to_server: Array[bool] = []
	client.multiplayer.connected_to_server.connect(func() -> void: to_server.append(true))
	assert_bool(await _until(func() -> bool: return not to_server.is_empty() and not connected.is_empty())).is_true()
	var client_id := client_peer.get_unique_id()
	assert_int(client_id).is_greater(1)
	assert_array(connected).is_equal([client_id])
	assert_bool(client.multiplayer.is_server()).is_false()

	var client_probe: QuicRpcProbe = client.get_node("Probe")
	var server_probe: QuicRpcProbe = server.get_node("Probe")
	client_probe.ping.rpc_id(1, "hello")
	assert_bool(await _until(func() -> bool: return not client_probe.pongs.is_empty())).is_true()
	assert_array(server_probe.pings).is_equal(["hello"])
	assert_array(client_probe.pongs).is_equal(["hello back"])
	assert_int(client_probe.pong_sender).is_equal(1)

	var server_thing: Node2D = server.get_node("Thing")
	var client_thing: Node2D = client.get_node("Thing")
	server_thing.position = Vector2(3, 4)
	server_thing.rotation = 1.5
	assert_bool(await _until(func() -> bool: return client_thing.position == Vector2(3, 4) and is_equal_approx(client_thing.rotation, 1.5))).is_true()

	assert_float(server_peer.get_peer_rtt(client_id)).is_greater(0.0)
	assert_dict(server_peer.get_peer_stats(client_id)).contains_keys(["rtt_ms", "lost_packets", "reliable_backlog"])
	assert_float(server_peer.get_peer_rtt(12345)).is_equal(-1.0)


func test_server_disconnect_is_seen_by_client() -> void:
	var server_peer := _server()
	var client_peer := _client(server_peer.get_certificate_sha256())
	var server := _branch("Server", server_peer)
	var client := _branch("Client", client_peer)
	var gone: Array[bool] = []
	client.multiplayer.server_disconnected.connect(func() -> void: gone.append(true))
	assert_bool(await _until(func() -> bool: return server.multiplayer.get_peers().size() == 1)).is_true()
	server_peer.disconnect_peer(client_peer.get_unique_id())
	assert_bool(await _until(func() -> bool: return not gone.is_empty())).is_true()
	assert_int(client_peer.get_connection_status()).is_equal(MultiplayerPeer.CONNECTION_DISCONNECTED)


func test_wrong_pin_fails_to_connect() -> void:
	var server_peer := _server()
	var client_peer := _client("00".repeat(32))
	_branch("Server", server_peer)
	var client := _branch("Client", client_peer)
	var failed: Array[bool] = []
	client.multiplayer.connection_failed.connect(func() -> void: failed.append(true))
	assert_bool(await _until(func() -> bool: return not failed.is_empty())).is_true()


func test_bad_arguments_are_errors() -> void:
	var peer := QuicPeer.new()
	assert_int(peer.create_server(-1)).is_equal(ERR_INVALID_PARAMETER)
	assert_int(peer.create_server(PORT, "not an ip")).is_equal(ERR_INVALID_PARAMETER)
	peer.pinned_certificate_sha256 = "zz"
	assert_int(peer.create_client("127.0.0.1", PORT)).is_equal(ERR_INVALID_PARAMETER)
	assert_int(peer.get_connection_status()).is_equal(MultiplayerPeer.CONNECTION_DISCONNECTED)
	assert_str(peer.get_certificate_sha256()).is_empty()
