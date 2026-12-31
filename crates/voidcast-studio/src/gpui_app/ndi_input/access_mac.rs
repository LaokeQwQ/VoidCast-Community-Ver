//! Only the operator's automatic-interface discovery may ask macOS for
//! Bonjour access. Never start a second browse on a different NIC, on launch,
//! on adapter enumeration, or when opening a previously selected preview.
use super::wire::{Directory, Issue};
use std::{
    ffi::c_void,
    net::Ipv4Addr,
    ptr::NonNull,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError},
    },
    time::{Duration, Instant},
};

unsafe extern "C" {
    fn vc_ndi_access_start() -> *mut c_void;
    fn vc_ndi_access_status(request: *mut c_void) -> i32;
    fn vc_ndi_access_cancel(request: *mut c_void);
}

const INITIAL: i32 = 0;
const POLICY: i32 = 2;

pub(super) struct Request(NonNull<c_void>);

impl Request {
    pub(super) fn begin(ip: Ipv4Addr, receive: bool) -> Option<Self> {
        if receive || !ip.is_unspecified() {
            return None;
        }
        // SAFETY: the Objective-C side transfers one retained object, or null
        // on older macOS versions. Only the supervisor owns the handle.
        NonNull::new(unsafe { vc_ndi_access_start() }).map(Self)
    }

    fn state(&self) -> i32 {
        // SAFETY: the request stays retained until Drop. Status is atomic.
        unsafe { vc_ndi_access_status(self.0.as_ptr()) }
    }

    pub(super) fn wait(&self, stop: &Receiver<()>, waiting: &AtomicBool) -> Result<(), Issue> {
        let start = Instant::now();
        wait_for_decision(|| self.state(), || start.elapsed(), stop, waiting)
    }

    pub(super) fn finish(&self, result: Result<Directory, Issue>) -> Result<Directory, Issue> {
        classify(result, self.state())
    }
}

impl Drop for Request {
    fn drop(&mut self) {
        // SAFETY: cancels the browser and consumes the sole transferred retain.
        unsafe { vc_ndi_access_cancel(self.0.as_ptr()) }
    }
}

// Never discard a real result (e.g. a configured NDI discovery server) or
// blame permissions for a runtime/driver error. "Ready" is not a broad grant.
fn classify(result: Result<Directory, Issue>, status: i32) -> Result<Directory, Issue> {
    match result {
        Ok(list) if list.sources.is_empty() && status == POLICY => Err(Issue::LocalNetwork),
        other => other,
    }
}

fn wait_for_decision(
    mut state: impl FnMut() -> i32,
    mut elapsed: impl FnMut() -> Duration,
    stop: &Receiver<()>,
    waiting: &AtomicBool,
) -> Result<(), Issue> {
    // Give the system prompt time before the SDK's short discovery window.
    // The total must stay well below the panel's 15-second startup deadline.
    loop {
        let status = state();
        let age = elapsed();
        match status {
            INITIAL if age < Duration::from_millis(350) => {}
            POLICY if age < Duration::from_secs(7) => waiting.store(true, Ordering::Relaxed),
            _ => break,
        }
        if !matches!(
            stop.recv_timeout(Duration::from_millis(40)),
            Err(RecvTimeoutError::Timeout)
        ) {
            waiting.store(false, Ordering::Relaxed);
            return Err(Issue::Start);
        }
    }
    waiting.store(false, Ordering::Relaxed);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpui_app::ndi_input::wire::Source;
    use std::sync::mpsc::channel;

    #[test]
    fn preview_and_pinned_adapters_never_request_default_browse() {
        assert!(Request::begin(Ipv4Addr::UNSPECIFIED, true).is_none());
        assert!(Request::begin(Ipv4Addr::LOCALHOST, false).is_none());
    }

    #[test]
    fn only_empty_results_with_explicit_policy_error_show_settings() {
        let mut found = Directory::default();
        found.sources.push(Source {
            id: "1".into(),
            name: "test".into(),
        });
        assert_eq!(classify(Ok(found), POLICY).unwrap().sources.len(), 1);
        assert_eq!(
            classify(Err(Issue::Start), POLICY).unwrap_err(),
            Issue::Start
        );
        for state in [0, 1, 3] {
            assert!(classify(Ok(Directory::default()), state).is_ok());
        }
        assert_eq!(
            classify(Ok(Directory::default()), POLICY).unwrap_err(),
            Issue::LocalNetwork
        );
    }

    #[test]
    fn prompt_can_resolve_time_out_or_be_cancelled_before_starting_helper() {
        let (tx, rx) = channel();
        let waiting = AtomicBool::new(false);
        let mut states = [POLICY, 1].into_iter();
        wait_for_decision(|| states.next().unwrap(), || Duration::ZERO, &rx, &waiting).unwrap();
        assert!(!waiting.load(Ordering::Relaxed));
        wait_for_decision(|| POLICY, || Duration::from_secs(8), &rx, &waiting).unwrap();
        tx.send(()).unwrap();
        assert!(wait_for_decision(|| POLICY, || Duration::ZERO, &rx, &waiting).is_err());
        assert!(!waiting.load(Ordering::Relaxed));
    }
}
