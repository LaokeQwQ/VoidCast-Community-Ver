//! Bounded, line-oriented bridge to Studio's signed media transfer helper.
//! Network access, media hashing and pipe I/O stay off the GPUI event loop.
use serde::Deserialize;
use std::{
    env, fs,
    io::{BufRead, BufReader, Read, Write},
    net::Ipv4Addr,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError},
    thread,
    time::{Duration, Instant},
};

// Refuse to start an older helper before it opens a cache or a LAN socket.
const MANIFEST_FORMAT: &str = "v2:ML-DSA-65";
const MAX_LINE: usize = 32 * 1024;
const MAX_SIZE: u64 = 64 << 30;

#[derive(Debug, Clone)]
pub struct TransferConfig {
    pub home: PathBuf,
    pub download_ip: Ipv4Addr,
    pub lan_ip: Ipv4Addr,
    pub workers: u8,
    pub p2p: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Ready(String),
    Progress {
        source: String,
        done: u64,
        size: u64,
    },
    Done {
        source: String,
        path: PathBuf,
        size: u64,
    },
    Error(Failure),
    Stopped,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    PublisherKey,
    ManifestVersion,
    SignatureMismatch,
    OutdatedHelper,
    Detail(String),
}

impl From<&str> for Failure {
    fn from(message: &str) -> Self {
        Self::Detail(message.to_owned())
    }
}

#[derive(Deserialize)]
#[serde(tag = "event", rename_all = "lowercase", deny_unknown_fields)]
enum Wire {
    Ready {
        message: String,
    },
    Progress {
        source: String,
        // Go marks this field omitempty, so an initial zero can be absent.
        #[serde(default)]
        done: u64,
        size: u64,
    },
    Done {
        source: String,
        path: PathBuf,
        size: u64,
    },
    Error {
        code: Option<String>,
        message: String,
    },
}

fn valid_cache_file(cache: &Path, path: &Path, size: u64) -> bool {
    if !path.is_absolute() || path.parent() != Some(cache) {
        return false;
    }
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let Some((hash, ext)) = name.split_once('.') else {
        return false;
    };
    hash.len() == 64
        && hash
            .bytes()
            .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f'))
        && matches!(
            ext,
            "mp4"
                | "mov"
                | "mkv"
                | "webm"
                | "avi"
                | "m4v"
                | "hap"
                | "gif"
                | "png"
                | "jpg"
                | "jpeg"
                | "webp"
                | "bmp"
        )
        && fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && m.len() == size)
}

fn decode(line: &[u8], cache: &Path) -> Option<Event> {
    let size_ok = |source: &str, size: u64| {
        matches!(source, "lan" | "origin" | "cache") && (1..=MAX_SIZE).contains(&size)
    };
    let text = |s: String| {
        s.chars()
            .filter(|c| !c.is_control())
            .take(512)
            .collect::<String>()
    };
    match serde_json::from_slice::<Wire>(line).ok()? {
        Wire::Ready { message } => Some(Event::Ready(text(message))),
        Wire::Error { code, message } => Some(Event::Error(match code.as_deref() {
            Some("publisher_key") => Failure::PublisherKey,
            Some("manifest_version") => Failure::ManifestVersion,
            Some("media_signature") => Failure::SignatureMismatch,
            // Pre-v2 helpers do not emit error codes.
            None if message == "flag provided but not defined: -require-format" => {
                Failure::OutdatedHelper
            }
            _ => Failure::Detail(text(message)),
        })),
        Wire::Progress { source, done, size } if size_ok(&source, size) && done <= size => {
            Some(Event::Progress { source, done, size })
        }
        Wire::Done { source, path, size }
            if size_ok(&source, size) && valid_cache_file(cache, &path, size) =>
        {
            Some(Event::Done { source, path, size })
        }
        _ => None,
    }
}

fn read_events(reader: impl Read, cache: &Path, tx: SyncSender<Event>) {
    let mut input = BufReader::new(reader);
    let mut line = Vec::new();
    let mut ready = false;
    loop {
        line.clear();
        match input
            .by_ref()
            .take(MAX_LINE as u64 + 1)
            .read_until(b'\n', &mut line)
        {
            Ok(0) => return,
            Ok(_) if line.len() <= MAX_LINE && line.ends_with(b"\n") => {}
            _ => {
                let _ = tx.send(Event::Error(
                    "Truncated or oversized transfer response".into(),
                ));
                return;
            }
        }
        let Some(event) = decode(&line, cache) else {
            let _ = tx.send(Event::Error(
                "Invalid transfer response or missing cache file".into(),
            ));
            return;
        };
        match &event {
            Event::Error(_) if !ready => {
                // Startup failures are terminal, unlike per-job errors.
                let _ = tx.send(event);
                return;
            }
            Event::Ready(_) if !ready => ready = true,
            Event::Ready(_) | Event::Done { .. } | Event::Progress { .. }
                if !ready || matches!(&event, Event::Ready(_)) =>
            {
                let _ = tx.send(Event::Error("Unexpected transfer startup sequence".into()));
                return;
            }
            _ => {}
        }
        // Coalesce pressure by dropping only intermediate progress, never a
        // completion or error. Disconnecting the receiver also unblocks send.
        if matches!(event, Event::Progress { .. }) {
            if matches!(tx.try_send(event), Err(TrySendError::Disconnected(_))) {
                return;
            }
        } else if tx.send(event).is_err() {
            return;
        }
    }
}

pub struct Transfer {
    child: Child,
    jobs: Option<SyncSender<Vec<u8>>>,
    events: Receiver<Event>,
    busy: bool,
    stopped: bool,
}

impl Transfer {
    pub fn start(config: TransferConfig) -> Result<Self, String> {
        let helper = crate::runtime_tools::Helper::Transfer
            .path()
            .map_err(|err| err.to_string())?;
        let key = env::var_os("VOIDCAST_ASSET_PUBLIC_KEY")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| config.home.join("transfer.pub"));
        Self::spawn(config, &helper, &key)
    }

    fn spawn(config: TransferConfig, helper: &Path, key: &Path) -> Result<Self, String> {
        if !(1..=16).contains(&config.workers) {
            return Err("Select 1-16 download workers".into());
        }
        if !helper.is_absolute() || !helper.symlink_metadata().is_ok_and(|m| m.is_file()) {
            return Err("Place voidcast-transfer in Runtime or beside Studio".into());
        }
        let cache = std::path::absolute(config.home.join("cache")).map_err(|e| e.to_string())?;
        let mut command = Command::new(helper);
        command
            .args(["--require-format", MANIFEST_FORMAT])
            .arg("--cache")
            .arg(&cache)
            .arg("--public-key")
            .arg(key)
            .arg("--workers")
            .arg(config.workers.to_string())
            .arg("--download-ip")
            .arg(config.download_ip.to_string())
            .arg("--lan-ip")
            .arg(config.lan_ip.to_string())
            .env_remove("VOIDCAST_HUB_TOKEN")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if config.p2p {
            command.arg("--p2p");
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000); // CREATE_NO_WINDOW
        }
        let child = command
            .spawn()
            .map_err(|e| format!("Cannot start voidcast-transfer: {e}"))?;
        let (tx, events) = mpsc::sync_channel(16);
        let (jobs, rx) = mpsc::sync_channel::<Vec<u8>>(1);
        // Construct the owner first so any thread startup failure also reaps the child.
        let mut service = Self {
            child,
            jobs: Some(jobs),
            events,
            busy: false,
            stopped: false,
        };
        let reader = service
            .child
            .stdout
            .take()
            .ok_or("No transfer output pipe")?;
        let mut writer = service.child.stdin.take().ok_or("No transfer input pipe")?;
        thread::Builder::new()
            .name("media-events".into())
            .spawn(move || read_events(reader, &cache, tx))
            .map_err(|e| e.to_string())?;
        thread::Builder::new()
            .name("media-jobs".into())
            .spawn(move || {
                while let Ok(job) = rx.recv() {
                    if writer.write_all(&job).is_err() {
                        break;
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(service)
    }

    pub fn fetch(&mut self, manifest: &Path) -> Result<(), String> {
        if self.busy {
            return Err("A media download is already running".into());
        }
        let jobs = self.jobs.as_ref().ok_or("Transfer stopped")?;
        let manifest = manifest
            .to_str()
            .filter(|s| !s.is_empty() && s.len() < MAX_LINE && !s.contains('\0'))
            .ok_or("Expected a UTF-8 manifest path")?;
        let mut line = serde_json::to_vec(&serde_json::json!({"manifest":manifest}))
            .map_err(|e| e.to_string())?;
        line.push(b'\n');
        if line.len() > MAX_LINE {
            return Err("Manifest path too long".into());
        }
        jobs.try_send(line)
            .map_err(|_| "Cannot send a transfer request")?;
        self.busy = true;
        Ok(())
    }

    pub fn poll(&mut self) -> Option<Event> {
        if self.stopped {
            return None;
        }
        match self.events.try_recv() {
            Ok(e) => {
                if matches!(e, Event::Done { .. } | Event::Error(_)) {
                    self.busy = false;
                }
                Some(e)
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                self.jobs.take();
                let _ = self.child.try_wait();
                if std::mem::take(&mut self.busy) {
                    // EOF after progress is not completion, even at 100%.
                    return Some(Event::Error(
                        "Transfer interrupted before the file was verified. Retry the manifest."
                            .into(),
                    ));
                }
                self.stopped = true;
                Some(Event::Stopped)
            }
        }
    }
}

impl Drop for Transfer {
    fn drop(&mut self) {
        // EOF makes the helper cancel its network work and clean temporary
        // files. Force termination only if the child does not honor EOF.
        self.jobs.take();
        self.child.stdin.take();
        let until = Instant::now() + Duration::from_millis(150);
        loop {
            match self.child.try_wait() {
                Ok(Some(_)) => return,
                Ok(None) if Instant::now() < until => thread::sleep(Duration::from_millis(2)),
                _ => break,
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn validates_output_before_ui_receives_it() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        fs::create_dir(&cache).unwrap();
        let good = cache.join(format!("{}.mp4", "f".repeat(64)));
        fs::write(&good, b"clip").unwrap();
        let done = |path: &Path, size: u64| {
            let json = serde_json::to_vec(&serde_json::json!({
                "event":"done","path":path,"source":"lan","size":size,
            }))
            .unwrap();
            decode(&json, &cache)
        };
        assert!(matches!(done(&good, 4), Some(Event::Done { size: 4, .. })));
        assert!(done(&good, 3).is_none());
        assert!(done(&good, 0).is_none());
        for path in [
            good.with_extension("exe"),
            tmp.path().join(good.file_name().unwrap()),
            cache.join("untrusted.png"),
        ] {
            fs::write(&path, b"clip").unwrap();
            assert!(done(&path, 4).is_none());
        }
        assert!(decode(
            br#"{"event":"progress","done":6,"size":5,"source":"lan"}"#,
            &cache
        )
        .is_none());
        assert!(decode(
            br#"{"event":"progress","done":1,"size":5,"source":"invalid"}"#,
            &cache
        )
        .is_none());
        assert!(matches!(
            decode(
                br#"{"event":"progress","size":5,"source":"origin"}"#,
                &cache
            ),
            Some(Event::Progress {
                done: 0,
                size: 5,
                ..
            })
        ));
        assert!(decode(br#"{"event":"progress","size":5}"#, &cache).is_none());
        assert!(decode(br#"{"event":"stopped"}"#, &cache).is_none());
        assert!(decode(br#"{"event":"ready","message":"ok","key":"other"}"#, &cache).is_none());
    }

    #[test]
    fn signature_failures_are_actionable_without_parsing_translated_text() {
        for (code, failure) in [
            ("publisher_key", Failure::PublisherKey),
            ("manifest_version", Failure::ManifestVersion),
            ("media_signature", Failure::SignatureMismatch),
            ("future", Failure::Detail("detail".into())),
        ] {
            let json = serde_json::json!({"event":"error","code":code,"message":"detail"});
            assert_eq!(
                decode(json.to_string().as_bytes(), Path::new(".")),
                Some(Event::Error(failure))
            );
        }
        assert_eq!(
            decode(
                br#"{"event":"error","message":"flag provided but not defined: -require-format"}"#,
                Path::new(".")
            ),
            Some(Event::Error(Failure::OutdatedHelper))
        );
    }

    #[test]
    fn bounded_stream_drops_progress_and_rejects_truncation() {
        let (tx, rx) = mpsc::sync_channel(2);
        let line = b"{\"event\":\"progress\",\"source\":\"origin\",\"done\":10,\"size\":11}\n";
        let ready = b"{\"event\":\"ready\",\"message\":\"ok\"}\n";
        let mut input = ready.to_vec();
        input.extend(line.repeat(100));
        read_events(&input[..], Path::new("."), tx);
        assert_eq!(rx.recv().unwrap(), Event::Ready("ok".into()));
        assert!(matches!(rx.recv().unwrap(), Event::Progress { .. }));
        assert!(rx.recv().is_err());
        for data in [
            &vec![b'-'; MAX_LINE + 1][..],
            &line[..line.len() - 1],
            b"invalid\n",
        ] {
            let (tx, rx) = mpsc::sync_channel(2);
            read_events(data, Path::new("."), tx);
            assert!(matches!(rx.recv().unwrap(), Event::Error(_)));
            assert!(rx.recv().is_err());
        }
    }

    #[test]
    fn startup_errors_and_protocol_failures_cannot_be_followed_by_success() {
        let ready = b"{\"event\":\"ready\",\"message\":\"ok\"}\n";
        let error = b"{\"event\":\"error\",\"message\":\"no key\"}\n";
        let progress = b"{\"event\":\"progress\",\"source\":\"origin\",\"done\":3,\"size\":3}\n";
        for input in [
            [progress.as_slice(), ready].concat(),
            [ready.as_slice(), ready, progress].concat(),
            [error.as_slice(), ready, progress].concat(),
        ] {
            let (tx, rx) = mpsc::sync_channel(4);
            read_events(&input[..], Path::new("."), tx);
            let messages = rx.iter().collect::<Vec<_>>();
            assert!(matches!(messages.last(), Some(Event::Error(_))));
            assert!(!messages.iter().any(|e| matches!(e, Event::Progress { .. })));
        }
        // A manifest error after startup is recoverable in the same helper.
        let (tx, rx) = mpsc::sync_channel(4);
        read_events(
            &[ready.as_slice(), error, progress].concat()[..],
            Path::new("."),
            tx,
        );
        assert!(matches!(rx.iter().last(), Some(Event::Progress { .. })));
    }

    fn wait_for(service: &mut Transfer) -> Event {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(event) = service.poll() {
                return event;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for a media event"
            );
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    #[ignore = "requires the local voidcast-transfer and voidcast-sign Go binaries"]
    fn go_transfer_roundtrip() {
        let bin = PathBuf::from(
            env::var_os("VOIDCAST_TEST_BIN_DIR")
                .expect("set VOIDCAST_TEST_BIN_DIR to target/debug"),
        );
        assert!(bin.is_absolute());
        let helper = bin.join(format!("voidcast-transfer{}", env::consts::EXE_SUFFIX));
        let signer = bin.join(format!("voidcast-sign{}", env::consts::EXE_SUFFIX));
        let sign = || {
            let mut cmd = Command::new(&signer);
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(0x08000000);
            }
            cmd.stdin(Stdio::null()).stdout(Stdio::null());
            cmd
        };
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("素材 Studio");
        fs::create_dir(&home).unwrap();
        let key = home.join("transfer.pub");
        let private = tmp.path().join("publisher.key");
        let cfg = TransferConfig {
            home: home.clone(),
            download_ip: Ipv4Addr::LOCALHOST,
            lan_ip: Ipv4Addr::UNSPECIFIED,
            workers: 4,
            p2p: false,
        };
        let mut missing = Transfer::spawn(cfg.clone(), &helper, &key).unwrap();
        assert!(matches!(wait_for(&mut missing), Event::Error(_)));
        assert_eq!(wait_for(&mut missing), Event::Stopped);
        assert!(missing.poll().is_none());
        drop(missing);

        let legacy_key = home.join("legacy.pub");
        fs::write(&legacy_key, b"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=").unwrap();
        let mut legacy = Transfer::spawn(cfg.clone(), &helper, &legacy_key).unwrap();
        assert_eq!(wait_for(&mut legacy), Event::Error(Failure::PublisherKey));
        assert_eq!(wait_for(&mut legacy), Event::Stopped);
        drop(legacy);

        assert!(sign()
            .arg("keygen")
            .arg("--private")
            .arg(&private)
            .arg("--public")
            .arg(&key)
            .status()
            .unwrap()
            .success());
        let media = home.join("测试.png");
        let manifest = home.join("测试.voidasset.json");
        let image = include_bytes!("../../../assets/samples/stage_monolith_still.png");
        fs::write(&media, image).unwrap();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let url = format!("http://{}/media", listener.local_addr().unwrap());
        assert!(sign()
            .arg("sign")
            .arg("--private")
            .arg(&private)
            .arg("--file")
            .arg(&media)
            .arg("--url")
            .arg(&url)
            .arg("--out")
            .arg(&manifest)
            .status()
            .unwrap()
            .success());
        let worker = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            socket
                .set_write_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut request = String::new();
            let mut reader = BufReader::new(&socket);
            while request.len() < 16 * 1024 && !request.ends_with("\r\n\r\n") {
                if reader.read_line(&mut request).unwrap() == 0 {
                    break;
                }
            }
            assert!(request.starts_with("GET /media HTTP"));
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                image.len()
            )
            .unwrap();
            socket.write_all(image).unwrap();
        });
        let mut service = Transfer::spawn(cfg.clone(), &helper, &key).unwrap();
        service.fetch(&manifest).unwrap();
        assert!(service.fetch(&manifest).is_err());
        assert!(matches!(wait_for(&mut service), Event::Ready(_)));
        loop {
            match wait_for(&mut service) {
                Event::Progress { .. } => {}
                Event::Done { source, path, size } => {
                    assert_eq!(source, "origin");
                    assert_eq!(size, image.len() as u64);
                    assert_eq!(fs::read(path).unwrap(), image.as_slice());
                    break;
                }
                other => panic!("unexpected transfer event: {other:?}"),
            }
        }
        worker.join().unwrap();
        let old_manifest = home.join("legacy.voidasset.json");
        fs::write(&old_manifest, br#"{"asset":{"version":1},"signature":""}"#).unwrap();
        service.fetch(&old_manifest).unwrap();
        assert_eq!(
            wait_for(&mut service),
            Event::Error(Failure::ManifestVersion)
        );
        // A rejected old manifest must not block a fresh, valid request.
        service.fetch(&manifest).unwrap();
        assert!(matches!(wait_for(&mut service),Event::Done{source,..} if source=="cache"));
        service.fetch(&home.join("missing.json")).unwrap();
        assert!(matches!(wait_for(&mut service), Event::Error(_)));
        service.child.kill().unwrap();
        assert_eq!(wait_for(&mut service), Event::Stopped);
        assert!(service.fetch(&manifest).is_err());
        drop(service);

        // Start with an empty cache. Leave the HTTP response incomplete and
        // verify that dropping the Studio handle cancels the child immediately.
        let mut cfg = cfg;
        cfg.home = home.join("cancel");
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let url = format!("http://{}/slow", listener.local_addr().unwrap());
        let manifest = home.join("slow.voidasset.json");
        assert!(sign()
            .arg("sign")
            .arg("--private")
            .arg(&private)
            .arg("--file")
            .arg(&media)
            .arg("--url")
            .arg(&url)
            .arg("--out")
            .arg(&manifest)
            .status()
            .unwrap()
            .success());
        let mut active = Transfer::spawn(cfg.clone(), &helper, &key).unwrap();
        active.fetch(&manifest).unwrap();
        assert!(matches!(wait_for(&mut active), Event::Ready(_)));
        listener.set_nonblocking(true).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut socket = loop {
            if let Ok((socket, _)) = listener.accept() {
                break socket;
            }
            assert!(Instant::now() < deadline, "no media request");
            thread::sleep(Duration::from_millis(5));
        };
        socket.set_nonblocking(false).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut reader = BufReader::new(&mut socket);
        let mut request = String::new();
        while request.len() < 16 * 1024 && !request.ends_with("\r\n\r\n") {
            if reader.read_line(&mut request).unwrap() == 0 {
                break;
            }
        }
        assert!(request.starts_with("GET /slow HTTP"));
        drop(active);
        let mut byte = [0];
        match socket.read(&mut byte) {
            Ok(0) => {}
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted
                ) => {}
            result => panic!("child did not close download: {result:?}"),
        }
        assert!(cfg.home.join("cache").read_dir().unwrap().next().is_none());
    }
}
