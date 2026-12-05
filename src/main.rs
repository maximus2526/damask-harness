use mk_harness::config;

fn main() -> eframe::Result {
    let _ = config::Config::default(); // перевірка доступу до APPDATA
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([900.0, 640.0])
            .with_min_inner_size([640.0, 400.0]),
        ..Default::default()
    };
    eframe::run_native(
        "MK-Harness",
        options,
        Box::new(|cc| Ok(Box::new(mk_harness::gui::MkApp::new(cc)))),
    )
}
