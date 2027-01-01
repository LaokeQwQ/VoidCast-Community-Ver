// Both generators emit static strings for the *target* platform. The
// inventory IDs remain stable across operating systems and saved shows.
fn video_label(value: &str) -> String {
    if !value.contains("@share") {
        return format!("{value:?}");
    }
    let mac = value
        .replace("@share2", "Syphon")
        .replace("@share", "Syphon");
    let pc = value
        .replace("@share2", "Spout 2")
        .replace("@share", "Spout");
    format!("if cfg!(target_os = \"macos\") {{ {mac:?} }} else {{ {pc:?} }}")
}
