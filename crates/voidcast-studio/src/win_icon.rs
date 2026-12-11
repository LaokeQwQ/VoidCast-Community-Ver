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

    #[cfg(feature = "gpui-ui")]
    mod capture {
        use super::{Bool, EnumThreadWindows, GetCurrentThreadId, Hwnd};
        use std::ffi::c_void;

        #[repr(C)]
        #[derive(Default, Clone, Copy)]
        struct Rect {
            left: i32,
            top: i32,
            right: i32,
            bottom: i32,
        }

        #[repr(C)]
        struct BitmapInfoHeader {
            bi_size: u32,
            bi_width: i32,
            bi_height: i32,
            bi_planes: u16,
            bi_bit_count: u16,
            bi_compression: u32,
            bi_size_image: u32,
            bi_x_pels_per_meter: i32,
            bi_y_pels_per_meter: i32,
            bi_clr_used: u32,
            bi_clr_important: u32,
        }

        const SRCCOPY: u32 = 0x00CC0020;
        const BI_RGB: u32 = 0;
        const DIB_RGB_COLORS: u32 = 0;
        const DWMWA_EXTENDED_FRAME_BOUNDS: u32 = 9;
        const PW_RENDERFULLCONTENT: u32 = 2;

        #[link(name = "user32")]
        extern "system" {
            fn IsWindowVisible(hwnd: Hwnd) -> Bool;
            fn GetWindowRect(hwnd: Hwnd, lp_rect: *mut Rect) -> Bool;
            fn SetForegroundWindow(hwnd: Hwnd) -> Bool;
            fn PrintWindow(hwnd: Hwnd, hdc_blt: *mut c_void, n_flags: u32) -> Bool;
            fn GetDC(hwnd: Hwnd) -> *mut c_void;
            fn ReleaseDC(hwnd: Hwnd, hdc: *mut c_void) -> i32;
        }

        #[link(name = "dwmapi")]
        extern "system" {
            fn DwmGetWindowAttribute(
                hwnd: Hwnd,
                dw_attribute: u32,
                pv_attribute: *mut c_void,
                cb_attribute: u32,
            ) -> i32;
        }

        #[link(name = "gdi32")]
        extern "system" {
            fn CreateCompatibleDC(hdc: *mut c_void) -> *mut c_void;
            fn DeleteDC(hdc: *mut c_void) -> Bool;
            fn CreateCompatibleBitmap(hdc: *mut c_void, cx: i32, cy: i32) -> *mut c_void;
            fn SelectObject(hdc: *mut c_void, h: *mut c_void) -> *mut c_void;
            fn DeleteObject(ho: *mut c_void) -> Bool;
            fn BitBlt(
                hdc: *mut c_void,
                x: i32,
                y: i32,
                cx: i32,
                cy: i32,
                hdc_src: *mut c_void,
                x1: i32,
                y1: i32,
                rop: u32,
            ) -> Bool;
            fn GetDIBits(
                hdc: *mut c_void,
                hbm: *mut c_void,
                start: u32,
                c_lines: u32,
                lpv_bits: *mut c_void,
                lpbmi: *mut BitmapInfoHeader,
                usage: u32,
            ) -> i32;
        }

        unsafe extern "system" fn find_visible_hwnd(hwnd: Hwnd, lparam: isize) -> Bool {
            if unsafe { IsWindowVisible(hwnd) } != 0 {
                let mut r = Rect::default();
                if unsafe { GetWindowRect(hwnd, &mut r) } != 0
                    && (r.right - r.left) >= 800
                    && (r.bottom - r.top) >= 500
                {
                    let out = unsafe { &mut *(lparam as *mut Hwnd) };
                    *out = hwnd;
                    return 0;
                }
            }
            1
        }

        pub fn capture_current_thread_window_png(path: &str) -> Result<(), String> {
            unsafe {
                let mut hwnd: Hwnd = std::ptr::null_mut();
                EnumThreadWindows(
                    GetCurrentThreadId(),
                    find_visible_hwnd,
                    (&mut hwnd as *mut Hwnd) as isize,
                );
                if hwnd.is_null() {
                    return Err("no visible studio HWND found (>=800x500)".to_string());
                }
                SetForegroundWindow(hwnd);

                let mut rect = Rect::default();
                let dwm_hr = DwmGetWindowAttribute(
                    hwnd,
                    DWMWA_EXTENDED_FRAME_BOUNDS,
                    (&mut rect as *mut Rect).cast(),
                    std::mem::size_of::<Rect>() as u32,
                );
                if dwm_hr != 0 {
                    GetWindowRect(hwnd, &mut rect);
                }

                let mut w_rect = Rect::default();
                GetWindowRect(hwnd, &mut w_rect);
                let full_w = (w_rect.right - w_rect.left).max(1);
                let full_h = (w_rect.bottom - w_rect.top).max(1);
                let crop_x = (rect.left - w_rect.left).max(0);
                let crop_y = (rect.top - w_rect.top).max(0);
                let w = (rect.right - rect.left).clamp(1, full_w);
                let h = (rect.bottom - rect.top).clamp(1, full_h);

                let screen_dc = GetDC(std::ptr::null_mut());
                if screen_dc.is_null() {
                    return Err("GetDC(NULL) failed".to_string());
                }
                let full_dc = CreateCompatibleDC(screen_dc);
                let full_bmp = CreateCompatibleBitmap(screen_dc, full_w, full_h);
                let old_full = SelectObject(full_dc, full_bmp);
                let pw_ok = PrintWindow(hwnd, full_dc, PW_RENDERFULLCONTENT) != 0;

                let mem_dc = CreateCompatibleDC(screen_dc);
                let bmp = CreateCompatibleBitmap(screen_dc, w, h);
                let old = SelectObject(mem_dc, bmp);
                if pw_ok {
                    BitBlt(mem_dc, 0, 0, w, h, full_dc, crop_x, crop_y, SRCCOPY);
                } else {
                    BitBlt(mem_dc, 0, 0, w, h, screen_dc, rect.left, rect.top, SRCCOPY);
                }
                SelectObject(full_dc, old_full);
                DeleteObject(full_bmp);
                DeleteDC(full_dc);
                SelectObject(mem_dc, old);

                let mut bmi = BitmapInfoHeader {
                    bi_size: std::mem::size_of::<BitmapInfoHeader>() as u32,
                    bi_width: w,
                    bi_height: -h,
                    bi_planes: 1,
                    bi_bit_count: 32,
                    bi_compression: BI_RGB,
                    bi_size_image: 0,
                    bi_x_pels_per_meter: 0,
                    bi_y_pels_per_meter: 0,
                    bi_clr_used: 0,
                    bi_clr_important: 0,
                };
                let mut bgra = vec![0u8; (w as usize) * (h as usize) * 4];
                let rows = GetDIBits(
                    mem_dc,
                    bmp,
                    0,
                    h as u32,
                    bgra.as_mut_ptr().cast(),
                    &mut bmi,
                    DIB_RGB_COLORS,
                );
                DeleteObject(bmp);
                DeleteDC(mem_dc);
                ReleaseDC(std::ptr::null_mut(), screen_dc);

                if rows == 0 {
                    return Err("GetDIBits returned 0".to_string());
                }

                let mut rgb = Vec::with_capacity((w as usize) * (h as usize) * 3);
                for px in bgra.as_chunks::<4>().0 {
                    rgb.push(px[2]);
                    rgb.push(px[1]);
                    rgb.push(px[0]);
                }
                let img = image::RgbImage::from_raw(w as u32, h as u32, rgb)
                    .ok_or_else(|| "failed to build RgbImage".to_string())?;
                if let Some(parent) = std::path::Path::new(path).parent() {
                    if !parent.as_os_str().is_empty() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                }
                img.save(path).map_err(|e| e.to_string())
            }
        }
    }

    #[cfg(feature = "gpui-ui")]
    pub use capture::capture_current_thread_window_png;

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

#[cfg(all(target_os = "windows", feature = "gpui-ui"))]
pub use imp::capture_current_thread_window_png;

#[cfg(not(target_os = "windows"))]
pub fn apply_current_thread_window_icons() {}
