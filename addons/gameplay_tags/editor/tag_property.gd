@tool
extends EditorProperty
## Tag editor: for a container (multi), an "Edit" button and one row per tag below the property,
## each with a remove button; for a single tag, a button showing it. Both open the tag picker.

const TagPicker := preload("tag_picker.gd")

var _multi: bool
var _button := Button.new()
var _list := VBoxContainer.new()


func _init(multi: bool) -> void:
	_multi = multi
	_button.clip_text = true
	_button.alignment = HORIZONTAL_ALIGNMENT_LEFT
	_button.pressed.connect(_open)
	add_child(_button)
	add_focusable(_button)
	if multi:
		add_child(_list)
		set_bottom_editor(_list)


func _update_property() -> void:
	var tags := _current()
	if not _multi:
		_button.text = "(none)" if tags.is_empty() else tags[0]
		_button.tooltip_text = "" if tags.is_empty() else _tooltip(tags[0])
		return
	_button.text = "Edit Tags... (%d)" % tags.size()
	for child in _list.get_children():
		child.queue_free()
	var theme := EditorInterface.get_editor_theme()
	var dim := theme.get_color(&"disabled_font_color", &"Editor").to_html()
	for tag in tags:
		var row := HBoxContainer.new()
		var label := RichTextLabel.new()
		label.bbcode_enabled = true
		label.fit_content = true
		label.scroll_active = false
		label.autowrap_mode = TextServer.AUTOWRAP_OFF
		label.size_flags_horizontal = Control.SIZE_EXPAND_FILL
		label.size_flags_vertical = Control.SIZE_SHRINK_CENTER
		var leaf := tag.get_slice(".", tag.count("."))
		label.text = "[color=#%s]%s[/color]%s" % [dim, tag.left(tag.length() - leaf.length()), leaf]
		label.tooltip_text = _tooltip(tag)
		row.add_child(label)
		var remove := Button.new()
		remove.flat = true
		remove.icon = theme.get_icon(&"Remove", &"EditorIcons")
		remove.tooltip_text = "Remove %s" % tag
		remove.pressed.connect(_remove.bind(tag))
		row.add_child(remove)
		_list.add_child(row)


func _tooltip(tag: String) -> String:
	if not GameplayTags.is_valid(tag):
		return tag
	var comment := GameplayTags.get_comment(tag)
	return tag if comment.is_empty() else "%s\n%s" % [tag, comment]


func _remove(tag: String) -> void:
	var tags := _current()
	tags.remove_at(tags.find(tag))
	emit_changed(get_edited_property(), tags)


func _current() -> PackedStringArray:
	var value: Variant = get_edited_object().get(get_edited_property())
	if _multi:
		var tags: PackedStringArray = value
		return tags
	var tag: StringName = value
	return PackedStringArray() if tag.is_empty() else PackedStringArray([tag])


func _open() -> void:
	var picker := TagPicker.new()
	picker.setup(_current(), _multi)
	picker.picked.connect(_on_picked)
	picker.visibility_changed.connect(func() -> void:
		if not picker.visible:
			picker.queue_free())
	EditorInterface.popup_dialog_centered(picker, Vector2i(420, 520))


func _on_picked(tags: PackedStringArray) -> void:
	if _multi:
		emit_changed(get_edited_property(), tags)
	else:
		emit_changed(get_edited_property(), StringName(tags[0]) if not tags.is_empty() else &"")
