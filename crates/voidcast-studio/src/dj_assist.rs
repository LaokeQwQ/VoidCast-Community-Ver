//! Conservative, advisory-only DJ handoff coach.
//!
//! It consumes only the live deck metadata already exposed by Pro DJ Link and
//! StageLinQ. A title/BPM suggestion is never treated as a phase-accurate cue,
//! never changes a deck, never triggers a VJ scene, and never claims to hear
//! audio that the protocol does not provide.

use crate::real_net_sync::{LiveDjDeck, NetDeckProtocol};
use crate::smart_assist::{compare_bpm, BpmMatch};
use std::time::{Duration, Instant};

const TRACK_CHANGE_SETTLE: Duration = Duration::from_millis(300);
const LOAD_PRIORITY: Duration = Duration::from_secs(3);
const LIVE_TIMEOUT: Duration = Duration::from_secs(6);
const HINT_LIFETIME: Duration = Duration::from_secs(18);
const ENDING_WINDOW_MS: u32 = 60_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DjHintKind {
    TrackLoaded,
    TwoDeckBlend,
    NearEnd,
}

/// A specific observation plus optional BPM comparison. It is not a command.
#[derive(Debug, Clone, PartialEq)]
pub struct DjHint {
    pub kind: DjHintKind,
    pub deck: u8,
    pub other_deck: Option<u8>,
    pub track_title: Option<String>,
    pub bpm: Option<f32>,
    pub other_bpm: Option<f32>,
    pub bpm_match: Option<BpmMatch>,
    pub remaining_seconds: Option<u32>,
}

impl DjHint {
    pub fn tempo_delta_percent(&self) -> Option<f32> {
        self.bpm_match.map(|m| m.delta_percent)
    }
}

#[derive(Debug)]
enum TrackKey {
    // Pro DJ Link sends a numeric ID; our StageLinQ feed supplies a title.
    Id(u32),
    Title(String),
}

impl TrackKey {
    fn read(deck: &LiveDjDeck) -> Self {
        if deck.track_id != 0 {
            Self::Id(deck.track_id)
        } else {
            Self::Title(deck.track_title.trim().to_owned())
        }
    }

    // Comparing like with like avoids reporting late ID metadata as a new track.
    // Keep the common per-frame path allocation free, including Unicode titles.
    fn matches(&self, deck: &LiveDjDeck) -> Option<bool> {
        match self {
            Self::Id(id) if deck.track_id != 0 => Some(*id == deck.track_id),
            Self::Title(title) if deck.track_id == 0 => {
                let next = deck.track_title.trim();
                Some(
                    title == next
                        || title
                            .chars()
                            .flat_map(char::to_lowercase)
                            .eq(next.chars().flat_map(char::to_lowercase)),
                )
            }
            _ => None,
        }
    }
}

#[derive(Debug, Default)]
struct Player {
    source_epoch: u64,
    protocol: Option<NetDeckProtocol>,
    ip: Option<String>,
    model: String,
    track: Option<TrackKey>,
    pending: Option<(TrackKey, Instant)>,
    missing_since: Option<Instant>,
    near_end_notified: bool,
    live_since: Option<u64>,
}

#[derive(PartialEq, Eq)]
enum Observation {
    // No comparable identity yet. Never continue an old notice across this edge.
    Reset,
    Same,
    Loaded,
}

impl Player {
    fn observe(&mut self, deck: &LiveDjDeck, index: usize, tick: u64, now: Instant) -> Observation {
        // Hub slots correspond to players 1–4. Never index the array using
        // untrusted player numbers, or count a duplicated player twice.
        if !deck.online
            || deck.protocol == NetDeckProtocol::None
            || usize::from(deck.deck_number) != index + 1
        {
            *self = Self::default();
            return Observation::Reset;
        }
        // Another network source can claim a player number between UI polls,
        // without the UI ever seeing an intervening offline snapshot.
        if self.source_epoch != deck.source_epoch
            || self.protocol != Some(deck.protocol)
            || self.ip != deck.ip
            || (deck.protocol == NetDeckProtocol::ProDjLink && self.model != deck.model)
        {
            *self = Self {
                source_epoch: deck.source_epoch,
                protocol: Some(deck.protocol),
                ip: deck.ip.clone(),
                model: deck.model.clone(),
                ..Self::default()
            };
        }
        self.live_since = audible(deck).then_some(self.live_since.unwrap_or(tick));

        if deck.track_id == 0 && deck.track_title.trim().is_empty() {
            // A quick unload followed by a different ID is a normal track
            // change. An extended gap needs a fresh baseline instead.
            self.missing_since.get_or_insert(now);
            self.pending = None;
            return Observation::Reset;
        }
        if self
            .missing_since
            .take()
            .is_some_and(|at| now.saturating_duration_since(at) >= LIVE_TIMEOUT)
        {
            self.track = None;
        }
        match self.track.as_ref().and_then(|key| key.matches(deck)) {
            None => {
                self.track = Some(TrackKey::read(deck));
                self.pending = None;
                self.near_end_notified = false;
                Observation::Reset
            }
            Some(true) => {
                self.pending = None;
                Observation::Same
            }
            Some(false) => {
                if let Some((pending, since)) = &self.pending {
                    if pending.matches(deck) == Some(true) {
                        if now.saturating_duration_since(*since) >= TRACK_CHANGE_SETTLE {
                            self.track = self.pending.take().map(|(key, _)| key);
                            self.near_end_notified = false;
                            return Observation::Loaded;
                        }
                        return Observation::Reset;
                    }
                }
                self.pending = Some((TrackKey::read(deck), now));
                Observation::Reset
            }
        }
    }

    fn ready(&self) -> bool {
        self.track.is_some() && self.pending.is_none() && self.missing_since.is_none()
    }
}

#[derive(Debug, Clone, Copy)]
enum Notice {
    // Record when the load first becomes visible, separately from its
    // creation timestamp. This avoids replaying loads seen before a blend.
    Loaded(usize, Option<Instant>),
    Ending(usize),
}

/// Handoffs are live status, never replayed notifications. Only the most
/// recent one-shot event is retained; it keeps its original expiry even when
/// an overlap temporarily occupies the booth strip.
#[derive(Debug, Default)]
pub struct DjCoach {
    tick: u64,
    last_update: Option<Instant>,
    players: [Player; 4],
    notice: Option<(Notice, Instant)>,
    current: Option<(DjHint, Instant)>,
}

impl DjCoach {
    /// Start or rebind the listener without carrying notices across networks.
    pub fn prime(&mut self, decks: &[LiveDjDeck; 4]) {
        self.prime_at(decks, Instant::now());
    }

    fn prime_at(&mut self, decks: &[LiveDjDeck; 4], now: Instant) {
        *self = Self {
            tick: 1,
            last_update: Some(now),
            ..Self::default()
        };
        for (i, deck) in decks.iter().enumerate() {
            self.players[i].observe(deck, i, self.tick, now);
        }
    }

    pub fn update(&mut self, decks: &[LiveDjDeck; 4], now: Instant) {
        if self.tick == 0 {
            self.prime_at(decks, now);
            return;
        }
        self.last_update = Some(now);
        self.tick = self.tick.saturating_add(1);
        // Keep subject and original timestamp, not a stale copy of a title,
        // pitch, reference player or countdown. Re-evaluate all of those below.
        self.notice = self
            .notice
            .filter(|(_, at)| now.saturating_duration_since(*at) < HINT_LIFETIME);
        let mut loaded = None;
        for (i, deck) in decks.iter().enumerate() {
            let observation = self.players[i].observe(deck, i, self.tick, now);
            if observation != Observation::Same
                && matches!(self.notice, Some((Notice::Loaded(n, _) | Notice::Ending(n), _)) if n == i)
            {
                self.notice = None;
            }
            // When two players change together prefer the off-air song a VJ
            // can still prepare for. Break ties in player-number order.
            if observation == Observation::Loaded
                && loaded.is_none_or(|old: usize| !standby(&decks[old]) && standby(deck))
            {
                loaded = Some(i);
            }
        }
        if let Some(i) = loaded {
            self.notice = Some((Notice::Loaded(i, None), now));
        }
        self.current = self.resolve(decks, now);
    }

    fn live_players(&self) -> impl Iterator<Item = (usize, u64)> + '_ {
        self.players
            .iter()
            .enumerate()
            .filter_map(|(i, p)| p.live_since.map(|since| (i, since)))
    }

    // A preview or a tempo master with a closed fader is never our musical
    // reference. Break ties by the longest continuous live run, then player #.
    fn anchor(&self, decks: &[LiveDjDeck; 4]) -> Option<usize> {
        self.live_players()
            .min_by_key(|&(i, since)| (!decks[i].master, since, i))
            .map(|(i, _)| i)
    }

    fn fresh(&self, now: Instant) -> bool {
        self.last_update
            .is_some_and(|at| now.saturating_duration_since(at) < LIVE_TIMEOUT)
    }

    /// Use the same snapshot as update(). Only trust a title after its identity
    /// has settled. A deck can report a valid tempo without a title or vice versa.
    #[cfg(any(feature = "gpui-ui", test))]
    pub(crate) fn recommendation_source<'a>(
        &self,
        decks: &'a [LiveDjDeck; 4],
        now: Instant,
    ) -> (Option<f32>, Option<&'a str>) {
        let Some(i) = self.anchor(decks).filter(|_| self.fresh(now)) else {
            return (None, None);
        };
        let player = &self.players[i];
        let deck = &decks[i];
        if !audible(deck) || player.pending.is_some() || player.source_epoch != deck.source_epoch {
            return (None, None);
        }
        let title = deck.track_title.trim();
        (
            valid_deck_bpm(deck),
            (player.ready() && !title.is_empty()).then_some(title),
        )
    }

    fn resolve(&mut self, decks: &[LiveDjDeck; 4], now: Instant) -> Option<(DjHint, Instant)> {
        // With three or more players, pair the anchor with the newest entry.
        let anchor = self.anchor(decks);
        if let Some(a) = anchor {
            let newest = self
                .live_players()
                .filter(|&(i, _)| i != a)
                .max_by_key(|&(i, since)| (since, std::cmp::Reverse(i)));
            if let Some((b, _)) = newest {
                self.notice = self
                    .notice
                    .filter(|(event, _)| matches!(event, Notice::Loaded(_, None)));
                return Some((
                    make_hint(DjHintKind::TwoDeckBlend, &decks[a], Some(&decks[b]), None),
                    now,
                ));
            }
        }

        // Let a new load stay readable instead of replacing it on the very
        // next animation frame with a simultaneous near-end advisory.
        let show_load = match self.notice.as_mut() {
            Some((Notice::Loaded(_, since), _)) => {
                now.saturating_duration_since(*since.get_or_insert(now)) < LOAD_PRIORITY
            }
            _ => false,
        };
        if !show_load {
            if let Some(hint) = self.ending_hint(decks, anchor, now) {
                return Some(hint);
            }
        }

        if let Some((Notice::Loaded(i, _), at)) = self.notice {
            let reference = anchor
                .filter(|&other| other != i)
                .map(|other| &decks[other]);
            return Some((
                make_hint(DjHintKind::TrackLoaded, &decks[i], reference, None),
                at,
            ));
        }
        self.notice = None;
        None
    }

    fn ending_hint(
        &mut self,
        decks: &[LiveDjDeck; 4],
        anchor: Option<usize>,
        now: Instant,
    ) -> Option<(DjHint, Instant)> {
        let i = anchor?;
        let deck = &decks[i];
        if !self.players[i].ready() || !(1..=ENDING_WINDOW_MS).contains(&deck.remaining_ms) {
            return None;
        }
        let next = best_standby_deck(decks, i, &self.players, valid_deck_bpm(deck))?;
        if !self.players[i].near_end_notified {
            self.players[i].near_end_notified = true;
            self.notice = Some((Notice::Ending(i), now));
        }
        let (Notice::Ending(n), at) = self.notice? else {
            return None;
        };
        (n == i).then(|| {
            (
                make_hint(
                    DjHintKind::NearEnd,
                    deck,
                    Some(next),
                    Some(deck.remaining_ms.div_ceil(1000)),
                ),
                at,
            )
        })
    }

    pub fn current_hint(&self, now: Instant) -> Option<&DjHint> {
        // Even a one-shot load should not outlive the last confirmation that
        // its source still exists. Polls never extend an event's own lifetime.
        self.current.as_ref().and_then(|(hint, at)| {
            (self.fresh(now) && now.saturating_duration_since(*at) < HINT_LIFETIME).then_some(hint)
        })
    }
}

// Tempo master and on-air tally are independent. A StageLinQ fader not
// reported yet has neither a valid on-air pair nor a measured closed level;
// a track title alone is not evidence that a standby channel is available.
fn audible(deck: &LiveDjDeck) -> bool {
    deck.online
        && deck.playing
        && deck.on_air
        && match deck.protocol {
            NetDeckProtocol::None => false,
            NetDeckProtocol::ProDjLink => true,
            NetDeckProtocol::StageLinQ => deck.fader_volume.is_finite() && deck.fader_volume > 0.01,
        }
}

fn standby(deck: &LiveDjDeck) -> bool {
    deck.online
        && !deck.on_air
        && match deck.protocol {
            NetDeckProtocol::None => false,
            NetDeckProtocol::ProDjLink => true,
            NetDeckProtocol::StageLinQ => (0.0..=0.01).contains(&deck.fader_volume),
        }
}

fn valid_deck_bpm(deck: &LiveDjDeck) -> Option<f32> {
    [deck.effective_bpm, deck.track_bpm]
        .into_iter()
        .find(|bpm| bpm.is_finite() && (20.0..=300.0).contains(bpm))
}

fn best_standby_deck<'a>(
    decks: &'a [LiveDjDeck; 4],
    subject: usize,
    players: &[Player; 4],
    current_bpm: Option<f32>,
) -> Option<&'a LiveDjDeck> {
    decks
        .iter()
        .enumerate()
        .filter(|(index, deck)| *index != subject && standby(deck) && players[*index].ready())
        .min_by(|(_, left), (_, right)| {
            let left_match = current_bpm
                .zip(valid_deck_bpm(left))
                .and_then(|(current, candidate)| compare_bpm(current, candidate));
            let right_match = current_bpm
                .zip(valid_deck_bpm(right))
                .and_then(|(current, candidate)| compare_bpm(current, candidate));
            match (left_match, right_match) {
                (Some(a), Some(b)) => a.delta_percent.total_cmp(&b.delta_percent),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => left.deck_number.cmp(&right.deck_number),
            }
        })
        .map(|(_, deck)| deck)
}

fn make_hint(
    kind: DjHintKind,
    deck: &LiveDjDeck,
    other: Option<&LiveDjDeck>,
    remaining_seconds: Option<u32>,
) -> DjHint {
    let bpm = valid_deck_bpm(deck);
    let other_bpm = other.and_then(valid_deck_bpm);
    DjHint {
        kind,
        deck: deck.deck_number,
        other_deck: other.map(|d| d.deck_number),
        track_title: (kind == DjHintKind::TrackLoaded && !deck.track_title.trim().is_empty())
            .then(|| deck.track_title.trim().to_owned()),
        bpm,
        other_bpm,
        bpm_match: bpm.zip(other_bpm).and_then(|(a, b)| compare_bpm(a, b)),
        remaining_seconds,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn deck(number: u8) -> LiveDjDeck {
        LiveDjDeck {
            source_epoch: 0,
            deck_number: number,
            online: false,
            protocol: NetDeckProtocol::None,
            model: String::new(),
            ip: None,
            playing: false,
            on_air: false,
            master: false,
            sync: false,
            track_bpm: 0.0,
            pitch_pct: 0.0,
            effective_bpm: 0.0,
            beat_in_bar: 1,
            beat_number: 0,
            track_id: 0,
            remaining_ms: 0,
            track_title: String::new(),
            track_artist: String::new(),
            fader_volume: 1.0,
        }
    }

    fn online_deck(number: u8, id: u32, title: &str, bpm: f32, on_air: bool) -> LiveDjDeck {
        LiveDjDeck {
            online: true,
            track_id: id,
            protocol: if id == 0 {
                NetDeckProtocol::StageLinQ
            } else {
                NetDeckProtocol::ProDjLink
            },
            fader_volume: if on_air { 1.0 } else { 0.0 },
            track_title: title.into(),
            track_bpm: bpm,
            effective_bpm: bpm,
            playing: on_air,
            on_air,
            master: on_air,
            ..deck(number)
        }
    }

    #[test]
    fn primed_song_is_quiet_and_a_stable_new_load_gets_tempo_context() {
        let t0 = Instant::now();
        let mut coach = DjCoach::default();
        let mut decks = [deck(1), deck(2), deck(3), deck(4)];
        decks[0] = online_deck(1, 11, "Current", 128.0, true);
        decks[1] = online_deck(2, 21, "Preloaded", 128.0, false);
        coach.prime(&decks);
        assert!(coach.current_hint(t0).is_none());

        decks[1].track_id = 22;
        decks[1].track_title = "New Track".into();
        coach.update(&decks, t0);
        assert!(
            coach.current_hint(t0).is_none(),
            "identity changes are debounced"
        );
        coach.update(&decks, t0 + TRACK_CHANGE_SETTLE);
        let hint = coach.current_hint(t0 + TRACK_CHANGE_SETTLE).unwrap();
        assert_eq!(hint.kind, DjHintKind::TrackLoaded);
        assert_eq!(hint.deck, 2);
        assert_eq!(hint.other_deck, Some(1));
        assert_eq!(hint.bpm_match.unwrap().delta_percent, 0.0);
    }

    #[test]
    fn first_identity_after_connect_is_seeded_before_later_loads_are_announced() {
        let t0 = Instant::now();
        let mut coach = DjCoach::default();
        let mut decks = [deck(1), deck(2), deck(3), deck(4)];
        decks[0].online = true;
        decks[0].protocol = NetDeckProtocol::ProDjLink;
        coach.prime(&decks);

        // Initial metadata often arrives after the device has connected.
        decks[0].track_id = 11;
        decks[0].track_title = "Already Loaded".into();
        coach.update(&decks, t0);
        coach.update(&decks, t0 + TRACK_CHANGE_SETTLE);
        assert!(coach.current_hint(t0 + TRACK_CHANGE_SETTLE).is_none());

        // Once a baseline exists, a stable identity change is a real cue.
        decks[0].track_id = 12;
        decks[0].track_title = "Fresh Track".into();
        coach.update(&decks, t0 + Duration::from_secs(1));
        coach.update(&decks, t0 + Duration::from_secs(1) + TRACK_CHANGE_SETTLE);
        let hint = coach
            .current_hint(t0 + Duration::from_secs(1) + TRACK_CHANGE_SETTLE)
            .unwrap();
        assert_eq!(hint.kind, DjHintKind::TrackLoaded);
        assert_eq!(hint.track_title.as_deref(), Some("Fresh Track"));
    }

    #[test]
    fn reconnecting_with_new_metadata_seeds_without_claiming_a_track_load() {
        let t0 = Instant::now();
        let mut coach = DjCoach::default();
        let mut decks = [deck(1), deck(2), deck(3), deck(4)];
        decks[0] = online_deck(1, 11, "Before disconnect", 128.0, true);
        coach.prime(&decks);
        decks[0].online = false;
        coach.update(&decks, t0);

        decks[0] = online_deck(1, 99, "Loaded while disconnected", 128.0, true);
        coach.update(&decks, t0 + Duration::from_secs(1));
        coach.update(&decks, t0 + Duration::from_secs(2));
        assert!(coach.current_hint(t0 + Duration::from_secs(2)).is_none());

        decks[0].track_id = 100;
        decks[0].track_title = "Next song".into();
        coach.update(&decks, t0 + Duration::from_secs(3));
        coach.update(&decks, t0 + Duration::from_secs(4));
        assert_eq!(
            coach
                .current_hint(t0 + Duration::from_secs(4))
                .unwrap()
                .kind,
            DjHintKind::TrackLoaded
        );
    }

    #[test]
    fn overlapping_playing_on_air_decks_show_advisory_and_no_commands() {
        let t0 = Instant::now();
        let mut coach = DjCoach::default();
        let mut decks = [deck(1), deck(2), deck(3), deck(4)];
        decks[0] = online_deck(1, 11, "A", 128.0, true);
        decks[1] = online_deck(2, 22, "B", 124.0, false);
        coach.prime(&decks);
        decks[1].playing = true;
        decks[1].on_air = true;
        coach.update(&decks, t0);
        let hint = coach.current_hint(t0).unwrap();
        assert_eq!(hint.kind, DjHintKind::TwoDeckBlend);
        assert_eq!((hint.deck, hint.other_deck), (1, Some(2)));
        assert_eq!(
            hint.bpm_match.unwrap().relation,
            crate::smart_assist::BpmRelation::Near
        );

        decks[1].on_air = false;
        coach.update(&decks, t0 + Duration::from_secs(1));
        assert!(
            coach.current_hint(t0 + Duration::from_secs(1)).is_none(),
            "a live overlap must clear immediately when a deck goes off air"
        );
        decks[1].on_air = true;
        let reentry = t0 + Duration::from_secs(2);
        coach.update(&decks, reentry);
        assert_eq!(
            coach.current_hint(reentry).unwrap().kind,
            DjHintKind::TwoDeckBlend
        );
        decks[1].playing = false;
        coach.update(&decks, reentry);
        assert!(coach.current_hint(reentry).is_none());
        assert!(coach.current_hint(t0 + Duration::from_secs(20)).is_none());
    }

    #[test]
    fn near_end_only_fires_once_when_a_standby_song_is_known() {
        let t0 = Instant::now();
        let mut coach = DjCoach::default();
        let mut decks = [deck(1), deck(2), deck(3), deck(4)];
        decks[0] = online_deck(1, 11, "Ending", 128.0, true);
        decks[0].remaining_ms = 55_200;
        decks[1] = online_deck(2, 22, "Next", 64.0, false);
        coach.prime(&decks);

        // Track load an existing deck into the window: one near-end prompt.
        coach.update(&decks, t0);
        let hint = coach.current_hint(t0).unwrap();
        assert_eq!(hint.kind, DjHintKind::NearEnd);
        assert_eq!(hint.remaining_seconds, Some(56));
        assert_eq!(
            hint.bpm_match.unwrap().relation,
            crate::smart_assist::BpmRelation::HalfTime
        );
        coach.update(&decks, t0 + Duration::from_secs(1));
        assert_eq!(
            coach
                .current_hint(t0 + Duration::from_secs(1))
                .unwrap()
                .kind,
            DjHintKind::NearEnd
        );
    }

    #[test]
    fn stage_title_without_confirmed_fader_is_not_a_standby() {
        let now = Instant::now();
        let mut coach = DjCoach::default();
        let mut decks = [
            online_deck(1, 1, "", 122., true),
            online_deck(2, 0, "Next", 122., false),
            deck(3),
            deck(4),
        ];
        decks[0].remaining_ms = 12_000;
        for volume in [1., 0.9, f32::NAN, f32::INFINITY] {
            decks[1].fader_volume = volume;
            coach.update(&decks, now);
            assert!(coach.current_hint(now).is_none());
        }
        decks[1].fader_volume = 0.;
        coach.update(&decks, now);
        assert_eq!(coach.current_hint(now).unwrap().kind, DjHintKind::NearEnd);
    }

    #[test]
    fn near_end_prefers_the_ready_deck_with_the_closest_tempo() {
        let t0 = Instant::now();
        let mut coach = DjCoach::default();
        let mut decks = [deck(1), deck(2), deck(3), deck(4)];
        decks[0] = online_deck(1, 11, "Ending", 128.0, true);
        decks[0].remaining_ms = 42_000;
        decks[1] = online_deck(2, 22, "Far Match", 145.0, false);
        decks[2] = online_deck(3, 33, "Close Match", 127.0, false);
        coach.prime(&decks);

        coach.update(&decks, t0);
        let hint = coach.current_hint(t0).unwrap();
        assert_eq!(hint.kind, DjHintKind::NearEnd);
        assert_eq!(hint.other_deck, Some(3));
        assert_eq!(hint.other_bpm, Some(127.0));
    }

    #[test]
    fn newly_loaded_track_takes_priority_when_an_overlap_ends() {
        let t0 = Instant::now();
        let mut coach = DjCoach::default();
        let mut decks = [deck(1), deck(2), deck(3), deck(4)];
        decks[0] = online_deck(1, 11, "A", 128.0, true);
        decks[1] = online_deck(2, 22, "B", 124.0, true);
        coach.prime(&decks);
        coach.update(&decks, t0);
        assert_eq!(
            coach.current_hint(t0).unwrap().kind,
            DjHintKind::TwoDeckBlend
        );

        decks[1].track_id = 23;
        decks[1].track_title = "Fresh Track".into();
        coach.update(&decks, t0 + Duration::from_millis(500));
        coach.update(&decks, t0 + Duration::from_millis(800));
        assert_eq!(
            coach
                .current_hint(t0 + Duration::from_millis(800))
                .unwrap()
                .kind,
            DjHintKind::TwoDeckBlend
        );
        decks[1].on_air = false;
        coach.update(&decks, t0 + Duration::from_secs(1));
        let hint = coach.current_hint(t0 + Duration::from_secs(1)).unwrap();
        assert_eq!(hint.kind, DjHintKind::TrackLoaded);
        assert_eq!(hint.deck, 2);
    }

    #[test]
    fn deferred_track_load_does_not_resurface_as_a_fresh_hint_after_a_long_blend() {
        let t0 = Instant::now();
        let mut coach = DjCoach::default();
        let mut decks = [deck(1), deck(2), deck(3), deck(4)];
        decks[0] = online_deck(1, 11, "A", 128.0, true);
        decks[1] = online_deck(2, 22, "B", 124.0, true);
        coach.prime(&decks);
        coach.update(&decks, t0);

        decks[1].track_id = 23;
        decks[1].track_title = "Fresh Track".into();
        coach.update(&decks, t0 + Duration::from_millis(500));
        coach.update(&decks, t0 + Duration::from_millis(800));
        coach.update(&decks, t0 + Duration::from_secs(25));
        decks[1].on_air = false;
        coach.update(&decks, t0 + Duration::from_secs(26));
        assert!(
            coach.current_hint(t0 + Duration::from_secs(26)).is_none(),
            "neither an expired load nor a finished blend is a current hint"
        );
    }

    #[test]
    fn missing_or_invalid_bpm_is_never_invented() {
        let t0 = Instant::now();
        let mut coach = DjCoach::default();
        let mut decks = [deck(1), deck(2), deck(3), deck(4)];
        decks[0] = online_deck(1, 11, "Current", f32::NAN, true);
        decks[1] = online_deck(2, 22, "Old", 0.0, false);
        coach.prime(&decks);
        decks[1].track_id = 23;
        decks[1].track_title = "New".into();
        coach.update(&decks, t0);
        coach.update(&decks, t0 + TRACK_CHANGE_SETTLE);
        let hint = coach.current_hint(t0 + TRACK_CHANGE_SETTLE).unwrap();
        assert!(hint.bpm.is_none());
        assert!(hint.other_bpm.is_none());
        assert!(hint.bpm_match.is_none());
    }

    #[test]
    fn pro_link_id_only_load_survives_short_unload_but_not_status_loss() {
        let t0 = Instant::now();
        let mut coach = DjCoach::default();
        let mut decks = [
            online_deck(1, 11, "", 128.0, true),
            deck(2),
            deck(3),
            deck(4),
        ];
        coach.update(&decks, t0);
        // A brief incorrect ID followed by the original song is not a load.
        for (ms, id) in [(10, 12), (200, 11), (500, 11), (600, 0), (800, 13)] {
            decks[0].track_id = id;
            let now = t0 + Duration::from_millis(ms);
            coach.update(&decks, now);
            assert!(coach.current_hint(now).is_none());
        }
        let loaded = t0 + Duration::from_millis(1100);
        coach.update(&decks, loaded);
        let hint = coach.current_hint(loaded).unwrap();
        assert_eq!(hint.kind, DjHintKind::TrackLoaded);
        assert!(hint.track_title.is_none());
        decks[0].track_id = 0;
        coach.update(&decks, loaded + Duration::from_secs(1));
        assert!(coach
            .current_hint(loaded + Duration::from_secs(1))
            .is_none());
        // Keep-alives can leave the deck online long after status was lost.
        decks[0].track_id = 42;
        let recovered = loaded + LIVE_TIMEOUT + Duration::from_secs(2);
        coach.update(&decks, recovered);
        coach.update(&decks, recovered + TRACK_CHANGE_SETTLE);
        assert!(coach
            .current_hint(recovered + TRACK_CHANGE_SETTLE)
            .is_none());
    }

    #[test]
    fn stage_title_only_load_is_quiet_on_case_change_and_expires_despite_updates() {
        let now = Instant::now();
        let mut coach = DjCoach::default();
        let mut decks = [
            online_deck(1, 0, "Étoile", 125.0, false),
            online_deck(2, 27, "", 128.0, false),
            deck(3),
            deck(4),
        ];
        decks[1].master = true; // tempo master alone does not mean playing on air
        coach.prime(&decks);
        decks[0].track_title = "  étoile  ".into();
        coach.update(&decks, now);
        coach.update(&decks, now + TRACK_CHANGE_SETTLE);
        assert!(coach.current_hint(now + TRACK_CHANGE_SETTLE).is_none());
        decks[0].track_title = "夜色".into();
        let changed = now + Duration::from_secs(1);
        coach.update(&decks, changed);
        let loaded = changed + TRACK_CHANGE_SETTLE;
        coach.update(&decks, loaded);
        let hint = coach.current_hint(loaded).unwrap();
        assert_eq!(hint.track_title.as_deref(), Some("夜色"));
        assert_eq!(hint.other_deck, None);
        // A live reference that comes in later and its pitch are not frozen.
        decks[1].playing = true;
        decks[1].on_air = true;
        decks[1].effective_bpm = 126.5;
        let later = loaded + Duration::from_secs(1);
        coach.update(&decks, later);
        let hint = coach.current_hint(later).unwrap();
        assert_eq!((hint.other_deck, hint.other_bpm), (Some(2), Some(126.5)));
        coach.update(&decks, loaded + HINT_LIFETIME);
        assert!(coach.current_hint(loaded + HINT_LIFETIME).is_none());
    }

    #[test]
    fn stage_preview_and_closed_or_invalid_faders_are_not_blends() {
        let now = Instant::now();
        let mut coach = DjCoach::default();
        let mut decks = [
            online_deck(1, 11, "", 128.0, true),
            online_deck(2, 0, "Preview", 128.0, false),
            deck(3),
            deck(4),
        ];
        coach.prime(&decks);
        decks[1].playing = true;
        for (on_air, volume) in [(false, 1.0), (true, 0.0), (true, 0.01), (true, f32::NAN)] {
            decks[1].on_air = on_air;
            decks[1].fader_volume = volume;
            coach.update(&decks, now);
            assert!(coach.current_hint(now).is_none());
        }
        decks[1].fader_volume = 0.5;
        coach.update(&decks, now);
        assert_eq!(
            coach.current_hint(now).unwrap().kind,
            DjHintKind::TwoDeckBlend
        );
        assert!(
            coach.current_hint(now + LIVE_TIMEOUT).is_none(),
            "no polls means no live confirmation"
        );
    }

    #[test]
    fn three_players_prefer_the_live_master_and_newest_entry_not_the_lowest_two() {
        let now = Instant::now();
        let mut coach = DjCoach::default();
        let mut decks = [
            online_deck(1, 1, "", 120.0, true),
            deck(2),
            online_deck(3, 3, "", 128.0, true),
            deck(4),
        ];
        decks[0].master = false;
        coach.prime(&decks);
        decks[3] = online_deck(4, 4, "", 126.0, true);
        decks[3].master = false;
        coach.update(&decks, now);
        let hint = coach.current_hint(now).unwrap();
        assert_eq!((hint.deck, hint.other_deck), (3, Some(4)));
        decks[3].effective_bpm = 125.5;
        coach.update(&decks, now);
        assert_eq!(coach.current_hint(now).unwrap().other_bpm, Some(125.5));
        decks[2].online = false;
        coach.update(&decks, now);
        let hint = coach.current_hint(now).unwrap();
        assert_eq!((hint.deck, hint.other_deck), (1, Some(4)));
        for number in [1, 0, 255] {
            decks[3].deck_number = number;
            coach.update(&decks, now);
            assert!(coach.current_hint(now).is_none());
        }
    }

    #[test]
    fn recommendations_follow_the_same_audible_anchor_even_when_its_tempo_is_unknown() {
        let now = Instant::now();
        let mut coach = DjCoach::default();
        let mut decks = [
            online_deck(1, 0, "Drift", 94., false),
            online_deck(2, 0, "Thunder", 130., false),
            deck(3),
            online_deck(4, 4, "Preview", 150., false),
        ];
        decks[3].master = true;
        decks[3].playing = true;
        decks[0].playing = true;
        decks[0].on_air = true;
        for volume in [f32::NAN, 0.01, 0.] {
            decks[0].fader_volume = volume;
            coach.update(&decks, now);
            assert_eq!(coach.recommendation_source(&decks, now), (None, None));
        }
        decks[0].fader_volume = 0.7;
        coach.update(&decks, now);
        decks[1].playing = true;
        decks[1].on_air = true;
        decks[1].fader_volume = 1.;
        coach.update(&decks, now);
        assert_eq!(coach.current_hint(now).unwrap().deck, 1);
        assert_eq!(
            coach.recommendation_source(&decks, now),
            (Some(94.), Some("Drift"))
        );
        decks[1].master = true;
        decks[1].effective_bpm = f32::INFINITY;
        decks[1].track_bpm = 0.;
        coach.update(&decks, now);
        assert_eq!(coach.current_hint(now).unwrap().deck, 2);
        assert_eq!(
            coach.recommendation_source(&decks, now),
            (None, Some("Thunder"))
        );
        assert_eq!(
            coach.recommendation_source(&decks, now + LIVE_TIMEOUT),
            (None, None)
        );
    }

    #[test]
    fn title_requires_stability_and_artist_only_updates_are_not_proof_of_a_new_song() {
        let now = Instant::now();
        let mut coach = DjCoach::default();
        let mut decks = [
            online_deck(1, 0, "Night", 118., true),
            deck(2),
            deck(3),
            deck(4),
        ];
        decks[0].track_artist = "A".into();
        coach.update(&decks, now);
        decks[0].track_artist = "B".into();
        coach.update(&decks, now);
        coach.update(&decks, now + TRACK_CHANGE_SETTLE);
        assert!(coach.current_hint(now + TRACK_CHANGE_SETTLE).is_none());
        let later = now + Duration::from_secs(1);
        decks[0].track_title = "Storm".into();
        coach.update(&decks, later);
        assert_eq!(coach.recommendation_source(&decks, later), (None, None));
        let settled = later + TRACK_CHANGE_SETTLE;
        coach.update(&decks, settled);
        assert_eq!(
            coach.recommendation_source(&decks, settled),
            (Some(118.), Some("Storm"))
        );
        assert_eq!(
            coach.current_hint(settled).unwrap().kind,
            DjHintKind::TrackLoaded
        );
        assert!(coach.current_hint(settled + LIVE_TIMEOUT).is_none());

        // A reboot may reclaim the same slot, address and name in one UI tick.
        decks[0].source_epoch += 1;
        decks[0].track_title = "Bass".into();
        coach.update(&decks, settled);
        coach.update(&decks, settled + TRACK_CHANGE_SETTLE);
        assert!(coach.current_hint(settled + TRACK_CHANGE_SETTLE).is_none());
        decks[0].online = false;
        coach.update(&decks, settled + TRACK_CHANGE_SETTLE);
        assert_eq!(
            coach.recommendation_source(&decks, settled + TRACK_CHANGE_SETTLE),
            (None, None)
        );
    }

    #[test]
    fn a_rebind_or_replacement_player_cannot_inherit_a_notice() {
        let now = Instant::now();
        let mut coach = DjCoach::default();
        let mut decks = [
            online_deck(1, 1, "", 128.0, false),
            deck(2),
            deck(3),
            deck(4),
        ];
        decks[0].ip = Some("192.0.2.1".into());
        coach.prime(&decks);
        decks[0].track_id = 2;
        coach.update(&decks, now);
        coach.update(&decks, now + TRACK_CHANGE_SETTLE);
        assert!(coach.current_hint(now + TRACK_CHANGE_SETTLE).is_some());
        decks[0].ip = Some("192.0.2.2".into());
        decks[0].track_id = 99;
        let later = now + Duration::from_secs(1);
        coach.update(&decks, later);
        coach.update(&decks, later + TRACK_CHANGE_SETTLE);
        assert!(coach.current_hint(later + TRACK_CHANGE_SETTLE).is_none());
        decks[0].track_id = 100;
        let pending = later + Duration::from_secs(1);
        coach.update(&decks, pending);
        coach.prime(&decks);
        coach.update(&decks, pending + TRACK_CHANGE_SETTLE);
        assert!(coach.current_hint(pending + TRACK_CHANGE_SETTLE).is_none());
    }

    #[test]
    fn near_end_countdown_stays_live_and_drops_with_the_standby() {
        let now = Instant::now();
        let mut coach = DjCoach::default();
        let mut decks = [
            online_deck(1, 11, "", 128.0, true),
            online_deck(2, 21, "", 129.0, false),
            deck(3),
            deck(4),
        ];
        decks[0].remaining_ms = 55_200;
        coach.prime(&decks);
        decks[1].track_id = 0;
        coach.update(&decks, now);
        assert!(coach.current_hint(now).is_none(), "unloaded standby");
        decks[1].track_id = 22;
        coach.update(&decks, now);
        assert!(coach.current_hint(now).is_none(), "pending identity");
        decks[1].track_id = 21;
        coach.update(&decks, now);
        assert_eq!(coach.current_hint(now).unwrap().remaining_seconds, Some(56));
        decks[0].remaining_ms = 53_000;
        let later = now + Duration::from_secs(2);
        coach.update(&decks, later);
        assert_eq!(
            coach.current_hint(later).unwrap().remaining_seconds,
            Some(53)
        );
        decks[1].online = false;
        coach.update(&decks, later);
        assert!(coach.current_hint(later).is_none());
        decks[1].online = true;
        coach.update(&decks, later);
        assert!(
            coach.current_hint(later).is_none(),
            "only one reminder per song"
        );
    }

    #[test]
    fn simultaneous_loads_prioritize_off_air_before_a_near_end_prompt() {
        let now = Instant::now();
        let mut coach = DjCoach::default();
        let mut decks = [
            online_deck(1, 11, "", 128.0, false),
            online_deck(2, 21, "", 129.0, true),
            deck(3),
            deck(4),
        ];
        coach.prime(&decks);
        decks[0].track_id = 12;
        decks[1].track_id = 22;
        decks[1].remaining_ms = 55_000;
        coach.update(&decks, now);
        let loaded = now + TRACK_CHANGE_SETTLE;
        coach.update(&decks, loaded);
        let next_frame = loaded + Duration::from_millis(16);
        coach.update(&decks, next_frame);
        let hint = coach.current_hint(next_frame).unwrap();
        assert_eq!((hint.kind, hint.deck), (DjHintKind::TrackLoaded, 1));
        coach.update(&decks, loaded + LOAD_PRIORITY);
        let hint = coach.current_hint(loaded + LOAD_PRIORITY).unwrap();
        assert_eq!((hint.kind, hint.deck), (DjHintKind::NearEnd, 2));
    }

    #[test]
    fn deferred_notice_cannot_reappear_after_unload_during_a_blend() {
        let now = Instant::now();
        let mut coach = DjCoach::default();
        let mut decks = [
            online_deck(1, 1, "", 120.0, true),
            online_deck(2, 2, "", 120.0, true),
            online_deck(3, 3, "", 120.0, false),
            deck(4),
        ];
        coach.prime(&decks);
        decks[2].track_id = 4;
        coach.update(&decks, now);
        coach.update(&decks, now + TRACK_CHANGE_SETTLE);
        assert_eq!(
            coach.current_hint(now + TRACK_CHANGE_SETTLE).unwrap().kind,
            DjHintKind::TwoDeckBlend
        );
        decks[2].track_id = 0;
        let later = now + Duration::from_secs(1);
        coach.update(&decks, later);
        decks[1].on_air = false;
        coach.update(&decks, later);
        assert!(coach.current_hint(later).is_none());
    }

    #[test]
    fn a_load_already_shown_before_the_blend_does_not_repeat_after_it() {
        let now = Instant::now();
        let mut coach = DjCoach::default();
        let mut decks = [
            online_deck(1, 1, "", 120.0, true),
            online_deck(2, 2, "", 126.0, false),
            deck(3),
            deck(4),
        ];
        coach.prime(&decks);
        decks[1].track_id = 3;
        coach.update(&decks, now);
        coach.update(&decks, now + TRACK_CHANGE_SETTLE);
        assert_eq!(
            coach.current_hint(now + TRACK_CHANGE_SETTLE).unwrap().kind,
            DjHintKind::TrackLoaded
        );
        decks[1].on_air = true;
        decks[1].playing = true;
        let later = now + Duration::from_secs(2);
        coach.update(&decks, later);
        assert_eq!(
            coach.current_hint(later).unwrap().kind,
            DjHintKind::TwoDeckBlend
        );
        decks[0].on_air = false;
        coach.update(&decks, later);
        assert!(coach.current_hint(later).is_none());
    }

    #[test]
    fn a_deferred_load_gets_reading_time_but_no_extension_to_its_original_expiry() {
        let now = Instant::now();
        let mut coach = DjCoach::default();
        let mut decks = [
            online_deck(1, 1, "", 120.0, true),
            online_deck(2, 2, "", 120.0, true),
            online_deck(3, 3, "", 120.0, false),
            deck(4),
        ];
        coach.prime(&decks);
        decks[2].track_id = 4;
        coach.update(&decks, now);
        let loaded = now + TRACK_CHANGE_SETTLE;
        coach.update(&decks, loaded);
        let expiry = loaded + HINT_LIFETIME;
        decks[1].on_air = false;
        decks[0].remaining_ms = 55_000;
        let after = expiry - Duration::from_secs(1);
        coach.update(&decks, after);
        let hint = coach.current_hint(after).unwrap();
        assert_eq!(
            (hint.kind, hint.deck, hint.other_deck),
            (DjHintKind::TrackLoaded, 3, Some(1))
        );
        assert!(coach.current_hint(expiry).is_none());
        coach.update(&decks, expiry);
        assert_eq!(
            coach.current_hint(expiry).unwrap().kind,
            DjHintKind::NearEnd
        );
    }
}
