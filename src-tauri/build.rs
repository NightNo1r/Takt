use std::{env, path::PathBuf, process::Command};

fn main() {
    // Compile the small Apple framework adapter for the same deployment target as Tauri.
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        let arch = match env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
            Ok("aarch64") => "arm64",
            Ok("x86_64") => "x86_64",
            other => panic!("Unsupported macOS target {other:?}"),
        };
        let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
        println!("cargo:rerun-if-changed=src/apple/TaktApple.swift");
        println!("cargo:rerun-if-changed=src/apple/CommandShortcut.swift");
        let status = Command::new("xcrun")
            .args([
                "swiftc",
                "-swift-version",
                "5",
                "-parse-as-library",
                "-emit-library",
                "-static",
                "-target",
                &format!("{arch}-apple-macosx14.0"),
                "-module-name",
                "TaktApple",
                "src/apple/TaktApple.swift",
                "src/apple/CommandShortcut.swift",
                "-o",
            ])
            .arg(out.join("libTaktApple.a"))
            .env("CLANG_MODULE_CACHE_PATH", out.join("swift-cache"))
            .status()
            .expect("Xcode Command Line Tools required");
        assert!(status.success(), "Swift framework adapter failed to build");
        println!("cargo:rustc-link-search=native={}", out.display());
        let tool = Command::new("xcrun")
            .args(["--find", "swiftc"])
            .output()
            .unwrap();
        let swiftc = PathBuf::from(String::from_utf8_lossy(&tool.stdout).trim());
        if let Some(usr) = swiftc.parent().and_then(|p| p.parent()) {
            println!(
                "cargo:rustc-link-search=native={}",
                usr.join("lib/swift/macosx").display()
            );
        }
        println!("cargo:rustc-link-search=native=/usr/lib/swift");
        println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
        println!("cargo:rustc-link-lib=static=TaktApple");
        for framework in ["AppKit", "Foundation", "EventKit", "UserNotifications"] {
            println!("cargo:rustc-link-lib=framework={framework}");
        }
    }
    tauri_build::try_build(
        tauri_build::Attributes::new()
            .app_manifest(tauri_build::AppManifest::new().commands(&["call"])),
    )
    .expect("Tauri application manifest");
}
