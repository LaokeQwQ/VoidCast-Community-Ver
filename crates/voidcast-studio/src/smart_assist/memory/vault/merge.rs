//! Pure, repeatable exchange. Unmatched assets stay where they came from.
//! Preference timestamps are per material, not the time a file was synced.
use super::{Issue, LocalAffinityHistory as History};
use crate::smart_assist::{
    memory::key, Feedback, UsageEvent, MAX_EDITS, MAX_FEEDBACK, MAX_HISTORY_EVENTS,
};
use std::collections::BTreeMap;

pub(super) fn project(h: &History, convert: impl Fn(u64) -> Option<u64>) -> History {
    let map = |s: &str| Some(key(convert(u64::from_str_radix(s, 16).ok()?)?));
    let mut result = History::default(); // opt-in never travels to another computer
    for e in &h.events {
        if let Some(id) = map(&e.asset_id) {
            result.events.push(UsageEvent {
                asset_id: id,
                alongside: e.alongside.iter().filter_map(|v| map(v)).collect(),
                after: e.after.as_deref().and_then(map),
                scene_id: None,
                ..e.clone()
            });
        }
    }
    result.feedback = h
        .feedback
        .iter()
        .filter_map(|(k, v)| Some((map(k)?, *v)))
        .collect();
    result.edits = h
        .edits
        .iter()
        .filter_map(|(k, t)| Some((map(k)?, *t)))
        .collect();
    result
}

fn choices(h: &History) -> BTreeMap<&str, (u64, Option<Feedback>)> {
    let mut table = BTreeMap::new();
    for (id, value) in h.feedback_entries() {
        table.insert(id, (0, Some(value)));
    }
    for (id, when) in &h.edits {
        table.entry(id.as_str()).or_insert((0, None)).0 = *when;
    }
    table
}

pub(super) fn combine(local: &History, remote: &History) -> Result<History, Issue> {
    let mut seen = BTreeMap::new();
    for event in local.events.iter().chain(&remote.events) {
        let id = (event.at_ms, event.layer, &event.asset_id);
        let e = seen.entry(id).or_insert_with(|| event.clone());
        // Later devices may have more complete dwell or cross-layer data.
        e.dwell = e.dwell.max(event.dwell);
        if e.bpm == 0 {
            e.bpm = event.bpm;
        }
        if e.after.is_none() {
            e.after.clone_from(&event.after);
        }
        for other in &event.alongside {
            if e.alongside.len() < 3 && !e.alongside.contains(other) {
                e.alongside.push(other.clone());
            }
        }
    }
    let skip = seen.len().saturating_sub(MAX_HISTORY_EVENTS);
    let mut result = History {
        enabled: local.enabled,
        events: seen.into_values().skip(skip).collect(),
        ..Default::default()
    };
    // Different devices can edit at the same millisecond. Prefer an undo,
    // then a request to show less, regardless of who opens the file last.
    let priority = |(stamp, value): (u64, Option<Feedback>)| {
        (
            stamp,
            match value {
                None => 2,
                Some(Feedback::Less) => 1,
                Some(Feedback::Favourite) => 0,
            },
        )
    };
    let mut prefs = choices(local);
    for (id, change) in choices(remote) {
        if prefs
            .get(id)
            .is_none_or(|existing| priority(change) > priority(*existing))
        {
            prefs.insert(id, change);
        }
    }
    let mut undos = vec![];
    for (id, (at, value)) in prefs {
        if let Some(v) = value {
            if result.feedback.len() >= MAX_FEEDBACK {
                // Never silently drop a deliberate mark to make room.
                return Err(Issue::Full);
            }
            result.feedback.push((id.to_owned(), v));
            if at > 0 {
                result.edits.push((id.to_owned(), at));
            }
        } else {
            undos.push((id.to_owned(), at));
        }
    }
    undos.sort_by_key(|(_, at)| std::cmp::Reverse(*at));
    result
        .edits
        .extend(undos.into_iter().take(MAX_EDITS - result.edits.len()));
    result
        .edits
        .sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
    Ok(result)
}
