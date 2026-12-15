@tool
extends EditorExportPlugin
## Exports skip .txt files: add the tag sources, which GameplayTags reads at startup.


func _get_name() -> String:
	return "gameplay_tags"


func _export_begin(_features: PackedStringArray, _is_debug: bool, _path: String, _flags: int) -> void:
	for path in GameplayTags.get_sources():
		if FileAccess.file_exists(path):
			add_file(path, FileAccess.get_file_as_bytes(path), false)
