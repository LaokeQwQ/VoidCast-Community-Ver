//! Nested in gpui_app::recommendations::audio to share its checked file,
//! command builder and supervised child, including platform-specific teardown.
use super::{command_with_limit, local_file, portable, Process, Purpose, RATE};
use crate::song_analysis::{measure_reader, AnalysisError, Report, FILE_RATE, MAX_MS};
use std::{
    path::Path,
    sync::atomic::{AtomicBool, AtomicU32, Ordering},
    thread,
    time::{Duration, Instant},
};

const _: () = assert!(RATE == FILE_RATE);

pub(crate) fn stream_song(
    path: &Path,
    cancel: &AtomicBool,
    progress: &AtomicU32,
) -> Result<Report, AnalysisError> {
    use AnalysisError::{Busy, Cancelled, NotLocal, Timeout, Unavailable, Unreadable};
    let check = || {
        if cancel.load(Ordering::Acquire) {
            Err(Cancelled)
        } else {
            Ok(())
        }
    };
    check()?;
    let purpose = Purpose::Groove { start_seconds: 0 };
    let input = local_file(path, cancel, purpose).ok_or(NotLocal)?;
    let before = input.metadata().map_err(|_| Unreadable)?;
    if !before.is_file() || before.len() == 0 {
        return Err(Unreadable);
    }
    // Ask for one extra second: a long input must fail, not be presented as a
    // complete song. The sample counter rejects the first over-limit block.
    let limit = MAX_MS as usize / 1000 + 1;
    let mut cmd = command_with_limit(path, &input, purpose, limit).ok_or(Unavailable)?;
    check()?;
    let mut process = Process::supervised(&mut cmd).ok_or(Unavailable)?;
    let output = process.child.stdout.take().ok_or(Unreadable)?;
    let report = thread::scope(|scope| {
        // The supervisor must drop inside this scope on an error so a
        // stalled pipe closes before the reader joins.
        let mut process = process;
        let reader = thread::Builder::new()
            .name("vj-song-meter".into())
            .spawn_scoped(scope, move || measure_reader(output, cancel, progress))
            .map_err(|_| Busy)?;
        let start = Instant::now();
        let mut changed = start;
        let mut last = 0;
        let mut tick = || {
            check()?;
            let ms = progress.load(Ordering::Acquire);
            if ms > last {
                changed = Instant::now();
                last = ms;
            }
            if changed.elapsed() > Duration::from_secs(25)
                || start.elapsed() > Duration::from_secs(900)
            {
                return Err(Timeout);
            }
            thread::sleep(Duration::from_millis(20));
            Ok(())
        };
        while !reader.is_finished() {
            tick()?;
        }
        let report = reader.join().map_err(|_| Unreadable)??;
        // Do not reap a macOS group leader before all pipe writers close.
        loop {
            check()?;
            if let Some(status) = process.child.try_wait().map_err(|_| Unreadable)? {
                #[cfg(target_os = "macos")]
                {
                    process.reaped = true;
                }
                return if status.success() {
                    Ok(report)
                } else {
                    Err(Unreadable)
                };
            }
            tick()?;
        }
    })?;
    check()?;
    let unchanged = local_file(path, cancel, purpose)
        .and_then(|file| file.metadata().ok())
        .is_some_and(|after| portable::same(&before, &after));
    check()?;
    if !unchanged {
        return Err(Unreadable);
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_invalid_and_cancelled_requests_before_launch() {
        let stop = AtomicBool::new(false);
        let progress = AtomicU32::new(0);
        let measure = |s: &str| stream_song(Path::new(s), &stop, &progress);
        assert_eq!(measure("relative.mp3"), Err(AnalysisError::NotLocal));
        stop.store(true, Ordering::Release);
        assert_eq!(measure("relative.wav"), Err(AnalysisError::Cancelled));
        assert_eq!(progress.load(Ordering::Acquire), 0);
    }
}
