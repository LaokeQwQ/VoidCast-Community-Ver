//! Real Physical Multi-Monitor / Independent Stage Output Window (`gpui`).
//!
//! Enumerates all physical OS displays via `cx.displays()` and opens an independent
//! `StageOutputWindow` (borderless Fullscreen on a secondary display or Windowed Stage
//! monitor) fed by `StageOutputChannel` at 60fps with zero-backpressure frame replacement
//! and strict `window.drop_image(prev)` GPU atlas hygiene.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::{
    div, prelude::*, px, size, App, Bounds, Context, DisplayId, FocusHandle, Focusable,
    ImageSource, KeyDownEvent, ObjectFit, Render, RenderImage, SharedString, TitlebarOptions,
    Window, WindowBounds, WindowOptions,
};

/// Physical display descriptor returned by [`enumerate_displays`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayTarget {
    pub id: DisplayId,
    pub index: usize,
    pub label: String,
    pub width: u32,
    pub height: u32,
}

/// Enumerates all real OS monitors via `cx.displays()`.
pub fn enumerate_displays(cx: &App) -> Vec<DisplayTarget> {
    cx.displays()
        .into_iter()
        .enumerate()
        .map(|(index, disp)| {
            let bounds = disp.bounds();
            let width = f32::from(bounds.size.width).round().max(1.0) as u32;
            let height = f32::from(bounds.size.height).round().max(1.0) as u32;
            let role = if index == 0 { "Primary" } else { "Stage" };
            DisplayTarget {
                id: disp.id(),
                index,
                label: format!("Display {} ({role} {width}x{height})", index + 1),
                width,
                height,
            }
        })
        .collect()
}

/// Lock-free / zero-backpressure stage frame & state bridge between main Studio and
/// [`StageOutputWindow`].
#[derive(Clone)]
pub struct StageOutputChannel {
    pub latest_frame: Arc<Mutex<Option<Arc<RenderImage>>>>,
    pub open_flag: Arc<AtomicBool>,
    pub show_test_overlay: Arc<AtomicBool>,
    pub fullscreen_flag: Arc<AtomicBool>,
    pub active_display_label: Arc<Mutex<String>>,
}

impl Default for StageOutputChannel {
    fn default() -> Self {
        Self::new()
    }
}

impl StageOutputChannel {
    pub fn new() -> Self {
        Self {
            latest_frame: Arc::new(Mutex::new(None)),
            open_flag: Arc::new(AtomicBool::new(false)),
            show_test_overlay: Arc::new(AtomicBool::new(false)),
            fullscreen_flag: Arc::new(AtomicBool::new(false)),
            active_display_label: Arc::new(Mutex::new("Display 1".to_string())),
        }
    }

    /// Publishes the latest warped 60fps Program `RenderImage` with zero backpressure.
    pub fn push_frame(&self, frame: Arc<RenderImage>) {
        if let Ok(mut guard) = self.latest_frame.lock() {
            *guard = Some(frame);
        }
    }

    pub fn is_open(&self) -> bool {
        self.open_flag.load(Ordering::Acquire)
    }

    pub fn close(&self) {
        self.open_flag.store(false, Ordering::Release);
    }

    pub fn set_test_overlay(&self, enabled: bool) {
        self.show_test_overlay.store(enabled, Ordering::Release);
    }

    pub fn test_overlay_enabled(&self) -> bool {
        self.show_test_overlay.load(Ordering::Acquire)
    }

    pub fn is_fullscreen(&self) -> bool {
        self.fullscreen_flag.load(Ordering::Acquire)
    }

    /// Opens the independent [`StageOutputWindow`] on the requested display index (or secondary
    /// display when `display_idx` is `None` and >=2 monitors exist), either borderless Fullscreen
    /// or Windowed.
    pub fn open_window(
        &self,
        display_idx: Option<usize>,
        fullscreen: bool,
        cx: &mut App,
    ) -> Result<DisplayTarget, String> {
        let displays = cx.displays();
        if displays.is_empty() {
            return Err("No physical displays reported by OS".to_string());
        }

        let target_idx = match display_idx {
            Some(i) if i < displays.len() => i,
            Some(_) => displays.len() - 1,
            None => {
                if displays.len() > 1 {
                    1
                } else {
                    0
                }
            }
        };

        let disp = &displays[target_idx];
        let disp_bounds = disp.bounds();
        let width = f32::from(disp_bounds.size.width).round().max(1.0) as u32;
        let height = f32::from(disp_bounds.size.height).round().max(1.0) as u32;
        let role = if target_idx == 0 { "Primary" } else { "Stage" };
        let target = DisplayTarget {
            id: disp.id(),
            index: target_idx,
            label: format!("Display {} ({role} {width}x{height})", target_idx + 1),
            width,
            height,
        };

        if let Ok(mut lbl) = self.active_display_label.lock() {
            *lbl = target.label.clone();
        }

        if self.open_flag.load(Ordering::Acquire) {
            return Ok(target);
        }

        let (window_bounds, titlebar) = if fullscreen {
            (WindowBounds::Fullscreen(disp_bounds), None)
        } else {
            let win_bounds = Bounds::centered(Some(disp.id()), size(px(1280.0), px(720.0)), cx);
            (
                WindowBounds::Windowed(win_bounds),
                Some(TitlebarOptions {
                    title: Some(SharedString::from(format!(
                        "VoidCast Stage Output — {}",
                        target.label
                    ))),
                    ..Default::default()
                }),
            )
        };

        self.open_flag.store(true, Ordering::Release);
        self.fullscreen_flag.store(fullscreen, Ordering::Release);

        let channel = self.clone();
        let open_flag = Arc::clone(&self.open_flag);
        let open_task = cx.open_window(
            WindowOptions {
                window_bounds: Some(window_bounds),
                titlebar,
                display_id: Some(disp.id()),
                is_resizable: !fullscreen,
                ..Default::default()
            },
            move |window, cx| {
                window.activate_window();
                cx.new(|cx| StageOutputWindow::new(channel, cx))
            },
        );
        cx.spawn(async move |_cx| {
            if open_task.await.is_err() {
                open_flag.store(false, Ordering::Release);
            }
        })
        .detach();

        Ok(target)
    }
}

/// Independent GPUI stage projector / secondary-monitor output window.
pub struct StageOutputWindow {
    channel: StageOutputChannel,
    active_image: Option<Arc<RenderImage>>,
    focus_handle: FocusHandle,
}

impl StageOutputWindow {
    pub fn new(channel: StageOutputChannel, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(16)).await;
                let keep_going = this
                    .update(cx, |_, cx| {
                        cx.notify();
                    })
                    .is_ok();
                if !keep_going {
                    break;
                }
            }
        })
        .detach();

        Self {
            channel,
            active_image: None,
            focus_handle,
        }
    }

    fn handle_key_down(
        &mut self,
        ev: &KeyDownEvent,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        if ev.keystroke.key.as_str() == "escape" {
            self.channel.close();
            window.remove_window();
        }
    }
}

impl Drop for StageOutputWindow {
    fn drop(&mut self) {
        self.channel.open_flag.store(false, Ordering::Release);
    }
}

impl Focusable for StageOutputWindow {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for StageOutputWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.channel.is_open() {
            if let Some(prev) = self.active_image.take() {
                let _ = window.drop_image(prev);
            }
            window.defer(cx, |win, _| win.remove_window());
            return div().size_full().bg(gpui::black());
        }

        let incoming = self
            .channel
            .latest_frame
            .lock()
            .ok()
            .and_then(|guard| guard.clone());

        let changed = match (&self.active_image, &incoming) {
            (Some(a), Some(b)) => !Arc::ptr_eq(a, b),
            (None, None) => false,
            _ => true,
        };

        if changed {
            if let Some(prev) = self.active_image.take() {
                let _ = window.drop_image(prev);
            }
            self.active_image = incoming;
        }

        let show_overlay = self.channel.test_overlay_enabled();
        let display_label = self
            .channel
            .active_display_label
            .lock()
            .map(|s| s.clone())
            .unwrap_or_else(|_| "Stage Output".to_string());

        let mut root = div()
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::handle_key_down))
            .relative()
            .size_full()
            .bg(gpui::black())
            .flex()
            .items_center()
            .justify_center();

        if let Some(frame) = self.active_image.clone() {
            root = root.child(
                gpui::img(ImageSource::Render(frame))
                    .size_full()
                    .object_fit(ObjectFit::Contain),
            );
        }

        if show_overlay {
            root = root.child(
                div()
                    .absolute()
                    .inset_0()
                    .border_2()
                    .border_color(gpui::rgb(0xE87D55))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .px_4()
                            .py_2()
                            .rounded_md()
                            .bg(gpui::rgba(0x141413D8))
                            .border_1()
                            .border_color(gpui::rgb(0xE87D55))
                            .text_sm()
                            .text_color(gpui::rgb(0xFAF9F5))
                            .child(format!("VOIDCAST STAGE OUTPUT • {display_label} • ESC to close")),
                    ),
            );
        }

        root
    }
}
