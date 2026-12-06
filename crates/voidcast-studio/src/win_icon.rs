//! Live Windows HWND Titlebar & Taskbar Icon setter (`#[cfg(target_os = "windows")]`).
//!
//! Zero extra crate dependencies: parses the embedded `voidcast-icon.ico` directly,
//! constructs 16x16 (`ICON_SMALL`) and 32x32/48x48 (`ICON_BIG`) `HICON` handles via
//! `CreateIconFromResourceEx`, and applies them to every window on the current UI
//! thread via `EnumThreadWindows` + `SendMessageW(WM_SETICON, ...)`.

#[cfg(target_os = "windows")]
mod imp {
    use std::ffi::c_void;
    use std::sync::OnceLock;

    const EMBEDDED_ICO: &[u8] = include_bytes!("../../../assets/brand/voidcast-icon.ico");

    const WM_SETICON: u32 = 0x0080;
    const ICON_SMALL: usize = 0;
    const ICON_BIG: usize = 1;
    const GCLP_HICON: i32 = -14;
    const GCLP_HICONSM: i32 = -34;
    const ICON_RESOURCE_VERSION: u32 = 0x0003_0000;

    type Hwnd = *mut c_void;
    type Hicon = *mut c_void;
    type Bool = i32;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentThreadId() -> u32;
    }

    #[link(name = "user32")]
    extern "system" {
        fn CreateIconFromResourceEx(
            presbits: *const u8,
            dw_res_size: u32,
            f_icon: Bool,
            dw_ver: u32,
            cx_desired: i32,
            cy_desired: i32,
            flags: u32,
        ) -> Hicon;
        fn EnumThreadWindows(
            dw_thread_id: u32,
            lpfn: unsafe extern "system" fn(Hwnd, isize) -> Bool,
            lparam: isize,
        ) -> Bool;
        fn SendMessageW(hwnd: Hwnd, msg: u32, wparam: usize, lparam: isize) -> isize;
        fn SetClassLongPtrW(hwnd: Hwnd, n_index: i32, dw_new_long: isize) -> isize;
    }

    #[derive(Debug, Clone, Copy)]
    pub struct IcoEntry<'a> {
        pub size: u16,
        pub data: &'a [u8],
    }

    /// Parses ICO directory entries from raw `.ico` bytes.
    pub fn parse_ico_entries(ico: &[u8]) -> Vec<IcoEntry<'_>> {
        if ico.len() < 6 {
            return Vec::new();
        }
        let reserved = u16::from_le_bytes([ico[0], ico[1]]);
        let ico_type = u16::from_le_bytes([ico[2], ico[3]]);
        let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
        if reserved != 0 || ico_type != 1 || count == 0 {
            return Vec::new();
        }
        let dir_end = 6usize.saturating_add(count * 16);
        if ico.len() < dir_end {
            return Vec::new();
        }

        let mut entries = Vec::with_capacity(count);
        for i in 0..count {
            let base = 6 + i * 16;
            let w_byte = ico[base];
            let h_byte = ico[base + 1];
            let w = if w_byte == 0 { 256u16 } else { u16::from(w_byte) };
            let h = if h_byte == 0 { 256u16 } else { u16::from(h_byte) };
            let size_bytes = u32::from_le_bytes([
                ico[base + 8],
                ico[base + 9],
                ico[base + 10],
                ico[base + 11],
            ]) as usize;
            let offset = u32::from_le_bytes([
                ico[base + 12],
                ico[base + 13],
                ico[base + 14],
                ico[base + 15],
            ]) as usize;

            if let Some(end) = offset.checked_add(size_bytes) {
                if end <= ico.len() && size_bytes > 0 {
                    entries.push(IcoEntry {
                        size: w.max(h),
                        data: &ico[offset..end],
                    });
                }
            }
        }
        entries
    }

    fn pick_best_entry<'a>(entries: &[IcoEntry<'a>], target: u16) -> Option<IcoEntry<'a>> {
        entries
            .iter()
            .copied()
            .min_by_key(|e| e.size.abs_diff(target))
    }

    struct CachedIcons {
        small: usize,
        big: usize,
    }

    static CACHED_ICONS: OnceLock<CachedIcons> = OnceLock::new();

    fn get_or_create_icons() -> &'static CachedIcons {
        CACHED_ICONS.get_or_init(|| {
            let entries = parse_ico_entries(EMBEDDED_ICO);
            let small_entry = pick_best_entry(&entries, 16);
            let big_entry = pick_best_entry(&entries, 48).or_else(|| pick_best_entry(&entries, 32));

            let small = small_entry
                .and_then(|e| unsafe {
                    let h = CreateIconFromResourceEx(
                        e.data.as_ptr(),
                        e.data.len() as u32,
                        1,
                        ICON_RESOURCE_VERSION,
                        16,
                        16,
                        0,
                    );
                    if h.is_null() { None } else { Some(h as usize) }
                })
                .unwrap_or(0);

            let big = big_entry
                .and_then(|e| unsafe {
                    let sz = i32::from(e.size.clamp(32, 48));
                    let h = CreateIconFromResourceEx(
                        e.data.as_ptr(),
                        e.data.len() as u32,
                        1,
                        ICON_RESOURCE_VERSION,
                        sz,
                        sz,
                        0,
                    );
                    if h.is_null() { None } else { Some(h as usize) }
                })
                .unwrap_or(0);

            CachedIcons { small, big }
        })
    }

    unsafe extern "system" fn apply_icon_to_hwnd(hwnd: Hwnd, lparam: isize) -> Bool {
        let icons = unsafe { &*(lparam as *const CachedIcons) };
        if icons.small != 0 {
            unsafe {
                SendMessageW(hwnd, WM_SETICON, ICON_SMALL, icons.small as isize);
                SetClassLongPtrW(hwnd, GCLP_HICONSM, icons.small as isize);
            }
        }
        if icons.big != 0 {
            unsafe {
                SendMessageW(hwnd, WM_SETICON, ICON_BIG, icons.big as isize);
                SetClassLongPtrW(hwnd, GCLP_HICON, icons.big as isize);
            }
        }
        1
    }

    /// Applies the embedded VoidCast `HICON` handles (`ICON_SMALL` + `ICON_BIG`) to
    /// all top-level windows belonging to the calling UI thread.
    pub fn apply_current_thread_window_icons() {
        let icons = get_or_create_icons();
        if icons.small == 0 && icons.big == 0 {
            return;
        }
        unsafe {
            let tid = GetCurrentThreadId();
            EnumThreadWindows(tid, apply_icon_to_hwnd, (icons as *const CachedIcons) as isize);
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn embedded_ico_has_six_sizes_and_creates_hicons() {
            let entries = parse_ico_entries(EMBEDDED_ICO);
            assert_eq!(entries.len(), 6, "expected 6 sizes in voidcast-icon.ico");
            let icons = get_or_create_icons();
            assert_ne!(icons.small, 0, "ICON_SMALL HICON creation failed");
            assert_ne!(icons.big, 0, "ICON_BIG HICON creation failed");
        }
    }
}

#[cfg(target_os = "windows")]
pub use imp::apply_current_thread_window_icons;

#[cfg(not(target_os = "windows"))]
pub fn apply_current_thread_window_icons() {}
