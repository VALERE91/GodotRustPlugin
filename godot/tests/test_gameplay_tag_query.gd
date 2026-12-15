extends GdUnitTestSuite
## GameplayTagQuery, against res://gameplay_tags.txt.


func _tags(names: Array[String]) -> GameplayTagContainer:
	return GameplayTagContainer.from_array(PackedStringArray(names))


func test_expression_matches() -> void:
	var q := GameplayTagQuery.from_expression("ANY(Status.Debuff) AND NOT ALL_EXACT(Element.Fire)")
	assert_bool(q.is_valid()).is_true()
	assert_bool(q.matches(_tags(["Status.Debuff.Stun"]))).is_true()
	assert_bool(q.matches(_tags(["Status.Debuff.Stun", "Element.Fire"]))).is_false()
	assert_bool(q.matches(_tags(["Status.Buff"]))).is_false()
	assert_bool(_tags(["Status.Debuff.Slow"]).matches_query(q)).is_true()


func test_empty_query_matches_nothing() -> void:
	var q := GameplayTagQuery.new()
	assert_bool(q.is_valid()).is_false()
	assert_str(q.get_error()).is_empty()
	assert_bool(q.matches(_tags(["Status.Buff"]))).is_false()


func test_invalid_query_reports_and_matches_nothing() -> void:
	var q := GameplayTagQuery.from_expression("ANY(Status.Nope)")
	assert_bool(q.is_valid()).is_false()
	assert_str(q.get_error()).is_equal("at 4: unknown tag 'Status.Nope'")
	assert_bool(q.matches(_tags(["Status.Buff"]))).is_false()


func test_saved_and_reloaded() -> void:
	var path := "user://test_gameplay_tag_query.tres"
	var expression := "ALL(Status, Element) OR NONE(Status)"
	assert_int(ResourceSaver.save(GameplayTagQuery.from_expression(expression), path)).is_equal(OK)
	var loaded: GameplayTagQuery = ResourceLoader.load(path, "", ResourceLoader.CACHE_MODE_IGNORE)
	assert_str(loaded.expression).is_equal(expression)
	assert_bool(loaded.matches(_tags(["Element.Fire"]))).is_true()
	DirAccess.remove_absolute(path)
