//! Isolated file-only media tools. No GUI, stdin, shell, network, or project paths in logs.
use super::{Job, Path};
use std::{
    io::{self, Read},
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const FORMATS: &str =
    "mov,mp4,m4a,3gp,3g2,mj2,matroska,webm,avi,flv,asf,mxf,mpeg,mpegts,ogg,wav,mp3,flac,aac,aiff";
const LOG_LIMIT: u64 = 512 * 1024;

#[cfg(windows)]
fn available(dir: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows::{Win32::Storage::FileSystem::GetDiskFreeSpaceExW, core::PCWSTR};
    let path: Vec<_> = dir.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut free = 0;
    // SAFETY: NUL-terminated path and writable u64 live for the call.
    unsafe { GetDiskFreeSpaceExW(PCWSTR(path.as_ptr()), Some(&mut free), None, None) }.ok()?;
    Some(free)
}

#[cfg(target_os = "macos")]
fn available(dir: &Path) -> Option<u64> {
    use std::{ffi::CString, mem::MaybeUninit, os::unix::ffi::OsStrExt};
    let name = CString::new(dir.as_os_str().as_bytes()).ok()?;
    let mut data = MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: statvfs fills the output structure on success.
    if unsafe { libc::statvfs(name.as_ptr(), data.as_mut_ptr()) } != 0 {
        return None;
    }
    let info = unsafe { data.assume_init() };
    (info.f_bavail as u64).checked_mul(info.f_frsize as u64)
}

#[cfg(not(any(windows, target_os = "macos")))]
fn available(_: &Path) -> Option<u64> {
    None
}

pub(super) fn local_input(command: &mut Command, path: &Path) {
    command
        .args([
            "-protocol_whitelist",
            "file",
            "-format_whitelist",
            FORMATS,
            "-err_detect",
            "explode",
            "-i",
        ])
        .arg(path);
}

#[cfg(any(windows, target_os = "macos"))]
fn tool(probe: bool) -> Option<Command> {
    let encoder = voidcast_native::media::ffmpeg_command();
    let encoder_path = Path::new(encoder.get_program());
    if !encoder_path.is_absolute() {
        return None;
    }
    if !probe {
        return Some(encoder);
    }
    let probe_path = std::env::var_os("VOIDCAST_FFPROBE")
        .filter(|name| Path::new(name).is_absolute())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            encoder_path.with_file_name(format!("ffprobe{}", std::env::consts::EXE_SUFFIX))
        });
    let cmd = Command::new(probe_path);
    #[cfg(windows)]
    let cmd = {
        use std::os::windows::process::CommandExt;
        let mut hidden = cmd;
        hidden.creation_flags(0x08000000);
        hidden
    };
    Some(cmd)
}

#[cfg(not(any(windows, target_os = "macos")))]
fn tool(_: bool) -> Option<Command> {
    None
}

struct Running(Child);
impl Drop for Running {
    fn drop(&mut self) {
        // Both helpers are direct children. Always reap, including after a
        // reader failure, cancellation or output limit, before removing work files.
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Job<'_> {
    pub(super) fn space(&self, dir: &Path, needed: u64) -> Result<(), String> {
        let free = available(dir).ok_or_else(|| {
            self.text(crate::msg::audio::CANT_CHECK_FREE_SPACE_CHOOSE_LOCAL.0, crate::msg::audio::CANT_CHECK_FREE_SPACE_CHOOSE_LOCAL.1)
        })?;
        let required = needed.saturating_add(128 * 1024 * 1024);
        if free < required {
            let mib = required.div_ceil(1024 * 1024);
            return Err(crate::msg::audio::WORKING_DRIVE_NEEDS_MIB_FREE!(self.en, mib = mib));
        }
        Ok(())
    }

    pub(super) fn command(&self, probe: bool, meter: bool) -> Result<Command, String> {
        let mut c = tool(probe).ok_or_else(|| self.tool_error())?;
        c.env_remove("FFREPORT")
            .stdin(Stdio::null())
            .stdout(if probe { Stdio::piped() } else { Stdio::null() })
            .stderr(if probe { Stdio::null() } else { Stdio::piped() })
            .args([
                "-hide_banner",
                "-loglevel",
                if meter { "info" } else { "error" },
                "-max_alloc",
                "134217728",
                "-threads",
                "1",
            ]);
        if !probe {
            c.args([
                "-nostdin",
                "-nostats",
                "-n",
                "-xerror",
                "-abort_on",
                "empty_output_stream",
                "-filter_threads",
                "1",
            ]);
        }
        Ok(c)
    }

    fn tool_error(&self) -> String {
        self.text(crate::msg::audio::COULDNT_START_FFMPEG_FFPROBE_CHECK_INSTALLATION.0, crate::msg::audio::COULDNT_START_FFMPEG_FFPROBE_CHECK_INSTALLATION.1)
        .into()
    }

    pub(super) fn run(
        &self,
        cmd: &mut Command,
        probe: bool,
        timeout: Duration,
    ) -> Result<Vec<u8>, String> {
        self.check()?;
        let start = Instant::now();
        let mut child = Running(cmd.spawn().map_err(|_| self.tool_error())?);
        let stream: Box<dyn Read + Send> = if probe {
            Box::new(child.0.stdout.take().ok_or_else(|| self.tool_error())?)
        } else {
            Box::new(child.0.stderr.take().ok_or_else(|| self.tool_error())?)
        };
        // The unused descriptor goes to null. A bounded channel lets the
        // parent poll cancellation even if FFmpeg hasn't emitted a byte.
        let (send, recv) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("vc-audio-render".into())
            .spawn(move || {
                let mut data = Vec::new();
                let got = stream
                    .take(LOG_LIMIT + 1)
                    .read_to_end(&mut data)
                    .map(|_| data);
                let _ = send.send(got);
            })
            .map_err(|_| self.tool_error())?;

        let mut data = None;
        loop {
            self.check()?;
            if start.elapsed() > timeout {
                return Err(self
                    .text(crate::msg::audio::PROCESSING_TIMED_OUT_TRY_SHORTER_CLIP.0, crate::msg::audio::PROCESSING_TIMED_OUT_TRY_SHORTER_CLIP.1)
                    .into());
            }
            if data.is_none() {
                match recv.recv_timeout(Duration::from_millis(40)) {
                    Ok(Ok(bytes)) if bytes.len() as u64 <= LOG_LIMIT => data = Some(bytes),
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    _ => return Err(self.invalid()),
                }
            }
            if let Some(exit) = child.0.try_wait().map_err(|_| self.tool_error())? {
                let log = data.take().unwrap_or_default();
                if exit.success() {
                    return Ok(log);
                }
                if String::from_utf8_lossy(&log).contains("No space left on device") {
                    return Err(self
                        .text(crate::msg::audio::NOT_ENOUGH_DISK_SPACE_NO_COPY.0, crate::msg::audio::NOT_ENOUGH_DISK_SPACE_NO_COPY.1)
                        .into());
                }
                return Err(self.invalid());
            }
            thread::sleep(Duration::from_millis(15));
        }
    }
}

pub(super) fn commit(
    src: &Path,
    staged: &Path,
    suffix: &str,
    job: &Job<'_>,
) -> Result<std::path::PathBuf, String> {
    let failed = || {
        job.text(crate::msg::audio::CANT_SAVE_COPY_CHECK_NAME_FOLDER.0, crate::msg::audio::CANT_SAVE_COPY_CHECK_NAME_FOLDER.1)
        .to_owned()
    };
    let mut temp = tempfile::TempPath::try_from_path(staged).map_err(|_| failed())?;
    std::fs::OpenOptions::new()
        .write(true)
        .open(&temp)
        .and_then(|f| f.sync_all())
        .map_err(|_| failed())?;
    let stem = src.file_stem().ok_or_else(failed)?;
    let ext = staged.extension().ok_or_else(failed)?;
    for n in 1..=999 {
        job.check()?;
        let mut name = stem.to_os_string();
        name.push(suffix);
        if n > 1 {
            name.push(format!(" ({n})"));
        }
        name.push(".");
        name.push(ext);
        let dest = src.with_file_name(name);
        match temp.persist_noclobber(&dest) {
            Ok(()) => return Ok(dest),
            Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => temp = e.path,
            Err(_) => return Err(failed()),
        }
    }
    Err(failed())
}
