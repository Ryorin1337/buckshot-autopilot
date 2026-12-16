use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::thread;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HotkeyEvent {
    ToggleAutoManual,
    ToggleClickThrough,
    ToggleVisibility,
}

pub fn start_global_hotkeys(on_wake: Arc<dyn Fn() + Send + Sync>) -> Receiver<HotkeyEvent> {
    let (tx, rx) = mpsc::channel();

    #[cfg(windows)]
    {
        let _ = thread::Builder::new()
            .name("buckshot-global-hotkeys".into())
            .spawn(move || {
                use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
                    RegisterHotKey, UnregisterHotKey, VK_F10, VK_F8, VK_F9,
                };
                use windows_sys::Win32::UI::WindowsAndMessaging::{
                    GetMessageW, MSG, WM_HOTKEY,
                };

                unsafe {
                    let _ = RegisterHotKey(std::ptr::null_mut(), 1, 0, VK_F8 as u32);
                    let _ = RegisterHotKey(std::ptr::null_mut(), 2, 0, VK_F9 as u32);
                    let _ = RegisterHotKey(std::ptr::null_mut(), 3, 0, VK_F10 as u32);

                    let mut msg: MSG = std::mem::zeroed();
                    while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                        if msg.message == WM_HOTKEY {
                            let ev = match msg.wParam {
                                1 => Some(HotkeyEvent::ToggleAutoManual),
                                2 => Some(HotkeyEvent::ToggleClickThrough),
                                3 => Some(HotkeyEvent::ToggleVisibility),
                                _ => None,
                            };
                            if let Some(event) = ev {
                                if tx.send(event).is_err() {
                                    break;
                                }
                                on_wake();
                            }
                        }
                    }

                    let _ = UnregisterHotKey(std::ptr::null_mut(), 1);
                    let _ = UnregisterHotKey(std::ptr::null_mut(), 2);
                    let _ = UnregisterHotKey(std::ptr::null_mut(), 3);
                }
            });
    }

    #[cfg(not(windows))]
    {
        let _ = (tx, on_wake);
    }

    rx
}
