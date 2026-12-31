//! Windows-only opening path. GPUI's SetWindowPlacement ignores the requested
//! focus policy. Keep Stage hidden until its destination has been verified.
//! Never activate the console as a workaround: it can cover a same-screen Stage.
use super::{
    DisplayTarget, StageOutputChannel, StageOutputWindow, level, native_display, refresh_displays,
};
use gpui::{App, WindowBounds, WindowHandle};
use windows::Win32::{
    Foundation::{HWND, RECT},
    Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromWindow},
    UI::WindowsAndMessaging::{
        GetClientRect, GetWindowRect, HWND_TOP, IsWindowVisible, SWP_NOACTIVATE, SWP_NOOWNERZORDER,
        SWP_NOZORDER, SWP_SHOWWINDOW, SetWindowPos,
    },
};

pub(super) struct Placement {
    monitor: usize,
    // Device pixels, including signed virtual-desktop coordinates.
    area: [i32; 4],
    fullscreen: bool,
}

impl Placement {
    pub(super) fn new(target: &DisplayTarget, bounds: WindowBounds) -> Result<Self, String> {
        let display = &target.identity;
        let fullscreen = matches!(bounds, WindowBounds::Fullscreen(_));
        let (monitor, pixels) = match (&display.panel, display.physical) {
            (Some((handle, _)), Some(size)) => (*handle, size),
            // Mirrored or unidentified screens can still host a window. Don't
            // guess the target DPI from the HWND created on the operator screen.
            _ if !fullscreen => {
                let monitors = native_display::monitors();
                let mut matches = monitors.iter().filter_map(|m| {
                    Some((m.handle, m.physical_size(display.bounds, display.primary)?))
                });
                let Some(found) = matches.next().filter(|_| matches.next().is_none()) else {
                    return Err(
                        "Cannot verify Stage position. Refresh displays and choose again.".into(),
                    );
                };
                found
            }
            _ => return Err("Cannot verify the fullscreen display.".into()),
        };
        let area = placement_area(display.bounds, pixels, bounds)
            .ok_or("Invalid Stage window dimensions.")?;
        Ok(Self {
            monitor,
            area,
            fullscreen,
        })
    }

    pub(super) fn reveal(
        self,
        stage: WindowHandle<StageOutputWindow>,
        channel: StageOutputChannel,
        cx: &App,
    ) {
        let Some(generation) = channel.session() else {
            return;
        };
        // WM_MOVE, WM_SIZE and WM_DPICHANGED must be able to re-enter GPUI.
        // Run on its UI executor with no borrowed App or Window during Win32
        // calls. Never retain an HWND across an await or post it to a thread.
        cx.spawn(async move |cx| {
            let current = || channel.is_current(generation);
            let Ok(Some(hwnd)) = stage.update(cx, |view, window, cx| {
                let target = view.target.as_ref()?;
                if view.generation != generation
                    || !current()
                    || !target.still_present(&refresh_displays(cx), self.fullscreen)
                {
                    return None;
                }
                level::hwnd(window).ok()
            }) else {
                // Even a failed window lookup must release the output slot.
                // Its watchdog retires the hidden window if it still exists.
                channel.close_if_current(generation);
                return;
            };
            // GPUI defers a hidden window's fullscreen transition until
            // activation. Request it now that the HWND is visible instead.
            if self.show(hwnd, current)
                && (!self.fullscreen
                    || (current()
                        && stage
                            .update(cx, |_, window, _| window.toggle_fullscreen())
                            .is_ok()))
            {
                channel.register_shown(generation, stage);
                return;
            }
            channel.close_if_current(generation);
            let _ = stage.update(cx, |view, window, _| view.retire(window));
        })
        .detach();
    }

    pub(super) fn show(&self, hwnd: HWND, current: impl Fn() -> bool) -> bool {
        let [x, y, w, h] = self.area;
        let flags = SWP_NOACTIVATE | SWP_NOOWNERZORDER;
        // SAFETY: the caller obtained this live Stage HWND on the same thread.
        // Move while hidden, then account for borders at the resulting DPI.
        unsafe {
            if !current()
                || SetWindowPos(hwnd, None, x, y, w, h, flags | SWP_NOZORDER).is_err()
                || !current()
                || MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL).0 as usize != self.monitor
            {
                return false;
            }
            let mut outer = RECT::default();
            let mut client = RECT::default();
            let (mut dx, mut dy) = (0, 0);
            if !self.fullscreen {
                if GetWindowRect(hwnd, &mut outer).is_err()
                    || GetClientRect(hwnd, &mut client).is_err()
                {
                    return false;
                }
                dx = (outer.right - outer.left - client.right).max(0);
                dy = (outer.bottom - outer.top - client.bottom).max(0);
            }
            // HWND_TOP raises this window once; "always on top" remains opt-in.
            SetWindowPos(
                hwnd,
                Some(HWND_TOP),
                x - dx / 2,
                y - dy / 2,
                w + dx,
                h + dy,
                flags | SWP_SHOWWINDOW,
            )
            .is_ok()
                && current()
                && IsWindowVisible(hwnd).as_bool()
                && MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL).0 as usize == self.monitor
        }
    }
}

fn placement_area(
    display: gpui::Bounds<gpui::Pixels>,
    pixels: [u32; 2],
    bounds: WindowBounds,
) -> Option<[i32; 4]> {
    let [width, height] = pixels.map(|n| n as f32);
    let scale = width / f32::from(display.size.width);
    let left = (f32::from(display.origin.x) * scale).round();
    let top = (f32::from(display.origin.y) * scale).round();
    let size = bounds.get_bounds().size;
    let w = f32::from(size.width) * scale;
    let h = f32::from(size.height) * scale;
    if ![scale, width, height, w, h]
        .into_iter()
        .all(|value| value.is_finite() && value > 0.)
        || !left.is_finite()
        || !top.is_finite()
    {
        return None;
    }
    if matches!(bounds, WindowBounds::Fullscreen(_)) {
        return Some([left as i32, top as i32, width as i32, height as i32]);
    }
    // The generic 1280x720 shortcut should fit small and portrait displays too.
    let fit = (width * 0.9 / w).min(height * 0.9 / h).min(1.);
    let w = (w * fit).round().max(1.);
    let h = (h * fit).round().max(1.);
    Some([
        (left + (width - w) * 0.5).round() as i32,
        (top + (height - h) * 0.5).round() as i32,
        w as i32,
        h as i32,
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Bounds, point, px, size};
    #[test]
    fn nonactivating_stage_uses_the_selected_screen_dpi_and_signed_origin() {
        let screen = Bounds::new(point(px(-2560.), px(-48.)), size(px(2560.), px(1440.)));
        let frame = Bounds::centered_at(screen.center(), size(px(1280.), px(720.)));
        assert_eq!(
            placement_area(screen, [3840, 2160], WindowBounds::Windowed(frame)),
            Some([-2880, 468, 1920, 1080])
        );
        assert_eq!(
            placement_area(screen, [3840, 2160], WindowBounds::Fullscreen(screen)),
            Some([-3840, -72, 3840, 2160])
        );
    }

    #[test]
    fn nonactivating_window_stays_on_single_portrait_screen_and_rejects_bad_bounds() {
        let screen = Bounds::new(point(px(0.), px(0.)), size(px(720.), px(1280.)));
        let frame = WindowBounds::Windowed(Bounds::centered_at(
            screen.center(),
            size(px(1280.), px(720.)),
        ));
        assert_eq!(
            placement_area(screen, [900, 1600], frame),
            Some([45, 572, 810, 456])
        );
        assert_eq!(placement_area(screen, [900, 0], frame), None);
        assert_eq!(
            placement_area(screen, [900, 1600], WindowBounds::default()),
            None
        );
    }
}
