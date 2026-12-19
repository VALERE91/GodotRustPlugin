class_name ReplicationRpcProbe
extends Node
## RPC target for test_replication_api.gd. Every call is recorded as [method, argument, sender].

var calls: Array = []


func _record(method: String, value: Variant) -> void:
	calls.append([method, value, multiplayer.get_remote_sender_id()])


func received(method: String) -> Array:
	return calls.filter(func(c: Array) -> bool: return c[0] == method)


@rpc("any_peer", "reliable")
func ping(message: String) -> void:
	_record("ping", message)
	pong.rpc_id(multiplayer.get_remote_sender_id(), message + " back")


@rpc("authority", "reliable")
func pong(message: String) -> void:
	_record("pong", message)


@rpc("authority", "reliable")
func server_only(message: String) -> void:
	_record("server_only", message)


@rpc("any_peer", "call_local", "reliable")
func shout(message: String) -> void:
	_record("shout", message)


@rpc("any_peer", "call_remote", "unreliable_ordered", 3)
func whisper(message: String) -> void:
	_record("whisper", message)
