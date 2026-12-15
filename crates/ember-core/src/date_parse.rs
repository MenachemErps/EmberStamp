//! Turn stamp text into a date.
//!
//! Camera date backs print two-digit years with an apostrophe (`'98 7 15`, `7 15 '98`,
//! `15 7 '98`). The apostrophe says which group is the year; validity (no month 15) usually
//! settles month vs day, and the configured order breaks real ties. When the reader merged or
//! added a group, the text is also tried with one stray group dropped and with the digits re-split
//! - those interpretations rank lower.

use crate::model::{DateOrder, EngineOptions};
use chrono::NaiveDate;

#[derive(Debug, Clone, PartialEq)]
pub struct DateCandidate {
    pub date: NaiveDate,
    /// e.g. "YMD"
    pub order: &'static str,
    /// Lower is more plausible.
    pub penalty: u8,
}

/// Two- or four-digit year to a full year inside `[min, max]`.
pub fn full_year(y: &str, min: i32, max: i32) -> Option<i32> {
    let v: i32 = y.parse().ok()?;
    let candidates: Vec<i32> = match y.len() {
        2 => vec![1900 + v, 2000 + v],
        4 => vec![v],
        _ => vec![],
    };
    candidates.into_iter().find(|c| *c >= min && *c <= max)
}

fn order_penalty(order: &str, year_pos: Option<usize>, pref: DateOrder) -> u8 {
    let wanted = match pref {
        DateOrder::Mdy => Some("MDY"),
        DateOrder::Dmy => Some("DMY"),
        DateOrder::Ymd => Some("YMD"),
        DateOrder::Auto => None,
    };
    if let Some(w) = wanted {
        return if order == w { 0 } else { 2 };
    }
    match (year_pos, order) {
        (Some(0), "YMD") => 0,
        (Some(0), _) => 2,
        (Some(_), "MDY") => 0,
        (Some(_), _) => 1,
        (None, "YMD") => 0,
        (None, "MDY") => 1,
        (None, _) => 2,
    }
}

static YEAR_FIRST: [&str; 2] = ["YMD", "YDM"];
static YEAR_LAST: [&str; 2] = ["MDY", "DMY"];
static NO_MARK: [&str; 3] = ["YMD", "MDY", "DMY"];

fn try_groups(groups: &[String], base: u8, opts: &EngineOptions, out: &mut Vec<DateCandidate>) {
    if groups.len() != 3 {
        return;
    }
    let year_pos = groups.iter().position(|g| g.starts_with('\''));
    let nums: Vec<String> = groups.iter().map(|g| g.trim_start_matches('\'').to_string()).collect();
    if nums.iter().any(|n| n.is_empty() || n.contains('\'')) {
        return;
    }
    let orders: &[&'static str] = match year_pos {
        Some(0) => &YEAR_FIRST[..],
        Some(2) => &YEAR_LAST[..],
        Some(_) => return,
        None => &NO_MARK[..],
    };
    for &order in orders {
        let mut y = "";
        let mut m = "";
        let mut d = "";
        for (i, c) in order.chars().enumerate() {
            match c {
                'Y' => y = nums[i].as_str(),
                'M' => m = nums[i].as_str(),
                _ => d = nums[i].as_str(),
            }
        }
        if m.len() > 2 || d.len() > 2 {
            continue;
        }
        let Some(year) = full_year(y, opts.min_year, opts.max_year) else { continue };
        let (Ok(mo), Ok(da)) = (m.parse::<u32>(), d.parse::<u32>()) else { continue };
        if let Some(date) = NaiveDate::from_ymd_opt(year, mo, da) {
            out.push(DateCandidate { date, order, penalty: base + order_penalty(order, year_pos, opts.date_order) });
        }
    }
}

/// All plausible dates for a stamp text, most plausible first, without duplicates.
pub fn parse(text: &str, opts: &EngineOptions) -> Vec<DateCandidate> {
    let cleaned: String = text
        .chars()
        .map(|c| match c {
            'O' | 'o' | 'D' => '0',
            'I' | 'l' | '|' => '1',
            'S' | 's' => '5',
            'B' => '8',
            '`' | '\u{2019}' | '\u{2018}' | '"' => '\'',
            other => other,
        })
        .filter(|c| c.is_ascii_digit() || *c == '\'' || c.is_whitespace() || matches!(*c, '.' | '-' | '/'))
        .map(|c| if matches!(c, '.' | '-' | '/') { ' ' } else { c })
        .collect();
    let groups: Vec<String> = cleaned.split_whitespace().map(|s| s.to_string()).collect();
    let mut out = Vec::new();
    try_groups(&groups, 0, opts, &mut out);
    if groups.len() == 4 {
        try_groups(&groups[1..], 2, opts, &mut out);
        try_groups(&groups[..3], 2, opts, &mut out);
    }
    if groups.len() < 3 && !groups.is_empty() {
        let joined: String = groups.concat();
        let apos_first = joined.starts_with('\'');
        let apos_any = joined.contains('\'');
        let digits: String = joined.chars().filter(|c| c.is_ascii_digit()).collect();
        let n = digits.len();
        if (4..=8).contains(&n) {
            for i in 1..n {
                for j in (i + 1)..n {
                    let mut gs = vec![digits[..i].to_string(), digits[i..j].to_string(), digits[j..].to_string()];
                    if apos_first {
                        gs[0].insert(0, '\'');
                    } else if apos_any {
                        gs[2].insert(0, '\'');
                    }
                    try_groups(&gs, 3, opts, &mut out);
                }
            }
        }
    }
    out.sort_by_key(|c| c.penalty);
    let mut seen = Vec::new();
    out.retain(|c| {
        if seen.contains(&c.date) {
            false
        } else {
            seen.push(c.date);
            true
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn first(t: &str) -> Option<String> {
        parse(t, &EngineOptions::default()).first().map(|c| c.date.to_string())
    }

    #[test]
    fn common_camera_formats() {
        assert_eq!(first("'98 7 15").as_deref(), Some("1998-07-15"));
        assert_eq!(first("12 25 '03").as_deref(), Some("2003-12-25"));
        assert_eq!(first("25 12 '03").as_deref(), Some("2003-12-25"));
        assert_eq!(first("6 4 '99").as_deref(), Some("1999-06-04")); // US order on a tie
        assert_eq!(first("'O1 11 3O").as_deref(), Some("2001-11-30"));
    }

    #[test]
    fn stray_group_and_merged_digits() {
        assert_eq!(first("'01 11 30 4").as_deref(), Some("2001-11-30"));
        assert_eq!(first("'9871 5").as_deref(), Some("1998-07-15"));
    }

    #[test]
    fn rejects_nonsense() {
        assert!(first("'98 15 40").is_none());
        assert!(first("1 1").is_none());
    }

    #[test]
    fn day_first_preference() {
        let opts = EngineOptions { date_order: DateOrder::Dmy, ..Default::default() };
        let r = parse("6 4 '99", &opts);
        assert_eq!(r[0].date.to_string(), "1999-04-06");
        assert_eq!(r.len(), 2);
    }
}
