use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[path = "catalog/desk_build.rs"]
mod desk_build;
#[path = "catalog/fx_build.rs"]
mod fx_build;
#[path = "catalog/sources_build.rs"]
mod sources_build;
#[path = "catalog/text_build.rs"]
mod text_build;

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("Cargo project root"));
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo output"));
    fx_build::generate(&manifest_dir, &out);
    desk_build::generate(&manifest_dir, &out);
    sources_build::generate(&manifest_dir, &out);
    text_build::generate(&manifest_dir, &out);
    let ico_path = manifest_dir
        .join("..")
        .join("..")
        .join("assets")
        .join("brand")
        .join("voidcast-icon.ico");

    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={}", ico_path.display());

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos")
        && env::var_os("CARGO_FEATURE_GPUI_UI").is_some()
    {
        build_core_audio();
        return;
    }
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let Ok(canonical_ico) = fs::canonicalize(&ico_path) else {
        println!(
            "cargo:warning=voidcast-studio icon not found at {}",
            ico_path.display()
        );
        return;
    };

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR missing"));
    let rc_path = out_dir.join("voidcast_icon.rc");
    let ico_str = strip_win_verbatim(&canonical_ico).replace('\\', "/");
    let rc_content = windows_resources(&ico_str);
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

fn windows_resources(icon: &str) -> String {
    let product = if env::var_os("CARGO_FEATURE_GPUI_UI").is_some() {
        "VoidCast Community"
    } else {
        "VoidCast Studio"
    };
    let version = env!("CARGO_PKG_VERSION");
    let major = env!("CARGO_PKG_VERSION_MAJOR");
    let minor = env!("CARGO_PKG_VERSION_MINOR");
    let patch = env!("CARGO_PKG_VERSION_PATCH");
    // Explorer, Task Manager and Windows Installer use these fields even when
    // the developer build and the installed edition use different filenames.
    format!(
        r#"1 ICON "{icon}"
1 VERSIONINFO
FILEVERSION {major},{minor},{patch},0
PRODUCTVERSION {major},{minor},{patch},0
FILEOS 0x40004
FILETYPE 1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "CompanyName", "VoidCast\0"
      VALUE "FileDescription", "{product}\0"
      VALUE "FileVersion", "{version}.0\0"
      VALUE "InternalName", "voidcast-studio\0"
      VALUE "OriginalFilename", "{product}.exe\0"
      VALUE "ProductName", "{product}\0"
      VALUE "ProductVersion", "{version}\0"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x0409, 1200
  END
END
"#
    )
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

fn build_core_audio() {
    println!("cargo:rerun-if-env-changed=MACOSX_DEPLOYMENT_TARGET");
    let arch = match env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("aarch64") => "arm64",
        Ok("x86_64") => "x86_64",
        _ => panic!("Unsupported macOS Studio architecture"),
    };
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR missing"));
    let archive = out.join("libvoidcast_core_audio.a");
    let mut pack = Command::new("xcrun");
    pack.args(["--sdk", "macosx", "ar", "crs"]).arg(&archive);
    let sources = vec![
        ("ndi_access", "src/gpui_app/ndi_input/access_mac.m"),
        (
            "core_audio",
            "src/gpui_app/capture_input/audio/core_audio.m",
        ),
        (
            "output_audio",
            "src/gpui_app/capture_input/audio/output_audio.m",
        ),
    ];
    for (name, source) in sources {
        println!("cargo:rerun-if-changed={source}");
        let object = out.join(format!("{name}.o"));
        let status = Command::new("xcrun")
            .args(["--sdk", "macosx", "clang", "-arch", arch])
            .args(["-fobjc-arc", "-fblocks", "-O2", "-c", source, "-o"])
            .arg(&object)
            .status()
            .expect("Cannot run xcrun clang");
        assert!(status.success(), "Cannot compile {source}");
        pack.arg(object);
    }
    assert!(pack.status().expect("Cannot run xcrun ar").success());
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=voidcast_core_audio");
    for framework in [
        "AppKit",
        "AVFoundation",
        "Foundation",
        "CoreFoundation",
        "AudioToolbox",
        "CoreAudio",
        "Network",
    ] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
    println!("cargo:rustc-link-lib=objc");
}
