extends GdUnitTestSuite
## ReplicationApi over ENet and QuicPeer: one server and two clients in one process, one branch each.

const PORT := 24631
const TIMEOUT_MS := 5000
const TRANSPORTS := [["enet"], ["quic"]]

var _roots: Array[Node] = []
var _peers: Array[MultiplayerPeer] = []
var _pin := ""


func after_test() -> void:
	for peer in _peers:
		if peer.get_connection_status() != MultiplayerPeer.CONNECTION_DISCONNECTED:
			peer.close()  # ENet errors on a second close.
	for root in _roots:
		var path := root.get_path()
		root.free()
		get_tree().set_multiplayer(null, path)
	_roots.clear()
	_peers.clear()


func _branch(branch_name: String, peer: MultiplayerPeer) -> Node:
	var root := Node.new()
	root.name = branch_name
	add_child(root)
	_roots.append(root)
	_peers.append(peer)
	var api := ReplicationApi.new()
	get_tree().set_multiplayer(api, root.get_path())
	api.multiplayer_peer = peer
	var probe := ReplicationRpcProbe.new()
	probe.name = "Probe"
	root.add_child(probe)
	return root


func _server(transport: String) -> Node:
	var peer: MultiplayerPeer
	if transport == "enet":
		var enet := ENetMultiplayerPeer.new()
		assert_int(enet.create_server(PORT, 4)).is_equal(OK)
		peer = enet
	else:
		var quic := QuicPeer.new()
		assert_int(quic.create_server(PORT, "127.0.0.1")).is_equal(OK)
		_pin = quic.get_certificate_sha256()
		peer = quic
	return _branch("Server", peer)


func _client(transport: String, branch_name: String) -> Node:
	var peer: MultiplayerPeer
	if transport == "enet":
		var enet := ENetMultiplayerPeer.new()
		assert_int(enet.create_client("127.0.0.1", PORT)).is_equal(OK)
		peer = enet
	else:
		var quic := QuicPeer.new()
		quic.pinned_certificate_sha256 = _pin
		assert_int(quic.create_client("127.0.0.1", PORT)).is_equal(OK)
		peer = quic
	var root := _branch(branch_name, peer)
	assert_bool(await _until(func() -> bool: return root.multiplayer.get_peers().has(1))).is_true()
	return root


func _until(condition: Callable) -> bool:
	var start := Time.get_ticks_msec()
	while not condition.call():
		if Time.get_ticks_msec() - start > TIMEOUT_MS:
			return false
		await get_tree().process_frame
	return true


func _probe(root: Node) -> ReplicationRpcProbe:
	return root.get_node("Probe")


func test_rpc_round_trip(transport: String, test_parameters := TRANSPORTS) -> void:
	var server := _server(transport)
	var joined: Array[int] = []
	server.multiplayer.peer_connected.connect(func(id: int) -> void: joined.append(id))
	var client := await _client(transport, "Client")
	var client_id := client.multiplayer.get_unique_id()
	assert_bool(await _until(func() -> bool: return joined == [client_id])).is_true()
	assert_bool(client.multiplayer.is_server()).is_false()

	_probe(client).ping.rpc_id(1, "hello")
	assert_bool(await _until(func() -> bool: return not _probe(client).received("pong").is_empty())).is_true()
	assert_array(_probe(server).calls).is_equal([["ping", "hello", client_id]])
	assert_array(_probe(client).calls).is_equal([["pong", "hello back", 1]])

	_probe(client).whisper.rpc_id(1, "psst")
	assert_bool(await _until(func() -> bool: return not _probe(server).received("whisper").is_empty())).is_true()
	assert_array(_probe(server).received("whisper")).is_equal([["whisper", "psst", client_id]])


func test_authority_rpcs_from_clients_are_dropped(transport: String, test_parameters := TRANSPORTS) -> void:
	var server := _server(transport)
	var client := await _client(transport, "Client")
	_probe(client).server_only.rpc_id(1, "forged")
	_probe(client).ping.rpc_id(1, "after")  # Same reliable channel: arrives after the forged call.
	assert_bool(await _until(func() -> bool: return not _probe(client).received("pong").is_empty())).is_true()
	assert_array(_probe(server).received("server_only")).is_empty()
	# Not an RPC at all: refused at the sender.
	assert_int(_probe(client).rpc_id(1, "_record", "x", 1)).is_equal(ERR_UNCONFIGURED)


func test_call_local_and_relay_between_clients(transport: String, test_parameters := TRANSPORTS) -> void:
	var server := _server(transport)
	var a := await _client(transport, "ClientA")
	var b := await _client(transport, "ClientB")
	var a_id := a.multiplayer.get_unique_id()
	var b_id := b.multiplayer.get_unique_id()
	# The server announces clients to each other.
	assert_bool(await _until(func() -> bool: return a.multiplayer.get_peers().has(b_id) and b.multiplayer.get_peers().has(a_id))).is_true()

	_probe(a).shout.rpc("everyone")
	for root: Node in [server, b]:
		assert_bool(await _until(func() -> bool: return not _probe(root).received("shout").is_empty())).is_true()
	assert_array(_probe(a).received("shout")).is_equal([["shout", "everyone", a_id]])
	assert_array(_probe(server).received("shout")).is_equal([["shout", "everyone", a_id]])
	assert_array(_probe(b).received("shout")).is_equal([["shout", "everyone", a_id]])

	_probe(a).ping.rpc_id(b_id, "direct")
	assert_bool(await _until(func() -> bool: return not _probe(b).received("ping").is_empty())).is_true()
	assert_array(_probe(b).received("ping")).is_equal([["ping", "direct", a_id]])
	assert_array(_probe(server).received("ping")).is_empty()

	var left: Array[int] = []
	b.multiplayer.peer_disconnected.connect(func(id: int) -> void: left.append(id))
	a.multiplayer.multiplayer_peer.close()
	assert_bool(await _until(func() -> bool: return left == [a_id])).is_true()


func test_time_sync(transport: String, test_parameters := TRANSPORTS) -> void:
	var server := _server(transport)
	var client := await _client(transport, "Client")
	var api: ReplicationApi = client.multiplayer
	assert_bool(await _until(func() -> bool: return api.is_time_synced())).is_true()
	var server_api: ReplicationApi = server.multiplayer
	# Same process, same clock: the clients' view of server time matches, within frame-level error.
	assert_float(absf(api.get_server_time() - server_api.get_server_time())).is_less(0.05)
	assert_float(api.get_rtt()).is_between(0.0, 100.0)
	assert_float(api.get_jitter()).is_greater_equal(0.0)
	assert_int(absi(api.get_server_tick() - server_api.get_server_tick())).is_less_equal(3)
	var client_id := client.multiplayer.get_unique_id()
	assert_bool(await _until(func() -> bool: return server_api.get_rtt(client_id) >= 0.0)).is_true()
	assert_float(api.get_rtt(12345)).is_equal(-1.0)
	assert_bool(server_api.is_time_synced()).is_true()


func test_single_player_without_peer() -> void:
	var root := Node.new()
	root.name = "Solo"
	add_child(root)
	_roots.append(root)
	var api := ReplicationApi.new()
	get_tree().set_multiplayer(api, root.get_path())
	var probe := ReplicationRpcProbe.new()
	probe.name = "Probe"
	root.add_child(probe)
	assert_bool(root.multiplayer.is_server()).is_true()
	assert_int(probe.rpc("shout", "alone")).is_equal(OK)
	assert_array(probe.calls).is_equal([["shout", "alone", 1]])
	assert_int(probe.rpc_id(1, "ping", "self")).is_equal(ERR_INVALID_PARAMETER)


func test_hostile_packets_are_dropped(transport: String, test_parameters := TRANSPORTS) -> void:
	var server := _server(transport)
	var client := await _client(transport, "Client")
	var peer := client.multiplayer.multiplayer_peer
	peer.set_target_peer(1)
	peer.transfer_mode = MultiplayerPeer.TRANSFER_MODE_RELIABLE
	peer.transfer_channel = 0
	# An RPC whose path leaves the server's branch, to the client's probe in this same process.
	# Method 3 is "shout" (any_peer) in the sorted RPC names.
	var path := "../Client/Probe".to_utf8_buffer()
	peer.put_packet(PackedByteArray([0, path.size(), 0]) + path + PackedByteArray([3, 0]) + var_to_bytes(["escaped"]))
	peer.put_packet(PackedByteArray([9, 9, 9]))  # unknown kind
	peer.put_packet(PackedByteArray([1, 0]))  # truncated relay
	_probe(client).ping.rpc_id(1, "after")
	assert_bool(await _until(func() -> bool: return not _probe(client).received("pong").is_empty())).is_true()
	assert_array(_probe(client).received("shout")).is_empty()
	assert_array(_probe(server).calls).is_equal([["ping", "after", client.multiplayer.get_unique_id()]])
