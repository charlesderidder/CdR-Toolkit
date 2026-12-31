#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() -> eframe::Result<()> {
    if std::env::args().any(|arg| arg == "--verify") {
        return Ok(());
    }
    if std::env::args().any(|arg| arg == "--verify-ffmpeg") {
        cdr_toolkit::ffmpeg::path().expect("ingebouwde FFmpeg verifiëren");
        return Ok(());
    }
    if std::env::args().any(|arg| arg == "--ziggo-viewer") {
        if let Err(error) = cdr_toolkit::ziggo::viewer() {
            eprintln!("Ziggo-viewer starten mislukt: {error}");
            std::process::exit(1);
        }
        return Ok(());
    }
    if !cdr_toolkit::admin::is_admin() && cdr_toolkit::admin::relaunch_as_admin().unwrap_or(false) {
        return Ok(());
    }
    cdr_toolkit::app::run()
}
