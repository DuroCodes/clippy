#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod audio;
mod crop;
mod media;
mod stage;
mod timeline;
mod waveform;

use eframe::egui::{self, FontData, FontDefinitions, FontFamily};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

fn main() -> eframe::Result {
    let open = std::env::args_os().nth(1).map(PathBuf::from);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1100.0, 760.0])
            .with_min_inner_size([720.0, 480.0])
            .with_title("Clippy")
            .with_app_id("clippy")
            .with_icon(window_icon()),
        ..Default::default()
    };

    eframe::run_native(
        "Clippy",
        options,
        Box::new(move |cc| {
            cc.egui_ctx.set_fonts(system_fonts());
            Ok(Box::new(app::ClippyApp::new(open)))
        }),
    )
}

fn system_fonts() -> FontDefinitions {
    let ui = read_first(&[
        "/System/Library/Fonts/Supplemental/Arial.ttf",
        "/System/Library/Fonts/Geneva.ttf",
        "/System/Library/Fonts/SFNS.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "C:\\Windows\\Fonts\\segoeui.ttf",
    ]);

    let mono = read_first(&[
        "/System/Library/Fonts/SFNSMono.ttf",
        "/System/Library/Fonts/Supplemental/Andale Mono.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
        "C:\\Windows\\Fonts\\consola.ttf",
    ]);

    let font_data: BTreeMap<String, Arc<FontData>> = [("ui", ui), ("mono", mono)]
        .into_iter()
        .filter_map(|(name, bytes)| bytes.map(|b| (name.into(), Arc::new(FontData::from_owned(b)))))
        .collect();

    let proportional = if font_data.contains_key("ui") {
        vec!["ui".into()]
    } else {
        Vec::new()
    };
    let monospace = if font_data.contains_key("mono") {
        vec!["mono".into()]
    } else {
        proportional.clone()
    };

    FontDefinitions {
        font_data,
        families: BTreeMap::from([
            (FontFamily::Proportional, proportional),
            (FontFamily::Monospace, monospace),
        ]),
    }
}

fn read_first(paths: &[&str]) -> Option<Vec<u8>> {
    paths.iter().find_map(|path| std::fs::read(path).ok())
}

fn window_icon() -> egui::IconData {
    #[cfg(target_os = "macos")]
    if is_app_bundle() {
        return egui::IconData::default();
    }

    #[cfg(target_os = "macos")]
    let bytes: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/icon.png"));

    #[cfg(not(target_os = "macos"))]
    let bytes: &[u8] = include_bytes!("../assets/icon.png");

    eframe::icon_data::from_png_bytes(bytes).unwrap_or_default()
}

#[cfg(target_os = "macos")]
fn is_app_bundle() -> bool {
    std::env::current_exe()
        .ok()
        .and_then(|exe| {
            let macos = exe.parent()?;
            let contents = macos.parent()?;
            let bundle = contents.parent()?;
            Some(
                macos.file_name()? == "MacOS"
                    && contents.file_name()? == "Contents"
                    && bundle.extension()? == "app",
            )
        })
        .unwrap_or(false)
}
