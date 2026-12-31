//! Geometry is derived, not saved back into the show. A narrower screen
//! must not delete a pane, change an instrument or overwrite desktop widths.
#[cfg(any(feature = "gpui-ui", test))]
use super::Arrangement;
use super::{Layout, Panel, Preferences};

#[cfg(any(feature = "gpui-ui", test))]
const COMBINE_BELOW: f32 = 1280.;

#[cfg(any(feature = "gpui-ui", test))]
#[derive(Clone, Copy, Debug)]
pub(crate) struct DockPlan {
    pub layout: Arrangement,
    pub tabs: bool,
    compact: bool,
}

impl Preferences {
    pub(crate) fn desk_kind(&self) -> Layout {
        if self.layout != Layout::Custom {
            return self.layout;
        }
        // Old preferences have no origin. Preserve the old live layout,
        // and recognize the two original three-panel presets by their order.
        self.custom_origin
            .unwrap_or_else(|| match self.custom.visible {
                [true, true, false, false] => Layout::Perform,
                [true, false, true, true] if self.custom.order[0] == Panel::Browser => {
                    Layout::Browse
                }
                [true, false, true, true] if !self.custom.booth => Layout::Beginner,
                _ => Layout::Studio,
            })
    }
}

#[cfg(any(feature = "gpui-ui", test))]
impl Preferences {
    pub(crate) fn dock_plan(&self, width: f32) -> DockPlan {
        let mut layout = self.arrangement();
        let kind = self.desk_kind();
        let compact = kind == Layout::Studio
            && width < COMBINE_BELOW
            && !self.split_narrow
            && layout.visible == [true; 4]
            && layout.order.windows(2).any(|pair| {
                matches!(
                    pair,
                    [Panel::Mixer, Panel::Clip] | [Panel::Clip, Panel::Mixer]
                )
            });
        if compact {
            layout.visible[Panel::Mixer as usize] = false;
            layout.widths = if self.layout == Layout::Custom {
                self.laptop_widths
            } else {
                None
            }
            .unwrap_or([846, 448, 454, 490]);
        }
        let tabs = compact || (kind == Layout::Beginner && !layout.visible[Panel::Mixer as usize]);
        DockPlan {
            layout,
            tabs,
            compact,
        }
    }

    pub(crate) fn reset_desk(&mut self) {
        self.custom_origin = Some(Layout::Studio);
        self.custom = Arrangement::default();
        self.laptop_widths = None;
        self.split_narrow = false;
    }

    /// Called only at the end of a divider drag. An old mouse-up from a
    /// different panel set must not resize or switch the current workspace.
    pub(crate) fn resize_dock(&mut self, width: f32, plan: DockPlan, sizes: &[f32]) -> bool {
        let now = self.dock_plan(width);
        if now.layout != plan.layout
            || now.tabs != plan.tabs
            || now.compact != plan.compact
            || sizes.len() != plan.layout.panels().count()
            || !sizes.iter().all(|v| v.is_finite() && *v > 0.)
        {
            return false;
        }
        let mut widths = plan.layout.widths;
        for (kind, &size) in plan.layout.panels().zip(sizes) {
            widths[kind as usize] = size.round().clamp(1., 32768.) as u16;
        }
        if plan.compact {
            self.customize(|_| {});
            self.laptop_widths = Some(widths);
        } else {
            self.customize(|layout| layout.widths = widths);
        }
        true
    }
}

#[cfg(feature = "gpui-ui")]
impl DockPlan {
    /// Stable while the pointer moves. Rebuild GPUI's initial divider
    /// positions only when the window, panel set or committed weights change.
    pub(crate) fn group_id(&self, width: f32) -> usize {
        let mut key = width.round() as usize;
        for kind in self.layout.order {
            let i = kind as usize;
            key = key.wrapping_mul(8) + (i << 1) + usize::from(self.layout.visible[i]);
            key = key
                .wrapping_mul(32769)
                .wrapping_add(self.layout.widths[i] as usize);
        }
        key.wrapping_mul(2) + usize::from(self.tabs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preferences::Density;

    #[test]
    fn dragging_or_toggling_never_changes_instrument_or_preset_intent() {
        for layout in [
            Layout::Studio,
            Layout::Beginner,
            Layout::Perform,
            Layout::Browse,
        ] {
            let mut prefs = Preferences {
                layout,
                ..Preferences::default()
            };
            let plan = prefs.dock_plan(960.);
            let sizes: Vec<_> = plan.layout.sizes(960.).iter().map(|s| s.1).collect();
            assert!(prefs.resize_dock(960., plan, &sizes));
            prefs.customize(|a| a.density = Density::Compact);
            prefs.customize(|a| a.booth = !a.booth);
            assert_eq!(prefs.layout, Layout::Custom);
            assert_eq!(prefs.desk_kind(), layout);
            let mut saved: Preferences =
                serde_json::from_slice(&serde_json::to_vec(&prefs).unwrap()).unwrap();
            saved.layout = Layout::Studio;
            saved.layout = Layout::Custom;
            assert_eq!(saved.desk_kind(), layout);
        }
    }

    #[test]
    fn laptop_tabs_keep_both_widths_and_respect_hidden_panels() {
        let mut p = Preferences::default();
        let desktop = p.arrangement();
        let narrow = p.dock_plan(960.);
        assert!(narrow.tabs);
        assert!(narrow.layout.sizes(960.)[0].1 >= 436.);
        assert!(!p.resize_dock(1600., narrow, &[436., 244., 280.]));
        assert!(p.resize_dock(960., narrow, &[436., 244., 280.]));
        assert_eq!(p.arrangement(), desktop);
        assert_eq!(p.dock_plan(960.).layout.sizes(960.)[2].1, 280.);
        let wide = p.dock_plan(1600.);
        assert!(!wide.tabs);
        assert!(p.resize_dock(1600., wide, &[480., 334., 366., 420.]));
        assert_eq!(p.dock_plan(960.).layout.sizes(960.)[2].1, 280.);
        assert_eq!(p.dock_plan(1600.).layout.widths, [480, 334, 366, 420]);
        p.split_narrow = true;
        assert!(!p.dock_plan(960.).tabs);
        p.split_narrow = false;
        p.customize(|a| a.order.swap(0, 1));
        assert!(!p.dock_plan(1024.).tabs);
        p.customize(|a| {
            a.order = Panel::ALL;
            a.toggle(Panel::Clip);
        });
        assert!(!p.dock_plan(960.).tabs);
        assert!(!p.dock_plan(960.).layout.visible[2]);
        p.reset_desk();
        assert_eq!(p.dock_plan(960.).layout, narrow.layout);
    }

    #[test]
    fn legacy_live_desks_and_corrupt_weights_are_distinct() {
        let mut p: Preferences = serde_json::from_str(r#"{"layout":"custom"}"#).unwrap();
        p.custom.visible = [true, true, false, false];
        assert_eq!(p.desk_kind(), Layout::Perform);
        p.laptop_widths = Some([0, 1, 1, 1]);
        assert!(p.validate().is_err());
        p.laptop_widths = None;
        p.custom_origin = Some(Layout::Custom);
        assert!(p.validate().is_err());
    }
}
