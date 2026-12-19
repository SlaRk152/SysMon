// Встраивает значок, манифест (Common Controls v6, DPI, UTF-8) и сведения о версии в .exe (MSVC и GNU).
fn main() {
    println!("cargo:rerun-if-changed=res/sysmon.rc");
    println!("cargo:rerun-if-changed=res/sysmon.manifest");
    println!("cargo:rerun-if-changed=res/sysmon.ico");
    let target = std::env::var("TARGET").unwrap_or_default();
    if !target.contains("windows") {
        return;
    }
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    if target.contains("msvc") {
        // MSVC: rc.exe из Windows SDK собирает тот же .rc (манифест + сведения о версии).
        embed_resource::compile("res/sysmon.rc", embed_resource::NONE).manifest_required().unwrap();
        return;
    }
    if target.contains("gnu") {
        let windres = if cfg!(windows) { "windres".to_string() } else { "x86_64-w64-mingw32-windres".to_string() };
        let obj = out.join("sysmon_res.o");
        let ok = std::process::Command::new(&windres)
            .args(["--input", "res/sysmon.rc", "--output-format=coff", "--output"])
            .arg(&obj)
            .args(["--include-dir", "res"])
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if ok {
            println!("cargo:rustc-link-arg-bins={}", obj.display());
        } else {
            println!("cargo:warning=windres не найден: манифест не встроен");
        }
    }
}
