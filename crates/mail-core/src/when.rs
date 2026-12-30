//! Time filters and short dates.

use chrono::{DateTime, Datelike, Days, Local, Months, NaiveDate, TimeZone};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TimeFilter {
    #[default]
    Any,
    ThisWeek,
    LastWeek,
    LastMonth,
    LastYear,
}

impl TimeFilter {
    pub const ALL: [TimeFilter; 5] = [
        Self::Any,
        Self::ThisWeek,
        Self::LastWeek,
        Self::LastMonth,
        Self::LastYear,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Any => "any",
            Self::ThisWeek => "this-week",
            Self::LastWeek => "last-week",
            Self::LastMonth => "last-month",
            Self::LastYear => "last-year",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Any => "Any time",
            Self::ThisWeek => "This week",
            Self::LastWeek => "Last week",
            Self::LastMonth => "Last month",
            Self::LastYear => "Last year",
        }
    }

    pub fn from_name(name: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|t| t.name() == name)
            .unwrap_or_default()
    }

    /// Start and end in milliseconds. Weeks start on Monday; month and year mean the previous calendar one.
    pub fn range(self, now: DateTime<Local>) -> Option<(i64, i64)> {
        let today = now.date_naive();
        let monday = today - Days::new(today.weekday().num_days_from_monday().into());
        let (from, to) = match self {
            Self::Any => return None,
            Self::ThisWeek => (monday, monday + Days::new(7)),
            Self::LastWeek => (monday - Days::new(7), monday),
            Self::LastMonth => {
                let first = today.with_day(1)?;
                (first - Months::new(1), first)
            }
            Self::LastYear => (
                NaiveDate::from_ymd_opt(today.year() - 1, 1, 1)?,
                NaiveDate::from_ymd_opt(today.year(), 1, 1)?,
            ),
        };
        Some((midnight(from), midnight(to)))
    }
}

fn midnight(day: NaiveDate) -> i64 {
    let mut time = day.and_time(chrono::NaiveTime::MIN);
    // Some places skip midnight when the clocks change.
    loop {
        if let Some(t) = Local.from_local_datetime(&time).earliest() {
            return t.timestamp_millis();
        }
        time += chrono::Duration::minutes(30);
    }
}

fn local(ms: i64) -> DateTime<Local> {
    Local
        .timestamp_millis_opt(ms)
        .single()
        .unwrap_or_else(|| Local.timestamp_nanos(0))
}

/// "10:04", "Yesterday", "Dec 22" or "Dec 2024".
pub fn short(ms: i64) -> String {
    let then = local(ms);
    let now = Local::now();
    let days = (now.date_naive() - then.date_naive()).num_days();
    let format = match days {
        0 => "%H:%M",
        1 => return "Yesterday".into(),
        _ if then.year() == now.year() || (0..180).contains(&days) => "%b %-d",
        _ => "%b %Y",
    };
    then.format(format).to_string()
}

pub fn long(ms: i64) -> String {
    local(ms).format("%a %-d %b %Y, %H:%M").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges() {
        let now = Local.with_ymd_and_hms(2026, 1, 1, 12, 0, 0).unwrap(); // a Thursday
        let day = |ms| local(ms).format("%Y-%m-%d").to_string();
        let r = |t: TimeFilter| t.range(now).map(|(a, b)| (day(a), day(b))).unwrap();
        assert_eq!(
            r(TimeFilter::ThisWeek),
            ("2025-12-29".into(), "2026-01-05".into())
        );
        assert_eq!(
            r(TimeFilter::LastWeek),
            ("2025-12-22".into(), "2025-12-29".into())
        );
        assert_eq!(
            r(TimeFilter::LastMonth),
            ("2025-12-01".into(), "2026-01-01".into())
        );
        assert_eq!(
            r(TimeFilter::LastYear),
            ("2025-01-01".into(), "2026-01-01".into())
        );
    }
}
