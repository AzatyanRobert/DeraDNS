use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=app.rc");
    println!("cargo:rerun-if-changed=assets/app.ico");
    println!("cargo:rerun-if-changed=assets/app.manifest");
    println!("cargo:rerun-if-changed=assets/app.test.manifest");

    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let object = out.join("deradns-resources.o");
    let windres = env::var("WINDRES").unwrap_or_else(|_| "windres.exe".to_string());
    let profile = env::var("PROFILE").unwrap_or_default();
    let root = env::current_dir().unwrap();
    let template = std::fs::read_to_string("app.rc").unwrap();
    let icon_path = root
        .join("assets/app.ico")
        .to_string_lossy()
        .replace('\\', "/");
    let manifest_name = if profile == "release" {
        "assets/app.manifest"
    } else {
        "assets/app.test.manifest"
    };
    let manifest_path = root
        .join(manifest_name)
        .to_string_lossy()
        .replace('\\', "/");
    let rc_text = template
        .replace("assets/app.ico", &icon_path)
        .replace("assets/app.manifest", &manifest_path);
    let rc_path = out.join("deradns.rc");
    std::fs::write(&rc_path, rc_text).unwrap();

    let mut cmd = Command::new(&windres);
    cmd.arg("--input")
        .arg(&rc_path)
        .arg("--output")
        .arg(&object)
        .args(["--target=pe-x86-64", "--include-dir", "assets"]);
    let status = cmd.status().unwrap_or_else(|error| {
        panic!("windres is required to build DeraDNS ({error}); install MinGW binutils and add it to PATH")
    });
    assert!(status.success(), "windres failed with {status}");
    println!("cargo:rustc-link-arg={}", object.display());
}
