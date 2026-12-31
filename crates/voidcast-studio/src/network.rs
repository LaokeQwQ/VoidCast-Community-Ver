//! Per-purpose IPv4 settings. Explicit addresses never silently select another adapter.
use serde::{Deserialize, Serialize};
use std::io::{self, Read};
use std::net::Ipv4Addr;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct NetworkSettings {
    pub download: Ipv4Addr,
    pub ndi: Ipv4Addr,
    pub dj: Ipv4Addr,
    pub control: Ipv4Addr,
    pub lan: Ipv4Addr,
    pub workers: u8,
    pub p2p: bool,
}

impl Default for NetworkSettings {
    fn default() -> Self {
        Self {
            download: Ipv4Addr::UNSPECIFIED,
            ndi: Ipv4Addr::UNSPECIFIED,
            dj: Ipv4Addr::UNSPECIFIED,
            control: Ipv4Addr::UNSPECIFIED,
            lan: Ipv4Addr::UNSPECIFIED,
            workers: 4,
            p2p: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    Download,
    Ndi,
    Dj,
    Control,
    Lan,
}

impl Route {
    pub const ALL: [Self; 5] = [Self::Download, Self::Ndi, Self::Dj, Self::Control, Self::Lan];
    pub fn ip(self, settings: NetworkSettings) -> Ipv4Addr {
        match self {
            Self::Download => settings.download,
            Self::Ndi => settings.ndi,
            Self::Dj => settings.dj,
            Self::Control => settings.control,
            Self::Lan => settings.lan,
        }
    }
    pub fn assign(self, settings: &mut NetworkSettings, ip: Ipv4Addr) {
        match self {
            Self::Download => settings.download = ip,
            Self::Ndi => settings.ndi = ip,
            Self::Dj => settings.dj = ip,
            Self::Control => settings.control = ip,
            Self::Lan => settings.lan = ip,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct Adapter {
    pub name: String,
    pub ip: Ipv4Addr,
    pub prefix: u8,
    pub index: u32,
}

#[derive(Debug, Default, Deserialize)]
pub struct Inventory {
    pub adapters: Vec<Adapter>,
    pub ndi_available: bool,
}

#[derive(Debug, Deserialize)]
pub struct NdiStatus {
    pub message: String,
    pub ndi_available: bool,
}

impl NetworkSettings {
    pub fn valid(&self) -> bool {
        (1..=16).contains(&self.workers)
            && Route::ALL.iter().all(|route| {
                let ip = route.ip(*self);
                !ip.is_broadcast() && !ip.is_multicast()
            })
            && (self.lan.is_unspecified() || self.lan.is_private())
    }

    pub fn missing(&self, inventory: &Inventory) -> Option<Ipv4Addr> {
        Route::ALL.into_iter().map(|route| route.ip(*self)).find(|ip| {
            !ip.is_unspecified() && !inventory.adapters.iter().any(|adapter| adapter.ip == *ip)
        })
    }
}

pub(crate) fn helper() -> io::Result<Command> {
    let mut cmd = Command::new(crate::runtime_tools::Helper::Network.path()?);
    cmd.env_remove("VOIDCAST_HUB_TOKEN").stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    Ok(cmd)
}

// These are one-shot requests only. The NDI video bridges have their own
// handshake and process lifetime. Leave headroom for a cold macOS launch
// before the helper's own 12 s SDK watchdog starts.
const HELPER_BUDGET: Duration = Duration::from_secs(20);
const JSON_LIMIT: usize = 1024 * 1024;
const HELPER_TIMEOUT: &str = "Network helper timed out";
const HELPER_FAILED: &str = "Network helper failed";
const HELPER_SIZE: &str = "Network helper response too large";

fn limited_pipe(reader: impl Read, keep: usize, limit: usize) -> Result<Vec<u8>, &'static str> {
    let mut pipe = reader.take(limit as u64 + 1);
    let mut bytes = Vec::new();
    (&mut pipe)
        .take(keep as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| HELPER_FAILED)?;
    // Retain only a short diagnostic, but consume the rest concurrently
    // with stdout so even a full stderr pipe cannot stall the reply.
    let skipped = io::copy(&mut pipe, &mut io::sink()).map_err(|_| HELPER_FAILED)?;
    if bytes.len() as u64 + skipped > limit as u64 {
        return Err(HELPER_SIZE);
    }
    Ok(bytes)
}

fn collect_reply(child: &mut Child, deadline: Instant) -> Result<Output, &'static str> {
    let out = child.stdout.take().ok_or(HELPER_FAILED)?;
    let err = child.stderr.take().ok_or(HELPER_FAILED)?;
    enum Stream {
        Reply,
        Log,
    }
    let (tx, rx) = mpsc::sync_channel(2);
    let log_tx = tx.clone();
    thread::Builder::new()
        .name("vc-network-log".into())
        .spawn(move || {
            let _ = log_tx.send((Stream::Log, limited_pipe(err, 2048, 4 * JSON_LIMIT)));
        })
        .map_err(|_| HELPER_FAILED)?;
    thread::Builder::new()
        .name("vc-network-reply".into())
        .spawn(move || {
            let _ = tx.send((Stream::Reply, limited_pipe(out, JSON_LIMIT, JSON_LIMIT)));
        })
        .map_err(|_| HELPER_FAILED)?;

    // Both readers and process exit share one deadline. Neither closing the
    // pipes early nor leaving one open can turn this into an unbounded join.
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    for _ in 0..2 {
        let (stream, data) = rx
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|err| match err {
                mpsc::RecvTimeoutError::Timeout => HELPER_TIMEOUT,
                mpsc::RecvTimeoutError::Disconnected => HELPER_FAILED,
            })?;
        match stream {
            Stream::Reply => stdout = data?,
            Stream::Log => stderr = data?,
        }
    }
    let status = wait_until(child, deadline)?;
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

fn wait_until(child: &mut Child, deadline: Instant) -> Result<ExitStatus, &'static str> {
    loop {
        if let Some(status) = child.try_wait().map_err(|_| HELPER_FAILED)? {
            return Ok(status);
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(HELPER_TIMEOUT);
        }
        thread::sleep(left.min(Duration::from_millis(10)));
    }
}

fn bounded_reply(child: &mut Child, deadline: Instant) -> Result<Output, &'static str> {
    let result = collect_reply(child, deadline);
    if result.is_err() {
        // The bundled helper is one direct child (no shell). Reap it even
        // on reader setup failure. Terminating it also releases both pipes.
        let _ = child.kill();
        let _ = wait_until(child, Instant::now() + Duration::from_millis(500));
    }
    result
}

fn get_json<T: serde::de::DeserializeOwned>(cmd: &mut Command) -> Result<T, String> {
    let deadline = Instant::now() + HELPER_BUDGET;
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("voidcast-network: {e}"))?;
    let result = bounded_reply(&mut child, deadline);
    if result.is_err() && !matches!(child.try_wait(), Ok(Some(_))) {
        // A slow OS-level teardown must not keep a GPUI worker blocked.
        let _ = thread::Builder::new()
            .name("vc-network-reap".into())
            .spawn(move || {
                let _ = child.kill();
                let _ = child.wait();
            });
    }
    let result = result?;
    if !result.status.success() {
        let log = String::from_utf8_lossy(&result.stderr);
        let message = log.trim();
        return Err(if message.is_empty() {
            HELPER_FAILED.to_owned()
        } else {
            message.chars().take(200).collect()
        });
    }
    serde_json::from_slice(&result.stdout).map_err(|_| "Invalid network helper response".into())
}

pub fn enumerate() -> Result<Inventory, String> {
    get_json(helper().map_err(|e| e.to_string())?.arg("--list"))
}

pub fn configure_ndi(home: &Path, ip: Ipv4Addr, probe: bool) -> Result<NdiStatus, String> {
    let mut cmd = helper().map_err(|e| e.to_string())?;
    cmd.env("NDI_CONFIG_DIR", home.join("ndi"))
        .arg("--ndi-ip").arg(ip.to_string()).arg("--config-dir").arg(home.join("ndi"));
    if probe {
        cmd.arg("--probe-ndi");
    }
    get_json(&mut cmd)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes_are_independent_and_opt_in_is_required() {
        let mut settings = NetworkSettings::default();
        assert!(!settings.p2p);
        assert_eq!(settings.workers, 4);
        assert_eq!(settings.missing(&Inventory::default()), None);
        let ip = Ipv4Addr::new(192, 168, 42, 129);
        Route::Download.assign(&mut settings, ip);
        assert_eq!(settings.missing(&Inventory::default()), Some(ip));
        assert!(settings.dj.is_unspecified() && settings.lan.is_unspecified());
        let inv: Inventory = serde_json::from_str(r#"{"adapters":[{"name":"RNDIS","ip":"192.168.42.129","prefix":24,"index":8}],"ndi_available":false}"#).unwrap();
        assert_eq!(settings.missing(&inv), None);
        for workers in [0, 17, 255] {
            assert!(!NetworkSettings { workers, ..settings }.valid());
        }
        settings.lan = Ipv4Addr::new(203, 0, 113, 1);
        assert!(!settings.valid());
        settings.lan = ip;
        assert!(settings.valid());
    }

    #[test]
    fn one_shot_helper_limits_and_cleanup() {
        use std::io::Write;
        const FIXTURE: &str = "VOIDCAST_TEST_NETWORK_REPLY";
        if let Ok(mode) = std::env::var(FIXTURE) {
            // Child runs this one test, never a network command or the SDK.
            match mode.as_str() {
                "logs" => {
                    io::stderr().write_all(&vec![b'L'; 384 * 1024]).unwrap();
                    std::process::exit(1);
                }
                "oversized" => {
                    let _ = io::stdout().write_all(&vec![b'x'; JSON_LIMIT + 1]);
                }
                "malformed" => return,
                "stalled" => {}
                _ => panic!("unexpected fixture"),
            }
            thread::sleep(Duration::from_secs(30));
            return;
        }
        let fixture = |mode: &str| {
            let mut cmd = Command::new(std::env::current_exe().unwrap());
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(0x08000000);
            }
            cmd.arg("one_shot_helper_limits_and_cleanup")
                .arg("--nocapture")
                .env(FIXTURE, mode)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            cmd
        };
        assert_eq!(
            get_json::<Inventory>(&mut fixture("logs")).unwrap_err(),
            "L".repeat(200)
        );
        assert_eq!(
            get_json::<Inventory>(&mut fixture("malformed")).unwrap_err(),
            "Invalid network helper response"
        );
        for (mode, budget, error) in [
            ("oversized", Duration::from_secs(8), HELPER_SIZE),
            ("stalled", Duration::from_millis(200), HELPER_TIMEOUT),
        ] {
            let mut child = fixture(mode).spawn().unwrap();
            assert_eq!(
                bounded_reply(&mut child, Instant::now() + budget).unwrap_err(),
                error
            );
            assert!(child.try_wait().unwrap().is_some());
        }
    }

    #[test]
    fn logs_are_drained_but_only_a_prefix_is_retained() {
        let sample = b"12345678";
        assert_eq!(limited_pipe(sample.as_slice(), 3, 8).unwrap(), b"123");
        assert_eq!(limited_pipe(sample.as_slice(), 8, 8).unwrap(), sample);
        assert_eq!(limited_pipe(sample.as_slice(), 3, 7), Err(HELPER_SIZE));
    }
}
