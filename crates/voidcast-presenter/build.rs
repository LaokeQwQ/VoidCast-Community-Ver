use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap_or_default());
    let ico_path = manifest_dir
        .join("..")
        .join("..")
        .join("assets")
        .join("brand")
        .join("voidcast-icon.ico");

    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={}", ico_path.display());

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let Ok(canonical_ico) = fs::canonicalize(&ico_path) else {
        println!(
            "cargo:warning=voidcast-presenter icon not found at {}",
            ico_path.display()
        );
        return;
    };

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR missing"));
    let rc_path = out_dir.join("voidcast_icon.rc");
    let ico_str = strip_win_verbatim(&canonical_ico).replace('\\', "/");
    let rc_content = format!("1 ICON \"{ico_str}\"\n");
    if let Err(err) = fs::write(&rc_path, rc_content) {
        println!("cargo:warning=failed to write {}: {err}", rc_path.display());
        return;
    }

    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let res_obj = out_dir.join("voidcast_icon.o");
    let res_file = out_dir.join("voidcast_icon.res");

    let compiled = if target_env == "msvc" {
        try_rc(&rc_path, &res_file).or_else(|| try_windres(&rc_path, &res_obj))
    } else {
        try_windres(&rc_path, &res_obj).or_else(|| try_rc(&rc_path, &res_file))
    };

    if let Some(artifact) = compiled {
        println!("cargo:rustc-link-arg-bins={}", artifact.display());
    } else {
        println!("cargo:warning=neither windres nor rc.exe found; skipping EXE icon embed");
    }
}

fn strip_win_verbatim(path: &Path) -> String {
    let s = path.to_string_lossy();
    s.strip_prefix(r"\\?\").unwrap_or(&s).to_string()
}

fn try_windres(rc_path: &Path, out_obj: &Path) -> Option<PathBuf> {
    let status = Command::new("windres")
        .arg(rc_path)
        .arg("-O")
        .arg("coff")
        .arg("-o")
        .arg(out_obj)
        .status()
        .ok()?;
    if status.success() && out_obj.exists() {
        Some(out_obj.to_path_buf())
    } else {
        None
    }
}

fn try_rc(rc_path: &Path, out_res: &Path) -> Option<PathBuf> {
    let status = Command::new("rc.exe")
        .arg("/nologo")
        .arg("/fo")
        .arg(out_res)
        .arg(rc_path)
        .status()
        .ok()?;
    if status.success() && out_res.exists() {
        Some(out_res.to_path_buf())
    } else {
        None
    }
}
