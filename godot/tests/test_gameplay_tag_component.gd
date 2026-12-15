extends GdUnitTestSuite
## GameplayTagComponent (counted tags + events), against res://gameplay_tags.txt.


func _component() -> GameplayTagComponent:
	var c: GameplayTagComponent = auto_free(GameplayTagComponent.new())
	return c


func test_counts_include_children() -> void:
	var c := _component()
	assert_int(c.add_count(&"Status.Debuff.Stun", 2)).is_equal(2)
	c.add_tag(&"Status.Debuff.Slow")
	assert_int(c.get_count(&"Status")).is_equal(3)
	assert_int(c.get_count(&"Status.Debuff.Stun")).is_equal(2)
	assert_int(c.get_explicit_count(&"Status.Debuff")).is_equal(0)
	assert_bool(c.has_tag(&"Status.Debuff")).is_true()
	assert_bool(c.has_tag_exact(&"Status.Debuff")).is_false()
	# Never below 0: the applied delta says what really changed.
	assert_int(c.add_count(&"Status.Debuff.Stun", -5)).is_equal(-2)
	c.remove_tag(&"Status.Debuff.Slow")
	assert_bool(c.has_tag(&"Status")).is_false()


func test_signals_on_appear_and_disappear_including_parents() -> void:
	var c := _component()
	var events: Array[String] = []
	c.tag_added.connect(func(tag: StringName) -> void: events.append("+" + tag))
	c.tag_removed.connect(func(tag: StringName) -> void: events.append("-" + tag))
	c.add_tag(&"Status.Debuff.Stun")
	c.add_tag(&"Status.Debuff.Slow")  # parents already present: only Slow appears
	c.add_tag(&"Status.Debuff.Stun")  # count 2: nothing appears
	c.remove_tag(&"Status.Debuff.Slow")
	c.add_count(&"Status.Debuff.Stun", -2)
	assert_array(events).is_equal([
		"+Status.Debuff.Stun", "+Status.Debuff", "+Status",
		"+Status.Debuff.Slow",
		"-Status.Debuff.Slow",
		"-Status.Debuff.Stun", "-Status.Debuff", "-Status",
	])


func test_tag_events_by_mode_and_reentrant() -> void:
	var c := _component()
	var calls: Array[String] = []
	var on_any := func(tag: StringName, count: int) -> void:
		# Re-entering the component from a callback is allowed.
		calls.append("any %s %d/%d" % [tag, count, c.get_count(tag)])
	var on_new := func(tag: StringName, count: int) -> void: calls.append("new %s %d" % [tag, count])
	c.register_tag_event(&"Status", on_any, GameplayTagComponent.ANY_COUNT_CHANGE)
	c.register_tag_event(&"Status.Debuff", on_new, GameplayTagComponent.NEW_OR_REMOVED)
	c.add_tag(&"Status.Debuff.Stun")
	c.add_tag(&"Status.Debuff.Stun")
	c.add_tag(&"Status.Buff")
	assert_bool(c.unregister_tag_event(&"Status", on_any)).is_true()
	assert_bool(c.unregister_tag_event(&"Status", on_any)).is_false()
	c.add_count(&"Status.Debuff.Stun", -2)
	assert_array(calls).is_equal([
		"new Status.Debuff 1", "any Status 1/1",
		"any Status 2/2",
		"any Status 3/3",
		"new Status.Debuff 0",
	])


func test_owned_tags_queries_and_initial_tags() -> void:
	var c := _component()
	c.initial_tags = GameplayTagContainer.from_array(PackedStringArray(["Element.Fire", "Status.Buff"]))
	add_child(c)
	assert_int(c.get_count(&"Element")).is_equal(1)
	var owned: GameplayTagContainer = GameplayTags.get_owned(c)
	assert_array(owned.get_tags()).contains_exactly_in_any_order(["Element.Fire", "Status.Buff"])
	assert_bool(c.matches_query(GameplayTagQuery.from_expression("ALL(Element, Status) AND NONE(Status.Debuff)"))).is_true()
	# A copy: editing it doesn't touch the component.
	owned.clear()
	assert_bool(c.has_tag(&"Status.Buff")).is_true()


func test_net_state_applies_diff_with_events() -> void:
	var server := _component()
	var client := _component()
	server.add_count(&"Status.Debuff.Stun", 3)
	server.add_tag(&"Status.Buff")
	client.add_tag(&"Element.Fire")
	var events: Array[String] = []
	client.tag_added.connect(func(tag: StringName) -> void: events.append("+" + tag))
	client.tag_removed.connect(func(tag: StringName) -> void: events.append("-" + tag))
	client.net_state = server.net_state
	assert_array(events).is_equal([
		"-Element.Fire", "-Element",
		"+Status.Buff", "+Status",
		"+Status.Debuff.Stun", "+Status.Debuff",
	])
	# Counts aren't replicated: present tags arrive with count 1.
	assert_int(client.get_count(&"Status.Debuff.Stun")).is_equal(1)
