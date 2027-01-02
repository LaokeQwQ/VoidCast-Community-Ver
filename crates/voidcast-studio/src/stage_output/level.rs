//! Native operations on the particular GPUI Stage passed by its owner.
//! Never search by title, cache handles or use the foreground window.

use gpui::{prelude::*, Div, Window};
#[cfg(any(windows, target_os = "macos"))]
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

#[cfg(windows)]
pub(super) fn hwnd(window: &Window) -> Result<windows::Win32::Foundation::HWND, String> {
    let handle = HasWindowHandle::window_handle(window)
        .map_err(|e| format!("Stage window handle unavailable: {e}"))?;
    let RawWindowHandle::Win32(native) = handle.as_raw() else {
        return Err("Expected a Win32 Stage window.".into());
    };
    Ok(windows::Win32::Foundation::HWND(native.hwnd.get() as *mut _))
}

#[cfg(windows)]
pub(super) fn set(window: &Window, enabled: bool) -> Result<(), String> {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongW, SetWindowPos, GWL_EXSTYLE, HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOACTIVATE,
        SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, WS_EX_TOPMOST,
    };

    let hwnd = hwnd(window)?;
    let after = if enabled {
        HWND_TOPMOST
    } else {
        HWND_NOTOPMOST
    };
    // SAFETY: the HWND is borrowed from this live window on its GPUI
    // thread. Only change stacking, not position, focus or owner order.
    unsafe {
        SetWindowPos(
            hwnd,
            Some(after),
            0,
            0,
            0,
            0,
            SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOOWNERZORDER,
        )
    }
    .map_err(|e| format!("Could not change Stage window level: {e}"))?;
    // SAFETY: re-read the extended style of this same live Stage window.
    let style = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32;
    if (style & WS_EX_TOPMOST.0 != 0) != enabled {
        return Err("Windows did not apply the requested Stage level.".into());
    }
    Ok(())
}

#[cfg(windows)]
mod border;

#[cfg(windows)]
pub(super) fn enable_resize(window: &Window) {
    if let Ok(hwnd) = hwnd(window) {
        border::enable(hwnd);
    }
}

#[cfg(windows)]
pub(super) fn draggable(root: Div) -> Div {
    // Keep all four native resize borders available in windowed mode.
    // The caption excludes Stage's focusable root from mouse hit-testing.
    let inset = gpui::px(8.);
    root.child(crate::gpui_app::window_move::caption(
        gpui::div()
            .absolute()
            .top(inset)
            .right(inset)
            .bottom(inset)
            .left(inset),
    ))
}

#[cfg(target_os = "macos")]
fn with_stage<T>(
    window: &Window,
    f: impl FnOnce(&objc2_app_kit::NSWindow) -> T,
) -> Result<T, String> {
    let stage = stage_window(window)?;
    Ok(f(&stage))
}

#[cfg(target_os = "macos")]
fn stage_window(
    window: &Window,
) -> Result<impl std::ops::Deref<Target = objc2_app_kit::NSWindow>, String> {
    let handle = HasWindowHandle::window_handle(window)
        .map_err(|e| format!("Stage window handle unavailable: {e}"))?;
    let RawWindowHandle::AppKit(native) = handle.as_raw() else {
        return Err("Expected an AppKit Stage window.".into());
    };
    // SAFETY: GPUI provides a live NSView for the duration of this borrow.
    // Both callers run on AppKit's main thread, never in a worker.
    let view = unsafe { native.ns_view.cast::<objc2_app_kit::NSView>().as_ref() };
    view.window()
        .ok_or_else(|| "Stage view is not attached to a window.".into())
}

#[cfg(target_os = "macos")]
pub(super) fn set(window: &Window, enabled: bool) -> Result<(), String> {
    use objc2_app_kit::{NSFloatingWindowLevel, NSNormalWindowLevel};
    with_stage(window, |stage| {
        let target = if enabled { NSFloatingWindowLevel } else { NSNormalWindowLevel };
        stage.setLevel(target);
        if stage.level() == target {
            Ok(())
        } else {
            Err("AppKit could not change the Stage window level.".into())
        }
    })?
}

#[cfg(target_os = "macos")]
pub(super) fn enable_resize(window: &Window) {
    use objc2_app_kit::NSWindowStyleMask;

    // GPUI 0.2.2 drops is_resizable for a window with no title bar.
    let _ = with_stage(window, |stage| {
        let mask = stage.styleMask();
        if !mask.intersects(NSWindowStyleMask::FullScreen | NSWindowStyleMask::Resizable) {
            stage.setStyleMask(mask | NSWindowStyleMask::Resizable);
        }
    });
}

#[cfg(target_os = "macos")]
pub(super) fn draggable(root: Div) -> Div {
    root.on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
        let _ = with_stage(window, |stage| {
            if let Some(event) = stage.currentEvent() {
                if event.r#type() == objc2_app_kit::NSEventType::LeftMouseDown {
                    stage.performWindowDragWithEvent(&event);
                }
            }
        });
    })
}

#[cfg(not(any(windows, target_os = "macos")))]
pub(super) fn set(_: &Window, _: bool) -> Result<(), String> {
    Err("Always on top is unavailable on this platform.".into())
}

#[cfg(not(any(windows, target_os = "macos")))]
pub(super) fn draggable(root: Div) -> Div {
    root.on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
        window.start_window_move();
    })
}

#[cfg(windows)]
pub(super) fn presentable(window: &Window) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{IsIconic, IsWindowVisible};
    // SAFETY: read-only queries on this GPUI window, on its UI thread.
    hwnd(window).is_ok_and(|h| unsafe { IsWindowVisible(h).as_bool() && !IsIconic(h).as_bool() })
}

#[cfg(target_os = "macos")]
pub(super) fn presentable(window: &Window) -> bool {
    with_stage(window, |stage| stage.isVisible() && !stage.isMiniaturized()).unwrap_or(false)
}

#[cfg(not(any(windows, target_os = "macos")))]
pub(super) fn presentable(_: &Window) -> bool {
    true
}

#[cfg(windows)]
pub(super) fn monitor(window: &Window) -> Option<usize> {
    use windows::Win32::Graphics::Gdi::{MonitorFromWindow, MONITOR_DEFAULTTONULL};
    // SAFETY: never retain the HWND, use only its current display.
    let handle = unsafe { MonitorFromWindow(hwnd(window).ok()?, MONITOR_DEFAULTTONULL) };
    (!handle.0.is_null()).then_some(handle.0 as usize)
}

#[cfg(windows)]
pub(super) fn prepare_restore(
    view: &super::StageOutputWindow,
    window: &Window,
    cx: &gpui::App,
) -> Result<impl FnOnce() -> Result<(), String>, String> {
    use windows::Win32::UI::WindowsAndMessaging::{
        IsIconic, IsWindowVisible, SetWindowPos, ShowWindow, HWND_TOP, HWND_TOPMOST,
        SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_SHOWWINDOW,
        SW_SHOWNOACTIVATE,
    };
    let hwnd = hwnd(window)?;
    let pinned = view.topmost_applied;
    let channel = view.channel.clone();
    let session = view.generation;
    // Recover a completely off-screen window only on its verified last
    // display. Never recenter on an arbitrary replacement/primary monitor.
    let placement = if monitor(window).is_none() {
        let target = view
            .target
            .as_ref()
            .filter(|t| t.still_present(&super::refresh_displays(cx), false))
            .ok_or("Cannot verify the previous display.")?;
        Some(super::reveal::Placement::new(
            target,
            gpui::WindowBounds::Windowed(window.bounds()),
        )?)
    } else {
        None
    };
    Ok(move || {
        let current = || channel.is_current(session) && !channel.is_fullscreen();
        // SAFETY: invoked synchronously on the acquiring UI thread, after
        // releasing GPUI borrows. ShowWindow's return is *previous* visibility.
        unsafe {
            if !current() {
                return Err("Stage window changed.".into());
            }
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
            if let Some(placement) = placement {
                if !placement.show(hwnd, current) {
                    return Err("Cannot recover Stage on its previous display.".into());
                }
            }
            if !current() {
                return Err("Stage window changed.".into());
            }
            SetWindowPos(
                hwnd,
                Some(if pinned { HWND_TOPMOST } else { HWND_TOP }),
                0,
                0,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOOWNERZORDER | SWP_SHOWWINDOW,
            )
            .map_err(|e| format!("Could not raise Stage: {e}"))?;
            if !current() || !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
                return Err("Stage window could not be restored.".into());
            }
        }
        Ok(())
    })
}

#[cfg(target_os = "macos")]
pub(super) fn prepare_restore(
    _: &super::StageOutputWindow,
    window: &Window,
    _: &gpui::App,
) -> Result<impl FnOnce() -> Result<(), String>, String> {
    let stage = stage_window(window)?;
    Ok(move || {
        // Don't make Stage key or activate the app behind the operator's back.
        stage.orderFront(None);
        if stage.isMiniaturized() || !stage.isVisible() {
            return Err("Restore Stage from the Dock.".into());
        }
        Ok(())
    })
}

#[cfg(not(any(windows, target_os = "macos")))]
pub(super) fn prepare_restore(
    _: &super::StageOutputWindow,
    _: &Window,
    _: &gpui::App,
) -> Result<impl FnOnce() -> Result<(), String>, String> {
    Ok(|| Err("Restoring Stage is unsupported on this platform.".into()))
}
