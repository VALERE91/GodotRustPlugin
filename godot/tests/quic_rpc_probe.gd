class_name QuicRpcProbe
extends Node
## RPC target for test_quic_peer.gd: the client pings, the server answers the sender.

var pings: Array[String] = []
var pongs: Array[String] = []
var pong_sender := 0


@rpc("any_peer", "reliable")
func ping(message: String) -> void:
	pings.append(message)
	pong.rpc_id(multiplayer.get_remote_sender_id(), message + " back")


@rpc("authority", "unreliable")
func pong(message: String) -> void:
	pongs.append(message)
	pong_sender = multiplayer.get_remote_sender_id()
