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
            let w = if w_byte == 0 {
                256u16
            } else {
                u16::from(w_byte)
            };
            let h = if h_byte == 0 {
                256u16
            } else {
                u16::from(h_byte)
            };
            let size_bytes =
                u32::from_le_bytes([ico[base + 8], ico[base + 9], ico[base + 10], ico[base + 11]])
                    as usize;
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
                    if h.is_null() {
                        None
                    } else {
                        Some(h as usize)
                    }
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
                    if h.is_null() {
                        None
                    } else {
                        Some(h as usize)
                    }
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
            EnumThreadWindows(
                tid,
                apply_icon_to_hwnd,
                (icons as *const CachedIcons) as isize,
            );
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

        const BI_RGB: u32 = 0;
        const DIB_RGB_COLORS: u32 = 0;
        const DWMWA_EXTENDED_FRAME_BOUNDS: u32 = 9;
        const PW_RENDERFULLCONTENT: u32 = 2;

        #[link(name = "user32")]
        extern "system" {
            fn GetWindowRect(hwnd: Hwnd, lp_rect: *mut Rect) -> Bool;
            fn GetSystemMetrics(index: i32) -> i32;
            fn SetWindowPos(
                hwnd: Hwnd,
                insert_after: Hwnd,
                x: i32,
                y: i32,
                cx: i32,
                cy: i32,
                flags: u32,
            ) -> Bool;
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

        unsafe extern "system" fn find_studio_hwnd(hwnd: Hwnd, lparam: isize) -> Bool {
            // Automated captures can be launched hidden. Visibility is not a
            // requirement of PrintWindow; never activate the test window.
            let mut r = Rect::default();
            if unsafe { GetWindowRect(hwnd, &mut r) } != 0
                && (r.right - r.left) >= 800
                && (r.bottom - r.top) >= 500
            {
                let out = unsafe { &mut *(lparam as *mut Hwnd) };
                *out = hwnd;
                return 0;
            }
            1
        }

        /// GPUI's DirectComposition swapchain is not painted when the host
        /// requests SW_HIDE. Let DWM render only this application's HWND beyond
        /// all displays. Keep it at the back and never activate the window.
        pub fn prepare_studio_capture() {
            const SM_XVIRTUALSCREEN: i32 = 76;
            const SM_CXVIRTUALSCREEN: i32 = 78;
            const SWP_NOSIZE: u32 = 1;
            const SWP_NOACTIVATE: u32 = 0x10;
            const SWP_SHOWWINDOW: u32 = 0x40;
            let mut hwnd: Hwnd = std::ptr::null_mut();
            unsafe {
                EnumThreadWindows(
                    GetCurrentThreadId(),
                    find_studio_hwnd,
                    (&mut hwnd as *mut Hwnd) as isize,
                );
                if !hwnd.is_null() {
                    let right =
                        GetSystemMetrics(SM_XVIRTUALSCREEN) + GetSystemMetrics(SM_CXVIRTUALSCREEN);
                    if right > 0 {
                        let bottom = std::ptr::without_provenance_mut(1);
                        SetWindowPos(
                            hwnd,
                            bottom,
                            right + 32,
                            0,
                            0,
                            0,
                            SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                        );
                    }
                }
            }
        }

        // A capture is limited to one of this Studio thread's windows. Never
        // sample the desktop, even when PrintWindow fails or another app is
        // covering the UI. Release the bitmap before reading it with GetDIBits.
        fn read_window(hwnd: Hwnd, width: i32, height: i32) -> Result<Vec<u8>, String> {
            if width <= 0 || height <= 0 || width as i64 * height as i64 > 64 * 1024 * 1024 {
                return Err("Invalid Studio capture dimensions".into());
            }
            let mut bgra = vec![0; width as usize * height as usize * 4];
            let mut info = BitmapInfoHeader {
                bi_size: std::mem::size_of::<BitmapInfoHeader>() as u32,
                bi_width: width,
                bi_height: -height,
                bi_planes: 1,
                bi_bit_count: 32,
                bi_compression: BI_RGB,
                bi_size_image: 0,
                bi_x_pels_per_meter: 0,
                bi_y_pels_per_meter: 0,
                bi_clr_used: 0,
                bi_clr_important: 0,
            };
            // No early returns once we own the scratch objects.
            unsafe {
                let source = GetDC(hwnd);
                if source.is_null() {
                    return Err("GetDC(Studio) failed".into());
                }
                let dc = CreateCompatibleDC(source);
                let bitmap = CreateCompatibleBitmap(source, width, height);
                ReleaseDC(hwnd, source);
                let mut rows = 0;
                if !dc.is_null() && !bitmap.is_null() {
                    let old = SelectObject(dc, bitmap);
                    if !old.is_null() && old as isize != -1 {
                        let printed = PrintWindow(hwnd, dc, PW_RENDERFULLCONTENT);
                        let unselected = SelectObject(dc, old) == bitmap;
                        if printed != 0 && unselected {
                            rows = GetDIBits(
                                dc,
                                bitmap,
                                0,
                                height as u32,
                                bgra.as_mut_ptr().cast(),
                                &mut info,
                                DIB_RGB_COLORS,
                            );
                        }
                    }
                }
                if !dc.is_null() {
                    DeleteDC(dc);
                }
                if !bitmap.is_null() {
                    DeleteObject(bitmap);
                }
                if rows != height {
                    return Err("Studio did not return a complete window image".into());
                }
            }
            Ok(bgra)
        }

        fn publish(path: &std::path::Path, image: &image::RgbImage) -> Result<(), String> {
            if !path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
                || !crate::resolume::plain_path(path)
                || path.exists()
            {
                return Err("Expected a new local .png file without links".into());
            }
            let path = std::path::absolute(path).map_err(|e| e.to_string())?;
            let parent = path.parent().ok_or("Invalid capture directory")?;
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            let mut temp = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
            image
                .write_to(temp.as_file_mut(), image::ImageFormat::Png)
                .map_err(|e| e.to_string())?;
            temp.as_file().sync_all().map_err(|e| e.to_string())?;
            temp.persist_noclobber(path)
                .map_err(|e| e.error.to_string())?;
            Ok(())
        }

        pub fn capture_current_thread_window_png(path: &str) -> Result<(), String> {
            let mut hwnd: Hwnd = std::ptr::null_mut();
            let mut full = Rect::default();
            let mut bounds = Rect::default();
            unsafe {
                EnumThreadWindows(
                    GetCurrentThreadId(),
                    find_studio_hwnd,
                    (&mut hwnd as *mut Hwnd) as isize,
                );
                if hwnd.is_null() || GetWindowRect(hwnd, &mut full) == 0 {
                    return Err("No Studio window found (>=800x500)".into());
                }
                if DwmGetWindowAttribute(
                    hwnd,
                    DWMWA_EXTENDED_FRAME_BOUNDS,
                    (&mut bounds as *mut Rect).cast(),
                    std::mem::size_of::<Rect>() as u32,
                ) != 0
                {
                    bounds = full;
                }
            }
            let width = full.right - full.left;
            let height = full.bottom - full.top;
            let pixels = read_window(hwnd, width, height)?;
            let left = (bounds.left - full.left).max(0);
            let top = (bounds.top - full.top).max(0);
            let right = (bounds.right - full.left).min(width);
            let bottom = (bounds.bottom - full.top).min(height);
            if left >= right || top >= bottom {
                return Err("Invalid Studio crop bounds".into());
            }
            let img =
                image::RgbImage::from_fn((right - left) as u32, (bottom - top) as u32, |x, y| {
                    let i = 4
                        * ((y as usize + top as usize) * width as usize
                            + x as usize
                            + left as usize);
                    image::Rgb([pixels[i + 2], pixels[i + 1], pixels[i]])
                });
            if img.as_raw().iter().all(|&v| v == 0) {
                return Err("Empty Studio window capture".into());
            }
            publish(std::path::Path::new(path), &img)
        }

        #[cfg(test)]
        #[test]
        fn capture_creates_new_png_only() {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("one.png");
            let img = image::RgbImage::from_pixel(2, 3, image::Rgb([32, 45, 78]));
            publish(&path, &img).unwrap();
            assert_eq!(img, image::open(&path).unwrap().to_rgb8());
            assert!(publish(&path, &image::RgbImage::new(10, 10)).is_err());
            assert_eq!(img, image::open(&path).unwrap().to_rgb8());
            assert!(publish(&path.with_extension("txt"), &img).is_err());
            assert_eq!(1, dir.path().read_dir().unwrap().count());
        }
    }

    #[cfg(feature = "gpui-ui")]
    pub use capture::{capture_current_thread_window_png, prepare_studio_capture};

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
pub use imp::{capture_current_thread_window_png, prepare_studio_capture};

#[cfg(not(target_os = "windows"))]
pub fn apply_current_thread_window_icons() {}
