//! Time ranges named in requests ("이번 주", "지난주", "최근 3일").

use chrono::{DateTime, Datelike, Duration, Local, NaiveTime, TimeZone};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum Period {
    Today,
    Yesterday,
    #[default]
    ThisWeek,
    LastWeek,
    ThisMonth,
    LastDays(u32),
}

impl Period {
    pub fn label(self) -> String {
        match self {
            Self::Today => "오늘".into(),
            Self::Yesterday => "어제".into(),
            Self::ThisWeek => "이번 주".into(),
            Self::LastWeek => "지난주".into(),
            Self::ThisMonth => "이번 달".into(),
            Self::LastDays(n) => format!("최근 {n}일"),
        }
    }

    /// Start (inclusive) and optional end (exclusive) in local time. Weeks
    /// start on Monday.
    pub fn range(self, now: DateTime<Local>) -> (DateTime<Local>, Option<DateTime<Local>>) {
        let midnight = |d: chrono::NaiveDate| {
            Local
                .from_local_datetime(&d.and_time(NaiveTime::MIN))
                .earliest()
                .unwrap_or(now)
        };
        let today = now.date_naive();
        match self {
            Self::Today => (midnight(today), None),
            Self::Yesterday => (midnight(today - Duration::days(1)), Some(midnight(today))),
            Self::ThisWeek => {
                let monday = today - Duration::days(today.weekday().num_days_from_monday() as i64);
                (midnight(monday), None)
            }
            Self::LastWeek => {
                let monday = today - Duration::days(today.weekday().num_days_from_monday() as i64);
                (midnight(monday - Duration::days(7)), Some(midnight(monday)))
            }
            Self::ThisMonth => (midnight(today.with_day(1).unwrap_or(today)), None),
            Self::LastDays(n) => (now - Duration::days(n.max(1) as i64), None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_week_starts_monday() {
        // 2026-12-12 is a Saturday.
        let now = Local.with_ymd_and_hms(2026, 12, 12, 15, 0, 0).unwrap();
        let (start, end) = Period::ThisWeek.range(now);
        assert_eq!(start, Local.with_ymd_and_hms(2026, 12, 7, 0, 0, 0).unwrap());
        assert!(end.is_none());
        let (start, end) = Period::LastWeek.range(now);
        assert_eq!(
            start,
            Local.with_ymd_and_hms(2026, 11, 30, 0, 0, 0).unwrap()
        );
        assert_eq!(
            end,
            Some(Local.with_ymd_and_hms(2026, 12, 7, 0, 0, 0).unwrap())
        );
    }

    #[test]
    fn monday_is_its_own_week_start() {
        let now = Local.with_ymd_and_hms(2026, 12, 7, 9, 0, 0).unwrap();
        let (start, _) = Period::ThisWeek.range(now);
        assert_eq!(start, Local.with_ymd_and_hms(2026, 12, 7, 0, 0, 0).unwrap());
    }
}
