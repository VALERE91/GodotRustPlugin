@tool
extends EditorPlugin

const InspectorPlugin := preload("inspector_plugin.gd")
const ExportPlugin := preload("export_plugin.gd")

var _inspector: EditorInspectorPlugin
var _export: EditorExportPlugin


func _enter_tree() -> void:
	_inspector = InspectorPlugin.new()
	add_inspector_plugin(_inspector)
	_export = ExportPlugin.new()
	add_export_plugin(_export)


func _exit_tree() -> void:
	remove_inspector_plugin(_inspector)
	remove_export_plugin(_export)
