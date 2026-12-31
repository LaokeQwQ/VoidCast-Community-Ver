use super::*;

fn queue(count: usize) -> AudioProcessing {
    let mut q = AudioProcessing::default();
    q.add(
        (0..count)
            .map(|i| PathBuf::from(format!("{i}.wav")))
            .collect(),
        false,
    );
    q
}

#[test]
fn defaults_are_dry_and_local_and_do_not_launch_any_work() {
    let mut q = AudioProcessing::default();
    assert!(!q.expanded);
    assert_eq!(q.plan().unwrap().target, Some(-18));
    assert!(!q.busy());
    assert!(!q.begin());
    q.add(
        vec![
            "intro.MOV".into(),
            "intro.MOV".into(),
            "first.aiff".into(),
            "cover.png".into(),
            "https://example.invalid/audio.wav".into(),
        ],
        true,
    );
    assert_eq!(q.pending(), 2);
    assert!(!q.busy());
    assert!(q.note.as_ref().unwrap().0.contains('3'));
    q.gain = false;
    assert!(!q.begin());
    assert!(!q.busy());
    assert_eq!(queue(36).items.len(), LIMIT);
}

#[test]
fn finished_files_are_not_copied_again_with_retries() {
    let mut q = queue(3);
    q.target = -23;
    assert!(q.begin());
    assert!(!q.begin());
    q.add(vec!["other.mov".into()], true);
    assert_eq!(q.items.len(), 3);
    q.target = -14;
    assert_eq!(q.batch.as_ref().unwrap().plan.target, Some(-23));
    q.settle(
        Kind::Copy(0),
        Ok(Outcome::Copy("0 - Gain.wav".into())),
        "-1.2 dBTP".into(),
        None,
        false,
    );
    q.settle(
        Kind::Copy(1),
        Err("bad source".into()),
        String::new(),
        None,
        false,
    );
    q.settle(
        Kind::Copy(2),
        Err("stopped".into()),
        String::new(),
        Some(Stop::User),
        false,
    );
    assert_eq!(q.pending(), 2);
    assert_eq!(
        q.items[0].status,
        Status::Complete {
            output: "0 - Gain.wav".into(),
            meter: "-1.2 dBTP".into()
        }
    );
    assert!(matches!(q.items[1].status, Status::Failed(_)));
    assert_eq!(q.items[2].status, Status::Cancelled);
    assert!(q.begin());
    assert_eq!(q.batch.as_ref().unwrap().total, 2);
    assert!(matches!(q.items[0].status, Status::Complete { .. }));
    assert_eq!(q.items[1].status, Status::Ready);
    assert_eq!(q.items[2].status, Status::Ready);
}

#[test]
fn protection_or_disconnect_cancels_remaining_work_without_losing_an_already_published_copy() {
    for reason in [
        Stop::Protected,
        Stop::Timeout,
        Stop::User,
        Stop::Disconnected,
    ] {
        let mut q = queue(2);
        assert!(q.begin());
        q.settle(
            Kind::Copy(0),
            Ok(Outcome::Copy("saved.wav".into())),
            String::new(),
            Some(reason),
            true,
        );
        assert!(matches!(q.items[0].status, Status::Complete { .. }));
        assert_eq!(q.items[1].status, Status::Cancelled);
        q.next(true);
        assert!(!q.busy());
        assert!(q.note.is_some());
    }
}
