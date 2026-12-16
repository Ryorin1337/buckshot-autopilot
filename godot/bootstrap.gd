extends SceneTree

# Zero-patch Godot 4.1.1 launcher for Buckshot Roulette (Singleplayer Only)
# Launched via: "Buckshot Roulette.exe" --script "<path>/godot/bootstrap.gd"
# Does NOT modify Buckshot Roulette.exe or any Steam game files.

var _booted := false
var _smoke_mode := false

func _initialize() -> void:
	# Ensure native autoloads exist (Godot 4.1.1 normally pre-mounts them from project.binary)
	if root.get_node_or_null("GlobalVariables") == null and ResourceLoader.exists("res://scripts/GlobalVariables.gd"):
		var gv_script = load("res://scripts/GlobalVariables.gd")
		if gv_script:
			var gv = gv_script.new()
			gv.name = "GlobalVariables"
			root.add_child(gv)

	if root.get_node_or_null("GlobalSteam") == null and ResourceLoader.exists("res://scripts/Steam.gd"):
		var gs_script = load("res://scripts/Steam.gd")
		if gs_script:
			var gs = gs_script.new()
			gs.name = "GlobalSteam"
			root.add_child(gs)

	# Locate sibling autopilot_bridge.gd
	var bridge_path := _resolve_bridge_path()
	if bridge_path != "" and FileAccess.file_exists(bridge_path):
		var f := FileAccess.open(bridge_path, FileAccess.READ)
		if f:
			var src := f.get_as_text()
			f.close()
			var bridge_script := GDScript.new()
			bridge_script.source_code = src
			var err := bridge_script.reload()
			if err == OK:
				var bridge_node = bridge_script.new()
				bridge_node.name = "BuckshotAutopilotBridge"
				root.add_child(bridge_node)
			else:
				push_error("[BuckshotAutopilot] Failed to compile bridge script: " + str(err))

	_smoke_mode = (OS.get_environment("BUCKSHOT_BRIDGE_SMOKE_TEST") == "1")

func _process(_delta: float) -> bool:
	# Defer loading main_scene until frame 1 so DisplayServer & GPU swapchain are fully ready
	if not _booted and not _smoke_mode:
		_booted = true
		var main_scene_path: String = str(ProjectSettings.get_setting("application/run/main_scene", "res://scenes/menu.tscn"))
		var err := change_scene_to_file(main_scene_path)
		if err != OK:
			push_error("[BuckshotAutopilot] Could not change to main scene: " + str(err))
	return false

func _resolve_bridge_path() -> String:
	var self_script: Script = get_script()
	if self_script and self_script.resource_path != "":
		var dir := self_script.resource_path.get_base_dir()
		if dir != "":
			return dir.path_join("autopilot_bridge.gd")

	var args := OS.get_cmdline_args()
	for i in range(args.size() - 1):
		if args[i] == "--script" or args[i] == "-s":
			return args[i + 1].get_base_dir().path_join("autopilot_bridge.gd")
	return ""
