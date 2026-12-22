//! Skrivebordsappen til rust-chat: et eget vindu, tegnet med egui (ren Rust,
//! GPU-tegnet), som snakker med den samme serveren som terminalklienten.
//!
//! Kjør: `cargo run -p rust-chat-app --release`

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")] // ingen konsoll på Windows

mod app;
mod card;
mod icon;
mod media;
mod memo;
mod messages;
mod net;
mod screen;
mod sound;
mod state;
mod theme;
mod update;
mod varsel;
mod voice;

fn main() -> eframe::Result {
    // `rust-chat-app --ikon fil.png [størrelse]` skriver appikonet (til Mac-pakken).
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("--ikon") {
        let path = args.get(2).map_or("ikon.png", String::as_str);
        let size = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(1024);
        if let Err(e) = icon::write_png(path, size) {
            eprintln!("Kunne ikke skrive ikonet: {e}");
            std::process::exit(1);
        }
        return Ok(());
    }

    // Vindusstørrelse og plassering huskes, men aldri fra testvinduer.
    let remember = app::remembers_window();
    // Minstemålet oppgis i punkter, og de er større med stor tekst.
    let zoom = app::size_from(rust_chat::config::setting("zoom").as_deref()) as f32 / 100.0;

    let mut viewport = eframe::egui::ViewportBuilder::default()
        .with_title(if app::testing() {
            "Rust Chat (test)"
        } else {
            "Rust Chat"
        })
        .with_app_id("rust-chat")
        .with_inner_size([1240.0, 780.0])
        .with_min_inner_size(app::MIN_WINDOW / zoom)
        .with_icon(icon::icon_data_for(
            &rust_chat::config::setting("ikon").unwrap_or_default(),
        ));
    if cfg!(target_os = "macos") {
        // Innholdet går helt opp under trafikklysene, som i Discord og Slack.
        viewport = viewport
            .with_fullsize_content_view(true)
            .with_title_shown(false)
            .with_titlebar_shown(false);
    }
    let options = eframe::NativeOptions {
        viewport,
        // eframe flytter vinduet inn igjen hvis skjermen det stod på er borte.
        persist_window: remember,
        persistence_path: rust_chat::config::file(if remember {
            "vindu.ron"
        } else {
            "vindu-test.ron"
        }),
        ..Default::default()
    };
    eframe::run_native(
        "Rust Chat",
        options,
        Box::new(|cc| Ok(Box::new(app::ChatApp::new(cc)))),
    )
}
