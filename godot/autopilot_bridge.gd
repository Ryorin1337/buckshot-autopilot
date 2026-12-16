extends Node

# Buckshot Roulette Singleplayer Fair-Sight Bridge
# - Strictly observes ONLY information visible to the human player on screen.
# - NEVER exposes hidden shell order from ShellSpawner.sequenceArray.
# - Detects every magazine reload via spawnedShellObjectArray[0] instance ID (even across equal-length rounds).
# - Hard-blocks multiplayer scenes immediately.
# - Converts Exclusive Fullscreen -> Borderless Fullscreen so the transparent Rust HUD stays visible on top.

const DEFAULT_PORT := 28570
const HEARTBEAT_INTERVAL := 0.35
const RECONNECT_INTERVAL := 1.0
const STEP_DELAY_SEC := 0.45

var ws := WebSocketPeer.new()
var ws_url := ""
var ws_connected := false
var reconnect_timer := 0.0
var heartbeat_timer := 0.0
var last_snapshot_hash := ""

var keep_borderless_fullscreen := true
var mp_blocked := false

# Cached singleplayer scene references
var cached_scene_id := 0
var rm = null # RoundManager
var ss = null # ShellSpawner
var im = null # ItemManager
var ii = null # ItemInteraction
var sh = null # ShotgunShooting
var se = null # ShellExamine
var bp = null # BurnerPhone
var da = null # DealerIntelligence
var it = null # InteractionManager
var hm = null # HandManager
var perm = null # PermissionManager
var cursor = null # CursorManager

# Strictly player-visible fair state tracker
var prev_first_shell_id := 0
var prev_seq_len := 0
var prev_hp_player := 0
var prev_hp_dealer := 0
var fair_live := 0
var fair_blank := 0
var fair_known: Array = []
var blind_inverted := false

# Event edge detectors
var prev_se_visible := false
var prev_phone_text := ""
var prev_player_anim := ""
var prev_player_anim_pos := 0.0
var prev_dealer_anim := ""
var prev_dealer_anim_pos := 0.0
var prev_phase := ""

# Pending multi-step execution state (cleared immediately on cancel / MANUAL switch)
var pending_steal_target := ""
var pending_shoot_target := ""
var pending_step_ready_at_ms := 0
var action_lock_until_ms := 0

# Smoke-test mode helper
var smoke_test_mode := false
var smoke_timer := 0.0

func _ready() -> void:
	var port_str := OS.get_environment("BUCKSHOT_BRIDGE_PORT")
	var port := DEFAULT_PORT
	if port_str.is_valid_int():
		port = int(port_str)
	ws_url = "ws://127.0.0.1:%d" % port
	smoke_test_mode = OS.get_environment("BUCKSHOT_BRIDGE_SMOKE_TEST") == "1"
	_connect_ws()

func _connect_ws() -> void:
	ws = WebSocketPeer.new()
	ws.outbound_buffer_size = 65536
	ws.inbound_buffer_size = 65536
	var err := ws.connect_to_url(ws_url)
	if err != OK:
		ws_connected = false

func _process(delta: float) -> void:
	if keep_borderless_fullscreen and not smoke_test_mode:
		if DisplayServer.window_get_mode() == DisplayServer.WINDOW_MODE_EXCLUSIVE_FULLSCREEN:
			DisplayServer.window_set_mode(DisplayServer.WINDOW_MODE_FULLSCREEN)

	_poll_ws(delta)

	if smoke_test_mode:
		smoke_timer += delta
		if ws_connected and heartbeat_timer <= 0.0:
			_send_json({
				"type": "snapshot",
				"phase": "menu",
				"scene": "smoke_test",
				"mpBlocked": false,
				"endless": false,
				"state": null,
				"availablePlayerItems": [],
				"availableDealerItems": [],
			})
			heartbeat_timer = 0.25
		heartbeat_timer -= delta
		if smoke_timer > 4.0:
			get_tree().quit(0)
		return

	_refresh_scene_refs()

	if mp_blocked:
		_clear_pending()
		heartbeat_timer -= delta
		if heartbeat_timer <= 0.0:
			heartbeat_timer = HEARTBEAT_INTERVAL
			_send_snapshot_if_needed(true)
		return

	if _has_valid_game_refs():
		_update_fair_tracker()
		_tick_pending_substep()

	heartbeat_timer -= delta
	var force_send := heartbeat_timer <= 0.0
	if force_send:
		heartbeat_timer = HEARTBEAT_INTERVAL
	_send_snapshot_if_needed(force_send)

func _poll_ws(delta: float) -> void:
	ws.poll()
	var state := ws.get_ready_state()
	match state:
		WebSocketPeer.STATE_OPEN:
			if not ws_connected:
				ws_connected = true
				last_snapshot_hash = ""
				_send_json({
					"type": "hello",
					"gameVersion": _safe_game_version(),
					"protocol": 1,
				})
			while ws.get_available_packet_count() > 0:
				var pkt := ws.get_packet()
				var txt := pkt.get_string_from_utf8()
				_handle_command_text(txt)
		WebSocketPeer.STATE_CLOSED:
			ws_connected = false
			reconnect_timer -= delta
			if reconnect_timer <= 0.0:
				reconnect_timer = RECONNECT_INTERVAL
				_connect_ws()
		_:
			pass

func _safe_game_version() -> String:
	var gv = get_tree().root.get_node_or_null("GlobalVariables")
	if gv != null and "currentVersion" in gv:
		return str(gv.currentVersion)
	return "unknown"

func _send_json(payload: Dictionary) -> void:
	if not ws_connected:
		return
	ws.send_text(JSON.stringify(payload))

func _send_event(message: String) -> void:
	_send_json({
		"type": "event",
		"message": message,
	})

func _has_valid_game_refs() -> bool:
	return is_instance_valid(rm) and is_instance_valid(ss)

func _refresh_scene_refs() -> void:
	var scene := get_tree().current_scene
	if not is_instance_valid(scene):
		mp_blocked = false
		cached_scene_id = 0
		_clear_scene_cache()
		return

	var path := str(scene.scene_file_path)
	var lower_path := path.to_lower()
	if lower_path.find("multiplayer") != -1 or lower_path.find("mp_") != -1:
		if not mp_blocked:
			mp_blocked = true
			_clear_scene_cache()
			_clear_pending()
			_send_event("检测到多人模式场景，已强制断开自动操作！")
		return

	mp_blocked = false
	var sid := scene.get_instance_id()
	if sid == cached_scene_id:
		return

	cached_scene_id = sid
	_clear_scene_cache()
	_reset_fair_tracker()

	if lower_path.ends_with("main.tscn"):
		rm = _find_node(scene, "standalone managers/round manager", "RoundManager")
		ss = _find_node(scene, "standalone managers/shell spawner", "ShellSpawner")
		im = _find_node(scene, "standalone managers/item manager", "ItemManager")
		ii = _find_node(scene, "standalone managers/item interaction", "ItemInteraction")
		sh = _find_node(scene, "standalone managers/shotgun shooting", "ShotgunShooting")
		se = _find_node(scene, "standalone managers/shell examine", "ShellExamine")
		bp = _find_node(scene, "standalone managers/burner phone manager", "BurnerPhone")
		da = _find_node(scene, "standalone managers/dealer intelligence", "DealerIntelligence")
		it = _find_node(scene, "standalone managers/interaction manager", "InteractionManager")
		if is_instance_valid(ii) and "hands" in ii:
			hm = ii.hands
		if is_instance_valid(rm) and "perm" in rm:
			perm = rm.perm
		if is_instance_valid(rm) and "cursor" in rm:
			cursor = rm.cursor
		_send_event("已挂载单人模式对局场景")

func _find_node(root_node: Node, direct_path: String, type_name: String) -> Node:
	var direct := root_node.get_node_or_null(direct_path)
	if direct != null:
		return direct
	var found := root_node.find_children("*", type_name, true, false)
	if found.size() > 0:
		return found[0]
	return null

func _clear_scene_cache() -> void:
	rm = null
	ss = null
	im = null
	ii = null
	sh = null
	se = null
	bp = null
	da = null
	it = null
	hm = null
	perm = null
	cursor = null

func _reset_fair_tracker() -> void:
	prev_first_shell_id = 0
	prev_seq_len = 0
	prev_hp_player = 0
	prev_hp_dealer = 0
	fair_live = 0
	fair_blank = 0
	fair_known = []
	blind_inverted = false
	prev_se_visible = false
	prev_phone_text = ""
	prev_player_anim = ""
	prev_player_anim_pos = 0.0
	prev_dealer_anim = ""
	prev_dealer_anim_pos = 0.0
	_clear_pending()

func _clear_pending() -> void:
	pending_steal_target = ""
	pending_shoot_target = ""
	pending_step_ready_at_ms = 0

func _current_first_shell_id() -> int:
	if not is_instance_valid(ss):
		return 0
	var arr = ss.spawnedShellObjectArray
	if arr is Array and arr.size() > 0 and is_instance_valid(arr[0]):
		return arr[0].get_instance_id()
	return 0

func _update_fair_tracker() -> void:
	var seq_size: int = ss.sequenceArray.size()
	var first_shell_id := _current_first_shell_id()

	# 1. Detect ANY new magazine load reliably via spawnedShellObjectArray[0] instance ID
	#    (works even when previous round ended with remaining shells of equal or larger count!)
	var is_new_mag := (first_shell_id != 0 and first_shell_id != prev_first_shell_id and seq_size > 0) or (seq_size > prev_seq_len)
	if is_new_mag:
		prev_first_shell_id = first_shell_id
		if rm.roundArray.size() > rm.currentRound and rm.currentRound >= 0:
			var cur_round = rm.roundArray[rm.currentRound]
			var init_live: int = int(cur_round.amountLive)
			var init_blank: int = int(cur_round.amountBlank)
			if init_live + init_blank == seq_size:
				fair_live = init_live
				fair_blank = init_blank
			else:
				fair_live = ss.sequenceArray.count("live")
				fair_blank = ss.sequenceArray.count("blank")
		else:
			fair_live = ss.sequenceArray.count("live")
			fair_blank = ss.sequenceArray.count("blank")

		fair_known = []
		for _i in range(seq_size):
			fair_known.append(0)
		blind_inverted = false
		prev_seq_len = seq_size
		prev_hp_player = int(rm.health_player)
		prev_hp_dealer = int(rm.health_opponent)
		_send_event("新弹匣装弹: %d 实 %d 空" % [fair_live, fair_blank])
		return

	# 2. Detect player / dealer inverter (including consecutive uses via animation position reset)
	if is_instance_valid(ii) and is_instance_valid(ii.animator_playerHands):
		var anim_player = ii.animator_playerHands
		var p_anim := str(anim_player.current_animation)
		var p_pos := float(anim_player.current_animation_position) if anim_player.is_playing() else 0.0
		if p_anim == "player use inverter" and (prev_player_anim != "player use inverter" or p_pos + 0.05 < prev_player_anim_pos):
			_on_player_inverter()
		prev_player_anim = p_anim
		prev_player_anim_pos = p_pos

	if is_instance_valid(hm) and is_instance_valid(hm.animator_hands):
		var anim_dealer = hm.animator_hands
		var d_anim := str(anim_dealer.current_animation)
		var d_pos := float(anim_dealer.current_animation_position) if anim_dealer.is_playing() else 0.0
		if d_anim == "dealer use inverter" and (prev_dealer_anim != "dealer use inverter" or d_pos + 0.05 < prev_dealer_anim_pos):
			_on_dealer_inverter()
		prev_dealer_anim = d_anim
		prev_dealer_anim_pos = d_pos

	# 3. Detect shell consumption (fired or beer-ejected) via visibly ejected shell color + HP damage cross-check
	var cur_p_hp := int(rm.health_player)
	var cur_d_hp := int(rm.health_opponent)
	if seq_size < prev_seq_len:
		var consumed := prev_seq_len - seq_size
		var hp_dropped := (cur_p_hp < prev_hp_player) or (cur_d_hp < prev_hp_dealer)
		for _k in range(consumed):
			var ejected_is_live := _read_visible_ejected_shell_is_live(hp_dropped)
			if blind_inverted:
				if ejected_is_live:
					fair_blank = maxi(0, fair_blank - 1)
				else:
					fair_live = maxi(0, fair_live - 1)
				blind_inverted = false
			else:
				if ejected_is_live:
					fair_live = maxi(0, fair_live - 1)
				else:
					fair_blank = maxi(0, fair_blank - 1)
			if fair_known.size() > 0:
				fair_known.remove_at(0)
			_send_event("退弹/开枪: %s (余 %d实 %d空)" % ["实弹" if ejected_is_live else "空弹", fair_live, fair_blank])
		prev_seq_len = seq_size

		if seq_size == 0:
			fair_live = 0
			fair_blank = 0
			fair_known = []
			blind_inverted = false

	prev_hp_player = cur_p_hp
	prev_hp_dealer = cur_d_hp

	# 4. Detect player Magnifying Glass visual reveal
	if is_instance_valid(se) and is_instance_valid(se.shellParent):
		var se_vis: bool = bool(se.shellParent.visible)
		if se_vis and not prev_se_visible:
			var is_live: bool = (se.mesh.get_surface_override_material(1) == se.mat_live)
			if blind_inverted:
				blind_inverted = false
				if is_live:
					fair_blank = maxi(0, fair_blank - 1)
					fair_live += 1
				else:
					fair_live = maxi(0, fair_live - 1)
					fair_blank += 1
			if fair_known.size() > 0:
				fair_known[0] = 1 if is_live else 2
			_send_event("放大镜查看: 第 1 发 = %s" % ("实弹" if is_live else "空弹"))
		prev_se_visible = se_vis

	# 5. Detect player Burner Phone dialogue text reveal (supports all game locales via tr())
	if is_instance_valid(bp) and is_instance_valid(bp.dia) and is_instance_valid(bp.dia.dialogueUI):
		var playing_phone := (is_instance_valid(ii) and is_instance_valid(ii.animator_playerHands) and str(ii.animator_playerHands.current_animation) == "player use burner phone")
		if playing_phone and bp.dia.dialogueUI.visible:
			var txt := str(bp.dia.dialogueUI.text)
			if txt != "" and txt != prev_phone_text:
				prev_phone_text = txt
				_parse_burner_phone_text(txt)
		elif not bp.dia.dialogueUI.visible:
			prev_phone_text = ""

func _read_visible_ejected_shell_is_live(hp_dropped: bool) -> bool:
	var candidates := []
	if is_instance_valid(rm) and "ejectManagers" in rm:
		for em in rm.ejectManagers:
			if is_instance_valid(em) and not (em in candidates):
				candidates.append(em)
	if is_instance_valid(sh) and is_instance_valid(sh.ejectionManager_player) and not (sh.ejectionManager_player in candidates):
		candidates.append(sh.ejectionManager_player)
	if is_instance_valid(da) and is_instance_valid(da.ejectManager) and not (da.ejectManager in candidates):
		candidates.append(da.ejectManager)
	if is_instance_valid(da) and is_instance_valid(da.shellEject_dealer) and not (da.shellEject_dealer in candidates):
		candidates.append(da.shellEject_dealer)

	# 1. Prefer the eject manager whose ejection animation JUST started (smallest current_animation_position)
	var freshest = null
	var freshest_pos := 999.0
	for em in candidates:
		if is_instance_valid(em.animator) and em.animator.is_playing():
			var pos := float(em.animator.current_animation_position)
			if pos < freshest_pos:
				freshest_pos = pos
				freshest = em
	if freshest != null and is_instance_valid(freshest.mesh):
		return freshest.mesh.get_surface_override_material(1) == freshest.mat_live

	# 2. If someone just lost HP on this exact shot frame (and not expired medicine), it is 100% a live shell
	if hp_dropped:
		return true

	# 3. Fallback to any visible unfaded ejected shell on screen
	for em in candidates:
		if is_instance_valid(em.mesh) and em.mesh.visible and not em.hasFaded:
			return em.mesh.get_surface_override_material(1) == em.mat_live
	return false

func _on_player_inverter() -> void:
	if fair_known.size() > 0 and fair_known[0] != 0:
		if blind_inverted:
			blind_inverted = false
		elif fair_known[0] == 1:
			fair_known[0] = 2
			fair_live = maxi(0, fair_live - 1)
			fair_blank += 1
		else:
			fair_known[0] = 1
			fair_blank = maxi(0, fair_blank - 1)
			fair_live += 1
	else:
		blind_inverted = not blind_inverted
	_send_event("我方使用逆转器")

func _on_dealer_inverter() -> void:
	# Vanilla Dealer AI only ever inverts a known blank into a live round
	if blind_inverted:
		blind_inverted = false
	else:
		fair_blank = maxi(0, fair_blank - 1)
		fair_live += 1
	if fair_known.size() > 0:
		fair_known[0] = 1
	_send_event("庄家使用逆转器 (第 1 发转为实弹)")

func _parse_burner_phone_text(txt: String) -> void:
	var slot_idx := -1
	var keys := ["SEQUENCE2", "SEQUENCE3", "SEQUENCE4", "SEQUENCE5", "SEQUENCE6", "SEQUENCE7"]
	for i in range(keys.size()):
		var needle := tr(keys[i])
		if needle != "" and txt.find(needle) != -1:
			slot_idx = i + 1
			break
	if slot_idx < 1 or slot_idx >= fair_known.size():
		return

	var live_word := (tr("LIVEROUND") % "").strip_edges()
	var blank_word := (tr("BLANKROUND") % "").strip_edges()
	var val := 0
	if live_word != "" and txt.find(live_word) != -1:
		val = 1
	elif blank_word != "" and txt.find(blank_word) != -1:
		val = 2

	if val != 0:
		fair_known[slot_idx] = val
		_send_event("手机提示: 第 %d 发 = %s" % [slot_idx + 1, "实弹" if val == 1 else "空弹"])

func _compute_phase() -> String:
	if mp_blocked:
		return "multiplayer_blocked"

	var scene := get_tree().current_scene
	if not is_instance_valid(scene):
		return "idle"

	var path := str(scene.scene_file_path).to_lower()
	if path.ends_with("menu.tscn"):
		return "menu"
	if not path.ends_with("main.tscn") or not _has_valid_game_refs():
		return "other_scene"

	if is_instance_valid(rm.btnParent_doubleor) and rm.btnParent_doubleor.visible:
		return "double_or_nothing"

	if is_instance_valid(im) and is_instance_valid(im.interaction_intake) and im.interaction_intake.interactionAllowed:
		return "grab_item"

	if is_instance_valid(im) and _find_allowed_empty_grid() != -1:
		return "place_item"

	if is_instance_valid(ii) and ii.stealing and ii.stealing_fs:
		return "steal_item"

	if is_instance_valid(sh) and is_instance_valid(sh.btnParent_shootingChoice) and sh.btnParent_shootingChoice.visible and is_instance_valid(it) and not it.fs_dec:
		return "shoot_choice"

	if rm.roundArray.size() == 0 or rm.health_player <= 0 or rm.health_opponent <= 0:
		return "waiting_match"

	# Strict player-turn gating: must have cursor, shotgun allowed, desk UI visible, no item lerp/steal, and dealer NOT holding shotgun
	var desk_ready: bool = (not is_instance_valid(rm.deskUI_parent)) or bool(rm.deskUI_parent.visible)
	var item_idle: bool = (not is_instance_valid(ii) or (not bool(ii.stealing) and not bool(ii.moving))) and (not is_instance_valid(im) or not bool(im.moving))
	var dealer_idle: bool = (not is_instance_valid(da)) or (not bool(da.dealerHoldingShotgun))
	if is_instance_valid(cursor) and cursor.cursor_visible and _is_shotgun_allowed() and desk_ready and item_idle and dealer_idle and ss.sequenceArray.size() > 0:
		return "player_turn"

	return "dealer_or_animating"

func _is_shotgun_allowed() -> bool:
	if not is_instance_valid(perm):
		return false
	for br in perm.interactionBranchArray:
		if is_instance_valid(br) and str(br.interactionAlias) == "shotgun":
			return bool(br.interactionAllowed)
	return false

func _find_allowed_empty_grid() -> int:
	if not is_instance_valid(im):
		return -1
	for i in range(im.gridParentArray.size()):
		if i < im.gridOccupiedArray.size() and not im.gridOccupiedArray[i]:
			var gp = im.gridParentArray[i]
			if is_instance_valid(gp) and gp.get_child_count() > 0:
				var br = gp.get_child(0)
				if is_instance_valid(br) and "interactionAllowed" in br and br.interactionAllowed:
					return i
	return -1

func _collect_table_items() -> Dictionary:
	var p_counts := {}
	var d_counts := {}
	var p_avail := []
	var d_avail := []
	if not is_instance_valid(im) or not is_instance_valid(im.itemSpawnParent):
		return {"p": p_counts, "d": d_counts, "p_avail": p_avail, "d_avail": d_avail}

	for child in im.itemSpawnParent.get_children():
		if not is_instance_valid(child) or child.is_queued_for_deletion() or child.get_child_count() < 2:
			continue
		var c0 = child.get_child(0)
		var c1 = child.get_child(1)
		if not (c0 is PickupIndicator) or not (c1 is InteractionBranch):
			continue
		var item_name := str(c1.itemName).to_lower()
		if item_name == "":
			continue
		if c1.isPlayerSide:
			p_counts[item_name] = int(p_counts.get(item_name, 0)) + 1
			if c1.interactionAllowed and not c1.interactionInvalid:
				p_avail.append(item_name)
		else:
			d_counts[item_name] = int(d_counts.get(item_name, 0)) + 1
			if c1.interactionAllowed and not c1.interactionInvalid:
				d_avail.append(item_name)

	return {"p": p_counts, "d": d_counts, "p_avail": p_avail, "d_avail": d_avail}

func _current_double_score() -> int:
	if not is_instance_valid(rm):
		return 0
	if int(rm.endscore) > 0:
		return int(rm.endscore)
	return int(rm.double_or_nothing_score)

func _build_snapshot() -> Dictionary:
	var phase := _compute_phase()
	var scene_path := ""
	if is_instance_valid(get_tree().current_scene):
		scene_path = str(get_tree().current_scene.scene_file_path)

	if mp_blocked or not _has_valid_game_refs() or rm.roundArray.size() == 0:
		return {
			"type": "snapshot",
			"phase": phase,
			"scene": scene_path,
			"mpBlocked": mp_blocked,
			"endless": bool(rm.endless) if is_instance_valid(rm) else false,
			"state": null,
			"availablePlayerItems": [],
			"availableDealerItems": [],
			"doubleScore": _current_double_score(),
		}

	var max_hp: int = clampi(int(rm.roundArray[0].startingHealth), 1, 6)
	var player_hp: int = clampi(int(rm.health_player), 0, max_hp)
	var dealer_hp: int = clampi(int(rm.health_opponent), 0, max_hp)

	var d_cuff := 0
	if rm.dealerCuffed:
		d_cuff = 2 if (is_instance_valid(da) and da.dealerAboutToBreakFree) else 1

	var p_cuff := 0
	if rm.playerCuffed:
		p_cuff = 2 if rm.playerAboutToBreakFree else 1

	var items := _collect_table_items()

	var state_dict := {
		"maxHp": max_hp,
		"playerHp": player_hp,
		"dealerHp": dealer_hp,
		"live": fair_live,
		"blank": fair_blank,
		"known": fair_known,
		"isInverted": blind_inverted,
		"isSawed": bool(rm.barrelSawedOff),
		"dealerCuff": d_cuff,
		"playerCuff": p_cuff,
		"turn": "player" if (phase == "player_turn" or phase == "steal_item" or phase == "shoot_choice") else "dealer",
		"isEndless": bool(rm.endless),
		"wireCutPlayer": bool(rm.wireIsCut_player),
		"wireCutDealer": bool(rm.wireIsCut_dealer),
		"playerItems": items["p"],
		"dealerItems": items["d"],
	}

	return {
		"type": "snapshot",
		"phase": phase,
		"scene": scene_path,
		"mpBlocked": false,
		"endless": bool(rm.endless),
		"state": state_dict,
		"availablePlayerItems": items["p_avail"],
		"availableDealerItems": items["d_avail"],
		"doubleScore": _current_double_score(),
	}

func _send_snapshot_if_needed(force: bool) -> void:
	if not ws_connected:
		return
	var snap := _build_snapshot()
	var encoded := JSON.stringify(snap)
	if force or encoded != last_snapshot_hash:
		last_snapshot_hash = encoded
		ws.send_text(encoded)

func _tick_pending_substep() -> void:
	var now := Time.get_ticks_msec()
	var phase := _compute_phase()
	if phase != prev_phase:
		prev_phase = phase
		if phase == "steal_item" or phase == "shoot_choice":
			pending_step_ready_at_ms = now + int(STEP_DELAY_SEC * 1000.0)

	if now < action_lock_until_ms or now < pending_step_ready_at_ms:
		return

	if phase == "steal_item" and pending_steal_target != "":
		var target := pending_steal_target
		pending_steal_target = ""
		_exec_steal_target(target)
	elif phase == "shoot_choice" and pending_shoot_target != "":
		var starget := pending_shoot_target
		pending_shoot_target = ""
		_exec_shoot_confirm(starget)

func _handle_command_text(txt: String) -> void:
	var parsed = JSON.parse_string(txt)
	if not (parsed is Dictionary):
		return

	var cmd := str(parsed.get("cmd", ""))
	if cmd == "set_borderless_fullscreen":
		keep_borderless_fullscreen = bool(parsed.get("enabled", true))
		return
	if cmd == "cancel_pending":
		_clear_pending()
		return

	# Hard-block any gameplay action in multiplayer
	if mp_blocked or not _has_valid_game_refs():
		return

	var now := Time.get_ticks_msec()
	if now < action_lock_until_ms:
		return

	match cmd:
		"grab_item":
			if _compute_phase() == "grab_item" and is_instance_valid(im):
				action_lock_until_ms = now + 450
				im.GrabItem()
		"place_item":
			var grid_idx := _find_allowed_empty_grid()
			if grid_idx != -1 and is_instance_valid(im):
				action_lock_until_ms = now + 450
				im.PlaceDownItem(grid_idx)
		"use_item":
			if _compute_phase() == "player_turn":
				_exec_player_item(str(parsed.get("item", "")))
		"adrenaline_steal":
			if _compute_phase() == "player_turn":
				var steal_name := str(parsed.get("item", ""))
				if steal_name != "":
					pending_steal_target = steal_name
					if not _exec_player_item("adrenaline"):
						pending_steal_target = ""
		"steal_target":
			if _compute_phase() == "steal_item":
				_exec_steal_target(str(parsed.get("item", "")))
		"shoot":
			if _compute_phase() == "player_turn" and is_instance_valid(sh):
				var target := str(parsed.get("target", "dealer"))
				pending_shoot_target = target
				action_lock_until_ms = now + 600
				sh.GrabShotgun()
		"shoot_confirm":
			if _compute_phase() == "shoot_choice":
				_exec_shoot_confirm(str(parsed.get("target", "dealer")))
		"double_or_nothing":
			if _compute_phase() == "double_or_nothing":
				action_lock_until_ms = now + 1000
				rm.Response(bool(parsed.get("accept", false)))

func _exec_player_item(item_name: String) -> bool:
	if not is_instance_valid(im) or not is_instance_valid(ii) or not is_instance_valid(im.itemSpawnParent):
		return false
	var target_lower := item_name.to_lower()
	for child in im.itemSpawnParent.get_children():
		if not is_instance_valid(child) or child.is_queued_for_deletion() or child.get_child_count() < 2:
			continue
		var c1 = child.get_child(1)
		if c1 is InteractionBranch and c1.isPlayerSide:
			if str(c1.itemName).to_lower() == target_lower and c1.interactionAllowed and not c1.interactionInvalid:
				action_lock_until_ms = Time.get_ticks_msec() + 700
				ii.PickupItemFromTable(child, c1.itemName)
				return true
	return false

func _exec_steal_target(item_name: String) -> bool:
	if not is_instance_valid(im) or not is_instance_valid(ii) or not is_instance_valid(im.itemSpawnParent):
		return false
	var target_lower := item_name.to_lower()
	for child in im.itemSpawnParent.get_children():
		if not is_instance_valid(child) or child.is_queued_for_deletion() or child.get_child_count() < 2:
			continue
		var c1 = child.get_child(1)
		if c1 is InteractionBranch and not c1.isPlayerSide:
			if str(c1.itemName).to_lower() == target_lower and c1.interactionAllowed and not c1.interactionInvalid:
				action_lock_until_ms = Time.get_ticks_msec() + 700
				ii.PickupItemFromTable(child, c1.itemName)
				return true
	return false

func _exec_shoot_confirm(target: String) -> void:
	if not is_instance_valid(it):
		return
	action_lock_until_ms = Time.get_ticks_msec() + 800
	if target == "self":
		it.InteractWith("text you")
	else:
		it.InteractWith("text dealer")
