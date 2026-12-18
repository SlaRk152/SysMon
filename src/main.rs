#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod alerts;
mod apphist;
mod collector;
mod history;
mod model;
mod settings;
mod sources;
mod ui;

fn main() -> eframe::Result {
    // Обычный запуск без прав администратора: если настроен запуск без UAC,
    // Планировщик запустит SysMon с правами, а этот процесс просто выходит.
    if let Some(code) = ui::launch::cli_setup() {
        std::process::exit(code);
    }
    if ui::launch::relay_to_elevated_task() {
        return Ok(());
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("SysMon")
            .with_inner_size([1240.0, 820.0])
            .with_min_inner_size([640.0, 420.0]),
        ..Default::default()
    };
    eframe::run_native("sysmon", options, Box::new(|cc| Ok(Box::new(ui::App::new(cc)))))
}
