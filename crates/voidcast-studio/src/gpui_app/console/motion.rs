//! Operator-only ink. The working desk already repaints; sample that clock,
//! paint a few quads while changing targets and then remove the overlay.
//! Never animate a container, action label, hitbox or a video surface.
use super::*;
use timing::{Phase, Track};

mod timing;

#[derive(Default)]
pub(in crate::gpui_app) struct Motion {
    layout: Track<Layout>,
    inspector: Track<&'static str>,
    browser: Track<&'static str>,
    expanded: Track<&'static str>,
    pad: Track<(u64, u32, Option<u64>)>,
    pub(super) opened: Option<Instant>,
}

impl VoidCastStudioView {
    pub(in crate::gpui_app) fn motion_allowed(&self) -> bool {
        self.desk_active
            && self.workspace.mode == StudioMode::Authoring
            && !self.workspace.tally.structural_locked
            && !self.workspace.tally.on_air
            && self.capture_path.is_none()
            && !self.show_splash
            && !self.workspace.arena.show_midi_map
            && !self.workspace.arena.show_shortcuts
            && !self.emergency_cut_latched
            && self.preflight.is_none()
            && !self.show_guard.reviewing()
            && !self.has_outputs()
    }

    pub(super) fn layout_mark(&self) -> Option<gpui::Canvas<()>> {
        let phase = self.dock.motion.layout.select(
            self.prefs.layout,
            self.last_ui_paint,
            self.motion_allowed(),
        )?;
        Some(underline(
            phase,
            self.theme.palette.arena_active_clip_text(),
            false,
        ))
    }

    pub(in crate::gpui_app) fn tab_mark(
        &self,
        id: &'static str,
        browser: bool,
        expanded: bool,
    ) -> Option<gpui::Canvas<()>> {
        let tracks = &self.dock.motion;
        let track = if expanded {
            &tracks.expanded
        } else if browser {
            &tracks.browser
        } else {
            &tracks.inspector
        };
        let phase = track.select(
            id,
            self.last_ui_paint,
            self.drawer.is_none() && self.motion_allowed(),
        )?;
        Some(underline(
            phase,
            self.theme.palette.arena_teal_bright(),
            false,
        ))
    }

    pub(in crate::gpui_app) fn pane_mark(
        &self,
        switched: Option<Instant>,
    ) -> Option<gpui::Canvas<()>> {
        let start = switched.max(self.dock.motion.opened)?;
        let phase = timing::sample(start, self.last_ui_paint, 165)?;
        self.motion_allowed()
            .then(|| underline(phase, self.theme.palette.arena_teal_bright(), true))
    }

    pub(in crate::gpui_app) fn pad_mark(
        &self,
        id: u32,
        epoch: Option<u64>,
        eligible: bool,
        tint: Color,
    ) -> Option<gpui::Canvas<()>> {
        let phase = self.dock.motion.pad.select(
            (self.workspace.arena.project_generation, id, epoch),
            self.last_ui_paint,
            eligible && self.motion_allowed(),
        )?;
        Some(
            gpui::canvas(
                |_, _, _| (),
                move |b, _, window, _| {
                    let w = f32::from(b.size.width);
                    let h = f32::from(b.size.height);
                    if w < 32. || h < 24. {
                        return;
                    }
                    // Reticle tightens against the picture, clear of the footer.
                    let inset = 2. + (1. - phase.travel) * 4.;
                    let arm = (w.min(h) * 0.17).clamp(5., 10.);
                    let ink = to_gpui_hsla_alpha(tint, phase.opacity);
                    for (x, dx) in [(inset, 0.), (w - inset - arm, arm - 2.)] {
                        for (y, dy) in [(inset, 0.), (h - inset - arm, arm - 2.)] {
                            let corner = point(b.origin.x + px(x), b.origin.y + px(y));
                            let line = point(corner.x, corner.y + px(dy));
                            let stem = point(corner.x + px(dx), corner.y);
                            window.paint_quad(gpui::fill(
                                gpui::Bounds::new(line, size(px(arm), px(2.))),
                                ink,
                            ));
                            window.paint_quad(gpui::fill(
                                gpui::Bounds::new(stem, size(px(2.), px(arm))),
                                ink,
                            ));
                        }
                    }
                },
            )
            .absolute()
            .inset_0()
            .size_full(),
        )
    }
}

fn underline(phase: Phase, tint: Color, header: bool) -> gpui::Canvas<()> {
    gpui::canvas(
        |_, _, _| (),
        move |b, _, window, _| {
            let w = f32::from(b.size.width);
            if w < 42. || b.size.height < px(14.) {
                return;
            }
            let range = if header { (w - 36.).min(140.) } else { w - 16. };
            let width = range * (0.18 + 0.82 * phase.travel);
            let x = if header { 18. } else { (w - width) * 0.5 };
            let start = point(b.origin.x + px(x), b.origin.y + b.size.height - px(3.));
            window.paint_quad(
                gpui::fill(
                    gpui::Bounds::new(start, size(px(width), px(2.))),
                    to_gpui_hsla_alpha(tint, phase.opacity * 0.86),
                )
                .corner_radii(px(1.)),
            );
        },
    )
    .absolute()
    .inset_0()
    .size_full()
}

// Called after the original pad hit-test. GPUI drops this tiny local state
// when the pointer leaves. No listener and no state allocated for idle pads.
pub(in crate::gpui_app) fn hover_inset(window: &mut Window, preview: bool, now: Instant) -> f32 {
    let id = if preview {
        "preview-hint-in"
    } else {
        "launch-hint-in"
    };
    window.with_global_id(id.into(), |key, window| {
        window.with_element_state(key, |then: Option<Instant>, _| {
            let start = then.unwrap_or(now);
            let offset = timing::sample(start, now, 95).map_or(0., |p| 4. * (1. - p.travel));
            (offset, start)
        })
    })
}
