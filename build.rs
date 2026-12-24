use std::path::PathBuf;
use std::process::Command;

fn main() {
    #[cfg(windows)]
    {
        let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
        let res = out.join("tgbotbridge_res.o");
        let status = Command::new("windres")
            .arg("-i")
            .arg("app.rc")
            .arg("-o")
            .arg(&res)
            .arg("-O")
            .arg("coff")
            .status()
            .expect("windres not found (add MinGW bin to PATH or use Tools/scripts/build.ps1)");
        if !status.success() {
            panic!("windres failed with {status}");
        }
        println!("cargo:rustc-link-arg={}", res.display());
        println!("cargo:rerun-if-changed=app.rc");
        println!("cargo:rerun-if-changed=app.manifest");
        println!("cargo:rerun-if-changed=assets/icon.ico");
    }
}
