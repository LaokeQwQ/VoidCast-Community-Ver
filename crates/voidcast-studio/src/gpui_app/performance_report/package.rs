//! Local opt-in ZIP. Only the typed allowlist below crosses to the writer;
//! never pass a workspace, preferences, filenames, logs, free text, adapter
//! names, account IDs, hosts or device lists to the background job.
use super::*;
use statistics::{Gauge, Loads, Minute, Summary};
use std::io::{Cursor, Write};
use std::time::{SystemTime, UNIX_EPOCH};
use zip::{write::SimpleFileOptions, CompressionMethod, ZipWriter};

#[derive(Serialize)]
struct Report {
    schema: u8,
    studio: &'static str,
    pro: bool,
    os: &'static str,
    architecture: &'static str,
    on_air: bool,
    program_size: [u32; 2],
    output_delay_ms: u16,
    accelerated: bool,
    preview: Preview,
    duration_ms: u128,
    compose: Summary,
    program_interval: Summary,
    longest_unavailable_ms: f64,
    counters: Counters,
    hardware: Loads,
    minute_history_truncated: bool,
    #[serde(skip)]
    history: Vec<Minute>,
}

impl Report {
    fn capture(run: &Run) -> Self {
        let scope = run.id.scope;
        Self {
            schema: 1,
            studio: env!("CARGO_PKG_VERSION"),
            pro: false,
            os: std::env::consts::OS,
            architecture: std::env::consts::ARCH,
            on_air: scope.on_air,
            program_size: scope.canvas,
            output_delay_ms: scope.output_delay_ms,
            accelerated: scope.accelerated,
            preview: scope.preview,
            duration_ms: run.elapsed.as_millis(),
            compose: run.times.compose.summary(),
            program_interval: run.times.cadence.summary(),
            longest_unavailable_ms: run.longest_block.as_secs_f64() * 1000.,
            counters: run.counters,
            hardware: run.telemetry.loads.clone(),
            minute_history_truncated: run.telemetry.truncated,
            history: run.telemetry.history.iter().copied().collect(),
        }
    }

    fn csv(&self) -> String {
        use std::fmt::Write;
        let mut rows = String::from("minute,cpu_pct,gpu_pct,ram_used_mib,vram_used_mib\n");
        for sample in &self.history {
            let _ = write!(rows, "{}", sample.minute);
            for value in [
                sample.cpu_pct,
                sample.gpu_pct,
                sample.ram_used_mib,
                sample.vram_used_mib,
            ] {
                rows.push(',');
                if let Some(v) = value {
                    let _ = write!(rows, "{v:.2}");
                }
            }
            rows.push('\n');
        }
        rows
    }

    fn summary(&self, english: bool) -> String {
        let t = |label| crate::msg::get(english, label);
        let value = |v: Option<f64>| v.map(|x| format!("{x:.2}")).unwrap_or_else(|| "—".into());
        let timing = |name, s: Summary| {
            format!(
                "{} (ms) · n={}: P95 {} / P99 {} / {} {}",
                t(name),
                s.count,
                value(s.p95_ms),
                value(s.p99_ms),
                t(crate::msg::desk::PERF_MAX),
                value(s.max_ms)
            )
        };
        let load = |name: &str, g: Gauge| {
            format!(
                "{name} · n={}: {} {} / {} {}",
                g.samples,
                t(crate::msg::desk::PERF_MEAN),
                value(g.mean),
                t(crate::msg::desk::PERF_MAX),
                value(g.peak)
            )
        };
        let [w, h] = self.program_size;
        let mode = t(if self.on_air {
            crate::msg::desk::PERF_LAST_SHOW
        } else {
            crate::msg::desk::PERF_DESK
        });
        let version = self.studio;
        let data = &self.hardware;
        [
            format!(
                "VoidCast {version} · {} · {mode}",
                t(crate::msg::desk::PERF_TITLE)
            ),
            format!(
                "{w}×{h} · {} · {:.1} s",
                t(self.preview.label()),
                self.duration_ms as f64 / 1000.
            ),
            timing(crate::msg::desk::PERF_COMPOSE, self.compose),
            timing(crate::msg::desk::PERF_INTERVAL, self.program_interval),
            format!(
                "{}: {:.2} ms",
                t(crate::msg::desk::PERF_HOLD),
                self.longest_unavailable_ms
            ),
            load("CPU (%)", data.cpu_pct),
            load("GPU (%)", data.gpu_pct),
            load("RAM (MiB)", data.ram_used_mib),
            load("VRAM (MiB)", data.vram_used_mib),
            String::new(),
            t(crate::msg::desk::PERF_BOUNDARY).into(),
            t(crate::msg::desk::PERF_TIMING_NOTE).into(),
            t(crate::msg::desk::PERF_TELEMETRY_NOTE).into(),
            t(crate::msg::desk::PERF_OUTPUTS_NOTE).into(),
        ]
        .join("\n")
    }

    fn archive(&self, english: bool) -> Result<Vec<u8>, ()> {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        let options = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Stored)
            .last_modified_time(zip::DateTime::default())
            .unix_permissions(0o600);
        let summary = self.summary(english);
        let json = serde_json::to_vec_pretty(self).map_err(|_| ())?;
        let csv = self.csv();
        for (name, bytes) in [
            ("report.txt", summary.as_bytes()),
            ("report.json", json.as_slice()),
            ("hardware.csv", csv.as_bytes()),
        ] {
            zip.start_file(name, options).map_err(|_| ())?;
            zip.write_all(bytes).map_err(|_| ())?;
        }
        Ok(zip.finish().map_err(|_| ())?.into_inner())
    }

    fn save(&self, directory: &Path, english: bool, serial: u128) -> Result<PathBuf, ()> {
        let data = self.archive(english)?;
        std::fs::create_dir_all(directory).map_err(|_| ())?;
        let path = directory.join(format!("VoidCast-Diagnostics-{serial}.zip"));
        let mut temp = tempfile::NamedTempFile::new_in(directory).map_err(|_| ())?;
        temp.write_all(&data)
            .and_then(|_| temp.as_file().sync_all())
            .map_err(|_| ())?;
        temp.persist_noclobber(&path).map_err(|_| ())?;
        Ok(path)
    }
}

impl VoidCastStudioView {
    pub(super) fn export_performance_report(&mut self, id: RunId, cx: &mut Context<Self>) {
        if !self.report_click_valid(id) {
            return;
        }
        let Some(run) = self.performance_report.get_mut(id) else {
            return;
        };
        if matches!(run.export, Export::Writing) {
            return;
        }
        let report = Report::capture(run);
        let english = self.locale == Locale::EnUs;
        run.export = Export::Writing;
        cx.notify();
        cx.spawn(async move |view, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let serial = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_nanos();
                    report.save(&studio_dir().join("Diagnostics"), english, serial)
                })
                .await;
            let _ = view.update(cx, |v, cx| {
                if v.workspace.arena.project_generation != id.scope.project {
                    return;
                }
                if let Some(run) = v.performance_report.get_mut(id) {
                    run.export = result.map_or(Export::Failed, Export::Saved);
                    if v.drawer == Some(Drawer::About) {
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn zip_allowlist_excludes_paths_ids_settings_and_missing_values() {
        let mut run = Run::new(super::super::tests::scope(123456789, true), Instant::now());
        run.export = Export::Saved(PathBuf::from("private/show-name-secret.zip"));
        let mut report = Report::capture(&run);
        report.history.push(Minute {
            cpu_pct: Some(0.),
            ..Default::default()
        });
        let bytes = report.archive(true).unwrap();
        let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
        assert_eq!(zip.len(), 3);
        for name in ["report.txt", "report.json", "hardware.csv"] {
            let mut file = String::new();
            zip.by_name(name)
                .unwrap()
                .read_to_string(&mut file)
                .unwrap();
            assert!(!file.contains("123456789"));
            assert!(!file.contains("show-name-secret"));
            if name == "report.json" {
                let data: serde_json::Value = serde_json::from_str(&file).unwrap();
                assert_eq!(data["on_air"], true);
                assert_eq!(data["compose"]["count"], 0);
                assert!(data["compose"]["p95_ms"].is_null());
                assert!(data["hardware"]["gpu_pct"]["peak"].is_null());
            }
            if name == "hardware.csv" {
                assert!(file.ends_with("0,0.00,,,\n"));
            }
        }
    }

    #[test]
    fn publish_does_not_overwrite_an_existing_archive() {
        let temp = tempfile::tempdir().unwrap();
        let run = Run::new(super::super::tests::scope(7, false), Instant::now());
        let report = Report::capture(&run);
        let path = report.save(temp.path(), true, 23).unwrap();
        let before = std::fs::read(&path).unwrap();
        assert!(report.save(temp.path(), false, 23).is_err());
        assert_eq!(std::fs::read(path).unwrap(), before);
        assert_eq!(std::fs::read_dir(temp.path()).unwrap().count(), 1);
    }
}
