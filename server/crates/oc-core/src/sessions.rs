//! Trading sessions as data (docs/ROADMAP.md → 38.1).
//!
//! A session is a wall-clock range in one IANA timezone. The functions answer
//! in UTC seconds, so the statistics endpoint can bucket by session hour
//! without knowing anything about daylight saving: the zone database does.
//!
//! `hour_of` counts *elapsed* hours from the session start, not wall-clock
//! hours. On a spring-forward day the London session is 8 real hours long
//! inside a 08:00–17:00 label; elapsed is the only index that stays stable when
//! a bucket is one hour wide.

use std::str::FromStr;

use chrono::{
    DateTime, Datelike, Duration, LocalResult, NaiveDate, NaiveTime, TimeZone, Timelike, Utc,
};
use chrono_tz::Tz;
use serde::Deserialize;

/// The three defaults, also the editable shape of `OCD_SESSIONS`.
pub const DEFAULT_SESSIONS: &str = r#"[
  {"id":"asia","label":"Asia","start":"09:00","end":"18:00","tz":"Asia/Tokyo"},
  {"id":"london","label":"London","start":"08:00","end":"17:00","tz":"Europe/London"},
  {"id":"newyork","label":"New York","start":"08:00","end":"17:00","tz":"America/New_York"}
]"#;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub id: String,
    pub label: String,
    /// Minutes after local midnight.
    start: u16,
    end: u16,
    pub tz: Tz,
}

#[derive(Deserialize)]
struct SessionEntry {
    id: String,
    #[serde(default)]
    label: Option<String>,
    start: String,
    end: String,
    tz: String,
}

/// `"HH:MM"` → minutes after midnight.
fn minute_of_day(value: &str) -> Result<u16, String> {
    let (hours, minutes) = value
        .split_once(':')
        .ok_or_else(|| format!("expected HH:MM, got {value:?}"))?;
    let hours: u16 = hours
        .parse()
        .map_err(|_| format!("bad hour in {value:?}"))?;
    let minutes: u16 = minutes
        .parse()
        .map_err(|_| format!("bad minute in {value:?}"))?;
    if hours > 23 || minutes > 59 {
        return Err(format!("out of range: {value:?}"));
    }
    Ok(hours * 60 + minutes)
}

impl Session {
    pub fn new(id: &str, label: &str, start: &str, end: &str, tz: &str) -> Result<Self, String> {
        if id.trim().is_empty() {
            return Err("a session needs an id".to_owned());
        }
        Ok(Session {
            id: id.to_owned(),
            label: label.to_owned(),
            start: minute_of_day(start)?,
            end: minute_of_day(end)?,
            tz: Tz::from_str(tz).map_err(|_| format!("unknown timezone {tz:?}"))?,
        })
    }

    /// UTC start and end (exclusive) of this session on that local date.
    /// Opening and closing time as minutes after local midnight, for the
    /// `sessions_list` MCP tool.
    pub fn minutes(&self) -> (u16, u16) {
        (self.start, self.end)
    }

    pub fn window(&self, date: NaiveDate) -> (i64, i64) {
        let start = self.instant(date, self.start);
        // An evening session runs into the next local day.
        let end_date = if self.end <= self.start {
            date.succ_opt().unwrap_or(date)
        } else {
            date
        };
        (start, self.instant(end_date, self.end))
    }

    fn instant(&self, date: NaiveDate, minute: u16) -> i64 {
        let time = NaiveTime::from_hms_opt(u32::from(minute) / 60, u32::from(minute) % 60, 0)
            .expect("minutes were validated");
        let naive = date.and_time(time);
        match self.tz.from_local_datetime(&naive) {
            LocalResult::Single(dt) => dt.timestamp(),
            // A repeated wall time (fall back): the first occurrence.
            LocalResult::Ambiguous(earlier, _) => earlier.timestamp(),
            // A skipped wall time (spring forward): the gap ends an hour later.
            LocalResult::None => {
                let later = naive + Duration::hours(1);
                self.tz
                    .from_local_datetime(&later)
                    .earliest()
                    .map(|dt| dt.timestamp())
                    .unwrap_or_else(|| later.and_utc().timestamp())
            }
        }
    }

    /// 0-based elapsed hour inside the session, `None` outside it.
    pub fn hour_of(&self, ts: i64) -> Option<u32> {
        self.minute_of(ts).map(|minute| minute / 60)
    }

    /// 0-based elapsed minute inside the session, `None` outside it. 56.2
    /// classifies a session's first minutes as `session_open`.
    pub fn minute_of(&self, ts: i64) -> Option<u32> {
        let local = DateTime::<Utc>::from_timestamp(ts, 0)?
            .with_timezone(&self.tz)
            .date_naive();
        // The session may have started on the previous local date.
        for date in std::iter::once(local).chain(local.pred_opt()) {
            let (start, end) = self.window(date);
            if ts >= start && ts < end {
                return Some(((ts - start) / 60) as u32);
            }
        }
        None
    }

    pub fn contains(&self, ts: i64) -> bool {
        self.hour_of(ts).is_some()
    }
}

/// Day of the week (0 = Monday) at `ts` in a named timezone. An unknown name
/// falls back to UTC rather than failing the journal write. 42.4.
pub fn weekday_in(timezone: &str, ts: i64) -> Option<i64> {
    let at = local(timezone, ts)?;
    Some(at.weekday().num_days_from_monday() as i64)
}

/// The local hour (0..23) at `ts`, for the journal's hour grouping. 42.5.
pub fn hour_of_day_in(timezone: &str, ts: i64) -> Option<i64> {
    let at = local(timezone, ts)?;
    Some(at.hour() as i64)
}

/// The local month `YYYY-MM` at `ts`, for the journal's month grouping. 42.5.
pub fn month_in(timezone: &str, ts: i64) -> Option<String> {
    let at = local(timezone, ts)?;
    Some(at.format("%Y-%m").to_string())
}

fn local(timezone: &str, ts: i64) -> Option<chrono::DateTime<chrono_tz::Tz>> {
    let tz: chrono_tz::Tz = timezone.parse().unwrap_or(chrono_tz::UTC);
    Some(chrono::DateTime::<chrono::Utc>::from_timestamp(ts, 0)?.with_timezone(&tz))
}

/// The configured sessions, in display order.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Sessions {
    list: Vec<Session>,
}

impl Sessions {
    pub fn defaults() -> Self {
        Self::parse(DEFAULT_SESSIONS).expect("the built-in sessions are valid")
    }

    /// `[{"id","label","start","end","tz"}, …]`, the same JSON in every place
    /// that stores it (`OCD_SESSIONS`, the kv key `oc_sessions`).
    pub fn parse(json: &str) -> Result<Self, String> {
        let entries: Vec<SessionEntry> =
            serde_json::from_str(json).map_err(|error| format!("not a session list: {error}"))?;
        let list = entries
            .into_iter()
            .map(|entry| {
                Session::new(
                    &entry.id,
                    entry.label.as_deref().unwrap_or(&entry.id),
                    &entry.start,
                    &entry.end,
                    &entry.tz,
                )
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Sessions { list })
    }

    pub fn get(&self, id: &str) -> Option<&Session> {
        self.list.iter().find(|session| session.id == id)
    }

    pub fn list(&self) -> &[Session] {
        &self.list
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Deserialize)]
    struct Fixture {
        sessions: Vec<Entry>,
        windows: Vec<WindowCase>,
        #[serde(default)]
        contains: Vec<ContainsCase>,
        #[serde(default)]
        hours: Vec<HourCase>,
    }

    #[derive(Deserialize)]
    struct Entry {
        id: String,
        #[serde(default)]
        label: Option<String>,
        start: String,
        end: String,
        tz: String,
    }

    #[derive(Deserialize)]
    struct WindowCase {
        session: String,
        date: String,
        start: String,
        end: String,
    }

    #[derive(Deserialize)]
    struct ContainsCase {
        session: String,
        ts: String,
        inside: bool,
    }

    #[derive(Deserialize)]
    struct HourCase {
        session: String,
        ts: String,
        hour: Option<u32>,
    }

    fn fixture() -> Fixture {
        serde_json::from_str(include_str!("../../../fixtures/sessions/cases.json"))
            .expect("the shared fixture parses")
    }

    fn sessions(fixture: &Fixture) -> Vec<Session> {
        fixture
            .sessions
            .iter()
            .map(|entry| {
                Session::new(
                    &entry.id,
                    entry.label.as_deref().unwrap_or(&entry.id),
                    &entry.start,
                    &entry.end,
                    &entry.tz,
                )
                .expect("a fixture session")
            })
            .collect()
    }

    fn date(value: &str) -> NaiveDate {
        NaiveDate::parse_from_str(value, "%Y-%m-%d").expect("a fixture date")
    }

    fn instant(value: &str) -> i64 {
        value
            .parse::<DateTime<Utc>>()
            .expect("a fixture instant")
            .timestamp()
    }

    #[test]
    fn the_shared_windows_match() {
        let fixture = fixture();
        let sessions = sessions(&fixture);
        for case in &fixture.windows {
            let session = sessions
                .iter()
                .find(|session| session.id == case.session)
                .expect("a fixture session id");
            let (start, end) = session.window(date(&case.date));
            assert_eq!(
                start,
                instant(&case.start),
                "{} {} start",
                case.session,
                case.date
            );
            assert_eq!(
                end,
                instant(&case.end),
                "{} {} end",
                case.session,
                case.date
            );
        }
    }

    #[test]
    fn contains_and_hour_index_match() {
        let fixture = fixture();
        let sessions = sessions(&fixture);
        for case in &fixture.contains {
            let session = sessions.iter().find(|s| s.id == case.session).unwrap();
            assert_eq!(
                session.contains(instant(&case.ts)),
                case.inside,
                "{} {}",
                case.session,
                case.ts
            );
        }
        for case in &fixture.hours {
            let session = sessions.iter().find(|s| s.id == case.session).unwrap();
            assert_eq!(
                session.hour_of(instant(&case.ts)),
                case.hour,
                "{} {}",
                case.session,
                case.ts
            );
        }
    }

    /// The two zones change over on different dates, so for two weeks a year
    /// the London open is four hours before New York instead of five. This is
    /// the weeks-of-differing-offsets case: the usual gap is five hours.
    #[test]
    fn the_london_new_york_gap_is_four_hours_for_two_weeks_a_year() {
        let sessions = Sessions::defaults();
        let london = sessions.get("london").unwrap();
        let newyork = sessions.get("newyork").unwrap();
        let gap = |value: &str| {
            let date = date(value);
            newyork.window(date).0 - london.window(date).0
        };
        assert_eq!(gap("2026-01-05"), 5 * 3600, "winter");
        assert_eq!(
            gap("2026-03-09"),
            4 * 3600,
            "New York changed, London not yet"
        );
        assert_eq!(gap("2026-06-01"), 5 * 3600, "summer");
        assert_eq!(
            gap("2026-10-26"),
            4 * 3600,
            "London changed, New York not yet"
        );
        assert_eq!(gap("2026-11-09"), 5 * 3600, "both on standard time");
    }

    #[test]
    fn defaults_parse_and_an_unknown_zone_is_an_error() {
        let sessions = Sessions::defaults();
        assert_eq!(
            sessions
                .list()
                .iter()
                .map(|s| s.id.as_str())
                .collect::<Vec<_>>(),
            ["asia", "london", "newyork"]
        );
        assert!(Sessions::parse(
            r#"[{"id":"x","start":"08:00","end":"09:00","tz":"Mars/Olympus"}]"#
        )
        .is_err());
        assert!(Sessions::parse(r#"[{"id":"x","start":"8","end":"09:00","tz":"UTC"}]"#).is_err());
        assert!(Sessions::parse("{}").is_err());
    }

    /// A session may be edited to run past local midnight.
    #[test]
    fn an_evening_session_ends_on_the_next_local_day() {
        let session = Session::new("night", "Night", "22:00", "02:00", "UTC").unwrap();
        let (start, end) = session.window(date("2026-06-01"));
        assert_eq!(end - start, 4 * 3600);
        assert!(session.contains(start + 3 * 3600));
        assert_eq!(session.hour_of(start + 3 * 3600), Some(3));
        assert!(!session.contains(start + 4 * 3600));
    }
}
