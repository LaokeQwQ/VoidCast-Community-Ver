//! One bounded unit of work at a time; no GPUI, device or arena state here.
use super::*;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Stop {
    User,
    Protected,
    Timeout,
    Disconnected,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Copy(usize),
}

impl Kind {
    fn budget(self) -> Duration {
        match self {
            // Each media subprocess has its own shorter duration-based
            // timeout. This cap covers the whole job, including a retry.
            Self::Copy(_) => Duration::from_secs(8 * 3600),
        }
    }
}

pub(super) enum Operation {
    Copy(usize, PathBuf, Plan),
}

pub(super) enum Outcome {
    Copy(PathBuf),
}

impl Operation {
    fn kind(&self) -> Kind {
        match self {
            Self::Copy(i, _, _) => Kind::Copy(*i),
        }
    }

    fn run(self, cancel: &AtomicBool, en: bool, step: &dyn Fn(&str)) -> Result<Outcome, String> {
        if cancel.load(Ordering::Acquire) {
            return Err(String::new());
        }
        match self {
            Self::Copy(_, source, plan) => {
                if user_files::protected(&source) {
                    return Err(crate::msg::get(en, crate::msg::audio::COPY_FILE_OUTSIDE_APP_BEFORE_PROCESSING)
                    .to_owned());
                }
                files::render(&source, plan.target, cancel, en, None, step).map(Outcome::Copy)
            }
        }
    }
}

enum Message {
    Step(String),
    End(Result<Outcome, String>),
}

pub(super) struct Worker {
    pub(super) kind: Kind,
    pub(super) stop: Option<Stop>,
    pub(super) step: String,
    pub(super) progress: u32,
    cancel: Arc<AtomicBool>,
    started: Instant,
    inbox: mpsc::Receiver<Message>,
}

impl Worker {
    pub(super) fn spawn(op: Operation, en: bool) -> std::io::Result<Self> {
        let (send, inbox) = mpsc::channel();
        let kind = op.kind();
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        std::thread::Builder::new()
            .name("media-audio".into())
            .spawn(move || {
                let result = op.run(&flag, en, &|step| {
                    if send.send(Message::Step(step.into())).is_err() {
                        flag.store(true, Ordering::Release);
                    }
                });
                let _ = send.send(Message::End(result));
            })?;
        Ok(Self {
            kind,
            stop: None,
            step: String::new(),
            progress: 0,
            cancel,
            started: Instant::now(),
            inbox,
        })
    }

    pub(super) fn cancel(&mut self, reason: Stop) {
        self.stop.get_or_insert(reason);
        self.cancel.store(true, Ordering::Release);
    }

    // A cancelled worker keeps the slot until the backend has reaped its
    // child process. Never overlap a second worker or block the UI on join.
    pub(super) fn poll(&mut self, now: Instant) -> Option<Result<Outcome, String>> {
        if now.saturating_duration_since(self.started) >= self.kind.budget() {
            self.cancel(Stop::Timeout);
        }
        loop {
            match self.inbox.try_recv() {
                Ok(Message::Step(text)) => {
                    self.progress = self.progress.saturating_add(1);
                    self.step = text;
                }
                Ok(Message::End(result)) => return Some(result),
                Err(mpsc::TryRecvError::Empty) => return None,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.cancel(Stop::Disconnected);
                    return Some(Err(String::new()));
                }
            }
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn timeout_disconnect_and_drop_cancel_without_reusing_a_live_slot() {
        let (tx, inbox) = mpsc::channel();
        let flag = Arc::new(AtomicBool::new(false));
        let now = Instant::now();
        let mut worker = Worker {
            kind: Kind::Copy(0),
            step: String::new(),
            progress: 0,
            stop: None,
            cancel: flag.clone(),
            started: now,
            inbox,
        };
        tx.send(Message::Step("分析".into())).unwrap();
        assert!(worker.poll(now).is_none());
        assert_eq!(worker.step, "分析");
        assert!(worker.poll(now + worker.kind.budget()).is_none());
        assert_eq!(worker.stop, Some(Stop::Timeout));
        assert!(flag.load(Ordering::Acquire));
        drop(tx);
        assert!(matches!(worker.poll(now), Some(Err(_))));
        assert_eq!(worker.stop, Some(Stop::Timeout));
        flag.store(false, Ordering::Release);
        drop(worker);
        assert!(flag.load(Ordering::Acquire));
    }
}
