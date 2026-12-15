extends SceneTree
## Extension calls vs a plain GDScript baseline (Dictionary of tags, parents expanded).
## Run with tools/bench_godot.sh, which provides the 1110-tag table (A0..9.B0..9.C0..9).

const N := 1_000_000

var _empty_ns := 0.0


func _init() -> void:
	var leaves: Array[StringName] = [&"A0.B1.C2", &"A1.B2.C3", &"A2.B3.C4", &"A3.B4.C5",
			&"A4.B5.C6", &"A5.B6.C7", &"A6.B7.C8", &"A7.B8.C9"]
	var container := GameplayTagContainer.new()
	var component := GameplayTagComponent.new()
	var dict: Dictionary[StringName, int] = {}
	for leaf in leaves:
		container.add(leaf)
		component.add_tag(leaf)
		_gd_add(dict, leaf, 1)
	var query := GameplayTagQuery.from_expression("ALL(A0.B1, A3) AND NOT ANY(A9.B9.C9, A8)")
	var hit := &"A3.B4"
	var hit_id := GameplayTags.id(hit)
	var leaf := &"A3.B4.C5"
	print("tags: %d, %d iterations, ns per call (empty loop subtracted)" % [GameplayTags.get_tag_count(), N])

	_empty_ns = _time(func() -> void:
		for i in N:
			pass)
	print("%-34s %8.1f" % ["empty loop (raw)", _empty_ns])
	_report("GDScript dict.has", _time(func() -> void:
		for i in N:
			dict.has(hit)))
	_report("container.has_tag(StringName)", _time(func() -> void:
		for i in N:
			container.has_tag(hit)))
	_report("container.has_tag_id(int)", _time(func() -> void:
		for i in N:
			container.has_tag_id(hit_id)))
	_report("component.has_tag(StringName)", _time(func() -> void:
		for i in N:
			component.has_tag(hit)))
	_report("GDScript query (4x dict.has)", _time(func() -> void:
		for i in N:
			var _r := dict.has(&"A0.B1") and dict.has(&"A3") and not (dict.has(&"A9.B9.C9") or dict.has(&"A8"))))
	_report("query.matches(container)", _time(func() -> void:
		for i in N:
			query.matches(container)))
	_report("component.matches_query(query)", _time(func() -> void:
		for i in N:
			component.matches_query(query)))
	_report("GDScript count add+remove", _time(func() -> void:
		for i in N:
			_gd_add(dict, leaf, 1)
			_gd_add(dict, leaf, -1)))
	_report("component add_tag+remove_tag", _time(func() -> void:
		for i in N:
			component.add_tag(leaf)
			component.remove_tag(leaf)))
	_report("container.net_state (cached)", _time(func() -> void:
		for i in N:
			var _s := container.net_state))
	component.free()
	quit()


## Count of `tag` and its parents, as a GDScript count container would keep them.
func _gd_add(dict: Dictionary[StringName, int], tag: StringName, delta: int) -> void:
	var name := String(tag)
	while true:
		var key := StringName(name)
		var count: int = dict.get(key, 0) + delta
		if count == 0:
			dict.erase(key)
		else:
			dict[key] = count
		var dot := name.rfind(".")
		if dot < 0:
			return
		name = name.left(dot)


func _time(body: Callable) -> float:
	var start := Time.get_ticks_usec()
	body.call()
	return (Time.get_ticks_usec() - start) * 1000.0 / N


func _report(label: String, ns: float) -> void:
	print("%-34s %8.1f" % [label, ns - _empty_ns])
