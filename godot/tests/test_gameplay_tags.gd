extends GdUnitTestSuite
## GameplayTags registry and GameplayTagContainer, against res://gameplay_tags.txt.


func _tags(names: Array[String]) -> GameplayTagContainer:
	return GameplayTagContainer.from_array(PackedStringArray(names))


func test_registry_loads_sources_with_implied_parents() -> void:
	assert_bool(GameplayTags.is_valid(&"Status.Debuff")).is_true() # implied by Status.Debuff.Stun
	assert_bool(GameplayTags.is_valid(&"Nope")).is_false()
	assert_int(GameplayTags.get_tag_count()).is_equal(8)
	assert_array(GameplayTags.get_roots()).is_equal([&"Element", &"Element-Fire", &"Status"])
	assert_array(GameplayTags.get_children(&"Status")).is_equal([&"Status.Buff", &"Status.Debuff"])
	assert_str(GameplayTags.get_parent(&"Status.Debuff.Stun")).is_equal("Status.Debuff")
	assert_str(GameplayTags.get_parent(&"Status")).is_empty()
	assert_str(GameplayTags.get_comment(&"Status.Debuff.Stun")).is_equal("can't act")


func test_ids_round_trip() -> void:
	var id: int = GameplayTags.id(&"Status.Debuff.Slow")
	assert_int(id).is_greater_equal(0)
	assert_str(GameplayTags.name(id)).is_equal("Status.Debuff.Slow")
	assert_bool(GameplayTags.matches_id(id, GameplayTags.id(&"Status"))).is_true()


func test_matches_is_hierarchical_one_way() -> void:
	assert_bool(GameplayTags.matches(&"Status.Debuff.Stun", &"Status")).is_true()
	assert_bool(GameplayTags.matches(&"Status", &"Status.Debuff")).is_false()
	assert_bool(GameplayTags.matches(&"Element-Fire", &"Element")).is_false()


func test_container_queries() -> void:
	var c := _tags(["Status.Debuff.Stun", "Element.Fire"])
	assert_bool(c.has_tag(&"Status")).is_true()
	assert_bool(c.has_tag(&"Status.Debuff.Stun")).is_true()
	assert_bool(c.has_tag(&"Status.Buff")).is_false()
	assert_bool(c.has_tag_exact(&"Status")).is_false()
	assert_bool(c.has_tag_id(GameplayTags.id(&"Element"))).is_true()
	assert_bool(c.has_any(_tags(["Status.Buff", "Element"]))).is_true()
	assert_bool(c.has_all(_tags(["Status.Debuff", "Element"]))).is_true()
	assert_bool(c.has_all(_tags(["Status.Debuff", "Status.Buff"]))).is_false()
	assert_bool(c.has_any_exact(_tags(["Status"]))).is_false()
	assert_bool(c.has_all_exact(_tags(["Element.Fire"]))).is_true()
	# Unreal's rules for an empty argument.
	assert_bool(c.has_any(GameplayTagContainer.new())).is_false()
	assert_bool(c.has_all(GameplayTagContainer.new())).is_true()


func test_container_edit_and_changed_signal() -> void:
	var c := GameplayTagContainer.new()
	var changes: Array[int] = [0]
	c.changed.connect(func() -> void: changes[0] += 1)
	assert_bool(c.add(&"Status.Buff")).is_true()
	assert_bool(c.add(&"Status.Buff")).is_false()
	assert_bool(c.add(&"Element.Fire")).is_true()
	assert_bool(c.remove(&"Status")).is_false() # exact: Status.Buff stays
	assert_int(c.size()).is_equal(2)
	assert_array(c.tags).contains_exactly(PackedStringArray(["Element.Fire", "Status.Buff"])) # id order
	c.append(_tags(["Status.Debuff.Slow", "Status.Buff"]))
	assert_int(c.size()).is_equal(3)
	c.clear()
	assert_bool(c.is_empty()).is_true()
	assert_int(changes[0]).is_equal(4) # add, add, append, clear


func test_filter() -> void:
	var c := _tags(["Status.Debuff.Stun", "Status.Buff", "Element.Fire"])
	assert_array(c.filter(_tags(["Status.Debuff", "Element"])).tags) \
		.contains_exactly_in_any_order(PackedStringArray(["Status.Debuff.Stun", "Element.Fire"]))
	assert_array(c.filter_exact(_tags(["Status.Buff", "Status"])).tags).contains_exactly(PackedStringArray(["Status.Buff"]))


func test_saved_as_names_and_reloaded() -> void:
	var path := "user://test_gameplay_tags_container.tres"
	assert_int(ResourceSaver.save(_tags(["Status.Debuff.Stun", "Element.Fire"]), path)).is_equal(OK)
	assert_str(FileAccess.get_file_as_string(path)).contains("Status.Debuff.Stun")
	var loaded: GameplayTagContainer = ResourceLoader.load(path, "", ResourceLoader.CACHE_MODE_IGNORE)
	assert_array(loaded.tags).contains_exactly_in_any_order(PackedStringArray(["Status.Debuff.Stun", "Element.Fire"]))
	DirAccess.remove_absolute(path)


func test_owned_tags_interface() -> void:
	var owner := Owner.new()
	assert_object(GameplayTags.get_owned(owner)).is_same(owner.tags)
	assert_object(GameplayTags.get_owned(RefCounted.new())).is_null()


class Owner:
	extends RefCounted
	var tags := GameplayTagContainer.from_array(PackedStringArray(["Status.Buff"]))

	func get_owned_gameplay_tags() -> GameplayTagContainer:
		return tags


func test_net_state_round_trip_and_rejects_garbage() -> void:
	var sent := GameplayTagContainer.from_array(PackedStringArray(["Status.Debuff.Stun", "Element.Fire"]))
	var received := GameplayTagContainer.new()
	received.net_state = sent.net_state
	assert_array(received.get_tags()).contains_exactly_in_any_order(["Status.Debuff.Stun", "Element.Fire"])
	# Malformed: rejected with an error, state unchanged.
	received.net_state = PackedByteArray([0xFF, 0xFF, 0xFF])
	assert_int(received.size()).is_equal(2)
	# Cache follows edits.
	sent.remove(&"Element.Fire")
	received.net_state = sent.net_state
	assert_array(received.get_tags()).contains_exactly(["Status.Debuff.Stun"])


func test_net_state_not_saved() -> void:
	var path := "user://test_gameplay_tags_net.tres"
	assert_int(ResourceSaver.save(GameplayTagContainer.from_array(PackedStringArray(["Status.Buff"])), path)).is_equal(OK)
	assert_str(FileAccess.get_file_as_string(path)).not_contains("net_state")
	DirAccess.remove_absolute(path)
