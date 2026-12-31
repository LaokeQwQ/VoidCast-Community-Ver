//! WASAPI packets are valid only until ReleaseBuffer. Copy on the source
//! thread, release promptly, then analyze independently of the COM buffer.
use super::*;
use windows::Win32::{
    Media::{
        KernelStreaming::{KSDATAFORMAT_SUBTYPE_PCM, WAVE_FORMAT_EXTENSIBLE},
        Multimedia::{KSDATAFORMAT_SUBTYPE_IEEE_FLOAT, WAVE_FORMAT_IEEE_FLOAT},
    },
    System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency},
};

const BLOCK: usize = 512;
const CHANNELS: usize = 8;

#[derive(Clone, Copy)]
pub(super) struct Format {
    pub(super) rate: u32,
    channels: usize,
    width: usize,
    float: bool,
}

impl Format {
    /// # Safety
    /// Must be the full WAVEFORMATEX allocation returned by GetMixFormat.
    pub(super) unsafe fn mix(raw: *const WAVEFORMATEX) -> Result<Self, Issue> {
        // SAFETY: checked non-null by the caller. Windows packs this layout.
        let mut wave = unsafe { raw.read_unaligned() };
        if u32::from(wave.wFormatTag) == WAVE_FORMAT_EXTENSIBLE {
            if usize::from(wave.cbSize)
                < size_of::<WAVEFORMATEXTENSIBLE>() - size_of::<WAVEFORMATEX>()
            {
                return Err(BAD_FORMAT);
            }
            // SAFETY: the preceding extension-size check covers the read.
            let ext = unsafe { raw.cast::<WAVEFORMATEXTENSIBLE>().read_unaligned() };
            let subtype = ext.SubFormat;
            // SAFETY: PCM and IEEE float identify this union member. In PCM
            // a narrower valid word is left-aligned within the container.
            let valid = unsafe { ext.Samples.wValidBitsPerSample };
            if valid > wave.wBitsPerSample {
                return Err(BAD_FORMAT);
            }
            wave.wFormatTag = if subtype == KSDATAFORMAT_SUBTYPE_PCM {
                WAVE_FORMAT_PCM as u16
            } else if subtype == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT {
                WAVE_FORMAT_IEEE_FLOAT as u16
            } else {
                return Err(BAD_FORMAT);
            };
        }
        Self::plain(wave)
    }

    pub(super) fn plain(wave: WAVEFORMATEX) -> Result<Self, Issue> {
        let rate = wave.nSamplesPerSec;
        let channels = usize::from(wave.nChannels);
        let bits = wave.wBitsPerSample;
        let width = usize::from(bits / 8);
        let float = match u32::from(wave.wFormatTag) {
            WAVE_FORMAT_PCM if matches!(bits, 8 | 16 | 24 | 32) => false,
            WAVE_FORMAT_IEEE_FLOAT if matches!(bits, 32 | 64) => true,
            _ => return Err(BAD_FORMAT),
        };
        if !(8_000..=192_000).contains(&rate)
            || !(1..=CHANNELS).contains(&channels)
            || usize::from(wave.nBlockAlign) != channels * width
        {
            return Err(BAD_FORMAT);
        }
        Ok(Self {
            rate,
            channels,
            width,
            float,
        })
    }

    fn stride(self) -> usize {
        self.channels * self.width
    }

    fn decode(self, raw: &[u8]) -> f32 {
        let value = match (self.float, raw) {
            (false, [a]) => (f32::from(*a) - 128.) / 128.,
            (false, [a, b]) => f32::from(i16::from_le_bytes([*a, *b])) / 32768.,
            (false, [a, b, c]) => i32::from_le_bytes([0, *a, *b, *c]) as f32 / 2147483648.,
            (false, [a, b, c, d]) => i32::from_le_bytes([*a, *b, *c, *d]) as f32 / 2147483648.,
            (true, [a, b, c, d]) => f32::from_le_bytes([*a, *b, *c, *d]),
            (true, [a, b, c, d, e, f, g, h]) => {
                f64::from_le_bytes([*a, *b, *c, *d, *e, *f, *g, *h]) as f32
            }
            _ => 0.,
        };
        if value.is_finite() {
            value.clamp(-1., 1.)
        } else {
            0.
        }
    }
}

pub(super) struct Packet {
    format: Format,
    data: Vec<u8>,
    flags: u32,
    qpc_100ns: u64,
}

impl Packet {
    pub(super) fn new(format: Format, frames: u32) -> Self {
        Self {
            format,
            data: Vec::with_capacity((frames as usize).clamp(BLOCK, 8192) * format.stride()),
            flags: 0,
            qpc_100ns: 0,
        }
    }

    pub(super) fn read(&mut self, reader: &IAudioCaptureClient) -> Result<bool, Issue> {
        // SAFETY: no other consumer uses this service. Poll and read on one thread.
        let next = unsafe { reader.GetNextPacketSize() }.map_err(issue)?;
        if next == 0 {
            return Ok(false);
        }
        if next > self.format.rate {
            return Err(BAD_FORMAT);
        }
        // Our largest configured buffer is half a second. Even on devices
        // rounding up, bound allocation and finish it before acquiring PCM.
        let stride = self.format.stride();
        self.data.resize(next as usize * stride, 0);
        let mut ptr = std::ptr::null_mut();
        let mut frames = 0;
        self.qpc_100ns = 0;
        self.flags = 0;
        // SAFETY: all out pointers refer to locals or exclusive fields.
        unsafe {
            reader.GetBuffer(
                &mut ptr,
                &mut frames,
                &mut self.flags,
                None,
                Some(&mut self.qpc_100ns),
            )
        }
        .map_err(issue)?;
        if frames == 0 {
            // AUDCLNT_S_BUFFER_EMPTY does not acquire a packet.
            return Ok(false);
        }
        let silent = self.flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
        let valid = frames <= next && (silent || !ptr.is_null());
        if valid && !silent {
            // SAFETY: GetBuffer grants frames * block_align bytes until
            // ReleaseBuffer. The destination was sized to at least this many.
            unsafe {
                std::ptr::copy_nonoverlapping(
                    ptr,
                    self.data.as_mut_ptr(),
                    frames as usize * stride,
                );
            }
        }
        // SAFETY: release the full non-empty packet on this worker on all
        // paths. No allocation, DSP, panicking operation or early exit above.
        unsafe { reader.ReleaseBuffer(frames) }.map_err(issue)?;
        if !valid {
            return Err(DEVICE_FAILED);
        }
        self.data.truncate(frames as usize * stride);
        Ok(true)
    }
}

fn frequency() -> Result<u64, Issue> {
    let mut freq = 0;
    // SAFETY: valid writable local, QPC frequency is fixed at boot.
    unsafe { QueryPerformanceFrequency(&mut freq) }.map_err(issue)?;
    if freq <= 0 {
        return Err(UNAVAILABLE);
    }
    Ok(freq as u64)
}

fn counter_100ns(freq: u64) -> Result<u64, Issue> {
    let mut counter = 0;
    // SAFETY: valid writable local. WASAPI reports QPC in 100 ns units.
    unsafe { QueryPerformanceCounter(&mut counter) }.map_err(issue)?;
    Ok((counter.max(0) as u128 * 10_000_000 / u128::from(freq)) as u64)
}

pub(super) struct Analysis {
    analyzer: InputAnalyzer,
    frequency: u64,
    last_wake: Instant,
    last: Option<Instant>,
    draining: bool,
    gap: bool,
}

impl Analysis {
    pub(super) fn new(format: Format) -> Result<Self, Issue> {
        Ok(Self {
            analyzer: InputAnalyzer::new(format.rate, format.channels as u16),
            frequency: frequency()?,
            last_wake: Instant::now(),
            last: None,
            draining: false,
            gap: false,
        })
    }

    pub(super) fn empty(&mut self) {
        self.last_wake = Instant::now();
        self.draining = false;
    }

    pub(super) fn push(
        &mut self,
        packet: &Packet,
        mailbox: &Mailbox,
        selection: &AtomicU32,
    ) -> Result<(), Issue> {
        let now = Instant::now();
        let counter = counter_100ns(self.frequency)?;
        self.process(packet, mailbox, selection, now, counter)
    }

    fn process(
        &mut self,
        packet: &Packet,
        mailbox: &Mailbox,
        selection: &AtomicU32,
        now: Instant,
        counter: u64,
    ) -> Result<(), Issue> {
        // A normal silent render endpoint can be idle indefinitely. A stalled
        // worker is different: its FIFO may contain an expired attack.
        if now.saturating_duration_since(self.last_wake) >= SIGNAL_TTL {
            self.draining = true;
        }
        self.last_wake = now;
        if packet.flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0 {
            self.gap = true;
        }
        let timed = packet.qpc_100ns != 0
            && packet.flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 == 0;
        let captured = if timed {
            let age =
                Duration::from_nanos(counter.saturating_sub(packet.qpc_100ns).saturating_mul(100));
            if age >= SIGNAL_TTL {
                self.draining = true;
                self.gap = true;
                return Ok(());
            }
            now.checked_sub(age).unwrap_or(now)
        } else if self.draining {
            // No usable timestamp after a scheduling gap. Wait for an empty
            // queue instead of presenting pre-stall PCM as a new beat.
            self.gap = true;
            return Ok(());
        } else {
            now
        };
        if let Some(last) = self.last {
            if self.gap {
                mailbox.note_dropout();
            }
            if self.gap || now.saturating_duration_since(last) >= SIGNAL_TTL {
                self.analyzer.reset();
            }
        }
        self.gap = false;
        self.last = Some(captured);
        let selected = band_from_code(selection.load(Ordering::Acquire));
        if selected != self.analyzer.selection() {
            self.analyzer.set_selection(selected);
        }
        let format = packet.format;
        let silent = packet.flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
        let mut samples = [0.; BLOCK * CHANNELS];
        let mut latest = None;
        for block in packet.data.chunks(BLOCK * format.stride()) {
            if mailbox.stop.load(Ordering::Acquire) {
                return Ok(());
            }
            let output = &mut samples[..block.len() / format.width];
            if !silent {
                for (dst, bytes) in output.iter_mut().zip(block.chunks_exact(format.width)) {
                    *dst = format.decode(bytes);
                }
            }
            latest = Some(self.analyzer.process(output, mailbox));
        }
        if let Some(features) = latest {
            mailbox.publish_at(features, captured, SIGNAL_TTL)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wave(channels: u16, tag: u32, bits: u16) -> WAVEFORMATEX {
        WAVEFORMATEX {
            wFormatTag: tag as u16,
            nChannels: channels,
            nSamplesPerSec: 48_000,
            nBlockAlign: channels * (bits / 8),
            nAvgBytesPerSec: 48_000 * u32::from(channels * (bits / 8)),
            wBitsPerSample: bits,
            cbSize: 0,
        }
    }

    fn samples() -> Packet {
        let format = Format::plain(wave(2, WAVE_FORMAT_PCM, 16)).unwrap();
        let mut packet = Packet::new(format, 512);
        // Inverted stereo must not cancel in power-based analysis.
        packet.data = [0, 96, 0, 160].repeat(512);
        packet
    }

    #[test]
    fn pcm_containers_float_clipping_and_packed_24_bit_sign() {
        for (tag, bits, raw, expected) in [
            (WAVE_FORMAT_PCM, 8, vec![128], 0.),
            (WAVE_FORMAT_PCM, 16, vec![0, 64], 0.5),
            (WAVE_FORMAT_PCM, 24, vec![0, 0, 128], -1.),
            (WAVE_FORMAT_PCM, 24, vec![0, 0, 64], 0.5),
            (WAVE_FORMAT_PCM, 32, vec![0, 0, 0, 192], -0.5),
            (
                WAVE_FORMAT_IEEE_FLOAT,
                32,
                f32::NAN.to_le_bytes().to_vec(),
                0.,
            ),
            (
                WAVE_FORMAT_IEEE_FLOAT,
                32,
                1.5_f32.to_le_bytes().to_vec(),
                1.,
            ),
            (
                WAVE_FORMAT_IEEE_FLOAT,
                64,
                (-0.25_f64).to_le_bytes().to_vec(),
                -0.25,
            ),
        ] {
            let format = Format::plain(wave(1, tag, bits)).unwrap();
            assert_eq!(format.decode(&raw), expected);
        }
    }

    #[test]
    fn accept_only_real_extensible_allocations_and_valid_pcm_layouts() {
        let mut ext = WAVEFORMATEXTENSIBLE {
            Format: wave(6, WAVE_FORMAT_EXTENSIBLE, 32),
            SubFormat: KSDATAFORMAT_SUBTYPE_IEEE_FLOAT,
            ..Default::default()
        };
        ext.Format.cbSize = 22;
        // SAFETY: all calls here refer to a real extended format on the stack.
        let parse = |e: &WAVEFORMATEXTENSIBLE| unsafe { Format::mix(&e.Format) };
        assert_eq!(parse(&ext).unwrap().stride(), 24);
        assert!(Format::plain(ext.Format).is_err());
        ext.SubFormat = KSDATAFORMAT_SUBTYPE_PCM;
        ext.Samples.wValidBitsPerSample = 24;
        assert_eq!(parse(&ext).unwrap().decode(&[0, 0, 0, 64]), 0.5);
        ext.Samples.wValidBitsPerSample = 33;
        assert!(parse(&ext).is_err());
        ext.Samples.wValidBitsPerSample = 24;
        ext.Format.cbSize = 21;
        assert!(parse(&ext).is_err());
        let mut bad = wave(2, WAVE_FORMAT_PCM, 16);
        bad.nBlockAlign = 3;
        assert!(Format::plain(bad).is_err());
        for unsupported in [
            wave(0, WAVE_FORMAT_PCM, 16),
            wave(9, WAVE_FORMAT_PCM, 16),
            wave(2, WAVE_FORMAT_IEEE_FLOAT, 24),
        ] {
            assert!(Format::plain(unsupported).is_err());
        }
    }

    #[test]
    fn expired_packets_and_worker_stalls_cannot_replay_a_hit() {
        let mailbox = Mailbox::default();
        let selection = AtomicU32::new(1);
        let mut packet = samples();
        let mut analysis = Analysis::new(packet.format).unwrap();
        let now = Instant::now();
        let mut counter = 10_000_000;
        let mut send = |packet: &Packet, at: Instant, time: u64| {
            analysis
                .process(packet, &mailbox, &selection, at, time)
                .unwrap();
            mailbox.latest.lock().unwrap().take()
        };
        packet.qpc_100ns = counter - 7_500_000;
        assert!(send(&packet, now, counter).is_none());
        packet.qpc_100ns = counter - 500_000;
        let hit = send(&packet, now, counter).unwrap();
        assert_eq!(hit.captured, now - Duration::from_millis(50));
        assert_eq!(hit.ttl, SIGNAL_TTL);
        assert!(hit.features.beat_pulse > 0.5);
        let later = now + Duration::from_millis(860);
        counter += 8_600_000;
        assert!(send(&packet, later, counter).is_none());
        packet.flags = AUDCLNT_BUFFERFLAGS_SILENT.0 as u32;
        packet.qpc_100ns = counter;
        let silent = send(&packet, later, counter).unwrap().features;
        assert_eq!(silent.frames_processed, 512);
        assert_eq!((silent.beat_pulse, silent.selected_level), (0., 0.));
        assert_eq!(mailbox.dropouts.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn untimed_fifo_after_a_stall_must_drain_and_discontinuities_reset_dsp() {
        let mut packet = samples();
        let mut analysis = Analysis::new(packet.format).unwrap();
        let mailbox = Mailbox::default();
        let selection = AtomicU32::new(1);
        analysis.last_wake = Instant::now() - Duration::from_secs(1);
        packet.qpc_100ns = 1;
        packet.flags = AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32;
        analysis.push(&packet, &mailbox, &selection).unwrap();
        assert!(mailbox.latest.lock().unwrap().is_none());
        analysis.empty();
        analysis.push(&packet, &mailbox, &selection).unwrap();
        assert!(
            mailbox
                .latest
                .lock()
                .unwrap()
                .take()
                .unwrap()
                .features
                .selected_level
                > 0.
        );
        packet.flags =
            (AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 | AUDCLNT_BUFFERFLAGS_SILENT.0) as u32;
        packet.qpc_100ns = 0;
        selection.store(3, Ordering::Release);
        packet.data.extend_from_slice(&[0, 96, 0, 160]);
        analysis.push(&packet, &mailbox, &selection).unwrap();
        let silent = mailbox.latest.lock().unwrap().take().unwrap().features;
        assert_eq!(silent.frames_processed, 513);
        assert_eq!((silent.beat_pulse, silent.selected_level), (0., 0.));
        assert_eq!(analysis.analyzer.selection(), band_from_code(3));
        assert_eq!(mailbox.dropouts.load(Ordering::Relaxed), 1);
        mailbox.stop.store(true, Ordering::Release);
        analysis.push(&packet, &mailbox, &selection).unwrap();
        assert!(mailbox.latest.lock().unwrap().is_none());
    }
}
