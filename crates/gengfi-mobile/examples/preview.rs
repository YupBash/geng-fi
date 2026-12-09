//! The mobile interface in a phone-sized desktop window, against a running
//! engine (`GENGFI_HOME`): `cargo run -p gengfi-mobile --example preview`.

fn main() -> eframe::Result {
    let home = std::env::var_os("GENGFI_HOME").map(std::path::PathBuf::from).expect("set GENGFI_HOME");
    let files = std::env::temp_dir().join("geng-fi-mobile-preview");
    let _ = std::fs::create_dir_all(&files);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([412.0, 892.0]).with_title("Geng-fi mobile"),
        ..Default::default()
    };
    eframe::run_native(
        "Geng-fi mobile",
        options,
        Box::new(move |cc| Ok(Box::new(gengfi_mobile::MobileApp::new(cc, home, files)))),
    )
}
