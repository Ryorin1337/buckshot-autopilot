#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod bridge;
mod engine;
mod hotkeys;
mod ui;

use std::sync::{Arc, Mutex};

use egui::ViewportBuilder;

use bridge::{start_bridge_server, DEFAULT_BRIDGE_PORT};
use hotkeys::start_global_hotkeys;
use ui::{AutopilotApp, FULL_SIZE};

fn main() -> Result<(), eframe::Error> {
    let port = std::env::var("BUCKSHOT_BRIDGE_PORT")
        .ok()
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(DEFAULT_BRIDGE_PORT);

    let ctx_slot: Arc<Mutex<Option<egui::Context>>> = Arc::new(Mutex::new(None));
    let wake_ctx = Arc::clone(&ctx_slot);
    let repaint_cb: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        if let Some(ref c) = *wake_ctx.lock().unwrap() {
            c.request_repaint();
        }
    });

    let bridge = start_bridge_server(port, Some(Arc::clone(&repaint_cb)))
        .expect("Failed to bind local WebSocket bridge server");
    let hotkey_rx = start_global_hotkeys(repaint_cb);

    let native_options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title("Buckshot Autopilot")
            .with_inner_size(FULL_SIZE)
            .with_min_inner_size([320.0, 120.0])
            .with_position([28.0, 48.0])
            .with_transparent(true)
            .with_decorations(false)
            .with_always_on_top()
            .with_resizable(true),
        ..Default::default()
    };

    eframe::run_native(
        "Buckshot Autopilot",
        native_options,
        Box::new(move |cc| {
            *ctx_slot.lock().unwrap() = Some(cc.egui_ctx.clone());
            Ok(Box::new(AutopilotApp::new(cc, bridge, hotkey_rx)))
        }),
    )
}
