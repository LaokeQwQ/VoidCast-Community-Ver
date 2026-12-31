//! Launch the shipped lessons in an independent workspace. Do not import
//! a project into the operator's live window or give it a save destination.
use super::{can_begin_beginner_practice, StudioMode, VoidCastStudioView};
use gpui::{AnyWindowHandle, App, Menu, MenuItem, WeakEntity};
use std::cell::Cell;
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::time::Duration;

gpui::actions!(voidcast, [PracticePulse, PracticeTide]);

fn is_practice_copy() -> bool {
    std::env::args()
        .skip(1)
        .any(|a| crate::preferences::practice_argument(&a))
}

pub(super) fn menu(english: bool) -> Option<Menu> {
    if is_practice_copy() {
        return None;
    }
    Some(Menu {
        name: (crate::msg::get(english, crate::msg::shared::PRACTICE)).into(),
        items: vec![
            MenuItem::action(
                crate::msg::get(english, crate::msg::mac_practice::PULSE_BEAT_SCALE),
                PracticePulse,
            ),
            MenuItem::action(
                crate::msg::get(english, crate::msg::mac_practice::TIDE_SCENES_LYRICS),
                PracticeTide,
            ),
        ],
    })
}

fn launch(name: &str) -> std::io::Result<Child> {
    let executable = std::env::current_exe()?;
    let contents = executable
        .parent()
        .and_then(std::path::Path::parent)
        .ok_or(std::io::ErrorKind::NotFound)?;
    let file = contents
        .join("Resources/Lessons")
        .join(name)
        .join(format!("{name}.voidshow"));
    if !file.is_file() {
        return Err(std::io::ErrorKind::NotFound.into());
    }
    let mut argument = std::ffi::OsString::from("--practice=");
    argument.push(file);
    Command::new(&executable)
        .arg(argument)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
}

#[derive(Clone)]
struct Launcher {
    main: AnyWindowHandle,
    owner: WeakEntity<VoidCastStudioView>,
    busy: Rc<Cell<bool>>,
}

impl Launcher {
    fn open(&self, name: &'static str, cx: &mut App) {
        let launcher = self.clone();
        cx.defer(move |cx| {
            if cx.active_window() != Some(launcher.main) {
                return;
            }
            let busy = launcher.busy;
            let _ = launcher.owner.update(cx, |view, cx| {
                if view.emergency_cut_latched {
                    view.flash(view.tr(crate::msg::mac_practice::PRACTICE_UNAVAILABLE_DURING_EMERGENCY_CUT));
                } else if !can_begin_beginner_practice(
                    view.has_outputs(),
                    view.workspace.mode == StudioMode::OnAir,
                    view.preflight.is_some(),
                ) {
                    let reason = if view.has_outputs() {
                        view.tr(crate::msg::mac_practice::STOP_EXTERNAL_OUTPUT_BEFORE_OPENING_LESSON)
                    } else if view.preflight.is_some() {
                        view.tr(crate::msg::mac_practice::FINISH_CANCEL_PREFLIGHT_FIRST)
                    } else {
                        view.tr(crate::msg::mac_practice::LEAVE_AIR_BEFORE_OPENING_LESSON)
                    };
                    view.flash(reason);
                } else if view.workspace.arena.show_midi_map {
                    view.flash(view.tr(crate::msg::shared::LEAVE_MIDI_LEARN_FIRST));
                } else if busy.get() {
                    view.flash(view.tr(crate::msg::mac_practice::CLOSE_CURRENT_PRACTICE_WINDOW_FIRST));
                } else if let Ok(mut child) = launch(name) {
                    busy.set(true);
                    // Poll without holding a GPUI borrow or blocking rendering.
                    cx.spawn(async move |owner, cx| {
                        let result = loop {
                            cx.background_executor().timer(Duration::from_millis(400)).await;
                            match child.try_wait() {
                                Ok(None) => continue,
                                status => break status,
                            }
                        };
                        busy.set(false);
                        if !matches!(result, Ok(Some(status)) if status.success()) {
                            let _ = owner.update(cx, |view, cx| {
                                view.flash(view.tr(crate::msg::mac_practice::PRACTICE_CLOSED_UNEXPECTEDLY));
                                cx.notify();
                            });
                        }
                    }).detach();
                } else {
                    view.flash(view.tr(crate::msg::mac_practice::CANNOT_OPEN_LESSON_COPY_COMPLETE_APP));
                }
                cx.notify();
            });
        });
    }
}

pub(super) fn install(main: AnyWindowHandle, owner: WeakEntity<VoidCastStudioView>, cx: &mut App) {
    if is_practice_copy() {
        return;
    }
    let pulse = Launcher {
        main,
        owner,
        busy: Rc::new(Cell::new(false)),
    };
    let tide = pulse.clone();
    cx.on_action(move |_: &PracticePulse, cx| pulse.open("随拍光球", cx));
    cx.on_action(move |_: &PracticeTide, cx| tide.open("潮汐练习室", cx));
}
