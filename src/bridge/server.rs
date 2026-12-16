use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use tungstenite::{accept, Message, WebSocket};

use crate::engine::{
    solve_adrenaline_steal_parallel, solve_deep_parallel, ActionKind, ExactMemo, GameState,
    ItemKey, ShootTarget, SolveResult, TurnOwner,
};

use super::protocol::{
    BridgePhase, ControlMode, PendingAutoAction, SharedBridgeState, WireCommand, WireMessage,
};

pub type RepaintCallback = Arc<dyn Fn() + Send + Sync>;

pub struct BridgeHandle {
    pub shared: Arc<Mutex<SharedBridgeState>>,
    cmd_tx: Sender<WireCommand>,
    pub port: u16,
}

impl BridgeHandle {
    pub fn send_command(&self, cmd: WireCommand) {
        let _ = self.cmd_tx.send(cmd);
    }

    pub fn set_mode(&self, mode: ControlMode) {
        let mut guard = self.shared.lock().unwrap();
        if mode == ControlMode::Auto && guard.mp_blocked {
            guard.push_log("多人模式已拦截，禁止开启自动托管！", true);
            return;
        }
        guard.config.mode = mode;
        if mode == ControlMode::Manual {
            guard.pending_auto = None;
            let _ = self.cmd_tx.send(WireCommand::CancelPending);
            guard.push_log("切换为：手动提示模式 (MANUAL)", false);
        } else {
            guard.push_log("切换为：自动托管模式 (AUTO)", false);
        }
    }

    pub fn toggle_mode(&self) -> ControlMode {
        let next = {
            let guard = self.shared.lock().unwrap();
            match guard.config.mode {
                ControlMode::Manual => ControlMode::Auto,
                ControlMode::Auto => ControlMode::Manual,
            }
        };
        self.set_mode(next);
        self.shared.lock().unwrap().config.mode
    }
}

pub fn start_bridge_server(
    port: u16,
    on_repaint: Option<RepaintCallback>,
) -> std::io::Result<BridgeHandle> {
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    let actual_port = listener.local_addr()?.port();
    let shared = Arc::new(Mutex::new(SharedBridgeState::new(actual_port)));
    let (cmd_tx, cmd_rx) = mpsc::channel::<WireCommand>();

    let shared_bg = Arc::clone(&shared);
    thread::Builder::new()
        .name("buckshot-ws-bridge".into())
        .spawn(move || {
            run_server_loop(listener, shared_bg, cmd_rx, on_repaint);
        })?;

    Ok(BridgeHandle {
        shared,
        cmd_tx,
        port: actual_port,
    })
}

fn trigger_repaint(cb: &Option<RepaintCallback>) {
    if let Some(f) = cb {
        f();
    }
}

fn run_server_loop(
    listener: TcpListener,
    shared: Arc<Mutex<SharedBridgeState>>,
    cmd_rx: Receiver<WireCommand>,
    on_repaint: Option<RepaintCallback>,
) {
    let mut exact_memo = ExactMemo::default();

    for incoming in listener.incoming() {
        let stream = match incoming {
            Ok(s) => s,
            Err(_) => {
                thread::sleep(Duration::from_millis(50));
                continue;
            }
        };

        let _ = stream.set_nodelay(true);
        let mut ws = match accept(stream) {
            Ok(ws) => ws,
            Err(_) => continue,
        };
        let _ = ws
            .get_ref()
            .set_read_timeout(Some(Duration::from_millis(35)));

        // Drain stale commands from before connect
        while cmd_rx.try_recv().is_ok() {}

        {
            let mut st = shared.lock().unwrap();
            st.connected = true;
            st.phase = BridgePhase::Idle;
            st.pending_auto = None;
            st.push_log("Godot 游戏桥接已连接", false);
            let borderless = st.config.keep_borderless_fullscreen;
            let _ = send_ws_cmd(
                &mut ws,
                &WireCommand::SetBorderlessFullscreen {
                    enabled: borderless,
                },
            );
        }
        trigger_repaint(&on_repaint);

        handle_client_session(&mut ws, &shared, &cmd_rx, &mut exact_memo, &on_repaint);

        {
            let mut st = shared.lock().unwrap();
            st.connected = false;
            st.phase = BridgePhase::Disconnected;
            st.mp_blocked = false;
            st.game_state = None;
            st.solve_result = None;
            st.pending_auto = None;
            st.push_log("游戏连接已断开", false);
        }
        trigger_repaint(&on_repaint);
    }
}

fn send_ws_cmd(ws: &mut WebSocket<TcpStream>, cmd: &WireCommand) -> bool {
    if let Ok(txt) = serde_json::to_string(cmd) {
        ws.send(Message::Text(txt.into())).is_ok()
    } else {
        false
    }
}

#[derive(Clone, PartialEq, Eq)]
struct SolveCacheKey {
    phase: BridgePhase,
    state: GameState,
    think_time_ms: u64,
    avail_dealer: Vec<String>,
}

fn compute_for_phase(
    phase: BridgePhase,
    gs: &GameState,
    avail_dealer: &[String],
    think_time_ms: u64,
    exact_memo: &mut ExactMemo,
) -> Option<SolveResult> {
    if !phase.should_solve() {
        return None;
    }
    match phase {
        BridgePhase::StealItem => Some(solve_adrenaline_steal_parallel(
            gs,
            avail_dealer,
            think_time_ms,
            exact_memo,
        )),
        BridgePhase::PlayerTurn | BridgePhase::ShootChoice => {
            Some(solve_deep_parallel(gs, think_time_ms, exact_memo))
        }
        _ => None,
    }
}

fn handle_client_session(
    ws: &mut WebSocket<TcpStream>,
    shared: &Arc<Mutex<SharedBridgeState>>,
    cmd_rx: &Receiver<WireCommand>,
    exact_memo: &mut ExactMemo,
    on_repaint: &Option<RepaintCallback>,
) {
    let mut last_solved_key: Option<SolveCacheKey> = None;
    let mut last_phase_seen = BridgePhase::Disconnected;
    let mut cooldown_until = Instant::now();

    loop {
        // 1. Read incoming WebSocket frames with short timeout
        match ws.read() {
            Ok(Message::Text(txt)) => {
                if let Ok(msg) = serde_json::from_str::<WireMessage>(txt.as_str()) {
                    process_wire_message(
                        msg,
                        shared,
                        exact_memo,
                        &mut last_solved_key,
                        &mut last_phase_seen,
                    );
                    trigger_repaint(on_repaint);
                }
            }
            Ok(Message::Ping(p)) => {
                let _ = ws.send(Message::Pong(p));
            }
            Ok(Message::Close(_)) => break,
            Ok(_) => {}
            Err(tungstenite::Error::Io(ref e))
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut => {}
            Err(_) => break,
        }

        // 2. Forward manual/UI commands (respecting MP hard block)
        let mut disconnected = false;
        while let Ok(cmd) = cmd_rx.try_recv() {
            let allow = {
                let st = shared.lock().unwrap();
                match cmd {
                    WireCommand::CancelPending | WireCommand::SetBorderlessFullscreen { .. } => {
                        true
                    }
                    _ => !st.mp_blocked,
                }
            };
            if allow {
                if !send_ws_cmd(ws, &cmd) {
                    disconnected = true;
                    break;
                }
                if !matches!(
                    cmd,
                    WireCommand::CancelPending | WireCommand::SetBorderlessFullscreen { .. }
                ) {
                    cooldown_until = Instant::now() + Duration::from_millis(650);
                }
            }
        }
        if disconnected {
            break;
        }

        // 3. Re-solve ONLY if user changed think time while on an active player decision phase
        {
            let maybe_recompute = {
                let st = shared.lock().unwrap();
                if !st.mp_blocked && st.phase.should_solve() {
                    if let Some(gs) = st.game_state {
                        let key = SolveCacheKey {
                            phase: st.phase,
                            state: gs,
                            think_time_ms: st.config.think_time_ms,
                            avail_dealer: st.available_dealer_items.clone(),
                        };
                        if last_solved_key.as_ref() != Some(&key) {
                            Some(key)
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                } else {
                    None
                }
            };
            if let Some(key) = maybe_recompute {
                let res = compute_for_phase(
                    key.phase,
                    &key.state,
                    &key.avail_dealer,
                    key.think_time_ms,
                    exact_memo,
                );
                last_solved_key = Some(key);
                let mut st = shared.lock().unwrap();
                st.solve_result = res;
                trigger_repaint(on_repaint);
            }
        }

        // 4. AUTO mode scheduler
        let cmd_to_fire = tick_auto_scheduler(shared, cooldown_until);
        if let Some((label, cmd)) = cmd_to_fire {
            if !send_ws_cmd(ws, &cmd) {
                break;
            }
            cooldown_until = Instant::now() + Duration::from_millis(750);
            {
                let mut st = shared.lock().unwrap();
                st.last_executed_label = Some(label.clone());
                st.push_log(format!("自动执行: {label}"), false);
            }
            trigger_repaint(on_repaint);
        }
    }
}

fn process_wire_message(
    msg: WireMessage,
    shared: &Arc<Mutex<SharedBridgeState>>,
    exact_memo: &mut ExactMemo,
    last_solved_key: &mut Option<SolveCacheKey>,
    last_phase_seen: &mut BridgePhase,
) {
    match msg {
        WireMessage::Hello { game_version } => {
            let mut st = shared.lock().unwrap();
            st.game_version = game_version.clone();
            st.push_log(format!("检测到游戏版本: {game_version}"), false);
        }
        WireMessage::Event { message } => {
            let mut st = shared.lock().unwrap();
            let warn = message.contains("多人");
            st.push_log(message, warn);
        }
        WireMessage::Snapshot {
            phase,
            scene,
            mp_blocked,
            endless,
            state,
            available_player_items,
            available_dealer_items,
            double_score,
        } => {
            let is_mp = mp_blocked || phase == BridgePhase::MultiplayerBlocked;
            if is_mp {
                let mut st = shared.lock().unwrap();
                let first_alert = !st.mp_blocked;
                st.mp_blocked = true;
                st.phase = BridgePhase::MultiplayerBlocked;
                st.scene = scene;
                st.config.mode = ControlMode::Manual;
                st.pending_auto = None;
                st.game_state = None;
                st.solve_result = None;
                if first_alert {
                    st.push_log(
                        "安全拦截：检测到多人模式！已强制切回手动并停用全部操作。",
                        true,
                    );
                }
                *last_solved_key = None;
                *last_phase_seen = BridgePhase::MultiplayerBlocked;
                return;
            }

            let converted = state.map(|s| s.to_engine_state(endless));
            let think_time_ms = shared.lock().unwrap().config.think_time_ms;

            // 严格仅在我方决策阶段才触发计算；庄家动画、抽摆道具、等待装弹期间不跑求解器
            let (new_solve, clear_solve) = if phase.should_solve() {
                if let Some(gs) = converted {
                    let key = SolveCacheKey {
                        phase,
                        state: gs,
                        think_time_ms,
                        avail_dealer: available_dealer_items.clone(),
                    };
                    if last_solved_key.as_ref() == Some(&key) {
                        (None, false)
                    } else {
                        let res = compute_for_phase(
                            phase,
                            &gs,
                            &available_dealer_items,
                            think_time_ms,
                            exact_memo,
                        );
                        *last_solved_key = Some(key);
                        (res, false)
                    }
                } else {
                    *last_solved_key = None;
                    (None, true)
                }
            } else {
                *last_solved_key = None;
                (None, true)
            };

            let mut st = shared.lock().unwrap();
            st.mp_blocked = false;
            st.phase = phase;
            st.scene = scene;
            st.endless = endless;
            st.double_score = double_score;
            st.available_player_items = available_player_items;
            st.available_dealer_items = available_dealer_items;
            st.game_state = converted;
            if let Some(res) = new_solve {
                st.solve_result = Some(res);
            } else if clear_solve {
                st.solve_result = None;
            }

            if phase != *last_phase_seen {
                if let Some(ref p) = st.pending_auto {
                    if p.phase != phase {
                        st.pending_auto = None;
                    }
                }
                *last_phase_seen = phase;
            }
        }
    }
}

pub fn pick_command_for_phase(
    phase: BridgePhase,
    solve: Option<&SolveResult>,
    avail_player: &[String],
    avail_dealer: &[String],
    auto_grab: bool,
    auto_double_by_cash: bool,
    double_score: i64,
    target_cash: i64,
) -> Option<(String, WireCommand)> {
    match phase {
        BridgePhase::GrabItem if auto_grab => Some(("抽取道具".into(), WireCommand::GrabItem)),
        BridgePhase::PlaceItem if auto_grab => Some(("放置道具".into(), WireCommand::PlaceItem)),
        BridgePhase::DoubleOrNothing if auto_double_by_cash => {
            let accept = double_score < target_cash;
            let label = if accept {
                format!("奖金 ${double_score} < 目标 ${target_cash} → 自动选 YES 加倍")
            } else {
                format!("奖金 ${double_score} ≥ 目标 ${target_cash} → 自动选 NO 撤离")
            };
            Some((label, WireCommand::DoubleOrNothing { accept }))
        }
        BridgePhase::PlayerTurn => {
            let res = solve?;
            for ranked in &res.ranked {
                if let Some(cmd) =
                    action_kind_to_wire_cmd(ranked.action.kind, avail_player, avail_dealer)
                {
                    return Some((ranked.action.label.clone(), cmd));
                }
            }
            None
        }
        BridgePhase::StealItem => {
            let res = solve?;
            for ranked in &res.ranked {
                if let ActionKind::Adrenaline { steal } = ranked.action.kind {
                    let gname = steal.godot_name();
                    if avail_dealer.is_empty()
                        || avail_dealer.iter().any(|x| x.eq_ignore_ascii_case(gname))
                    {
                        return Some((
                            format!("偷取并立即使用 {}", steal.name()),
                            WireCommand::StealTarget {
                                item: gname.into(),
                            },
                        ));
                    }
                }
            }
            None
        }
        BridgePhase::ShootChoice => {
            let res = solve?;
            let dealer_ev = res
                .ranked
                .iter()
                .find(|r| {
                    r.action.kind
                        == ActionKind::Shoot {
                            target: ShootTarget::Dealer,
                        }
                })
                .map(|r| r.ev);
            let self_ev = res
                .ranked
                .iter()
                .find(|r| {
                    r.action.kind
                        == ActionKind::Shoot {
                            target: ShootTarget::SelfTarget,
                        }
                })
                .map(|r| r.ev);
            let target = match (dealer_ev, self_ev) {
                (Some(d), Some(s)) if s > d => "self",
                (None, Some(_)) => "self",
                _ => "dealer",
            };
            let label = if target == "self" {
                "确认朝自己开枪"
            } else {
                "确认朝庄家开枪"
            };
            Some((
                label.into(),
                WireCommand::ShootConfirm {
                    target: target.into(),
                },
            ))
        }
        _ => None,
    }
}

pub fn action_kind_to_wire_cmd(
    kind: ActionKind,
    avail_player: &[String],
    avail_dealer: &[String],
) -> Option<WireCommand> {
    match kind {
        ActionKind::Shoot { target } => Some(WireCommand::Shoot {
            target: match target {
                ShootTarget::Dealer => "dealer".into(),
                ShootTarget::SelfTarget => "self".into(),
            },
        }),
        ActionKind::Item { item } => {
            let gname = item.godot_name();
            if avail_player.is_empty() || avail_player.iter().any(|x| x.eq_ignore_ascii_case(gname))
            {
                Some(WireCommand::UseItem {
                    item: gname.into(),
                })
            } else {
                None
            }
        }
        ActionKind::Adrenaline { steal } => {
            let adr = ItemKey::Adrenaline.godot_name();
            let target = steal.godot_name();
            let has_adr =
                avail_player.is_empty() || avail_player.iter().any(|x| x.eq_ignore_ascii_case(adr));
            let has_target = avail_dealer.is_empty()
                || avail_dealer.iter().any(|x| x.eq_ignore_ascii_case(target));
            if has_adr && has_target {
                Some(WireCommand::AdrenalineSteal {
                    item: target.into(),
                })
            } else {
                None
            }
        }
    }
}

fn tick_auto_scheduler(
    shared: &Arc<Mutex<SharedBridgeState>>,
    cooldown_until: Instant,
) -> Option<(String, WireCommand)> {
    let now = Instant::now();
    let mut st = shared.lock().unwrap();

    if st.mp_blocked || st.config.mode != ControlMode::Auto {
        st.pending_auto = None;
        return None;
    }

    if now < cooldown_until {
        return None;
    }

    if let Some(pending) = st.pending_auto.clone() {
        if pending.phase == st.phase {
            if now >= pending.execute_at {
                st.pending_auto = None;
                return Some((pending.label, pending.command));
            }
            return None;
        } else {
            st.pending_auto = None;
        }
    }

    if st.phase == BridgePhase::PlayerTurn {
        if let Some(gs) = st.game_state {
            if gs.turn != TurnOwner::Player {
                return None;
            }
        } else {
            return None;
        }
    }

    let chosen = pick_command_for_phase(
        st.phase,
        st.solve_result.as_ref(),
        &st.available_player_items,
        &st.available_dealer_items,
        st.config.auto_grab_items,
        st.config.auto_double_by_cash,
        st.double_score,
        st.config.target_cash,
    )?;

    let delay_ms = match st.phase {
        BridgePhase::GrabItem => st.config.auto_delay_ms.min(350),
        BridgePhase::PlaceItem => st.config.auto_delay_ms.min(280),
        BridgePhase::DoubleOrNothing => st.config.auto_delay_ms.max(800),
        _ => st.config.auto_delay_ms,
    };

    st.pending_auto = Some(PendingAutoAction {
        label: chosen.0,
        command: chosen.1,
        scheduled_at: now,
        execute_at: now + Duration::from_millis(delay_ms),
        phase: st.phase,
    });
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use tungstenite::connect;

    #[test]
    fn ws_auto_mode_solves_and_dispatches_best_move_and_blocks_mp() {
        let handle = start_bridge_server(0, None).unwrap();
        {
            let mut st = handle.shared.lock().unwrap();
            st.config.auto_delay_ms = 20;
            st.config.target_cash = 280_000;
        }

        let url = format!("ws://127.0.0.1:{}", handle.port);
        let (mut client, _) = connect(url).unwrap();
        let _ = client.read(); // initial SetBorderlessFullscreen

        handle.set_mode(ControlMode::Auto);

        // 1. Dealer animating phase -> MUST NOT run solver!
        let dealer_anim = serde_json::json!({
            "type": "snapshot",
            "phase": "dealer_or_animating",
            "scene": "res://scenes/main.tscn",
            "mpBlocked": false,
            "endless": true,
            "state": {
                "maxHp": 4, "playerHp": 4, "dealerHp": 4,
                "live": 2, "blank": 2, "known": [0, 0, 0, 0],
                "isEndless": true, "turn": "dealer",
                "playerItems": {}, "dealerItems": {}
            }
        });
        client
            .send(Message::Text(dealer_anim.to_string().into()))
            .unwrap();
        thread::sleep(Duration::from_millis(90));
        assert!(
            handle.shared.lock().unwrap().solve_result.is_none(),
            "dealer_or_animating must NOT trigger Expectimax solving"
        );

        // 2. Player turn: Acceptance Test #3 (full HP steal cig -> 100% win)
        let snap = serde_json::json!({
            "type": "snapshot",
            "phase": "player_turn",
            "scene": "res://scenes/main.tscn",
            "mpBlocked": false,
            "endless": true,
            "availablePlayerItems": ["adrenaline"],
            "availableDealerItems": ["cigarettes"],
            "state": {
                "maxHp": 3, "playerHp": 3, "dealerHp": 2,
                "live": 3, "blank": 0, "known": [0, 0, 0],
                "isEndless": true, "turn": "player",
                "playerItems": { "adrenaline": 1 },
                "dealerItems": { "cigarettes": 1 }
            }
        });
        client.send(Message::Text(snap.to_string().into())).unwrap();
        let msg = client.read().unwrap();
        let cmd: WireCommand = serde_json::from_str(msg.to_text().unwrap()).unwrap();
        assert_eq!(
            cmd,
            WireCommand::AdrenalineSteal {
                item: "cigarettes".into()
            }
        );

        // 3. Double or Nothing auto YES/NO by cash target
        let yes_choice = pick_command_for_phase(
            BridgePhase::DoubleOrNothing,
            None,
            &[],
            &[],
            true,
            true,
            140_000,
            280_000,
        )
        .unwrap();
        assert_eq!(yes_choice.1, WireCommand::DoubleOrNothing { accept: true });

        let no_choice = pick_command_for_phase(
            BridgePhase::DoubleOrNothing,
            None,
            &[],
            &[],
            true,
            true,
            280_000,
            280_000,
        )
        .unwrap();
        assert_eq!(no_choice.1, WireCommand::DoubleOrNothing { accept: false });

        // 4. Multiplayer hard lock
        let mp_snap = serde_json::json!({
            "type": "snapshot",
            "phase": "multiplayer_blocked",
            "scene": "res://multiplayer/scenes/mp_lobby.tscn",
            "mpBlocked": true,
            "endless": false,
            "state": null
        });
        client
            .send(Message::Text(mp_snap.to_string().into()))
            .unwrap();
        thread::sleep(Duration::from_millis(120));
        {
            let st = handle.shared.lock().unwrap();
            assert!(st.mp_blocked);
            assert_eq!(st.config.mode, ControlMode::Manual);
            assert!(st.pending_auto.is_none());
        }
        handle.set_mode(ControlMode::Auto);
        assert_eq!(
            handle.shared.lock().unwrap().config.mode,
            ControlMode::Manual
        );
    }
}
