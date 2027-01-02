//! The loading window owns no outputs, MIDI, or application state. The first
//! desktop draw gets the actual preloaded compositor; no second initialization.
use super::*;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::OnceLock;

// Only the decorative wave uses a clock. The four localized labels advance
// after the profile, renderer, canvas and first composition have been prepared.
const COMPOSITOR: usize = 1;
const WORKSPACE: usize = 2;
const READY: usize = 3;
const INTRO: Duration = Duration::from_millis(850);

#[derive(Default)]
pub(super) struct Progress {
    phase: AtomicUsize,
    device: OnceLock<String>,
    skip: AtomicBool,
}

impl Progress {
    pub(super) fn device_ready(&self, adapter: &str, backend: &str) {
        let _ = self.device.set(format!("{adapter}  ·  {backend}"));
        self.phase.store(COMPOSITOR, Ordering::Release);
    }

    pub(super) fn canvas_ready(&self) {
        self.phase.store(WORKSPACE, Ordering::Release);
    }

    pub(super) fn composite_ready(&self) {
        self.phase.store(READY, Ordering::Release);
    }

    fn phase(&self) -> usize {
        self.phase.load(Ordering::Acquire)
    }

    fn skip_intro(&self) {
        self.skip.store(true, Ordering::Release);
    }

    fn handoff(&self, elapsed: Duration) -> bool {
        self.phase() == READY && (elapsed >= INTRO || self.skip.load(Ordering::Acquire))
    }
}

struct Splash {
    copy: &'static Strings,
    logo: Option<Arc<RenderImage>>,
    progress: Arc<Progress>,
    started: Instant,
    focus: FocusHandle,
}

impl Render for Splash {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        window.request_animation_frame();
        let phase = self.progress.phase();
        let seconds = self.started.elapsed().as_secs_f32();
        let copy = self.copy;
        let mint = gpui::rgb(0x71ead4);
        let dim = gpui::rgb(0xa6b8bf);
        let mut wave = h_flex()
            .w_full()
            .h(px(110.))
            .items_center()
            .justify_between();
        // Lightweight procedural signal: no shader compilation or GPU readback
        // is needed to animate while the offscreen graphics backend starts.
        for i in 0..88 {
            let x = i as f32 / 87.;
            let curve = (x * std::f32::consts::PI).sin();
            let a = (x * 19. - seconds * 3.8).sin();
            let b = (x * 41. + seconds * 2.4).cos();
            let h = 3. + curve * (16. + (a * 53. + b * 30.).abs());
            let tint = if x < 0.6 { 0x58dac9 } else { 0x8db5ff };
            wave = wave.child(div().w(px(3.)).h(px(h)).rounded(px(2.)).bg(gpui::rgb(tint)));
        }
        let subline = self
            .progress
            .device
            .get()
            .map_or(copy.splash_subtitle, String::as_str);
        let status = h_flex()
            .items_center()
            .gap(px(12.))
            .w_full()
            .child(
                div()
                    .text_color(mint)
                    .font_family(crate::theme::mono_family())
                    .child(format!("{:02} / 04", phase + 1)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(copy.splash_work_states[phase]),
            )
            .when(phase == READY, |row| {
                row.child(
                    div()
                        .id("boot-enter")
                        .cursor_pointer()
                        .px(px(10.))
                        .py(px(4.))
                        .rounded(px(5.))
                        .bg(mint)
                        .text_color(gpui::rgb(0x072729))
                        .child(copy.splash_skip)
                        .on_click(cx.listener(|this, _, _, _| this.progress.skip_intro())),
                )
            });
        v_flex()
            .id("voidcast-boot")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if matches!(event.keystroke.key.as_str(), "escape" | "enter" | "space") {
                    this.progress.skip_intro();
                    cx.stop_propagation();
                }
            }))
            .size_full()
            .px(px(36.))
            .py(px(30.))
            .justify_between()
            .font(crate::theme::desk_font())
            .text_size(px(13.))
            .text_color(gpui::rgb(0xf1f6fc))
            .bg(gpui::linear_gradient(
                130.,
                gpui::linear_color_stop(gpui::rgb(0x102935), 0.),
                gpui::linear_color_stop(gpui::rgb(0x09111c), 1.),
            ))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(px(14.))
                    .when_some(self.logo.clone(), |row, logo| {
                        row.child(
                            img(ImageSource::Render(logo))
                                .w(px(48.))
                                .h(px(48.))
                                .object_fit(ObjectFit::Contain),
                        )
                    })
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(4.))
                            .child(
                                div()
                                    .text_size(px(25.))
                                    .font_weight(FontWeight::BOLD)
                                    .child(copy.splash_title),
                            )
                            .child(div().truncate().text_color(dim).child(subline.to_owned())),
                    )
                    .child(
                        div()
                            .font_family(crate::theme::mono_family())
                            .text_color(dim)
                            .child(env!("CARGO_PKG_VERSION")),
                    ),
            )
            .child(wave)
            .child(
                v_flex()
                    .w_full()
                    .gap(px(11.))
                    .child(status.h(px(30.)))
                    .child(
                        div()
                            .w_full()
                            .h(px(4.))
                            .rounded(px(2.))
                            .bg(gpui::rgb(0x30414d))
                            .child(
                                div()
                                    .h_full()
                                    .rounded(px(2.))
                                    .bg(mint)
                                    .w(gpui::relative((phase + 1) as f32 / 4.)),
                            ),
                    ),
            )
    }
}

// Borrow the exact temporary window on the UI thread. The desktop and its
// Stage windows never inherit this policy, even if lowering the splash fails.
#[cfg(windows)]
fn set_level(window: &Window, raised: bool) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER,
        SWP_NOSIZE,
    };
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::Win32(native) = handle.as_raw() else {
        return;
    };
    let target = if raised { HWND_TOPMOST } else { HWND_NOTOPMOST };
    // SAFETY: this GPUI window is alive for this call and no handle is saved.
    let result = unsafe {
        SetWindowPos(
            HWND(native.hwnd.get() as *mut _),
            Some(target),
            0,
            0,
            0,
            0,
            SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOOWNERZORDER,
        )
    };
    if let Err(error) = result {
        eprintln!("VoidCast startup window level: {error}");
    }
}

#[cfg(target_os = "macos")]
fn set_level(window: &Window, raised: bool) {
    use objc2_app_kit::{NSFloatingWindowLevel, NSNormalWindowLevel, NSView};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::AppKit(native) = handle.as_raw() else {
        return;
    };
    // SAFETY: GPUI owns the NSView; both calls run on the AppKit main thread.
    let view = unsafe { native.ns_view.cast::<NSView>().as_ref() };
    if let Some(window) = view.window() {
        window.setLevel(if raised {
            NSFloatingWindowLevel
        } else {
            NSNormalWindowLevel
        });
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
fn set_level(_: &Window, _: bool) {}

type Prepared = Box<StudioLaunchConfig>;

pub(super) fn launch(
    mode: StartupMode,
    locale: Locale,
    prepare: impl FnOnce(&Progress) -> Result<Prepared, String> + Send + 'static,
    present: impl FnOnce(Prepared, &mut App) + 'static,
    cx: &mut App,
) {
    let finish = move |result, cx: &mut App| match result {
        Ok(config) => present(config, cx),
        Err(error) => {
            eprintln!("{error}");
            cx.quit();
        }
    };
    let progress = Arc::new(Progress::default());
    if mode != StartupMode::AnimatedSplash {
        finish(prepare(&progress), cx);
        return;
    }
    let started = Instant::now();
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(size(px(604.), px(310.)), cx)),
        is_resizable: false,
        is_minimizable: false,
        titlebar: None,
        ..Default::default()
    };
    let splash = cx.open_window(options, |window, cx| {
        window.set_window_title(crate::i18n::APP_NAME);
        win_icon::apply_current_thread_window_icons();
        set_level(window, true);
        window.on_window_should_close(cx, |window, cx| {
            set_level(window, false);
            cx.quit();
            true
        });
        let focus = cx.focus_handle();
        focus.focus(window);
        cx.new(|_| Splash {
            copy: strings(locale),
            logo: load_png_as_render_image(LOGO_PNG_BYTES),
            progress: progress.clone(),
            started,
            focus,
        })
    });
    let splash = match splash {
        Ok(window) => window,
        Err(error) => {
            // A missing loading window must not prevent a working editor.
            eprintln!("VoidCast startup window: {error}");
            finish(prepare(&progress), cx);
            return;
        }
    };
    #[cfg(target_os = "macos")]
    cx.activate(true);
    let worker = progress.clone();
    let prepared = cx
        .background_executor()
        .spawn(async move { prepare(&worker) });
    cx.spawn(async move |cx| {
        let result = prepared.await;
        if result.is_ok() {
            progress.composite_ready();
        }
        // A fast computer may finish before the first short animation. Never
        // delay a slow load by another fixed intro, or wait for a paint event
        // from a hidden window. Enter/Esc skip only this optional tail.
        while result.is_ok() && !progress.handoff(started.elapsed()) {
            cx.background_executor()
                .timer(Duration::from_millis(16))
                .await;
        }
        let _ = cx.update(|cx| {
            if splash.read(cx).is_err() {
                return;
            }
            // GPUI draws the new root inside open_window. Keep the temporary
            // window alive until that returns, then lower and remove it.
            finish(result, cx);
            let _ = splash.update(cx, |_, window, _| {
                set_level(window, false);
                window.remove_window();
            });
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_depends_on_actual_work_not_elapsed_time() {
        let progress = Progress::default();
        let late = INTRO + Duration::from_secs(60);
        assert_eq!(progress.phase(), 0);
        assert!(!progress.handoff(late));
        progress.device_ready("Software", "Fallback");
        assert_eq!(progress.phase(), COMPOSITOR);
        assert!(!progress.handoff(late));
        progress.canvas_ready();
        assert_eq!(progress.phase(), WORKSPACE);
        assert!(!progress.handoff(late));
        progress.composite_ready();
        assert_eq!(progress.phase(), READY);
        assert!(!progress.handoff(Duration::ZERO));
        assert!(progress.handoff(INTRO));
        assert!(progress.handoff(late));
    }

    #[test]
    fn skip_does_not_skip_the_renderer_or_first_frame() {
        let progress = Progress::default();
        progress.skip_intro();
        assert!(!progress.handoff(INTRO));
        progress.device_ready("Test", "Test");
        progress.canvas_ready();
        assert!(!progress.handoff(Duration::ZERO));
        progress.composite_ready();
        assert!(progress.handoff(Duration::ZERO));
    }
}
