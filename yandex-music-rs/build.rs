use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR not set"));
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR not set"));
    let ico_path = manifest_dir.join("assets").join("icon.ico");
    let ico_escaped = ico_path.to_string_lossy().replace('\\', "/");

    let rc_content = format!(
        "1 ICON \"{ico_escaped}\"\n\
         1 VERSIONINFO\n\
         FILEVERSION 5,113,2,0\n\
         PRODUCTVERSION 5,113,2,0\n\
         FILEOS 0x40004\n\
         FILETYPE 0x1\n\
         BEGIN\n\
           BLOCK \"StringFileInfo\"\n\
           BEGIN\n\
             BLOCK \"040904B0\"\n\
             BEGIN\n\
               VALUE \"FileDescription\", \"Yandex Music (Rust WebView2 Host)\"\n\
               VALUE \"FileVersion\", \"5.113.2.0\"\n\
               VALUE \"ProductName\", \"Yandex Music (Rust)\"\n\
               VALUE \"ProductVersion\", \"5.113.2.0\"\n\
             END\n\
           END\n\
           BLOCK \"VarFileInfo\"\n\
           BEGIN\n\
             VALUE \"Translation\", 0x0409, 1200\n\
           END\n\
         END\n"
    );

    let rc_path = out_dir.join("app.rc");
    let obj_path = out_dir.join("app_res.o");
    fs::write(&rc_path, rc_content).expect("Failed to write app.rc");

    let status = Command::new("windres")
        .arg("-i")
        .arg(&rc_path)
        .arg("-O")
        .arg("coff")
        .arg("-o")
        .arg(&obj_path)
        .status()
        .expect("Failed to execute windres");

    assert!(status.success(), "windres failed with status {status}");
    println!("cargo:rustc-link-arg-bins={}", obj_path.display());
}
