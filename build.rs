use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/frameguardia.ico");
    println!("cargo:rerun-if-changed=assets/app.manifest");
    println!("cargo:rerun-if-changed=assets/setup.manifest");
    println!("cargo:rerun-if-changed=assets/app.rc");
    println!("cargo:rerun-if-changed=assets/setup.rc");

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
