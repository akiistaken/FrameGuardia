use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/frameguardia.ico");
    println!("cargo:rerun-if-changed=assets/app.manifest");
    println!("cargo:rerun-if-changed=assets/setup.manifest");
    println!("cargo:rerun-if-changed=assets/app.rc");
    println!("cargo:rerun-if-changed=assets/setup.rc");

    // Stamp the binary with its source commit so the startup log can tell
    // stale installs apart from fresh builds.
    let git_hash = Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "nogit".to_string());
    println!("cargo:rustc-env=FG_GIT_HASH={git_hash}");
    // Re-run when HEAD moves so the stamp never goes stale across commits.
    let manifest_dir0 = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let git_dir = manifest_dir0.join(".git");
    println!("cargo:rerun-if-changed={}", git_dir.join("HEAD").display());
    if let Ok(head) = std::fs::read_to_string(git_dir.join("HEAD")) {
        if let Some(reff) = head.trim().strip_prefix("ref: ") {
            println!(
                "cargo:rerun-if-changed={}",
                git_dir.join(reff).display()
            );
        }
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let assets = manifest_dir.join("assets");

    compile_res(&assets, "app.rc", &out_dir.join("app_res.o"), "frameguardia");
    compile_res(&assets, "setup.rc", &out_dir.join("setup_res.o"), "frameguardia-setup");
}

fn compile_res(assets: &Path, rc_name: &str, out_obj: &Path, bin_name: &str) {
    let rc_path = assets.join(rc_name);
    if !rc_path.is_file() {
        return;
    }
    let status = Command::new("windres")
        .current_dir(assets)
        .args([
            "-I",
            ".",
            "-i",
            rc_name,
            "-o",
            out_obj.to_string_lossy().as_ref(),
            "-O",
            "coff",
        ])
        .status()
        .expect("Failed to execute windres");

    assert!(status.success(), "windres failed on {rc_name}");
    println!("cargo::rustc-link-arg-bin={bin_name}={}", out_obj.display());
}
