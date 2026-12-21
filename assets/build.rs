use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn main() {
    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=assets/icon.ico");
        let _ = winresource::WindowsResource::new()
            .set_icon("assets/icon.ico")
            .compile();
    }

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        build_macos_icon();
    }
}

fn build_macos_icon() {
    println!("cargo:rerun-if-changed=assets/AppIcon.icon/icon.json");
    println!("cargo:rerun-if-changed=assets/AppIcon.icon/Assets/crop.svg");
    println!("cargo:rerun-if-changed=assets/icon.png");

    let Some(out_dir) = env::var_os("OUT_DIR").map(PathBuf::from) else {
        return;
    };
    let dest = out_dir.join("icon.png");

    if compile_app_icon(&out_dir, &dest) {
        return;
    }

    let _ = fs::copy("assets/icon.png", dest);
}

fn compile_app_icon(out_dir: &Path, dest: &Path) -> bool {
    let compiled = out_dir.join("appicon");
    let iconset = out_dir.join("AppIcon.iconset");
    let plist = out_dir.join("AppIcon.plist");

    if fs::create_dir_all(&compiled).is_err() {
        return false;
    }

    let actool_ok = Command::new("xcrun")
        .args(["actool", "assets/AppIcon.icon", "--compile"])
        .arg(&compiled)
        .args([
            "--output-format",
            "human-readable-text",
            "--output-partial-info-plist",
        ])
        .arg(&plist)
        .args([
            "--app-icon",
            "AppIcon",
            "--include-all-app-icons",
            "--enable-on-demand-resources",
            "NO",
            "--development-region",
            "en",
            "--target-device",
            "mac",
            "--minimum-deployment-target",
            "26.0",
            "--platform",
            "macosx",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());

    if !actool_ok {
        return false;
    }

    let icns = compiled.join("AppIcon.icns");
    let _ = fs::remove_dir_all(&iconset);
    let iconutil_ok = Command::new("iconutil")
        .args(["-c", "iconset"])
        .arg(&icns)
        .arg("-o")
        .arg(&iconset)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());

    if !iconutil_ok {
        return false;
    }

    let source = [
        "icon_128x128@2x.png",
        "icon_256x256.png",
        "icon_128x128.png",
    ]
    .into_iter()
    .map(|name| iconset.join(name))
    .find(|path| path.is_file());

    source.is_some_and(|path| fs::copy(path, dest).is_ok())
}
