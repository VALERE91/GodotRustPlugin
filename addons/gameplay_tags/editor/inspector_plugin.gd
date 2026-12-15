@tool
extends EditorInspectorPlugin
## Tag picker for GameplayTagContainer.tags and for StringName properties exported with
## `@export_custom(PROPERTY_HINT_NONE, "gameplay_tag")`; parse errors under GameplayTagQuery.

const TagProperty := preload("tag_property.gd")


func _can_handle(_object: Object) -> bool:
	return true


func _parse_property(object: Object, type: Variant.Type, name: String, _hint: PropertyHint,
		hint_string: String, _usage: int, _wide: bool) -> bool:
	if object is GameplayTagContainer and name == "tags":
		add_property_editor(name, TagProperty.new(true))
		return true
	if type == TYPE_STRING_NAME and hint_string == "gameplay_tag":
		add_property_editor(name, TagProperty.new(false))
		return true
	return false


func _parse_end(object: Object) -> void:
	var query := object as GameplayTagQuery
	if not query:
		return
	var label := Label.new()
	label.autowrap_mode = TextServer.AUTOWRAP_WORD_SMART
	label.add_theme_color_override(&"font_color",
			EditorInterface.get_editor_theme().get_color(&"error_color", &"Editor"))
	var update := func() -> void: label.text = query.get_error()
	update.call()
	query.changed.connect(update)
	label.tree_exiting.connect(func() -> void: query.changed.disconnect(update))
	add_custom_control(label)
