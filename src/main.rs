#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
use eframe::egui;

/// Іконка вікна: помаранчевий заокруглений квадрат із «MK»-смугами, без зовнішніх файлів.
fn icon() -> egui::IconData {
    let n = 64usize;
    let mut rgba = vec![0u8; n * n * 4];
    for y in 0..n {
        for x in 0..n {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            // заокруглений квадрат
            let r = 14.0;
            let cx = fx.clamp(r, n as f32 - r);
            let cy = fy.clamp(r, n as f32 - r);
            let inside = (fx - cx).powi(2) + (fy - cy).powi(2) <= r * r;
            if !inside {
                continue;
            }
            // літера M зліва, K справа — стовпчики й діагоналі
            let m = (14..=19).contains(&x) && (16..48).contains(&y)
                || (29..=34).contains(&x) && (16..48).contains(&y)
                || (16..48).contains(&y) && ((fx - 14.0 - (fy - 16.0) * 0.45).abs() < 3.0 || (fx - 34.0 + (fy - 16.0) * 0.45).abs() < 3.0) && fy < 32.0;
            let k = (39..=44).contains(&x) && (16..48).contains(&y)
                || (16..48).contains(&y) && fx > 42.0 && (fx - 42.0 - (fy - 32.0).abs() * 0.55).abs() < 3.2;
            let i = (y * n + x) * 4;
            let px = if m || k { [0x14, 0x14, 0x16, 255] } else { [0xF2, 0x8A, 0x3C, 255] };
            rgba[i..i + 4].copy_from_slice(&px);
        }
    }
    egui::IconData { rgba, width: n as u32, height: n as u32 }
}

/// Одна копія на папку даних: дві копії перезаписували б config.json і сесії одна одної.
#[cfg(windows)]
fn single_instance() -> bool {
    #[link(name = "kernel32")]
    extern "system" {
        fn CreateMutexW(attr: *const std::ffi::c_void, owner: i32, name: *const u16) -> *mut std::ffi::c_void;
        fn GetLastError() -> u32;
    }
    #[link(name = "user32")]
    extern "system" {
        fn MessageBoxW(hwnd: *mut std::ffi::c_void, text: *const u16, caption: *const u16, kind: u32) -> i32;
    }
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    mk_harness::config::data_dir().to_string_lossy().to_lowercase().hash(&mut h);
    let name: Vec<u16> = format!("Local\\MK-Harness-{:x}", h.finish()).encode_utf16().chain([0]).collect();
    // хендл навмисно не закриваємо: м'ютекс живе, доки живе процес
    let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
    const ERROR_ALREADY_EXISTS: u32 = 183;
    if !handle.is_null() && unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        let text: Vec<u16> = "MK-Harness уже запущено.\nПереключись на відкрите вікно (панель задач).".encode_utf16().chain([0]).collect();
        let cap: Vec<u16> = "MK-Harness".encode_utf16().chain([0]).collect();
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
            .with_title("MK-Harness")
            .with_inner_size([1200.0, 780.0])
            .with_min_inner_size([820.0, 520.0])
            .with_icon(icon()),
        ..Default::default()
    };
    eframe::run_native("MK-Harness", options, Box::new(|cc| Ok(Box::new(mk_harness::gui::MkApp::new(cc)))))
}
