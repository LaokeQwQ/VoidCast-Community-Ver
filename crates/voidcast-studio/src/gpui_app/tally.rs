//! Session-only, opt-in local operator tally. No UDP probes, new listeners,
//! paths, clip/track names or credentials. An observed state is not an ACK.
use super::*;
use crate::real_net_sync::OSC_DEFAULT_PORT;
use crate::workspace::{MAX_STAGE_COLUMNS, STAGE_COLUMNS};
use std::net::Ipv4Addr;

mod shared;

// VCT1 has twenty offline nibbles; VCT2 appends the remaining forty.
// Do not silently change the wire format if the workspace grows again.
const _: () = assert!(STAGE_COLUMNS == 20 && MAX_STAGE_COLUMNS == 60);
const LEGACY_MASK_BYTES: usize = STAGE_COLUMNS as usize / 2;
const MASK_BYTES: usize = MAX_STAGE_COLUMNS as usize / 2;

#[derive(Default)]
pub(super) struct Link {
    publisher: Option<shared::Publisher>,
    last: Option<Instant>,
    rejected: u64,
}

impl Link {
    pub(super) fn disconnect(&mut self) {
        *self = Self::default();
    }
    pub(super) fn count_rejected(&mut self, n: usize) {
        self.rejected = self.rejected.saturating_add(n as u64);
    }
    fn due(&self) -> bool {
        self.publisher.is_some()
            && self
                .last
                .is_none_or(|v| v.elapsed() >= Duration::from_millis(250))
    }
}

#[derive(Default)]
struct Snapshot {
    dirty: bool,
    preview: bool,
    cut: bool,
    gpu_fault: bool,
    trimming: bool,
    busy: bool,
    source: Option<[u8; 32]>,
    masks: (u32, u32),
    delay_ms: u16,
    osc: [u64; 3],
    targets_changed: bool,
    // Each nibble is L1..L4 (scratch layer skipped), lower nibble C01,
    // upper C02, then C03/C04 etc. No file or source names are shared.
    offline: [u8; MASK_BYTES],
    live_layer: Option<u16>,
}

fn offline_slots(ws: &StudioWorkspace, failed: impl Fn((u16, u16)) -> bool) -> [u8; MASK_BYTES] {
    let mut mask = [0; MASK_BYTES];
    for (i, layer) in STAGE_LAYERS.into_iter().enumerate() {
        for col in 0..ws.stage_columns() {
            let Some(slot) = ws.clip_matrix.slot(layer, col) else {
                continue;
            };
            // The Deck blocks a whole column on any set bit. Match scene_plan:
            // parked files and local performance pads are preserved, not GO
            // targets. In particular a stale decoder fault must not block GO.
            if slot.manual_only()
                || (slot.offline_path.is_none() && slot.media_path.is_none())
                || !ws.slot_role_compatible(layer, col)
            {
                continue;
            }
            if slot.offline_path.is_some() || failed((layer, col)) {
                mask[usize::from(col / 2)] |= 1 << (usize::from(col % 2) * 4 + i);
            }
        }
    }
    mask
}

fn active_columns(ws: &StudioWorkspace) -> [u8; 4] {
    let matrix = &ws.clip_matrix;
    STAGE_LAYERS.map(|layer| {
        matrix
            .active_slot_per_layer
            .get(usize::from(layer))
            .and_then(|id| *id)
            .and_then(|id| matrix.slots.get(id as usize))
            .filter(|s| {
                s.layer == layer && s.column < ws.stage_columns() && s.active && s.has_media
            })
            .map_or(0, |s| (s.column + 1) as u8)
    })
}

impl Snapshot {
    /// Little endian; offset 0 is the publisher's sequence. Two decks still use
    /// a byte-for-byte VCT1 prefix (128 bytes). VCT2 keeps all legacy fields
    /// except the magic and extends the same atomic snapshot to 160 bytes.
    fn image(&self, ws: &StudioWorkspace, route: Ipv4Addr, tick_ms: u64) -> [u8; shared::SIZE] {
        let a = &ws.arena;
        let live_mask = STAGE_LAYERS
            .iter()
            .position(|&l| self.live_layer == Some(l))
            .map_or(0, |row| 1u8 << row);
        let offline = self.offline.iter().map(|v| v.count_ones()).sum::<u32>() as u8;
        let flags = [
            ws.mode == StudioMode::OnAir,
            a.blackout,
            a.freeze_hold,
            a.show_test_card,
            self.cut,
            self.dirty,
            self.preview,
            self.gpu_fault,
            a.take_active,
            self.trimming,
            self.busy,
            self.source.is_some(),
            self.source.is_some() && self.targets_changed,
            offline > 0 || live_mask != 0,
        ]
        .into_iter()
        .enumerate()
        .fold(0u32, |bits, (i, b)| bits | (u32::from(b) << i));
        let [w, h] = a.program_size();
        let mut image = [0u8; shared::SIZE];
        let columns = ws.stage_columns();
        if columns > STAGE_COLUMNS {
            image[4..8].copy_from_slice(b"VCT2");
            image[128] = columns as u8;
            image[129..149].copy_from_slice(&self.offline[LEGACY_MASK_BYTES..]);
            // 149..160 reserved; the unused offline nibbles also remain zero.
        } else {
            image[4..8].copy_from_slice(b"VCT1");
        }
        image[8..16].copy_from_slice(&tick_ms.to_le_bytes());
        let fields = [
            flags,
            self.masks.0,
            self.masks.1 & self.masks.0,
            w,
            h,
            (a.bpm * 100.).round() as u32,
            (a.master_opacity * 1000.).round() as u32,
            (a.crossfader * 1000.).round() as u32,
        ];
        for (dst, x) in image[16..48].chunks_exact_mut(4).zip(fields) {
            dst.copy_from_slice(&x.to_le_bytes());
        }
        image[48..52].copy_from_slice(&active_columns(ws));
        if let Some(source) = self.source {
            image[52..84].copy_from_slice(&source);
        }
        image[84..88].copy_from_slice(&u32::from(self.delay_ms).to_le_bytes());
        for (dst, x) in image[88..112].chunks_exact_mut(8).zip(self.osc) {
            dst.copy_from_slice(&x.to_le_bytes());
        }
        // VCT1 detail flag (bit 13). Old senders used only the low byte of
        // [112..116] for the count; keep the existing IPv4 field untouched.
        image[112] = offline;
        image[113] = live_mask;
        image[114..116].copy_from_slice(&self.offline[..2]);
        image[120..128].copy_from_slice(&self.offline[2..LEGACY_MASK_BYTES]);
        image[116..120].copy_from_slice(&route.octets());
        image
    }
}

impl VoidCastStudioView {
    fn can_share_tally(&self) -> bool {
        self.capture_path.is_none()
            && self.net_sync.is_some()
            && self.net_snapshot.ports.osc_7000.bound_port() == Some(OSC_DEFAULT_PORT)
    }

    fn toggle_local_status(&mut self, cx: &mut Context<Self>) {
        if self.workspace.mode != StudioMode::Authoring {
            return;
        }
        if self.local_status.publisher.take().is_none() {
            if !self.can_share_tally() {
                self.flash(self.tr(crate::msg::tally::OSC_7000_NOT_LISTENING_LOCAL_STATUS));
            } else {
                match shared::Publisher::create(self.prefs.network.control) {
                    Ok(publisher) => {
                        self.local_status.publisher = Some(publisher);
                        self.local_status.last = None;
                        self.publish_local_status();
                    }
                    Err(_) => self.flash(
                        self.tr(crate::msg::tally::STATUS_CHANNEL_UNAVAILABLE_CHECK_SECOND_STUDIO),
                    ),
                }
            }
        }
        cx.notify();
    }

    pub(super) fn publish_local_status(&mut self) {
        if self.local_status.publisher.is_some() && !self.can_share_tally() {
            self.local_status.disconnect();
            return;
        }
        if !self.local_status.due() {
            return;
        }
        // Always derive “changed” from the fields the show writer persists.
        self.show_guard.observe(&self.workspace, true);
        let offline = offline_slots(&self.workspace, |key| self.gpu.media_error(key).is_some());
        let snapshot = Snapshot {
            dirty: self.show_guard.dirty(),
            preview: crate::show_file::pending_fx(&self.workspace),
            cut: self.emergency_cut_latched,
            gpu_fault: self.gpu.program_fault(),
            trimming: self.conversions.pending_trim_update(),
            busy: self.show_panel.busy(),
            source: self.show_panel.source_hash(),
            masks: self.output_masks(),
            delay_ms: self.prefs.output_delay_ms,
            osc: [
                self.net_snapshot.osc_packets,
                self.net_snapshot.osc_dropped,
                self.local_status.rejected,
            ],
            offline,
            targets_changed: self.show_guard.targets_changed,
            live_layer: self.gpu.live_input_layer(),
        };
        if let Some(publisher) = self.local_status.publisher.as_mut() {
            publisher.publish(&snapshot.image(
                &self.workspace,
                self.prefs.network.control,
                shared::now_ms(),
            ));
            self.local_status.last = Some(Instant::now());
        }
    }

    pub(super) fn render_local_status(&self, cx: &mut Context<Self>) -> Div {
        let on = self.local_status.publisher.is_some();
        let label = if on {
            self.tr(crate::msg::tally::STOP_LOCAL_STATUS)
        } else {
            self.tr(crate::msg::tally::SHARE_LOCAL_STATUS)
        };
        let title = if on {
            format!(
                "{}   ·   {}:7000   ·   {}",
                self.tr(crate::msg::tally::SHARING_LOCAL_STATUS),
                self.prefs.network.control,
                if self.workspace.stage_columns() > STAGE_COLUMNS {
                    "VCT2"
                } else {
                    "VCT1"
                }
            )
        } else {
            self.tr(crate::msg::tally::LOCAL_STATUS_SESSION_ONLY).into()
        };
        self.network_card()
            .child(
                routing::network_row()
                    .child(self.heading(title))
                    .child(div().flex_1())
                    .child(
                        self.keycap("local-status", label, on)
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_local_status(cx))),
                    ),
            )
            .child(
                self.body_text(self.tr(crate::msg::tally::SHARES_SHOW_HASH_FADERS_COLUMNS_OUTPUT)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn extended_fixture(decks: usize, col: u16, size: [u32; 2]) -> [u8; shared::SIZE] {
        let mut ws = StudioWorkspace::new();
        while ws.deck_count() < decks {
            ws.add_deck().unwrap();
        }
        ws.set_deck_metadata(1, Some("Set"), Some(3)).unwrap();
        assert!(ws.set_program_size(size));
        ws.assign_slot_shader(0, col, 1, "Picture").unwrap();
        ws.trigger_arena_column(col).unwrap();
        // Simulate two failures *after* a successful launch. They include the
        // final visible slot and the first slot outside VCT1's address space.
        ws.set_track_role(4, TrackRole::Material).unwrap();
        for (layer, col) in [(1, 20), (4, ws.stage_columns() - 1)] {
            ws.clip_matrix.slot_mut(layer, col).unwrap().offline_path = Some("missing.mov".into());
        }
        Snapshot {
            offline: offline_slots(&ws, |_| false),
            ..Default::default()
        }
        .image(&ws, Ipv4Addr::LOCALHOST, shared::now_ms())
    }

    #[test]
    fn renamed_two_deck_shows_stay_legacy_and_larger_shows_publish_full_masks() {
        let mut ws = StudioWorkspace::new();
        ws.set_deck_metadata(1, Some("Set"), Some(3)).unwrap();
        let status = Snapshot::default().image(&ws, Ipv4Addr::LOCALHOST, 7);
        assert_eq!(&status[4..8], b"VCT1");
        assert_eq!(&status[128..], &[0; 32]);

        for decks in 3..=6 {
            let last = decks * 10;
            let col = if decks == 3 { 20 } else { last as u16 - 1 };
            let image = extended_fixture(decks, col, [4096, 1080]);
            assert_eq!(&image[4..8], b"VCT2");
            assert_eq!(image[48], col as u8 + 1);
            assert_eq!(image[112], 2);
            assert_eq!(image[128], last as u8);
            assert_eq!(image[129], 0x02);
            let end = 129 + last / 2 - LEGACY_MASK_BYTES;
            assert_eq!(image[end - 1], 0x80);
            assert!(image[end..].iter().all(|&byte| byte == 0));
        }
    }

    fn fixture() -> [u8; shared::SIZE] {
        let mut ws = StudioWorkspace::new();
        ws.arena.bpm = 126.25;
        ws.arena.master_opacity = 0.735;
        ws.arena.crossfader = 0.925;
        assert!(ws.set_program_size([1920, 1080]));
        for (layer, col) in [(0, 0), (1, 1), (2, 6), (3, 19)] {
            ws.clip_matrix.slot_mut(layer, col).unwrap().has_media = true;
            ws.clip_matrix.trigger_slot(layer, col).unwrap();
        }
        ws.enter_on_air().unwrap();
        ws.arena.freeze_hold = true;
        Snapshot {
            source: Some([0xab; 32]),
            masks: (7, 5),
            delay_ms: 250,
            osc: [4_294_967_409, 12, 3],
            offline: {
                let mut mask = [0; MASK_BYTES];
                mask[0] = 0x21;
                mask[9] = 0x80;
                mask
            },
            live_layer: Some(STAGE_LAYERS[2]),
            dirty: true,
            targets_changed: true,
            ..Default::default()
        }
        .image(&ws, Ipv4Addr::LOCALHOST, shared::now_ms())
    }

    #[test]
    fn tally_skips_scratch_and_exposes_only_numeric_state() {
        let data = fixture();
        assert_eq!(&data[4..8], b"VCT1");
        assert_eq!(&data[48..52], &[1, 2, 20, 0]);
        assert_eq!(&data[52..84], &[0xab; 32]);
        assert_eq!(&data[116..120], &[127, 0, 0, 1]);
        assert_eq!(&data[112..116], &[3, 4, 0x21, 0]);
        assert_eq!(&data[120..128], &[0, 0, 0, 0, 0, 0, 0, 0x80]);
        assert_eq!(&data[128..], &[0; 32]);
        assert_eq!(
            &data[16..20],
            &(1u32 | 4 | 32 | 2048 | 4096 | 8192).to_le_bytes()
        );
        assert_eq!(&data[36..40], &12625u32.to_le_bytes());
        assert_eq!(&data[88..96], &4_294_967_409u64.to_le_bytes());
        assert!(!Link::default().due());
    }

    #[test]
    fn gpu_fault_is_independent_of_blackout_and_freeze_in_vct1() {
        let mut ws = StudioWorkspace::new();
        ws.arena.freeze_hold = true;
        ws.arena.blackout = true;
        let mut state = Snapshot {
            masks: (7, 5),
            ..Default::default()
        };
        let manual = state.image(&ws, Ipv4Addr::LOCALHOST, 1);
        state.gpu_fault = true;
        let mut fault = state.image(&ws, Ipv4Addr::LOCALHOST, 1);
        assert_eq!(manual[16] & 0x86, 0x06);
        assert_eq!(fault[16] & 0x86, 0x86);
        fault[16] &= !0x80;
        assert_eq!(manual, fault);
    }

    #[test]
    fn health_mask_maps_last_column_and_excludes_scratch_and_unused_slots() {
        let mut ws = StudioWorkspace::new();
        ws.set_track_role(4, TrackRole::Material).unwrap();
        for (layer, col) in [(0, 0), (1, 1), (2, 5), (4, 19)] {
            ws.clip_matrix.slot_mut(layer, col).unwrap().offline_path = Some("missing.mp4".into());
        }
        ws.clip_matrix.slot_mut(3, 4).unwrap().media_path = Some("live.mp4".into());
        assert_eq!(
            offline_slots(&ws, |key| key == (3, 4) || key == (1, 19))[..LEGACY_MASK_BYTES],
            [0x21, 0, 4, 0, 0, 0, 0, 0, 0, 0x80]
        );
        let image = Snapshot::default().image(&ws, Ipv4Addr::LOCALHOST, 1);
        assert_eq!(&image[112..116], &[0; 4]);
        assert_eq!(&image[120..], &[0; 40]);
        assert_eq!(
            u32::from_le_bytes(image[16..20].try_into().unwrap()) & (4096 | 8192),
            0
        );
    }

    #[test]
    fn parked_failures_never_block_mixed_columns_or_publish_local_details() {
        use crate::lyrics::{parse_lrc, LyricVisual};
        use crate::preferences::{AudioInputBackend, AudioInputSource};

        let mut ws = StudioWorkspace::new();
        for col in [12, 13] {
            ws.assign_slot_shader(0, col, 1, "Picture").unwrap();
        }
        ws.set_track_role(1, TrackRole::Overlay).unwrap();
        let visual = LyricVisual::new(parse_lrc("[00:00]One\n[00:01]Two").unwrap());
        ws.assign_slot_lyrics(1, 12, visual, "Verse").unwrap();
        ws.set_track_role(3, TrackRole::Audio).unwrap();
        let source = AudioInputSource {
            backend: AudioInputBackend::DirectShow,
            host: String::new(),
            device: "Private sound desk".into(),
            sample_rate_hz: 48_000,
            buffer_ms: 100,
            buffer_frames: 0,
            channel_pair: 0,
            auto_gain: false,
            continuous: true,
        };
        ws.assign_slot_audio(3, 12, source.clone()).unwrap();
        ws.set_track_role(4, TrackRole::Material).unwrap();
        ws.assign_slot_media(
            4,
            12,
            "decoder-error.mov".into(),
            "Clip".into(),
            "mov".into(),
            (1920, 1080),
        )
        .unwrap();
        ws.clip_matrix.slot_mut(4, 13).unwrap().offline_path = Some("lost.png".into());
        ws.set_track_role(4, TrackRole::Effect).unwrap();

        let no_probes = |_| panic!("manual/parked pads must not query decoder state");
        assert_eq!(offline_slots(&ws, no_probes), [0; MASK_BYTES]);
        for (layer, col) in [(1, 12), (3, 12), (4, 0)] {
            ws.trigger_clip_live(layer, col).unwrap();
        }
        for col in [12, 13] {
            ws.trigger_arena_column(col).unwrap();
            assert_eq!(active_columns(&ws), [(col + 1) as u8, 13, 13, 1]);
        }
        let lyrics = ws.clip_matrix.slot(1, 12).unwrap().lyrics.as_ref().unwrap();
        assert_eq!(lyrics.current_text(), Some("One"));
        let packet = |ws: &StudioWorkspace| {
            Snapshot {
                offline: offline_slots(ws, no_probes),
                ..Default::default()
            }
            .image(ws, Ipv4Addr::LOCALHOST, 1)
        };
        let before = packet(&ws);
        assert_eq!(before[112], 0);
        ws.eject_arena_layer(3);
        ws.unbind_audio_source(&source);
        assert_eq!(packet(&ws)[112], 0);
        let mut renamed = source;
        renamed.device = "Another private endpoint".into();
        ws.assign_slot_audio(3, 12, renamed).unwrap();
        ws.trigger_clip_live(3, 12).unwrap();
        assert_eq!(before, packet(&ws));

        // Restore the picture role: both the failed decoder and the missing
        // file must now be reported in their original nibbles.
        ws.eject_arena_layer(4);
        ws.set_track_role(4, TrackRole::Material).unwrap();
        assert_eq!(offline_slots(&ws, |key| key == (4, 12))[6], 0x88);
        assert!(!ws.is_launchable_column(13));
    }

    fn saved_show_fixture(
        name: &str,
        decks: usize,
        column: u16,
        size: [u32; 2],
    ) -> [u8; shared::SIZE] {
        use crate::show_file::{inspect::compatibility, save, LoadedShow};

        // These are the same authoring fixtures whose inspection JSON is
        // consumed by the paired Go preflight tests. No OSC socket is opened.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(format!("{name}.voidshow"));
        save(&compatibility::fixture(name, decks, column), &path, None).unwrap();
        let file = LoadedShow::open(&path, None).unwrap();
        assert_eq!(file.version(), if name == "v7" { 7 } else { 8 });
        let mut ws = StudioWorkspace::new();
        assert!(ws.set_program_size(size));
        file.apply(&mut ws, true).unwrap();
        assert_eq!(active_columns(&ws), [0; 4]);
        ws.trigger_arena_column(column - 1).unwrap();
        assert_eq!(active_columns(&ws), [column as u8, 0, 0, 0]);
        Snapshot {
            source: Some(file.source_hash),
            offline: offline_slots(&ws, |_| false),
            ..Default::default()
        }
        .image(&ws, Ipv4Addr::LOCALHOST, shared::now_ms())
    }

    #[test]
    #[ignore = "Optional paired desktop reader, isolated fixture name only"]
    fn local_status_roundtrip_with_desk_reader() {
        let reader =
            std::env::var_os("VOIDCAST_TALLY_TEST_READER").expect("set fixture reader path");
        let (mut publisher, name) = shared::test_publisher();
        // Change formats under the same name and then return to a legacy show.
        // The paired reader uses exactly the normal Desk seqlock and decoder.
        for case in [
            "VCT1", "v7", "renamed", "deck3", "deck6", "VCT2-21", "VCT2-60", "VCT1",
        ] {
            let image = match case {
                "v7" => saved_show_fixture(case, 2, 20, [1920, 1080]),
                "renamed" => saved_show_fixture(case, 2, 20, [4096, 1080]),
                "deck3" => saved_show_fixture(case, 3, 21, [1080, 1920]),
                "deck6" => saved_show_fixture(case, 6, 60, [2160, 4096]),
                "VCT2-21" => extended_fixture(3, 20, [4096, 1080]),
                "VCT2-60" => extended_fixture(6, 59, [1080, 4096]),
                _ => fixture(),
            };
            publisher.publish(&image);
            let output = std::process::Command::new(&reader)
                .args([name.as_str(), case])
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{case}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(
                String::from_utf8_lossy(&output.stdout).trim(),
                format!("PASS {case}")
            );
        }
    }
}
