pub const PNG: &[u8] = include_bytes!("../assets/icon.png");

pub fn egui_icon() -> eframe::egui::IconData {
    match image::load_from_memory(PNG) {
        Ok(i) => {
            let i = i.to_rgba8();
            eframe::egui::IconData {
                width: i.width(),
                height: i.height(),
                rgba: i.into_raw(),
            }
        }
        Err(_) => eframe::egui::IconData::default(),
    }
}
