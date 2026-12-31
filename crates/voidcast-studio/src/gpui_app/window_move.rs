//! Window furniture shared by the operator window, practice, test prompt and Stage.
//! Call only on non-interactive islands. Never put a title region over a button.
use gpui::{prelude::*, Div, MouseButton};

pub(crate) fn caption(region: Div) -> Div {
    #[cfg(windows)]
    {
        // A focusable ancestor in GPUI 0.2.2 calls prevent_default on *every*
        // mouse down, including WM_NCLBUTTONDOWN. HTCAPTION by itself passes a
        // hit test but never reaches DefWindowProc in that case. Exclude the
        // parent's hitbox here, not its keyboard handlers or any sibling.
        region
            .occlude()
            .window_control_area(gpui::WindowControlArea::Drag)
            .on_mouse_down(MouseButton::Left, win::press)
    }
    #[cfg(target_os = "macos")]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        region.on_mouse_down(MouseButton::Left, |event, window, _| {
            if event.click_count == 2 {
                window.titlebar_double_click();
                return;
            }
            if window.is_fullscreen() {
                return;
            }
            let Ok(handle) = HasWindowHandle::window_handle(window) else {
                return;
            };
            let RawWindowHandle::AppKit(raw) = handle.as_raw() else {
                return;
            };
            // SAFETY: NSView belongs to this window, borrowed only on AppKit's main thread.
            let view = unsafe { raw.ns_view.cast::<objc2_app_kit::NSView>().as_ref() };
            if let Some(owner) = view.window() {
                if let Some(down) = owner.currentEvent() {
                    if down.r#type() == objc2_app_kit::NSEventType::LeftMouseDown {
                        owner.performWindowDragWithEvent(&down);
                    }
                }
            }
        })
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        region.on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move())
    }
}

#[cfg(windows)]
mod win {
    use gpui::{App, MouseDownEvent, Window};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::Gdi::ClientToScreen,
        System::SystemServices::MK_LBUTTON,
        UI::{
            Input::KeyboardAndMouse::{GetCapture, ReleaseCapture},
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::{
                GetClientRect, GetSystemMetrics, GetWindowLongW, GetWindowRect, IsIconic, IsZoomed,
                SetWindowPos, ShowWindow, ShowWindowAsync, GWL_STYLE, SM_CXDRAG, SM_CYDRAG,
                SWP_NOACTIVATE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER, SW_MAXIMIZE,
                SW_RESTORE, WM_CANCELMODE, WM_CAPTURECHANGED, WM_KILLFOCUS, WM_LBUTTONDOWN,
                WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCDESTROY, WS_MAXIMIZEBOX,
            },
        },
    };

    // A caption down always starts inside the client area (nonnegative Y).
    // Bit 31 therefore stays free in the anchor; incoming move coordinates
    // are signed, so never mask that bit on a move message.
    const MOVING: usize = 1 << 31;

    // Windows mouse-message coordinates are *signed* even on 64-bit Windows.
    fn pack(x: i32, y: i32) -> usize {
        usize::from(x as u16) | (usize::from(y as u16) << 16)
    }

    fn point(value: usize) -> POINT {
        POINT {
            x: value as i16 as i32,
            y: (value >> 16) as i16 as i32,
        }
    }

    pub(super) fn press(event: &MouseDownEvent, window: &mut Window, cx: &mut App) {
        let Ok(handle) = HasWindowHandle::window_handle(window) else {
            return;
        };
        let RawWindowHandle::Win32(raw) = handle.as_raw() else {
            return;
        };
        let hwnd = HWND(raw.hwnd.get() as *mut _);
        let double = event.click_count == 2;
        if window.is_fullscreen() {
            if double {
                window.toggle_fullscreen();
                cx.stop_propagation();
            }
            return;
        }
        // SAFETY: this is the live GPUI HWND dispatching this down on its own
        // UI thread. No HWND, entity, or OS pointer is stored after the call.
        unsafe {
            // GPUI registers its window class without CS_DBLCLKS. Use GPUI's
            // own OS-timed click count and leave fixed-size prompts alone.
            if double && GetWindowLongW(hwnd, GWL_STYLE) as u32 & WS_MAXIMIZEBOX.0 != 0 {
                if GetCapture() == hwnd {
                    let _ = ReleaseCapture();
                }
                let cmd = if IsZoomed(hwnd).as_bool() {
                    SW_RESTORE
                } else {
                    SW_MAXIMIZE
                };
                if ShowWindowAsync(hwnd, cmd).as_bool() {
                    cx.stop_propagation();
                    return;
                }
            }
            // The normal non-client path has no capture. Keep it native for
            // snap, monitor transfers, and dragging out of maximization.
            if GetCapture() == hwnd {
                // GPUI hit-tests the previous mouse position. If the very first
                // press was sent to the client, GPUI already owns capture and
                // has now re-hit-tested the actual event. Track just that press.
                let scale = window.scale_factor();
                let x = (f32::from(event.position.x) * scale).round() as i32;
                let y = (f32::from(event.position.y) * scale).round() as i32;
                let _ = SetWindowSubclass(hwnd, Some(client_drag), 1, pack(x, y));
            }
        }
    }

    // A stale first hit may be a client press even on a maximized window.
    // Carry the original grab point horizontally into the restored window,
    // rather than jumping its left edge to the cursor.
    fn restore(hwnd: HWND, down: &mut POINT, current: &mut POINT) -> bool {
        let mut bounds = RECT::default();
        // SAFETY: called from this HWND's subclass before forwarding the message.
        unsafe {
            if GetClientRect(hwnd, &mut bounds).is_err()
                || bounds.right <= 0
                || !ClientToScreen(hwnd, current).as_bool()
            {
                return false;
            }
            let width = bounds.right;
            let _ = ShowWindow(hwnd, SW_RESTORE);
            if IsZoomed(hwnd).as_bool()
                || GetClientRect(hwnd, &mut bounds).is_err()
                || bounds.right <= 0
            {
                return false;
            }
            down.x = (i64::from(down.x) * i64::from(bounds.right) / i64::from(width)) as i32;
            let mut origin = POINT::default();
            if !ClientToScreen(hwnd, &mut origin).as_bool() {
                return false;
            }
            current.x = current.x.saturating_sub(origin.x);
            current.y = current.y.saturating_sub(origin.y);
            true
        }
    }

    // Move outside the GPUI input callback: SetWindowPos synchronously emits
    // WM_MOVE and must be able to re-enter GPUI. The only state is a packed
    // client anchor; no raw allocation or global mouse tracking is involved.
    unsafe extern "system" fn client_drag(
        hwnd: HWND,
        message: u32,
        keys: WPARAM,
        data: LPARAM,
        id: usize,
        anchor: usize,
    ) -> LRESULT {
        // SAFETY: installed only on this process's own live caption host.
        // Never retain a client drag beyond the lifetime of its capture.
        unsafe {
            match message {
                WM_LBUTTONUP | WM_LBUTTONDOWN | WM_CAPTURECHANGED | WM_KILLFOCUS
                | WM_CANCELMODE | WM_NCDESTROY => {
                    let _ = RemoveWindowSubclass(hwnd, Some(client_drag), id);
                }
                WM_MOUSEMOVE if keys.0 & MK_LBUTTON.0 as usize == 0 || GetCapture() != hwnd => {
                    let _ = RemoveWindowSubclass(hwnd, Some(client_drag), id);
                }
                WM_MOUSEMOVE => {
                    let mut down = point(anchor & !MOVING);
                    let mut current = point(data.0 as usize);
                    if anchor & MOVING == 0 {
                        if (current.x - down.x).abs() < GetSystemMetrics(SM_CXDRAG)
                            && (current.y - down.y).abs() < GetSystemMetrics(SM_CYDRAG)
                        {
                            return LRESULT(0);
                        }
                        if IsZoomed(hwnd).as_bool() && !restore(hwnd, &mut down, &mut current) {
                            return LRESULT(0);
                        }
                        if GetCapture() != hwnd {
                            return LRESULT(0);
                        }
                        // The threshold only guards the first movement. Once
                        // underway follow every pixel, even when slowing down.
                        let _ = SetWindowSubclass(
                            hwnd,
                            Some(client_drag),
                            id,
                            MOVING | pack(down.x, down.y),
                        );
                    }
                    let dx = current.x.saturating_sub(down.x);
                    let dy = current.y.saturating_sub(down.y);
                    let mut rect = RECT::default();
                    if (dx != 0 || dy != 0)
                        && !IsIconic(hwnd).as_bool()
                        && !IsZoomed(hwnd).as_bool()
                        && GetWindowRect(hwnd, &mut rect).is_ok()
                    {
                        let _ = SetWindowPos(
                            hwnd,
                            None,
                            rect.left.saturating_add(dx),
                            rect.top.saturating_add(dy),
                            0,
                            0,
                            SWP_NOSIZE | SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_NOACTIVATE,
                        );
                    }
                    return LRESULT(0);
                }
                _ => {}
            }
            DefSubclassProc(hwnd, message, keys, data)
        }
    }

    #[test]
    fn mouse_positions_keep_their_sign_outside_the_window() {
        for (x, y) in [
            (-32768, 32767),
            (-1200, -43),
            (0, 0),
            (180, 48),
            (820, -260),
        ] {
            let p = point(pack(x, y));
            assert_eq!((p.x, p.y), (x, y));
        }
    }
}
