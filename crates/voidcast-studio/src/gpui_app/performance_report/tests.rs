use super::*;

pub(super) fn scope(project: u64, on_air: bool) -> Scope {
    Scope {
        project,
        on_air,
        canvas: [1920, 1080],
        preview: Preview {
            quality: 0,
            hover: true,
        },
        accelerated: true,
        output_delay_ms: 0,
    }
}

fn pass(state: &mut State, scope: Scope, now: Instant, cost: f32) {
    state.observe(scope, now).record(
        now,
        Pass {
            render_ms: cost,
            ..Default::default()
        },
    );
}

#[test]
fn on_air_has_its_own_report_which_survives_return_to_editing() {
    let mut s = State::default();
    let now = Instant::now();
    let desk = scope(4, false);
    let show = scope(4, true);
    pass(&mut s, desk, now, 300.);
    let a = now + Duration::from_secs(1);
    pass(&mut s, show, a, 5.);
    let end = a + Duration::from_millis(2200);
    pass(&mut s, show, end, 12.);
    let key = s.selected().unwrap().id;
    pass(&mut s, desk, end + Duration::from_millis(16), 90.);
    let report = s.selected().unwrap();
    assert_eq!(report.id, key);
    assert_eq!(report.counters.compose_passes, 2);
    assert_eq!(report.times.compose.summary().max_ms, Some(12.));
    assert_eq!(report.times.cadence.summary().max_ms, Some(2200.));
    s.show_desk = true;
    assert_eq!(
        s.selected().unwrap().times.compose.summary().max_ms,
        Some(90.)
    );
    let mut changed = desk;
    changed.preview.quality = 1;
    pass(&mut s, changed, end + Duration::from_millis(64), 10.);
    assert_eq!(
        s.selected().unwrap().times.compose.summary().max_ms,
        Some(10.)
    );
    assert!(s.get_mut(key).is_some());
    pass(&mut s, show, end + Duration::from_secs(1), 2.);
    assert!(s.get_mut(key).is_none());
    assert_eq!(s.selected().unwrap().times.cadence.summary().count, 0);
}

#[test]
fn stale_exports_cannot_replace_a_new_project_report() {
    let now = Instant::now();
    let mut s = State::default();
    pass(&mut s, scope(1, true), now, 1.);
    let previous = s.selected().unwrap().id;
    pass(&mut s, scope(1, false), now + Duration::from_secs(1), 2.);
    pass(&mut s, scope(2, false), now + Duration::from_secs(2), 3.);
    assert!(s.last_show.is_none());
    assert!(s.get_mut(previous).is_none());
    assert_eq!(s.selected().unwrap().id.scope.project, 2);
}

#[test]
fn fault_duration_uses_the_transport_clock_and_excludes_operator_holds() {
    let now = Instant::now();
    let show = scope(2, true);
    let mut s = State::default();
    s.observe(show, now).record(
        now,
        Pass {
            fault: true,
            fallback: true,
            ..Default::default()
        },
    );
    let after = now + Duration::from_millis(1700);
    // A hidden desk does not have to repaint to show elapsed failure time.
    assert_eq!(
        s.observe(show, after).longest_block,
        Duration::from_millis(1700)
    );
    s.observe(show, after).record(
        after,
        Pass {
            freeze: true,
            fault: true,
            ..Default::default()
        },
    );
    let later = after + Duration::from_secs(20);
    s.observe(show, later).record(
        later,
        Pass {
            blackout: true,
            waiting: true,
            ..Default::default()
        },
    );
    let run = s.observe(show, later + Duration::from_secs(30));
    assert_eq!(run.longest_block, Duration::from_millis(1700));
    assert_eq!(run.counters.freeze_requested, 1);
    assert_eq!(run.counters.blackout_requested, 1);
    assert_eq!(run.counters.program_fault, 2);
    assert_eq!(run.counters.fallback_black, 1);
}
