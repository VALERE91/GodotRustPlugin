@tool
extends ConfirmationDialog
## Searchable tag tree (checkboxes when multi). "Add" appends a tag to the first source file.
## Re-reads the sources when they changed since the last opening (edited in the script editor).

signal picked(tags: PackedStringArray)

static var _source_times: Dictionary[String, int] = {}

var _multi: bool
var _selected: Dictionary[StringName, bool] = {}
var _search := LineEdit.new()
var _tree := Tree.new()
var _new_tag := LineEdit.new()


func setup(tags: PackedStringArray, multi: bool) -> void:
	_multi = multi
	for tag in tags:
		_selected[StringName(tag)] = true
	title = "Select Gameplay Tags" if multi else "Select a Gameplay Tag"
	var box := VBoxContainer.new()
	_search.placeholder_text = "Filter tags"
	_search.clear_button_enabled = true
	_search.text_changed.connect(func(_text: String) -> void: _rebuild())
	box.add_child(_search)
	_tree.hide_root = true
	_tree.size_flags_vertical = Control.SIZE_EXPAND_FILL
	_tree.item_edited.connect(_on_item_edited)
	_tree.item_selected.connect(_on_item_selected)
	_tree.item_activated.connect(_on_item_activated)
	box.add_child(_tree)
	var row := HBoxContainer.new()
	_new_tag.placeholder_text = "New tag, e.g. Status.Debuff.Stun"
	_new_tag.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	_new_tag.text_submitted.connect(func(_text: String) -> void: _add_tag())
	row.add_child(_new_tag)
	var add := Button.new()
	add.text = "Add"
	add.pressed.connect(_add_tag)
	row.add_child(add)
	box.add_child(row)
	add_child(box)
	if not multi:
		add_button("None", true, "none")
		custom_action.connect(func(_action: StringName) -> void:
			_selected.clear()
			_emit()
			hide())
	confirmed.connect(_emit)
	_reload_if_changed()
	_rebuild()


func _emit() -> void:
	var tags := PackedStringArray()
	for tag: StringName in _selected:
		tags.append(tag)
	tags.sort()
	picked.emit(tags)


func _reload_if_changed() -> void:
	var changed := false
	for path in GameplayTags.get_sources():
		var time := FileAccess.get_modified_time(path) if FileAccess.file_exists(path) else 0
		if _source_times.get(path, -1) != time:
			_source_times[path] = time
			changed = true
	if changed:
		GameplayTags.reload()


func _rebuild() -> void:
	_tree.clear()
	var root := _tree.create_item()
	var filter := _search.text.strip_edges()
	for tag in GameplayTags.get_roots():
		_add_item(root, tag, filter)


## Returns false (and adds nothing) when neither `tag` nor a tag under it passes `filter`.
func _add_item(parent: TreeItem, tag: StringName, filter: String) -> bool:
	var item := _tree.create_item(parent)
	var shown_child := false
	for child in GameplayTags.get_children(tag):
		shown_child = _add_item(item, child, filter) or shown_child
	if not shown_child and not filter.is_empty() and not String(tag).containsn(filter):
		item.free()
		return false
	if _multi:  # first: set_cell_mode() clears the cell's text
		item.set_cell_mode(0, TreeItem.CELL_MODE_CHECK)
		item.set_editable(0, true)
		item.set_checked(0, _selected.has(tag))
	elif _selected.has(tag):
		item.select(0)
	item.set_text(0, String(tag).get_slice(".", String(tag).count(".")))
	item.set_metadata(0, tag)
	var comment := GameplayTags.get_comment(tag)
	item.set_tooltip_text(0, tag if comment.is_empty() else "%s\n%s" % [tag, comment])
	item.collapsed = filter.is_empty() and not _has_selected_under(tag)
	return true


func _has_selected_under(tag: StringName) -> bool:
	for selected: StringName in _selected:
		if selected != tag and GameplayTags.matches(selected, tag):
			return true
	return false


func _on_item_edited() -> void:
	var item := _tree.get_edited()
	var tag: StringName = item.get_metadata(0)
	if item.is_checked(0):
		_selected[tag] = true
	else:
		_selected.erase(tag)


func _on_item_selected() -> void:
	if not _multi:
		var tag: StringName = _tree.get_selected().get_metadata(0)
		_selected = {tag: true}


func _on_item_activated() -> void:
	if not _multi:
		_emit()
		hide()


func _add_tag() -> void:
	var tag := _new_tag.text.strip_edges()
	if tag.is_empty():
		return
	if not GameplayTags.is_valid(tag):
		var sources := GameplayTags.get_sources()
		if sources.is_empty():
			push_error("Gameplay tags: no source file in Project Settings > gameplay_tags/sources")
			return
		var path := sources[0]
		var text := FileAccess.get_file_as_string(path) if FileAccess.file_exists(path) else ""
		if not text.is_empty() and not text.ends_with("\n"):
			text += "\n"
		var file := FileAccess.open(path, FileAccess.WRITE)
		if not file:
			push_error("Gameplay tags: can't write %s: %s" % [path, error_string(FileAccess.get_open_error())])
			return
		file.store_string(text + tag + "\n")
		file.close()
		EditorInterface.get_resource_filesystem().update_file(path)
		GameplayTags.reload()
		if not GameplayTags.is_valid(tag):
			return  # rejected by the parser, which printed why
	if not _multi:
		_selected.clear()
	_selected[StringName(tag)] = true
	_new_tag.clear()
	_rebuild()
