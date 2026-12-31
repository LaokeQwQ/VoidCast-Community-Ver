//! Single source of truth for the F8 meter, the mascot, performance pads and
//! the visual sends. All helpers are pure reads of a single capture snapshot.
use super::{BeatBand, BeatResponse};
use voidcast_native::audio_analysis::{AudioBand, AudioFeatures, BandSelection, MusicFrame};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct MusicalHit {
    pub frame: u64,
    pub age: f32,
    pub power: f32,
    pub level: f32,
    pub band: BeatBand,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct BeatMeter {
    pub level: f32,
    pub drive: f32,
    pub threshold: f32,
    pub gain: f32,
    pub band: BeatBand,
}

fn unit(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0., 1.)
    } else {
        0.
    }
}

fn index(band: BeatBand) -> usize {
    match band {
        BeatBand::Kick | BeatBand::Low | BeatBand::Auto => MusicFrame::KICK,
        BeatBand::Bass => MusicFrame::BASS,
        BeatBand::Vocal | BeatBand::Mid => MusicFrame::VOCAL,
        BeatBand::Snare => MusicFrame::SNARE,
        BeatBand::Hats | BeatBand::High => MusicFrame::HATS,
        BeatBand::Custom => MusicFrame::CUSTOM,
        BeatBand::Drum => MusicFrame::DRUM,
        BeatBand::Inst => MusicFrame::INST,
    }
}

fn age(raw: &AudioFeatures, i: usize) -> Option<f32> {
    let event = raw.music.events[i];
    if event == 0 || !(8_000..=192_000).contains(&raw.music.sample_rate) {
        return None;
    }
    Some(raw.frames_processed.checked_sub(event)? as f32 / raw.music.sample_rate as f32)
}

impl BeatResponse {
    fn lane(self, raw: &AudioFeatures, band: BeatBand) -> BeatMeter {
        let m = &raw.music;
        let i = index(band);
        let level = unit(match band {
            BeatBand::Low => raw.low,
            BeatBand::Mid => raw.mid,
            BeatBand::High => raw.high,
            BeatBand::Custom
                if raw.selection != BandSelection::custom(self.low_hz, self.high_hz) =>
            {
                0.
            }
            _ => m.levels[i],
        });
        let crest = unit(m.peaks[i]).max(level);
        let trim = self.sensitivity.min(200) as f32 / 100.;
        // A little of a loud vowel also reaches the bass and accompaniment
        // filters. Independently normalising that residue would make three
        // sends equally strong. Compare against the current mix, not the
        // previous loud section. A real kick keeps its own gain even under
        // a much louder melodic bed.
        let mix = if matches!(band, BeatBand::Vocal | BeatBand::Bass | BeatBand::Inst) {
            [
                MusicFrame::DRUM,
                MusicFrame::VOCAL,
                MusicFrame::BASS,
                MusicFrame::INST,
            ]
            .into_iter()
            .map(|i| unit(m.levels[i]))
            .fold(0., f32::max)
        } else {
            0.
        };
        // Use one reference for the gate and the trim, including at the
        // gain ceiling. Raising the trim can still open the gate; zero mutes.
        let reference = if self.auto_sensitivity {
            0.78 / crest.max(0.30 * mix).max(0.011)
        } else {
            1.
        };
        let gain = trim * reference;
        let drive = unit(level * gain);
        let threshold = if self.auto_threshold {
            // In drive units, before the performer's trim. Auto-gain and the
            // adaptive gate also work independently on a quiet line input.
            // A sustained sub raises the local floor. Keep some headroom
            // for quiet attacks detected by the low-band predictor even if
            // the combined level barely changes. Do not boost mic hiss.
            let floor = unit(m.floors[i]);
            let base = (floor * 0.65 + crest * 0.055).max(mix * 0.055).max(0.0025);
            (base * reference).clamp(0.0025, 0.82)
        } else {
            self.threshold.min(100) as f32 / 100.
        };
        BeatMeter {
            level,
            drive,
            threshold,
            gain,
            band,
        }
    }

    fn onset(self, raw: &AudioFeatures, meter: BeatMeter) -> Option<MusicalHit> {
        self.recent(raw, meter, 0.180)
    }

    // A low pulse can reserve the next downbeat only if it passed the same
    // gate as a real hit. In particular a stale, rejected edge has no hold.
    fn recent(self, raw: &AudioFeatures, meter: BeatMeter, limit: f32) -> Option<MusicalHit> {
        let band = meter.band;
        if self.sensitivity == 0
            || (band == BeatBand::Custom
                && raw.selection != BandSelection::custom(self.low_hz, self.high_hz))
        {
            return None;
        }
        let i = index(band);
        let seconds = age(raw, i)?;
        if seconds > limit {
            return None;
        }
        let attack = unit(raw.music.attacks[i]);
        let level = unit(attack * meter.gain);
        let accent = unit(raw.music.accents[i]);
        // At device open the first analysis windows have no noise history.
        // Suppress small steps from the line itself, but let a real strike
        // through. Check its sample stamp, not when the UI happens to wake.
        if self.auto_threshold
            && raw.music.events[i] < u64::from(raw.music.sample_rate) / 16
            && attack < 0.016
        {
            return None;
        }
        if level <= meter.threshold || accent == 0. || (self.auto_threshold && accent < 0.40) {
            return None;
        }
        let power = unit(accent * (level * 1.85).sqrt().min(1.12));
        Some(MusicalHit {
            frame: raw.music.events[i],
            age: seconds,
            power,
            level,
            band,
        })
    }

    pub(crate) fn measure(self, raw: &AudioFeatures) -> BeatMeter {
        use BeatBand::*;
        if self.band != Auto {
            return self.lane(raw, self.band);
        }
        let kick = self.lane(raw, Kick);
        // In a regular kick passage don't insert a vocal in the narrow gap
        // immediately before a downbeat. Once the kick drops out, hand over
        // to actual new notes rather than inventing a beat from the clock.
        let m = &raw.music;
        let lead = if m.period > 0 && m.sample_rate > 0 {
            (m.period as f32 / m.sample_rate as f32 * 1.08).clamp(0.30, 1.22)
        } else if m.levels[MusicFrame::KICK] < 0.0016 {
            0.34
        } else {
            // An irregular low pulse may include a slow, swung gap. Keep
            // its downbeat free even before the grid has an interval.
            1.48
        };
        if self.recent(raw, kick, lead).is_some() {
            return kick;
        }
        let vocal = self.lane(raw, Vocal);
        let bass = self.lane(raw, Bass);
        let inst = self.lane(raw, Inst);
        let drum = self.lane(raw, Drum);
        match (self.onset(raw, vocal), self.onset(raw, bass)) {
            (Some(v), Some(b))
                if b.power > v.power * 1.10
                    || ((v.age - b.age).abs() < 0.048 && bass.level > vocal.level * 0.57) =>
            {
                bass
            }
            (Some(_), _) => vocal,
            (_, Some(_)) => bass,
            _ if self.onset(raw, inst).is_some() => inst,
            // Only a distinct snare body can lead a percussion break.
            // The explicit Drum lane, unlike Auto, also follows hats.
            _ if m.events[MusicFrame::SNARE] != 0
                && m.events[MusicFrame::SNARE] == m.events[MusicFrame::DRUM]
                && (m.events[MusicFrame::HATS].abs_diff(m.events[MusicFrame::SNARE])
                    > u64::from(m.sample_rate) / 24
                    || m.attacks[MusicFrame::SNARE] > 0.55 * m.attacks[MusicFrame::HATS])
                && self.onset(raw, drum).is_some() =>
            {
                drum
            }
            _ => [vocal, bass, inst]
                .into_iter()
                .filter(|lane| lane.drive > lane.threshold)
                .max_by(|a, b| a.level.total_cmp(&b.level))
                .unwrap_or(kick),
        }
    }

    pub(crate) fn hit(self, raw: &AudioFeatures) -> Option<MusicalHit> {
        self.meter_hit(raw, self.measure(raw))
    }

    fn meter_hit(self, raw: &AudioFeatures, meter: BeatMeter) -> Option<MusicalHit> {
        let note = self.onset(raw, meter)?;
        // A simultaneous vocal consonant reaches its filter a hop earlier
        // than a kick. Only the fallback lanes wait for the low crossover.
        if self.band == BeatBand::Auto && note.band != BeatBand::Kick && note.age < 0.022 {
            return None;
        }
        Some(note)
    }

    /// Build the *routed* copy. Its instrument accents are now direct
    /// 0..1 visual gates. Never apply these settings to the raw meter/tempo.
    pub(crate) fn route(self, raw: &AudioFeatures) -> AudioFeatures {
        let meter = self.measure(raw);
        let mut out = *raw;
        let pulse = |note: MusicalHit| {
            let p = ((note.age - 0.039) / 0.141).clamp(0., 1.);
            unit(note.power * (1. - p * p * (3. - 2. * p)))
        };
        out.music.routed = true;
        out.selected_band = match meter.band {
            BeatBand::Vocal | BeatBand::Snare | BeatBand::Mid | BeatBand::Inst => AudioBand::Mid,
            BeatBand::Hats | BeatBand::High => AudioBand::High,
            BeatBand::Custom => AudioBand::Custom,
            _ => AudioBand::Low,
        };
        out.selected_level = if meter.drive > meter.threshold {
            meter.drive
        } else {
            0.
        };
        out.beat_pulse = self.meter_hit(raw, meter).map_or(0., pulse);
        out.beat = out.beat_pulse > 0.;
        // Original broad sends retain their response and do not track the
        // automatic lane's gain. That would make one band pump another.
        let gain = self.sensitivity.min(200) as f32 / 100.;
        out.low = unit(raw.low * gain);
        out.mid = unit(raw.mid * gain);
        out.high = unit(raw.high * gain);
        for band in [
            BeatBand::Kick,
            BeatBand::Bass,
            BeatBand::Vocal,
            BeatBand::Snare,
            BeatBand::Hats,
            BeatBand::Drum,
            BeatBand::Inst,
            BeatBand::Custom,
        ] {
            let lane = self.lane(raw, band);
            let mut value = self.onset(raw, lane).map_or(0., pulse);
            // Let melodic sends carry a held note, without re-striking pads.
            if matches!(band, BeatBand::Vocal | BeatBand::Bass | BeatBand::Inst)
                && lane.drive > lane.threshold
            {
                value = value.max((lane.drive - lane.threshold) * 0.45);
            }
            out.music.accents[index(band)] = value;
        }
        out
    }
}

#[cfg(test)]
mod tests;
