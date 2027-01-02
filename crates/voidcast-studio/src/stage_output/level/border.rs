//! Hit testing for a windowed, frameless virtual output, never the program
//! screen. GPUI hits the previous cursor location for custom captions; its
//! focus handler can also consume native sizing presses. Use the OS cursor
//! and the *current* coordinates. Avoid entering the modal sizing loop:
//! the operator, stage uploads and audio must continue during a long drag.
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::Gdi::ClientToScreen,
    System::SystemServices::MK_LBUTTON,
    UI::{
        HiDpi::GetDpiForWindow,
        Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture},
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::{
            GetClientRect, GetWindowRect, IsIconic, IsZoomed, SetWindowPos, HTBOTTOM, HTBOTTOMLEFT,
            HTBOTTOMRIGHT, HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT, SWP_NOACTIVATE,
            SWP_NOOWNERZORDER, SWP_NOZORDER, WM_CANCELMODE, WM_CAPTURECHANGED, WM_KILLFOCUS,
            WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCDESTROY, WM_NCHITTEST, WM_NCLBUTTONDOWN,
        },
    },
};

pub(super) fn enable(hwnd: HWND) {
    // SAFETY: caller owns this Stage HWND on the GPUI thread. The callback
    // owns no pointers or Rust state; it removes itself on destruction.
    unsafe {
        let _ = SetWindowSubclass(hwnd, Some(border), 1, 0);
    }
}

fn point(value: usize) -> POINT {
    POINT {
        x: value as i16 as i32,
        y: (value >> 16) as i16 as i32,
    }
}

fn edge(client: RECT, p: POINT, inset: i32) -> Option<u32> {
    let x = if p.x < client.left + inset {
        -1
    } else {
        i32::from(p.x >= client.right - inset)
    };
    let y = if p.y < client.top + inset {
        -1
    } else {
        i32::from(p.y >= client.bottom - inset)
    };
    Some(match (x, y) {
        (-1, -1) => HTTOPLEFT,
        (0, -1) => HTTOP,
        (1, -1) => HTTOPRIGHT,
        (-1, 0) => HTLEFT,
        (1, 0) => HTRIGHT,
        (-1, 1) => HTBOTTOMLEFT,
        (0, 1) => HTBOTTOM,
        (1, 1) => HTBOTTOMRIGHT,
        _ => return None,
    })
}

fn anchor(edge: u32, r: RECT) -> POINT {
    POINT {
        x: match edge {
            HTLEFT | HTTOPLEFT | HTBOTTOMLEFT => r.left,
            _ => r.right,
        },
        y: match edge {
            HTTOP | HTTOPRIGHT | HTTOPLEFT => r.top,
            _ => r.bottom,
        },
    }
}

fn resized(edge: u32, mut r: RECT, dest: POINT, min: POINT) -> RECT {
    match edge {
        HTLEFT | HTTOPLEFT | HTBOTTOMLEFT => r.left = dest.x.min(r.right - min.x),
        HTRIGHT | HTTOPRIGHT | HTBOTTOMRIGHT => r.right = dest.x.max(r.left + min.x),
        _ => {}
    }
    match edge {
        HTTOP | HTTOPLEFT | HTTOPRIGHT => r.top = dest.y.min(r.bottom - min.y),
        HTBOTTOM | HTBOTTOMLEFT | HTBOTTOMRIGHT => r.bottom = dest.y.max(r.top + min.y),
        _ => {}
    }
    r
}

// Returns the actual outer and client rectangles, in physical screen
// coordinates, and DPI. Invisible frame extents are not part of the image.
fn bounds(hwnd: HWND) -> Option<(RECT, RECT, i32)> {
    let mut outer = RECT::default();
    let mut client = RECT::default();
    let mut origin = POINT::default();
    // SAFETY: queried only while handling a message for this HWND.
    unsafe {
        if IsZoomed(hwnd).as_bool()
            || IsIconic(hwnd).as_bool()
            || !ClientToScreen(hwnd, &mut origin).as_bool()
        {
            return None;
        }
        GetWindowRect(hwnd, &mut outer).ok()?;
        GetClientRect(hwnd, &mut client).ok()?;
        let dpi = GetDpiForWindow(hwnd).clamp(96, 960) as i32;
        client.left = origin.x;
        client.top = origin.y;
        client.right += origin.x;
        client.bottom += origin.y;
        Some((outer, client, dpi))
    }
}

unsafe extern "system" fn border(
    hwnd: HWND,
    msg: u32,
    key: WPARAM,
    data: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    // SAFETY: only installed on this process's own virtual screen. Never
    // make synchronous GPUI calls from the native callback.
    unsafe {
        if msg == WM_NCDESTROY {
            let _ = RemoveWindowSubclass(hwnd, Some(border), id);
        } else if matches!(msg, WM_NCHITTEST | WM_NCLBUTTONDOWN) {
            if let Some((outer, client, dpi)) = bounds(hwnd) {
                let p = point(data.0 as usize);
                if let Some(hit) = edge(client, p, (dpi + 11) / 12) {
                    if msg == WM_NCHITTEST {
                        return LRESULT(hit as isize);
                    }
                    // Store the small grab inset (not absolute screen coordinates)
                    // as two signed offsets. Subclass id identifies the edge.
                    let at = anchor(hit, outer);
                    let delta =
                        usize::from((p.x - at.x) as u16) | (usize::from((p.y - at.y) as u16) << 16);
                    if GetCapture().0.is_null()
                        && SetWindowSubclass(hwnd, Some(drag), hit as usize, delta).as_bool()
                    {
                        let _ = SetCapture(hwnd);
                        if GetCapture() == hwnd {
                            return LRESULT(0);
                        }
                        let _ = RemoveWindowSubclass(hwnd, Some(drag), hit as usize);
                    }
                }
            }
        }
        DefSubclassProc(hwnd, msg, key, data)
    }
}

unsafe extern "system" fn drag(
    hwnd: HWND,
    msg: u32,
    key: WPARAM,
    data: LPARAM,
    id: usize,
    value: usize,
) -> LRESULT {
    // SAFETY: UI-thread callback, only for this one press. Never retain
    // cursor capture after deactivation, cancellation or destruction.
    unsafe {
        let lost =
            msg == WM_MOUSEMOVE && (key.0 & MK_LBUTTON.0 as usize == 0 || GetCapture() != hwnd);
        if lost
            || matches!(
                msg,
                WM_LBUTTONUP | WM_KILLFOCUS | WM_CANCELMODE | WM_CAPTURECHANGED | WM_NCDESTROY
            )
        {
            let _ = RemoveWindowSubclass(hwnd, Some(drag), id);
            if msg != WM_CAPTURECHANGED && GetCapture() == hwnd {
                let _ = ReleaseCapture();
            }
            if msg == WM_LBUTTONUP {
                return LRESULT(0);
            }
        } else if msg == WM_MOUSEMOVE {
            let mut cursor = point(data.0 as usize);
            if ClientToScreen(hwnd, &mut cursor).as_bool() {
                if let Some((outer, client, dpi)) = bounds(hwnd) {
                    let down = point(value);
                    let target = POINT {
                        x: cursor.x - down.x,
                        y: cursor.y - down.y,
                    };
                    // Same 96 logical pixels as stage_options, plus frame insets.
                    let min = POINT {
                        x: dpi + (outer.right - outer.left) - (client.right - client.left),
                        y: dpi + (outer.bottom - outer.top) - (client.bottom - client.top),
                    };
                    let r = resized(id as u32, outer, target, min);
                    if r != outer {
                        let _ = SetWindowPos(
                            hwnd,
                            None,
                            r.left,
                            r.top,
                            r.right - r.left,
                            r.bottom - r.top,
                            SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER,
                        );
                    }
                }
            }
            return LRESULT(0);
        }
        DefSubclassProc(hwnd, msg, key, data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const R: RECT = RECT {
        left: -1200,
        top: -23,
        right: -100,
        bottom: 692,
    };

    #[test]
    fn every_edge_and_corner_has_equal_grab_area_at_scaled_dpi() {
        let mut hits = Vec::new();
        for y in [R.top + 11, 0, R.bottom - 12] {
            for x in [R.left + 11, -200, R.right - 12] {
                hits.push(edge(R, POINT { x, y }, 12));
            }
        }
        assert_eq!(
            hits,
            [
                Some(HTTOPLEFT),
                Some(HTTOP),
                Some(HTTOPRIGHT),
                Some(HTLEFT),
                None,
                Some(HTRIGHT),
                Some(HTBOTTOMLEFT),
                Some(HTBOTTOM),
                Some(HTBOTTOMRIGHT)
            ]
        );
        assert_eq!(
            edge(
                R,
                POINT {
                    x: R.left + 12,
                    y: R.bottom - 13
                },
                12
            ),
            None
        );
    }

    #[test]
    fn dragging_keeps_opposite_edges_stationary_at_the_limit() {
        let min = POINT { x: 162, y: 153 };
        let r = resized(HTTOPLEFT, R, POINT { x: 256, y: 900 }, min);
        assert_eq!((r.left, r.top, r.right, r.bottom), (-262, 539, -100, 692));
        let r = resized(HTRIGHT, R, POINT { x: 350, y: 850 }, min);
        assert_eq!((r.left, r.top, r.right, r.bottom), (-1200, -23, 350, 692));
        let r = resized(HTBOTTOMRIGHT, R, POINT { x: -2000, y: -900 }, min);
        assert_eq!((r.left, r.top, r.right, r.bottom), (-1200, -23, -1038, 130));
    }
}
