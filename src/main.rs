#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
use eframe::egui;

/// Іконка вікна: маскот Damask (ковадло з очима) на темному заокругленому квадраті.
fn icon() -> egui::IconData {
    let n = 64usize;
    egui::IconData { rgba: damask_harness::gui::theme::app_icon_rgba(n), width: n as u32, height: n as u32 }
}

/// Одна копія на папку даних: дві копії перезаписували б config.json і сесії одна одної.
#[cfg(windows)]
fn single_instance() -> bool {
    if std::env::var_os("DAMASK_SNAPSHOT_DIR").filter(|v| !v.is_empty()).is_some() {
        return true;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn CreateMutexW(attr: *const std::ffi::c_void, owner: i32, name: *const u16) -> *mut std::ffi::c_void;
        fn GetLastError() -> u32;
    }
    #[link(name = "user32")]
    extern "system" {
        fn MessageBoxW(hwnd: *mut std::ffi::c_void, text: *const u16, caption: *const u16, kind: u32) -> i32;
    }
    let dir = damask_harness::config::data_dir();
    // стара збірка (MK-Harness) з тією ж текою даних — теж «вже запущено»
    let legacy = std::env::var_os("APPDATA").map(|a| std::path::PathBuf::from(a).join("MK-Harness"));
    let old_running = legacy.as_deref().map(damask_harness::config::legacy_instance_running).unwrap_or(false) || damask_harness::config::legacy_instance_running(&dir);
    let name: Vec<u16> = damask_harness::config::instance_mutex_name(damask_harness::config::INSTANCE_PREFIX, &dir).encode_utf16().chain([0]).collect();
    // хендл навмисно не закриваємо: м'ютекс живе, доки живе процес
    let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
    const ERROR_ALREADY_EXISTS: u32 = 183;
    if old_running || (!handle.is_null() && unsafe { GetLastError() } == ERROR_ALREADY_EXISTS) {
        // мова інтерфейсу ще не встановлена (GUI не запущено) — беремо її з config.json
        let lang = std::fs::read_to_string(dir.join("config.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(damask_harness::config::strip_bom(&t)).ok())
            .and_then(|v| v["ui"]["lang"].as_str().map(String::from))
            .unwrap_or_default();
        damask_harness::i18n::set(damask_harness::i18n::Lang::from_code(&lang));
        let msg = damask_harness::l!(
            "Damask Harness is already running.\nSwitch to the open window (taskbar).",
            "Damask Harness уже запущено.\nПереключись на відкрите вікно (панель задач)."
        );
        let text: Vec<u16> = msg.encode_utf16().chain([0]).collect();
        let cap: Vec<u16> = "Damask Harness".encode_utf16().chain([0]).collect();
        unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), cap.as_ptr(), 0x40) };
        return false;
    }
    true
}

#[cfg(not(windows))]
fn single_instance() -> bool {
    true
}

fn main() -> eframe::Result {
    if !single_instance() {
        return Ok(());
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Damask Harness")
            .with_inner_size([1440.0, 900.0])
            .with_min_inner_size([720.0, 540.0])
            .with_icon(icon()),
        ..Default::default()
    };
    eframe::run_native("Damask Harness", options, Box::new(|cc| Ok(Box::new(damask_harness::gui::DamaskApp::new(cc)))))
}
