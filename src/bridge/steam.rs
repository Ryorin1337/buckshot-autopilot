use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const STEAM_APP_ID: &str = "2835570";

/// 自动探测 Steam 正版《恶魔轮盘》可执行文件路径
pub fn detect_buckshot_exe() -> Option<PathBuf> {
    let mut libraries = Vec::new();
    if let Some(steam_root) = read_steam_path_from_registry() {
        libraries.push(steam_root.clone());
        let vdf_path = steam_root.join("steamapps").join("libraryfolders.vdf");
        if let Ok(content) = fs::read_to_string(&vdf_path) {
            for lib in parse_steam_library_paths(&content) {
                if !libraries.contains(&lib) {
                    libraries.push(lib);
                }
            }
        }
    }

    // Common fallback drives
    for fallback in [
        r"C:\Program Files (x86)\Steam",
        r"D:\Steam",
        r"D:\SteamLibrary",
        r"E:\SteamLibrary",
        r"F:\SteamLibrary",
    ] {
        let p = PathBuf::from(fallback);
        if p.exists() && !libraries.contains(&p) {
            libraries.push(p);
        }
    }

    for lib in libraries {
        let candidates = [
            lib.join("steamapps")
                .join("common")
                .join("Buckshot Roulette")
                .join("Buckshot Roulette_windows")
                .join("Buckshot Roulette.exe"),
            lib.join("steamapps")
                .join("common")
                .join("Buckshot Roulette")
                .join("Buckshot Roulette.exe"),
        ];
        for c in candidates {
            if c.is_file() {
                return Some(c);
            }
        }
    }

    None
}

fn parse_steam_library_paths(vdf: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for line in vdf.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("\"path\"") {
            let val = rest.trim().trim_matches('"').replace("\\\\", "\\");
            if !val.is_empty() {
                out.push(PathBuf::from(val));
            }
        }
    }
    out
}

#[cfg(windows)]
fn read_steam_path_from_registry() -> Option<PathBuf> {
    use windows_sys::Win32::System::Registry::{
        RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ,
    };

    let subkey: Vec<u16> = "Software\\Valve\\Steam\0".encode_utf16().collect();
    let value: Vec<u16> = "SteamPath\0".encode_utf16().collect();
    let mut buf = [0u16; 512];
    let mut byte_len: u32 = (buf.len() * 2) as u32;

    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buf.as_mut_ptr() as *mut _,
            &mut byte_len,
        )
    };
    if status != 0 {
        return None;
    }
    let u16_len = (byte_len as usize / 2).saturating_sub(1);
    let path_str = String::from_utf16_lossy(&buf[..u16_len]);
    if path_str.is_empty() {
        None
    } else {
        Some(PathBuf::from(path_str.replace('/', "\\")))
    }
}

#[cfg(not(windows))]
fn read_steam_path_from_registry() -> Option<PathBuf> {
    None
}

/// 定位随项目分发的 godot/bootstrap.gd（兼容 cargo run 与 release 单文件目录）
pub fn resolve_bootstrap_script() -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe() {
        let mut dir = exe.parent();
        for _ in 0..4 {
            if let Some(d) = dir {
                let candidate = d.join("godot").join("bootstrap.gd");
                if candidate.is_file() {
                    return Some(candidate);
                }
                dir = d.parent();
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        let candidate = cwd.join("godot").join("bootstrap.gd");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// 通过 Godot 原生 --script 零入侵启动单人游戏（不修改游戏原文件）
pub fn launch_game_with_bridge(
    exe_path: &Path,
    bootstrap_path: &Path,
    bridge_port: u16,
    use_opengl3: bool,
) -> Result<(), String> {
    if !exe_path.is_file() {
        return Err(format!("找不到游戏可执行文件：{}", exe_path.display()));
    }
    if !bootstrap_path.is_file() {
        return Err(format!("找不到桥接启动脚本：{}", bootstrap_path.display()));
    }

    let mut cmd = Command::new(exe_path);
    if let Some(dir) = exe_path.parent() {
        cmd.current_dir(dir);
    }
    if use_opengl3 {
        cmd.arg("--rendering-driver").arg("opengl3");
    }
    cmd.arg("--script")
        .arg(bootstrap_path)
        .env("BUCKSHOT_BRIDGE_PORT", bridge_port.to_string())
        .env("SteamAppId", STEAM_APP_ID)
        .env("SteamGameId", STEAM_APP_ID);

    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("启动游戏失败：{e}"))
}
