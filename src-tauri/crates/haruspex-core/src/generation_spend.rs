//! What pictures and clips made on a paid service (OpenRouter) have cost,
//! summed since the user last reset the count in Settings → Image generation
//! or Settings → Video generation. Local and self-hosted backends cost
//! nothing and never land here.
//!
//! Each sum is the price the service reported with the result (`usage.cost`).
//! A result it reported no price for is counted in `unpriced`, so the total
//! says when it is short. A count for the user to watch, not a bill.
//!
//! The window kept it in its localStorage, so a picture or clip made with no
//! window, or from a browser, was never counted. It lives here now, in the
//! `generation_spend` row of `app_settings`, and every caller adds to the
//! one count. The window hands over the count it kept once
//! ([`adopt`]).

use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::db::InstanceDb;
use crate::settings::{load_typed, save_typed, SettingsSection};
use crate::sync_util::LockExt;

/// One change at a time: each reads the count, then saves it.
static COUNT: Mutex<()> = Mutex::new(());

/// The count (`GenerationSpend`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct GenerationSpend {
    /// US dollars.
    pub usd: f64,
    pub pictures: u32,
    pub clips: u32,
    /// Pictures and clips made with no price reported.
    pub unpriced: u32,
    /// When the count began (ISO 8601).
    pub since: String,
}

/// What was made: a picture or a clip.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "lowercase")]
pub enum SpendKind {
    Picture,
    Clip,
}

/// Arguments for `generation_spend_record`.
#[derive(Clone, Debug, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct GenerationSpendRecordArgs {
    pub what: SpendKind,
    pub made: u32,
    /// What they cost together; `None` when no price came with them.
    pub usd: Option<f64>,
}

/// Arguments for `generation_spend_adopt`.
#[derive(Clone, Debug, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct GenerationSpendAdoptArgs {
    pub spend: GenerationSpend,
}

/// Now, as JavaScript's `toISOString` writes it.
fn now_iso() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn fresh() -> GenerationSpend {
    GenerationSpend {
        usd: 0.0,
        pictures: 0,
        clips: 0,
        unpriced: 0,
        since: now_iso(),
    }
}

/// A sum that can be added: a finite amount, not below 0.
fn amount(v: f64) -> f64 {
    if v.is_finite() && v >= 0.0 {
        v
    } else {
        0.0
    }
}

/// Read the count, change it, and save it. A count that was never saved
/// begins now, and is saved, so its start stays put.
fn change(db: &InstanceDb, f: impl FnOnce(&mut GenerationSpend)) -> GenerationSpend {
    let _one = COUNT.lock_or_recover();
    let kept = load_typed::<GenerationSpend>(db, SettingsSection::GenerationSpend);
    let unsaved = kept.is_none();
    let mut spend = kept.unwrap_or_else(fresh);
    let before = spend.clone();
    f(&mut spend);
    if unsaved || spend != before {
        if let Err(e) = save_typed(db, SettingsSection::GenerationSpend, &spend) {
            log::warn!("could not save what generation has cost: {e}");
        }
    }
    spend
}

/// The count as it stands.
pub fn spend(db: &InstanceDb) -> GenerationSpend {
    change(db, |_| {})
}

/// `made` pictures or clips that cost `usd` together, or that came with no
/// price (`None`).
pub fn record(db: &InstanceDb, what: SpendKind, made: u32, usd: Option<f64>) -> GenerationSpend {
    change(db, |s| {
        if made == 0 {
            return;
        }
        let priced = usd.filter(|u| u.is_finite() && *u >= 0.0);
        s.usd += priced.unwrap_or(0.0);
        match what {
            SpendKind::Picture => s.pictures += made,
            SpendKind::Clip => s.clips += made,
        }
        if priced.is_none() {
            s.unpriced += made;
        }
    })
}

/// Start the count again from now.
pub fn reset(db: &InstanceDb) -> GenerationSpend {
    change(db, |s| *s = fresh())
}

/// Add a count kept elsewhere (the window's, from before the count lived
/// here). It began at the earlier of the two starts.
pub fn adopt(db: &InstanceDb, earlier: &GenerationSpend) -> GenerationSpend {
    change(db, |s| {
        s.usd += amount(earlier.usd);
        s.pictures += earlier.pictures;
        s.clips += earlier.clips;
        s.unpriced += earlier.unpriced;
        let start = |at: &str| chrono::DateTime::parse_from_rfc3339(at).ok();
        if let (Some(theirs), Some(ours)) = (start(&earlier.since), start(&s.since)) {
            if theirs < ours {
                s.since = earlier.since.clone();
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_count_begins_once_and_adds_what_was_made() {
        let db = InstanceDb::open_in_memory();
        let first = spend(&db);
        assert_eq!((first.usd, first.pictures, first.clips), (0.0, 0, 0));
        // Its start is saved, so it doesn't move.
        assert_eq!(spend(&db).since, first.since);

        record(&db, SpendKind::Picture, 2, Some(0.08));
        record(&db, SpendKind::Clip, 1, Some(0.5));
        let s = record(&db, SpendKind::Clip, 1, None);
        assert!((s.usd - 0.58).abs() < 1e-9);
        assert_eq!((s.pictures, s.clips, s.unpriced), (2, 2, 1));
        assert_eq!(spend(&db), s);
    }

    #[test]
    fn nothing_made_or_a_bad_price_adds_nothing() {
        let db = InstanceDb::open_in_memory();
        record(&db, SpendKind::Picture, 0, Some(1.0));
        let s = record(&db, SpendKind::Picture, 1, Some(f64::NAN));
        assert_eq!((s.usd, s.pictures, s.unpriced), (0.0, 1, 1));
        let s = record(&db, SpendKind::Clip, 1, Some(-2.0));
        assert_eq!((s.usd, s.clips, s.unpriced), (0.0, 1, 2));
    }

    #[test]
    fn a_reset_starts_from_nothing() {
        let db = InstanceDb::open_in_memory();
        record(&db, SpendKind::Clip, 1, Some(0.5));
        let s = reset(&db);
        assert_eq!((s.usd, s.clips, s.unpriced), (0.0, 0, 0));
        assert_eq!(spend(&db), s);
    }

    #[test]
    fn the_windows_count_is_added_from_its_earlier_start() {
        let db = InstanceDb::open_in_memory();
        record(&db, SpendKind::Clip, 1, Some(0.5));
        let windows = GenerationSpend {
            usd: 1.25,
            pictures: 3,
            clips: 1,
            unpriced: 1,
            since: "2026-01-02T03:04:05.000Z".into(),
        };
        let s = adopt(&db, &windows);
        assert!((s.usd - 1.75).abs() < 1e-9);
        assert_eq!((s.pictures, s.clips, s.unpriced), (3, 2, 1));
        assert_eq!(s.since, "2026-01-02T03:04:05.000Z");

        // A later start keeps the count's own.
        let later = GenerationSpend {
            since: "2999-01-01T00:00:00.000Z".into(),
            usd: f64::INFINITY,
            ..windows
        };
        let after = adopt(&db, &later);
        assert_eq!(after.since, "2026-01-02T03:04:05.000Z");
        assert!((after.usd - 1.75).abs() < 1e-9);
    }
}
