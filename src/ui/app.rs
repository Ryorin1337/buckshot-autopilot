use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use egui::{
    Align, Color32, Context, CornerRadius, Frame, Layout, Margin, ProgressBar, RichText, Sense,
    Stroke, Ui, Vec2, ViewportCommand,
};

use crate::bridge::{
    action_kind_to_wire_cmd, detect_buckshot_exe, launch_game_with_bridge,
    resolve_bootstrap_script, AutopilotConfig, BridgeHandle, BridgePhase, ControlMode,
    PendingAutoAction, WireCommand,
};
use crate::engine::{
    get_true_slot0_live_prob, solve_deep_parallel, ActionKind, DealerSlot0, ExactMemo, GameState,
    ItemCounts, ItemKey, SolveResult, TurnOwner, DEFAULT_THINK_TIME_MS, MAX_SHELLS,
};
use crate::hotkeys::HotkeyEvent;

use super::shell_strip::draw_shell_strip;
use super::theme::{
    bg_base, bg_card, bg_recessed, install_fonts_and_style, AMBER_WARN, BRASS, BRASS_DIM, CRIMSON,
    CRIMSON_BG, HAIRLINE, SAGE_GREEN, STEEL_BLUE, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
};

pub const FULL_SIZE: [f32; 2] = [382.0, 610.0];
pub const COMPACT_SIZE: [f32; 2] = [382.0, 152.0];

pub struct AutopilotApp {
    bridge: BridgeHandle,
    hotkey_rx: Receiver<HotkeyEvent>,
    steam_exe: Option<PathBuf>,
    bootstrap_path: Option<PathBuf>,
    launch_error: Option<String>,

    // UI states
    opacity: f32,
    use_opengl3: bool,
    compact_mode: bool,
    show_settings: bool,
    click_through: bool,
    visible: bool,

    // Offline interactive preview board when game isn't connected yet
    demo_enabled: bool,
    demo_preset_idx: usize,
    demo_state: GameState,
    demo_solve: Option<SolveResult>,
    demo_memo: ExactMemo,
}

impl AutopilotApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        bridge: BridgeHandle,
        hotkey_rx: Receiver<HotkeyEvent>,
    ) -> Self {
        install_fonts_and_style(&cc.egui_ctx);

        let demo_state = make_demo_preset(0);
        let mut demo_memo = ExactMemo::default();
        let demo_solve = Some(solve_deep_parallel(
            &demo_state,
            DEFAULT_THINK_TIME_MS,
            &mut demo_memo,
        ));

        Self {
            bridge,
            hotkey_rx,
            steam_exe: detect_buckshot_exe(),
            bootstrap_path: resolve_bootstrap_script(),
            launch_error: None,
            opacity: 0.88,
            use_opengl3: true,
            compact_mode: false,
            show_settings: false,
            click_through: false,
            visible: true,
            demo_enabled: false,
            demo_preset_idx: 0,
            demo_state,
            demo_solve,
            demo_memo,
        }
    }

    fn process_hotkeys(&mut self, ctx: &Context) {
        while let Ok(ev) = self.hotkey_rx.try_recv() {
            match ev {
                HotkeyEvent::ToggleAutoManual => {
                    self.bridge.toggle_mode();
                }
                HotkeyEvent::ToggleClickThrough => {
                    self.click_through = !self.click_through;
                    ctx.send_viewport_cmd(ViewportCommand::MousePassthrough(self.click_through));
                    let mut st = self.bridge.shared.lock().unwrap();
                    st.push_log(
                        if self.click_through {
                            "鼠标穿透已开启（按 F9 恢复操作悬浮窗）"
                        } else {
                            "鼠标穿透已关闭（可点击悬浮窗）"
                        },
                        false,
                    );
                }
                HotkeyEvent::ToggleVisibility => {
                    self.visible = !self.visible;
                    ctx.send_viewport_cmd(ViewportCommand::Visible(self.visible));
                }
            }
        }
    }

    fn set_compact(&mut self, ctx: &Context, compact: bool) {
        self.compact_mode = compact;
        let sz = if compact { COMPACT_SIZE } else { FULL_SIZE };
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(Vec2::new(sz[0], sz[1])));
    }

    fn alpha(&self) -> u8 {
        (self.opacity.clamp(0.50, 0.98) * 255.0) as u8
    }

    fn trigger_launch_game(&mut self) {
        self.launch_error = None;
        let Some(ref exe) = self.steam_exe else {
            self.launch_error = Some("未找到 Buckshot Roulette.exe，请点击浏览手动指定".into());
            return;
        };
        let Some(ref boot) = self.bootstrap_path else {
            self.launch_error = Some("缺少 godot/bootstrap.gd 桥接脚本".into());
            return;
        };
        match launch_game_with_bridge(exe, boot, self.bridge.port, self.use_opengl3) {
            Ok(()) => {
                let mut st = self.bridge.shared.lock().unwrap();
                st.push_log(
                    if self.use_opengl3 {
                        "已用 OpenGL3 兼容模式启动单人游戏，等待桥接连入..."
                    } else {
                        "已用 Vulkan 默认模式启动单人游戏，等待桥接连入..."
                    },
                    false,
                );
            }
            Err(e) => {
                self.launch_error = Some(e);
            }
        }
    }

    fn switch_demo_preset(&mut self, idx: usize) {
        self.demo_preset_idx = idx;
        self.demo_state = make_demo_preset(idx);
        let think_ms = self.bridge.shared.lock().unwrap().config.think_time_ms;
        self.demo_solve = Some(solve_deep_parallel(
            &self.demo_state,
            think_ms,
            &mut self.demo_memo,
        ));
    }
}

impl eframe::App for AutopilotApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        self.process_hotkeys(ctx);

        let (
            connected,
            game_version,
            phase,
            mp_blocked,
            endless,
            double_score,
            live_state,
            avail_player,
            avail_dealer,
            live_solve,
            config,
            pending_auto,
            logs,
        ) = {
            let st = self.bridge.shared.lock().unwrap();
            (
                st.connected,
                st.game_version.clone(),
                st.phase,
                st.mp_blocked,
                st.endless,
                st.double_score,
                st.game_state,
                st.available_player_items.clone(),
                st.available_dealer_items.clone(),
                st.solve_result.clone(),
                st.config.clone(),
                st.pending_auto.clone(),
                st.logs.iter().cloned().collect::<Vec<_>>(),
            )
        };

        if pending_auto.is_some() {
            ctx.request_repaint_after(Duration::from_millis(33));
        }

        let alpha = self.alpha();
        let outer_border = if mp_blocked {
            CRIMSON
        } else if config.mode == ControlMode::Auto {
            BRASS
        } else {
            HAIRLINE
        };

        egui::CentralPanel::default()
            .frame(Frame::NONE.inner_margin(Margin::same(4)))
            .show(ctx, |ui| {
                Frame::NONE
                    .fill(bg_base(alpha))
                    .stroke(Stroke::new(1.2_f32, outer_border))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::same(10))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.set_min_height(ui.available_height());

                        // 1. Draggable tactical title bar
                        self.render_titlebar(ctx, ui, connected, mp_blocked, &game_version);
                        ui.add_space(5.0);

                        // 2. Permanent Singleplayer-Only Warning Strip
                        render_mp_notice_strip(ui, mp_blocked);
                        ui.add_space(6.0);

                        // 3. Primary AUTO / MANUAL switch bar
                        self.render_mode_switch(ui, config.mode, mp_blocked);

                        if self.compact_mode {
                            ui.add_space(6.0);
                            self.render_compact_strip(
                                ui,
                                connected,
                                phase,
                                mp_blocked,
                                live_state.as_ref(),
                                live_solve.as_ref(),
                                pending_auto.as_ref(),
                            );
                            return;
                        }

                        // Optional Settings Drawer
                        if self.show_settings {
                            ui.add_space(6.0);
                            self.render_settings_drawer(ui, &config);
                        }

                        ui.add_space(6.0);

                        // 4. Hard Multiplayer Lockout Body
                        if mp_blocked {
                            render_mp_lock_screen(ui);
                            return;
                        }

                        // 5. Main Scrollable Tactical Content
                        egui::ScrollArea::vertical()
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                if !connected {
                                    self.render_launcher_card(ui, alpha);
                                    if self.demo_enabled {
                                        ui.add_space(8.0);
                                        self.render_demo_bar(ui);
                                        ui.add_space(4.0);
                                        render_live_tactical_body(
                                            ui,
                                            alpha,
                                            &self.demo_state,
                                            self.demo_solve.as_ref(),
                                            BridgePhase::PlayerTurn,
                                            self.demo_state.is_endless,
                                            0,
                                            &config,
                                            None,
                                            &[],
                                            &[],
                                            None,
                                            true,
                                        );
                                    }
                                } else {
                                    // 无尽模式目标奖金快捷控制条（自动识别到无尽模式或处于加倍选择界面时显示）
                                    if endless || phase == BridgePhase::DoubleOrNothing {
                                        self.render_endless_cash_card(
                                            ui,
                                            alpha,
                                            phase,
                                            double_score,
                                            &config,
                                            pending_auto.as_ref(),
                                        );
                                        ui.add_space(6.0);
                                    }

                                    if let Some(gs) = live_state.as_ref() {
                                        let mut manual_exec: Option<WireCommand> = None;
                                        render_live_tactical_body(
                                            ui,
                                            alpha,
                                            gs,
                                            live_solve.as_ref(),
                                            phase,
                                            endless,
                                            double_score,
                                            &config,
                                            pending_auto.as_ref(),
                                            &avail_player,
                                            &avail_dealer,
                                            Some(&mut manual_exec),
                                            false,
                                        );
                                        if let Some(cmd) = manual_exec {
                                            self.bridge.send_command(cmd);
                                        }
                                    } else {
                                        render_waiting_card(ui, alpha, phase, endless);
                                    }
                                }

                                ui.add_space(8.0);
                                render_event_feed(ui, alpha, &logs);
                            });
                    });
            });
    }
}

impl AutopilotApp {
    fn render_titlebar(
        &mut self,
        ctx: &Context,
        ui: &mut Ui,
        connected: bool,
        mp_blocked: bool,
        game_version: &str,
    ) {
        let bar_h = 24.0;
        let (rect, resp) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), bar_h), Sense::drag());
        if resp.drag_started() {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }

        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(rect), |ui| {
            ui.horizontal_centered(|ui| {
                let dot_col = if mp_blocked {
                    CRIMSON
                } else if connected {
                    SAGE_GREEN
                } else {
                    TEXT_MUTED
                };
                let (dot_rect, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
                ui.painter().circle_filled(dot_rect.center(), 4.0, dot_col);

                ui.label(
                    RichText::new("BUCKSHOT // AUTOPILOT")
                        .monospace()
                        .strong()
                        .size(12.0)
                        .color(TEXT_PRIMARY),
                );

                if !game_version.is_empty() && connected {
                    ui.label(
                        RichText::new(game_version.replace(" (STEAM)", ""))
                            .monospace()
                            .size(10.0)
                            .color(TEXT_MUTED),
                    );
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .small_button(RichText::new("×").monospace().color(TEXT_SECONDARY))
                        .on_hover_text("关闭悬浮窗")
                        .clicked()
                    {
                        ctx.send_viewport_cmd(ViewportCommand::Close);
                    }

                    let gear_col = if self.show_settings {
                        BRASS
                    } else {
                        TEXT_SECONDARY
                    };
                    if ui
                        .small_button(RichText::new("设置").size(10.5).color(gear_col))
                        .clicked()
                    {
                        self.show_settings = !self.show_settings;
                    }

                    let fold_txt = if self.compact_mode { "展开" } else { "折叠" };
                    if ui
                        .small_button(RichText::new(fold_txt).size(10.5).color(TEXT_SECONDARY))
                        .clicked()
                    {
                        self.set_compact(ctx, !self.compact_mode);
                    }

                    let pt_txt = if self.click_through { "穿透开" } else { "F9穿透" };
                    let pt_col = if self.click_through { BRASS } else { TEXT_MUTED };
                    if ui
                        .small_button(RichText::new(pt_txt).size(10.0).color(pt_col))
                        .on_hover_text("按全局热键 F9 随时开关鼠标穿透，F10 显隐悬浮窗")
                        .clicked()
                    {
                        self.click_through = !self.click_through;
                        ctx.send_viewport_cmd(ViewportCommand::MousePassthrough(
                            self.click_through,
                        ));
                    }
                });
            });
        });
    }

    fn render_mode_switch(&mut self, ui: &mut Ui, mode: ControlMode, mp_blocked: bool) {
        let half = (ui.available_width() - 6.0) * 0.5;
        ui.horizontal(|ui| {
            let manual_active = mode == ControlMode::Manual;
            let manual_btn = egui::Button::new(
                RichText::new("手动提示  MANUAL")
                    .strong()
                    .size(11.5)
                    .color(if manual_active {
                        TEXT_PRIMARY
                    } else {
                        TEXT_MUTED
                    }),
            )
            .min_size(Vec2::new(half, 30.0))
            .fill(if manual_active {
                Color32::from_rgb(48, 44, 38)
            } else {
                Color32::from_rgb(24, 23, 21)
            })
            .stroke(Stroke::new(
                if manual_active { 1.4_f32 } else { 1.0_f32 },
                if manual_active {
                    TEXT_SECONDARY
                } else {
                    HAIRLINE
                },
            ));

            if ui.add(manual_btn).clicked() && mode != ControlMode::Manual {
                self.bridge.set_mode(ControlMode::Manual);
            }

            let auto_active = mode == ControlMode::Auto && !mp_blocked;
            let auto_btn = egui::Button::new(
                RichText::new(if mp_blocked {
                    "自动已锁定"
                } else {
                    "自动托管  AUTO [F8]"
                })
                .strong()
                .size(11.5)
                .color(if auto_active {
                    Color32::from_rgb(20, 17, 13)
                } else if mp_blocked {
                    CRIMSON
                } else {
                    BRASS
                }),
            )
            .min_size(Vec2::new(half, 30.0))
            .fill(if auto_active {
                BRASS
            } else {
                Color32::from_rgb(24, 23, 21)
            })
            .stroke(Stroke::new(
                if auto_active { 1.4_f32 } else { 1.0_f32 },
                if mp_blocked {
                    CRIMSON
                } else if auto_active {
                    BRASS
                } else {
                    BRASS_DIM
                },
            ));

            if ui
                .add_enabled(!mp_blocked, auto_btn)
                .on_hover_text("全局热键 F8：游戏前台随时切换自动/手动")
                .clicked()
                && mode != ControlMode::Auto
            {
                self.bridge.set_mode(ControlMode::Auto);
            }
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn render_compact_strip(
        &mut self,
        ui: &mut Ui,
        connected: bool,
        phase: BridgePhase,
        mp_blocked: bool,
        state: Option<&GameState>,
        solve: Option<&SolveResult>,
        pending: Option<&PendingAutoAction>,
    ) {
        if mp_blocked {
            ui.label(
                RichText::new("⛔ 多人模式已强制断开，请退回单人模式")
                    .strong()
                    .color(CRIMSON),
            );
            return;
        }
        if !connected {
            ui.label(
                RichText::new("未连接游戏 · 点击「展开」启动单人版")
                    .size(11.5)
                    .color(TEXT_SECONDARY),
            );
            return;
        }
        if let Some(gs) = state {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("实{} 空{}", gs.live, gs.blank))
                        .monospace()
                        .strong()
                        .size(12.0)
                        .color(CRIMSON),
                );
                if let Some(p) = pending {
                    ui.label(
                        RichText::new(format!("▶ {}", p.label))
                            .strong()
                            .size(12.0)
                            .color(BRASS),
                    );
                } else if let Some(top) = solve.and_then(|r| r.ranked.first()) {
                    ui.label(
                        RichText::new(format!("推荐: {}", top.action.label))
                            .strong()
                            .size(12.0)
                            .color(BRASS),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!("{:.1}%", top.ev * 100.0))
                                .monospace()
                                .strong()
                                .size(12.5)
                                .color(ev_color(top.ev)),
                        );
                    });
                } else {
                    ui.label(RichText::new(phase.label()).size(11.5).color(TEXT_SECONDARY));
                }
            });
            return;
        }
        ui.label(RichText::new(phase.label()).size(11.5).color(TEXT_SECONDARY));
    }

    fn render_endless_cash_card(
        &mut self,
        ui: &mut Ui,
        alpha: u8,
        phase: BridgePhase,
        double_score: i64,
        config: &AutopilotConfig,
        pending_auto: Option<&PendingAutoAction>,
    ) {
        let is_prompt = phase == BridgePhase::DoubleOrNothing;
        Frame::NONE
            .fill(bg_card(alpha))
            .stroke(Stroke::new(
                if is_prompt { 1.4_f32 } else { 1.0_f32 },
                if is_prompt { BRASS } else { HAIRLINE },
            ))
            .corner_radius(CornerRadius::same(5))
            .inner_margin(Margin::same(8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let mut auto_cash = config.auto_double_by_cash;
                let mut target_cash = config.target_cash;
                let mut changed = false;

                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("无尽模式目标奖金")
                            .strong()
                            .size(11.5)
                            .color(BRASS),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let cur_txt = if double_score > 0 {
                            format!("当前 ${}", format_money(double_score))
                        } else {
                            "首轮进行中".into()
                        };
                        ui.label(
                            RichText::new(cur_txt)
                                .monospace()
                                .strong()
                                .size(11.5)
                                .color(if double_score >= target_cash && double_score > 0 {
                                    SAGE_GREEN
                                } else {
                                    TEXT_PRIMARY
                                }),
                        );
                    });
                });

                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if ui.checkbox(&mut auto_cash, "自动选 YES/NO").changed() {
                        changed = true;
                    }
                    ui.label(RichText::new("目标 $").size(11.0).color(TEXT_SECONDARY));
                    if ui
                        .add(
                            egui::DragValue::new(&mut target_cash)
                                .range(10_000..=100_000_000)
                                .speed(10_000),
                        )
                        .changed()
                    {
                        changed = true;
                    }
                });

                ui.add_space(3.0);
                ui.horizontal_wrapped(|ui| {
                    for &(lbl, val) in &[
                        ("$70k", 70_000_i64),
                        ("$140k", 140_000),
                        ("$280k", 280_000),
                        ("$560k", 560_000),
                        ("$1.12M", 1_120_000),
                        ("$2.24M", 2_240_000),
                    ] {
                        if ui
                            .selectable_label(target_cash == val, RichText::new(lbl).size(10.0))
                            .clicked()
                        {
                            target_cash = val;
                            changed = true;
                        }
                    }
                });

                if is_prompt {
                    ui.add_space(5.0);
                    let will_accept = double_score < target_cash;
                    ui.label(
                        RichText::new(if will_accept {
                            format!(
                                "策略判定：当前 ${} < 目标 ${} → 选 YES（继续翻倍）",
                                format_money(double_score),
                                format_money(target_cash)
                            )
                        } else {
                            format!(
                                "策略判定：当前 ${} ≥ 目标 ${} → 选 NO（拿钱撤离）",
                                format_money(double_score),
                                format_money(target_cash)
                            )
                        })
                        .strong()
                        .size(11.0)
                        .color(if will_accept { BRASS } else { SAGE_GREEN }),
                    );

                    if let Some(p) = pending_auto {
                        let total_s = (p.execute_at - p.scheduled_at).as_secs_f32().max(0.05);
                        let elapsed_s = Instant::now()
                            .saturating_duration_since(p.scheduled_at)
                            .as_secs_f32();
                        ui.add_space(3.0);
                        ui.add(
                            ProgressBar::new((elapsed_s / total_s).clamp(0.0, 1.0))
                                .fill(BRASS)
                                .desired_height(6.0),
                        );
                    } else {
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            if ui
                                .button(RichText::new("立刻点 YES (翻倍)").size(11.0).color(BRASS))
                                .clicked()
                            {
                                self.bridge
                                    .send_command(WireCommand::DoubleOrNothing { accept: true });
                            }
                            if ui
                                .button(
                                    RichText::new("立刻点 NO (撤离)")
                                        .size(11.0)
                                        .color(SAGE_GREEN),
                                )
                                .clicked()
                            {
                                self.bridge
                                    .send_command(WireCommand::DoubleOrNothing { accept: false });
                            }
                        });
                    }
                }

                if changed {
                    let mut st = self.bridge.shared.lock().unwrap();
                    st.config.auto_double_by_cash = auto_cash;
                    st.config.target_cash = target_cash;
                }
            });
    }

    fn render_settings_drawer(&mut self, ui: &mut Ui, config: &AutopilotConfig) {
        let alpha = self.alpha();
        Frame::NONE
            .fill(bg_card(alpha))
            .stroke(Stroke::new(1.0_f32, HAIRLINE))
            .corner_radius(CornerRadius::same(4))
            .inner_margin(Margin::same(8))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("悬浮窗不透明度")
                            .size(11.0)
                            .color(TEXT_SECONDARY),
                    );
                    ui.add(egui::Slider::new(&mut self.opacity, 0.55..=0.98).show_value(false));
                    ui.label(
                        RichText::new(format!("{}%", (self.opacity * 100.0).round() as u32))
                            .monospace()
                            .size(11.0),
                    );
                });

                let mut delay_ms = config.auto_delay_ms;
                let mut auto_grab = config.auto_grab_items;
                let mut auto_cash = config.auto_double_by_cash;
                let mut target_cash = config.target_cash;
                let mut borderless = config.keep_borderless_fullscreen;
                let mut think_ms = config.think_time_ms;
                let mut changed = false;

                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("自动出手间隔")
                            .size(11.0)
                            .color(TEXT_SECONDARY),
                    );
                    if ui
                        .add(egui::Slider::new(&mut delay_ms, 250..=1800).suffix(" ms"))
                        .changed()
                    {
                        changed = true;
                    }
                });

                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("多核深搜思考时间")
                            .size(11.0)
                            .color(TEXT_SECONDARY),
                    );
                    for &(label, val) in &[
                        ("50ms", 50u64),
                        ("150ms", 150),
                        ("350ms", 350),
                        ("800ms", 800),
                    ] {
                        if ui.selectable_label(think_ms == val, label).clicked() {
                            think_ms = val;
                            changed = true;
                        }
                    }
                });

                ui.horizontal(|ui| {
                    if ui.checkbox(&mut auto_grab, "自动抽/摆道具").changed() {
                        changed = true;
                    }
                    if ui.checkbox(&mut auto_cash, "无尽按目标自动YES/NO").changed() {
                        changed = true;
                    }
                });

                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("无尽目标奖金 ($)")
                            .size(11.0)
                            .color(TEXT_SECONDARY),
                    );
                    if ui
                        .add(
                            egui::DragValue::new(&mut target_cash)
                                .range(10_000..=100_000_000)
                                .speed(10_000),
                        )
                        .changed()
                    {
                        changed = true;
                    }
                });

                if ui
                    .checkbox(&mut borderless, "自动将独占全屏转为无边框全屏（防遮挡悬浮窗）")
                    .changed()
                {
                    changed = true;
                    self.bridge
                        .send_command(WireCommand::SetBorderlessFullscreen { enabled: borderless });
                }

                ui.label(
                    RichText::new("全局热键：F8 自动/手动 · F9 鼠标穿透 · F10 显隐悬浮窗")
                        .size(10.5)
                        .color(TEXT_MUTED),
                );

                if changed {
                    let mut st = self.bridge.shared.lock().unwrap();
                    st.config.auto_delay_ms = delay_ms;
                    st.config.auto_grab_items = auto_grab;
                    st.config.auto_double_by_cash = auto_cash;
                    st.config.target_cash = target_cash;
                    st.config.keep_borderless_fullscreen = borderless;
                    st.config.think_time_ms = think_ms;
                }
            });
    }

    fn render_launcher_card(&mut self, ui: &mut Ui, alpha: u8) {
        Frame::NONE
            .fill(bg_card(alpha))
            .stroke(Stroke::new(1.0_f32, HAIRLINE))
            .corner_radius(CornerRadius::same(5))
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                ui.label(
                    RichText::new("启动 Steam 单人版（零文件修改）")
                        .strong()
                        .size(12.5)
                        .color(TEXT_PRIMARY),
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        "通过 Godot 原生 --script 挂载只读公平桥接，不改原版 .exe / .pck，自动区分剧情模式与无尽模式。",
                    )
                    .size(11.0)
                    .color(TEXT_SECONDARY),
                );
                ui.add_space(6.0);

                let exe_display = self
                    .steam_exe
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| "未自动检测到 Buckshot Roulette.exe".into());

                Frame::NONE
                    .fill(bg_recessed(alpha))
                    .stroke(Stroke::new(1.0_f32, HAIRLINE))
                    .corner_radius(CornerRadius::same(3))
                    .inner_margin(Margin::symmetric(6, 4))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(exe_display)
                                        .monospace()
                                        .size(10.0)
                                        .color(TEXT_SECONDARY),
                                )
                                .truncate(),
                            );
                        });
                    });

                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let launch_btn = egui::Button::new(
                        RichText::new("▶ 启动单人游戏并挂载")
                            .strong()
                            .size(12.0)
                            .color(Color32::from_rgb(20, 17, 13)),
                    )
                    .fill(BRASS)
                    .min_size(Vec2::new(192.0, 30.0));

                    if ui.add(launch_btn).clicked() {
                        self.trigger_launch_game();
                    }

                    if ui
                        .add(
                            egui::Button::new(RichText::new("浏览...").size(11.5))
                                .min_size(Vec2::new(62.0, 30.0)),
                        )
                        .clicked()
                    {
                        if let Some(picked) = rfd::FileDialog::new()
                            .set_title("选择 Buckshot Roulette.exe")
                            .add_filter("Executable", &["exe"])
                            .pick_file()
                        {
                            self.steam_exe = Some(picked);
                            self.launch_error = None;
                        }
                    }

                    let demo_label = if self.demo_enabled {
                        "关闭预览"
                    } else {
                        "离线预览"
                    };
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(demo_label).size(11.0).color(if self.demo_enabled {
                                    BRASS
                                } else {
                                    TEXT_SECONDARY
                                }),
                            )
                            .min_size(Vec2::new(68.0, 30.0)),
                        )
                        .on_hover_text("未开游戏时也能本地演练 Rust Expectimax 求解效果")
                        .clicked()
                    {
                        self.demo_enabled = !self.demo_enabled;
                    }
                });

                ui.add_space(4.0);
                ui.checkbox(
                    &mut self.use_opengl3,
                    RichText::new("OpenGL3 兼容模式启动（推荐，绕过 N 卡 Vulkan 驱动闪退）")
                        .size(10.5)
                        .color(TEXT_SECONDARY),
                );

                if let Some(ref err) = self.launch_error {
                    ui.add_space(4.0);
                    ui.label(RichText::new(err).size(11.0).color(CRIMSON));
                }

                ui.add_space(4.0);
                ui.label(
                    RichText::new(format!(
                        "本地桥接端口 ws://127.0.0.1:{} · 等待游戏接入",
                        self.bridge.port
                    ))
                    .monospace()
                    .size(10.0)
                    .color(TEXT_MUTED),
                );
            });
    }

    fn render_demo_bar(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("离线演练:").size(11.0).color(BRASS));
            for (idx, label) in [
                (0, "满血偷烟"),
                (1, "逻辑推断"),
                (2, "锯管啤酒"),
                (3, "8v7大局面"),
            ] {
                if ui
                    .selectable_label(
                        self.demo_preset_idx == idx,
                        RichText::new(label).size(10.5),
                    )
                    .clicked()
                {
                    self.switch_demo_preset(idx);
                }
            }
        });
    }
}

fn render_mp_notice_strip(ui: &mut Ui, mp_blocked: bool) {
    let (fill, stroke, text, text_col) = if mp_blocked {
        (
            CRIMSON_BG,
            CRIMSON,
            "⛔ 检测到多人模式：自动托管与读取已强制断开！",
            TEXT_PRIMARY,
        )
    } else {
        (
            Color32::from_rgba_unmultiplied(64, 46, 18, 175),
            Color32::from_rgb(138, 98, 36),
            "⚠ 仅限单人模式使用 · 请勿打开多人联机",
            AMBER_WARN,
        )
    };

    Frame::NONE
        .fill(fill)
        .stroke(Stroke::new(1.0_f32, stroke))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(Margin::symmetric(8, 4))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(text).strong().size(11.0).color(text_col));
        });
}

fn render_mp_lock_screen(ui: &mut Ui) {
    Frame::NONE
        .fill(CRIMSON_BG)
        .stroke(Stroke::new(1.5_f32, CRIMSON))
        .corner_radius(CornerRadius::same(5))
        .inner_margin(Margin::same(14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new("⛔ 多人模式保护已触发")
                    .strong()
                    .size(15.0)
                    .color(TEXT_PRIMARY),
            );
            ui.add_space(6.0);
            ui.label(
                RichText::new(
                    "本工具仅供单人模式 / 无尽模式个人展示与博弈研究使用。\n\n已自动执行：\n• 强制切回手动模式并锁定自动开关\n• 清空全部待执行指令队列\n• 停止读取对局状态\n\n请退回主菜单并进入单人模式后继续使用。",
                )
                .size(12.0)
                .color(TEXT_PRIMARY),
            );
        });
}

fn render_waiting_card(ui: &mut Ui, alpha: u8, phase: BridgePhase, endless: bool) {
    Frame::NONE
        .fill(bg_card(alpha))
        .stroke(Stroke::new(1.0_f32, HAIRLINE))
        .corner_radius(CornerRadius::same(5))
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(phase.label())
                        .strong()
                        .size(13.0)
                        .color(BRASS),
                );
                if phase != BridgePhase::Menu && phase != BridgePhase::Idle {
                    pill(
                        ui,
                        if endless {
                            "无尽模式"
                        } else {
                            "剧情模式"
                        },
                        if endless { BRASS } else { STEEL_BLUE },
                    );
                }
            });
            ui.add_space(4.0);
            ui.label(
                RichText::new(
                    "进入单人模式（剧情或无尽）开局装弹后，悬浮窗会自动识别模式并实时同步可见血量、弹匣、逻辑推断弹种与桌面道具。\n随时按 F8 切换自动托管 / 手动提示。",
                )
                .size(11.5)
                .color(TEXT_SECONDARY),
            );
        });
}

#[allow(clippy::too_many_arguments)]
fn render_live_tactical_body(
    ui: &mut Ui,
    alpha: u8,
    state: &GameState,
    solve: Option<&SolveResult>,
    phase: BridgePhase,
    endless: bool,
    double_score: i64,
    config: &AutopilotConfig,
    pending_auto: Option<&PendingAutoAction>,
    avail_player: &[String],
    avail_dealer: &[String],
    mut manual_exec_out: Option<&mut Option<WireCommand>>,
    is_demo: bool,
) {
    let slot0_prob = solve
        .map(|s| s.slot0_live_prob)
        .unwrap_or_else(|| get_true_slot0_live_prob(state));

    // A. Vitals + Mode + Prominent Shell Counters & Deduced Rack
    Frame::NONE
        .fill(bg_card(alpha))
        .stroke(Stroke::new(1.0_f32, HAIRLINE))
        .corner_radius(CornerRadius::same(5))
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                render_hp_pips(ui, "我方", state.player_hp, state.max_hp, SAGE_GREEN);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    render_hp_pips(ui, "庄家", state.dealer_hp, state.max_hp, CRIMSON);
                });
            });

            ui.add_space(5.0);
            ui.horizontal_wrapped(|ui| {
                let (mode_tag, mode_col) = if is_demo {
                    ("离线预览", TEXT_SECONDARY)
                } else if endless {
                    ("无尽模式", BRASS)
                } else {
                    ("剧情模式", STEEL_BLUE)
                };
                pill(ui, mode_tag, mode_col);
                pill(ui, phase.label(), TEXT_PRIMARY);
                if state.is_sawed {
                    pill(ui, "锯管 2伤", CRIMSON);
                }
                if state.dealer_cuff == 1 {
                    pill(ui, "庄家已铐", STEEL_BLUE);
                } else if state.dealer_cuff == 2 {
                    pill(ui, "手铐冷却", TEXT_MUTED);
                }
                if state.player_cuff == 1 {
                    pill(ui, "我方被铐", CRIMSON);
                }
                if state.wire_cut_player {
                    pill(ui, "我方剪线禁回血", CRIMSON);
                }
                if state.wire_cut_dealer {
                    pill(ui, "庄家剪线禁回血", SAGE_GREEN);
                }
                if double_score > 0 {
                    pill(ui, &format!("${}", format_money(double_score)), BRASS);
                }
            });

            ui.add_space(6.0);
            draw_shell_strip(ui, state, slot0_prob, alpha);
        });

    ui.add_space(6.0);

    // B. Decision Hero Card (Paused quietly during dealer animations!)
    Frame::NONE
        .fill(bg_card(alpha))
        .stroke(Stroke::new(
            1.2_f32,
            if pending_auto.is_some() {
                BRASS
            } else {
                HAIRLINE
            },
        ))
        .corner_radius(CornerRadius::same(5))
        .inner_margin(Margin::same(10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());

            let Some(solve) = solve else {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(if phase == BridgePhase::DealerOrAnimating {
                            "庄家回合 / 动画中 · 暂停计算"
                        } else {
                            phase.label()
                        })
                        .strong()
                        .size(12.5)
                        .color(TEXT_SECONDARY),
                    );
                });
                if let Some(p) = pending_auto {
                    let total_s = (p.execute_at - p.scheduled_at).as_secs_f32().max(0.05);
                    let elapsed_s = Instant::now()
                        .saturating_duration_since(p.scheduled_at)
                        .as_secs_f32();
                    ui.add_space(4.0);
                    ui.add(
                        ProgressBar::new((elapsed_s / total_s).clamp(0.0, 1.0))
                            .fill(BRASS)
                            .desired_height(6.0)
                            .text(RichText::new(format!("自动执行: {}", p.label)).size(10.0)),
                    );
                } else {
                    ui.add_space(2.0);
                    ui.label(
                        RichText::new("仅在我方回合/选择阶段运行求解器，轮到你出手时立即出解。")
                            .size(10.5)
                            .color(TEXT_MUTED),
                    );
                }
                return;
            };

            ui.horizontal(|ui| {
                let title = if phase == BridgePhase::StealItem {
                    "肾上腺素 · 偷取并立即生效"
                } else if config.mode == ControlMode::Auto && !is_demo {
                    "AUTO 托管决策"
                } else {
                    "最优建议"
                };
                ui.label(RichText::new(title).size(11.0).color(TEXT_SECONDARY));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let nodes_str = format_nodes(solve.nodes_visited);
                    let meta = if solve.truncated {
                        format!(
                            "深搜 D{} · {:.0}ms · {} ({}核)",
                            solve.depth_reached, solve.ms, nodes_str, solve.threads_used
                        )
                    } else {
                        format!(
                            "精确解 D{} · {:.1}ms · {}",
                            solve.depth_reached, solve.ms, nodes_str
                        )
                    };
                    ui.label(
                        RichText::new(meta)
                            .monospace()
                            .size(10.0)
                            .color(if solve.truncated {
                                AMBER_WARN
                            } else {
                                TEXT_MUTED
                            }),
                    );
                });
            });

            if let Some(top) = solve.ranked.first() {
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(&top.action.label)
                            .strong()
                            .size(17.5)
                            .color(TEXT_PRIMARY),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!("{:.1}%", top.ev * 100.0))
                                .monospace()
                                .strong()
                                .size(20.0)
                                .color(ev_color(top.ev)),
                        );
                    });
                });

                if let Some(p) = pending_auto {
                    let total_s = (p.execute_at - p.scheduled_at).as_secs_f32().max(0.05);
                    let elapsed_s = Instant::now()
                        .saturating_duration_since(p.scheduled_at)
                        .as_secs_f32();
                    let frac = (elapsed_s / total_s).clamp(0.0, 1.0);
                    ui.add_space(4.0);
                    ui.add(
                        ProgressBar::new(frac)
                            .fill(BRASS)
                            .desired_height(6.0)
                            .text(RichText::new(format!("即将自动执行: {}", p.label)).size(10.0)),
                    );
                } else if !is_demo && config.mode == ControlMode::Manual {
                    let manual_cmd = match phase {
                        BridgePhase::PlayerTurn => {
                            action_kind_to_wire_cmd(top.action.kind, avail_player, avail_dealer)
                        }
                        BridgePhase::StealItem => match top.action.kind {
                            ActionKind::Adrenaline { steal } => Some(WireCommand::StealTarget {
                                item: steal.godot_name().into(),
                            }),
                            _ => None,
                        },
                        _ => None,
                    };
                    if let Some(cmd) = manual_cmd {
                        ui.add_space(4.0);
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("单步代点此操作")
                                        .size(11.0)
                                        .color(Color32::from_rgb(20, 17, 13)),
                                )
                                .fill(BRASS_DIM)
                                .min_size(Vec2::new(ui.available_width(), 24.0)),
                            )
                            .clicked()
                        {
                            if let Some(out) = manual_exec_out.as_deref_mut() {
                                *out = Some(cmd);
                            }
                        }
                    }
                }

                if !solve.top_branches.is_empty() {
                    ui.add_space(5.0);
                    for b in solve.top_branches.iter().take(4) {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!("{} ({:.0}%)", b.name, b.prob * 100.0))
                                    .size(10.5)
                                    .color(TEXT_SECONDARY),
                            );
                            if let Some(ref fu) = b.follow_up {
                                ui.label(
                                    RichText::new(format!("→ {fu}"))
                                        .size(10.5)
                                        .color(BRASS),
                                );
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(
                                    RichText::new(format!("{:.1}%", b.val * 100.0))
                                        .monospace()
                                        .size(10.5)
                                        .color(ev_color(b.val)),
                                );
                            });
                        });
                    }
                }
            }
        });

    // C. Ranked Candidate List (Top 5)
    if let Some(solve) = solve {
        if solve.ranked.len() > 1 {
            ui.add_space(6.0);
            Frame::NONE
                .fill(bg_card(alpha))
                .stroke(Stroke::new(1.0_f32, HAIRLINE))
                .corner_radius(CornerRadius::same(5))
                .inner_margin(Margin::same(8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new("候选动作排行").size(10.5).color(TEXT_MUTED));
                    ui.add_space(4.0);
                    let top_ev = solve.ranked[0].ev;
                    for (i, r) in solve.ranked.iter().take(5).enumerate() {
                        let is_best = i == 0;
                        let delta = (r.ev - top_ev) * 100.0;
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!("#{}", i + 1))
                                    .monospace()
                                    .size(10.5)
                                    .color(if is_best { BRASS } else { TEXT_MUTED }),
                            );
                            ui.label(
                                RichText::new(&r.action.label)
                                    .size(11.5)
                                    .color(if is_best {
                                        TEXT_PRIMARY
                                    } else {
                                        TEXT_SECONDARY
                                    }),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(
                                    RichText::new(format!("{:.1}%", r.ev * 100.0))
                                        .monospace()
                                        .size(11.5)
                                        .color(if is_best {
                                            ev_color(r.ev)
                                        } else {
                                            TEXT_SECONDARY
                                        }),
                                );
                                if !is_best && delta < -0.05 {
                                    ui.label(
                                        RichText::new(format!("{delta:.1}%"))
                                            .monospace()
                                            .size(10.0)
                                            .color(TEXT_MUTED),
                                    );
                                }
                            });
                        });
                        let bar_w = ui.available_width();
                        let (bar_rect, _) =
                            ui.allocate_exact_size(Vec2::new(bar_w, 3.0), Sense::hover());
                        ui.painter().rect_filled(
                            bar_rect,
                            CornerRadius::same(1),
                            Color32::from_rgb(34, 32, 29),
                        );
                        let fill_rect = egui::Rect::from_min_size(
                            bar_rect.min,
                            Vec2::new(bar_w * (r.ev as f32).clamp(0.0, 1.0), 3.0),
                        );
                        ui.painter().rect_filled(
                            fill_rect,
                            CornerRadius::same(1),
                            if is_best {
                                BRASS
                            } else {
                                Color32::from_rgb(95, 88, 76)
                            },
                        );
                        ui.add_space(3.0);
                    }
                });
        }
    }

    // D. Compact Table Items Inventory
    ui.add_space(6.0);
    Frame::NONE
        .fill(bg_card(alpha))
        .stroke(Stroke::new(1.0_f32, HAIRLINE))
        .corner_radius(CornerRadius::same(5))
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            render_items_line(ui, "我方道具", &state.player_items, SAGE_GREEN);
            ui.add_space(3.0);
            render_items_line(ui, "庄家道具", &state.dealer_items, CRIMSON);
        });
}

fn render_hp_pips(ui: &mut Ui, label: &str, hp: u8, max_hp: u8, color: Color32) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).size(11.5).color(TEXT_SECONDARY));
        for i in 0..max_hp {
            let (rect, _) = ui.allocate_exact_size(Vec2::new(10.0, 14.0), Sense::hover());
            let filled = i < hp;
            ui.painter().rect_filled(
                rect,
                CornerRadius::same(2),
                if filled {
                    color
                } else {
                    Color32::from_rgb(38, 35, 32)
                },
            );
        }
        ui.label(
            RichText::new(format!("{hp}/{max_hp}"))
                .monospace()
                .strong()
                .size(11.5)
                .color(TEXT_PRIMARY),
        );
    });
}

fn render_items_line(ui: &mut Ui, title: &str, items: &ItemCounts, tint: Color32) {
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(title).size(10.5).color(tint));
        let mut any = false;
        for key in ItemKey::ALL {
            let c = items.get(key);
            if c > 0 {
                any = true;
                pill(ui, &format!("{}×{c}", key.short_name()), TEXT_PRIMARY);
            }
        }
        if !any {
            ui.label(RichText::new("无").size(10.5).color(TEXT_MUTED));
        }
    });
}

fn render_event_feed(ui: &mut Ui, alpha: u8, logs: &[crate::bridge::LogEntry]) {
    Frame::NONE
        .fill(bg_recessed(alpha))
        .stroke(Stroke::new(1.0_f32, HAIRLINE))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(Margin::same(6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("公平视野日志").size(10.0).color(TEXT_MUTED));
            for entry in logs.iter().rev().take(4).rev() {
                ui.label(
                    RichText::new(format!("› {}", entry.text))
                        .size(10.5)
                        .color(if entry.is_warn {
                            AMBER_WARN
                        } else {
                            TEXT_SECONDARY
                        }),
                );
            }
        });
}

fn pill(ui: &mut Ui, text: &str, color: Color32) {
    Frame::NONE
        .fill(Color32::from_rgba_unmultiplied(36, 33, 30, 210))
        .stroke(Stroke::new(1.0_f32, HAIRLINE))
        .corner_radius(CornerRadius::same(3))
        .inner_margin(Margin::symmetric(5, 1))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(10.0).color(color));
        });
}

fn ev_color(ev: f64) -> Color32 {
    if ev >= 0.999 {
        SAGE_GREEN
    } else if ev >= 0.55 {
        BRASS
    } else if ev <= 0.35 {
        CRIMSON
    } else {
        TEXT_PRIMARY
    }
}

fn format_nodes(n: usize) -> String {
    if n >= 1_000_000 {
        format!("{:.2}M节点", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}k节点", n as f64 / 1_000.0)
    } else {
        format!("{n}节点")
    }
}

fn format_money(amount: i64) -> String {
    let s = amount.abs().to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    let formatted: String = out.chars().rev().collect();
    if amount < 0 {
        format!("-{formatted}")
    } else {
        formatted
    }
}

fn make_demo_preset(idx: usize) -> GameState {
    let mut s = GameState {
        max_hp: 4,
        player_hp: 4,
        dealer_hp: 4,
        live: 1,
        blank: 1,
        known: [0; MAX_SHELLS],
        dealer_slot0: DealerSlot0::Unknown,
        is_inverted: false,
        is_sawed: false,
        dealer_cuff: 0,
        player_cuff: 0,
        turn: TurnOwner::Player,
        is_endless: true,
        wire_cut_player: false,
        wire_cut_dealer: false,
        player_items: ItemCounts::empty(),
        dealer_items: ItemCounts::empty(),
    };

    match idx {
        0 => {
            s.max_hp = 3;
            s.player_hp = 3;
            s.dealer_hp = 2;
            s.live = 3;
            s.blank = 0;
            s.player_items.set(ItemKey::Adrenaline, 1);
            s.dealer_items.set(ItemKey::Cig, 1);
        }
        1 => {
            // 逻辑确切推断演示：2实2空，手机看到第2/3发为实弹 -> 第1/4发自动标「推空」
            s.max_hp = 4;
            s.player_hp = 3;
            s.dealer_hp = 3;
            s.live = 2;
            s.blank = 2;
            s.known = [0, 1, 1, 0, 0, 0, 0, 0];
            s.player_items.set(ItemKey::Saw, 1);
        }
        2 => {
            s.max_hp = 4;
            s.player_hp = 1;
            s.dealer_hp = 2;
            s.live = 1;
            s.blank = 1;
            s.known[0] = 2;
            s.is_sawed = true;
            s.player_items.set(ItemKey::Beer, 1);
        }
        _ => {
            s.max_hp = 6;
            s.player_hp = 4;
            s.dealer_hp = 4;
            s.live = 4;
            s.blank = 4;
            for k in [
                ItemKey::Mag,
                ItemKey::Saw,
                ItemKey::Beer,
                ItemKey::Cuff,
                ItemKey::Cig,
                ItemKey::Inv,
                ItemKey::Adrenaline,
                ItemKey::Phone,
            ] {
                s.player_items.set(k, 1);
            }
            for k in [
                ItemKey::Mag,
                ItemKey::Saw,
                ItemKey::Beer,
                ItemKey::Cuff,
                ItemKey::Cig,
                ItemKey::Med,
                ItemKey::Adrenaline,
            ] {
                s.dealer_items.set(k, 1);
            }
        }
    }
    s
}
