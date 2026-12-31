use super::*;

fn pattern(steps: u8) -> Sequence {
    Sequence {
        enabled: true,
        levels: std::array::from_fn(|i| (i % 5) as u8),
        curve: Curve::Glide,
        steps,
        depth: 55,
    }
}

#[test]
fn shifts_wrap_one_visible_step_and_undo_at_each_resolution() {
    for steps in [4, 8, 16] {
        let old = pattern(steps);
        let stride = 16 / usize::from(steps);
        let earlier = Variation::Earlier.apply(old).unwrap();
        let later = Variation::Later.apply(old).unwrap();
        assert_eq!(earlier.levels[16 - stride], old.levels[0]);
        assert_eq!(later.levels[0], old.levels[16 - stride]);
        assert_eq!(Variation::Later.apply(earlier), Some(old));
        assert_eq!(Variation::Earlier.apply(later), Some(old));
        for variant in [
            Variation::Earlier,
            Variation::Later,
            Variation::Beat,
            Variation::Offbeat,
            Variation::Backbeat,
        ] {
            if let Some(next) = variant.apply(old) {
                assert_eq!(
                    Sequence {
                        levels: old.levels,
                        ..next
                    },
                    old
                );
                for i in 0..16 {
                    if i % stride != 0 {
                        assert_eq!(next.levels[i], old.levels[i]);
                    }
                }
            }
        }
    }
}

#[test]
fn rhythm_variations_hit_the_drawn_beats_only() {
    for steps in [4, 8, 16] {
        let old = pattern(steps);
        let hits = |v: Variation| {
            v.apply(old).map(|s| {
                (0..16)
                    .step_by(16 / usize::from(steps))
                    .filter(|&i| s.levels[i] != 0)
                    .collect::<Vec<_>>()
            })
        };
        assert_eq!(hits(Variation::Beat), Some(vec![0, 4, 8, 12]));
        assert_eq!(hits(Variation::Backbeat), Some(vec![4, 12]));
        assert_eq!(
            hits(Variation::Offbeat),
            (steps != 4).then_some(vec![2, 6, 10, 14])
        );
    }
    assert!(Variation::Earlier.apply(pattern(0)).is_none());
}

#[test]
fn stale_menu_cannot_follow_a_changed_pattern_or_identical_clip_reassignment() {
    let mut ws = StudioWorkspace::new();
    ws.select_clip_for_preview(3, 0).unwrap();
    let scope = FxScope::Clip;
    let target = scope.resolve(&ws).unwrap();
    let lane = Lane {
        key: fx_history::Key::new(target, &ws),
        kind: 8,
        current: pattern(8),
    };
    let mut slot = crate::fx::new_slot(8).unwrap();
    slot.sequence = lane.current;
    *target.rack_mut(&mut ws).unwrap() = vec![slot.clone()];
    assert!(lane.matches(scope, &ws));
    assert!(!lane.matches(FxScope::Layer, &ws));
    target.rack_mut(&mut ws).unwrap()[0].sequence.levels[0] = 4;
    assert!(!lane.matches(scope, &ws));
    let shader = ws.clip_matrix.slot(3, 0).unwrap().shader_kind.unwrap();
    ws.assign_slot_shader(3, 0, shader, "Replacement").unwrap();
    let target = scope.resolve(&ws).unwrap();
    *target.rack_mut(&mut ws).unwrap() = vec![slot];
    assert!(!lane.matches(scope, &ws));
}

#[test]
fn checking_a_stale_preview_keeps_next_beat_armed() {
    let mut ws = StudioWorkspace::new();
    let program = ws.arena.effects_stack.clone();
    let mut slot = crate::fx::new_slot(8).unwrap();
    slot.sequence = pattern(16);
    assert!(ws.audition_rack(vec![slot]));
    assert!(ws.arm_rack());
    let lane = Lane {
        key: fx_history::Key::new(FxTarget::Preview, &ws),
        kind: 8,
        current: pattern(4),
    };
    assert!(!lane.matches(FxScope::Composition, &ws));
    assert!(ws.arena.audition.next_beat);
    assert_eq!(ws.arena.effects_stack, program);
}
