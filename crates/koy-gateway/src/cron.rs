//! Cron schedules for pipelines and loops: minute hour day-of-month month day-of-week (0 = Sunday) — each `*`, a number,
//! a list (1,15), a range (1-5) or a step (*/15, 0-30/10). Times are this computer's local time. When both day-of-month
//! and day-of-week are restricted, either may match (as in cron).

use chrono::{DateTime, Datelike, Duration, Local, NaiveDate, TimeZone};
use std::collections::BTreeSet;

const RANGES: [(u32, u32); 5] = [(0, 59), (0, 23), (1, 31), (1, 12), (0, 6)];

fn field(text: &str, (lo, hi): (u32, u32)) -> Result<BTreeSet<u32>, String> {
    let mut out = BTreeSet::new();
    for part in text.split(',') {
        let part = part.trim();
        let c = crate::re!(r"^(\*|\d+(?:-\d+)?)(?:/(\d+))?$").captures(part).ok_or_else(|| format!("\"{part}\" isn't a cron field"))?;
        let step: u32 = c.get(2).map(|m| m.as_str().parse().unwrap_or(0)).unwrap_or(1);
        let (a, b) = if &c[1] == "*" {
            (lo, hi)
        } else if c[1].contains('-') {
            let mut it = c[1].split('-').map(|x| x.parse::<u32>().unwrap_or(0));
            (it.next().unwrap_or(0), it.next().unwrap_or(0))
        } else {
            let n: u32 = c[1].parse().unwrap_or(0);
            (n, if c.get(2).is_some() { hi } else { n })
        };
        if a < lo || b > hi || a > b || step < 1 {
            return Err(format!("\"{part}\" is out of range {lo}-{hi}"));
        }
        let mut v = a;
        while v <= b {
            out.insert(if v == 7 && hi == 6 { 0 } else { v });
            v += step;
        }
    }
    Ok(out)
}

#[derive(Debug)]
pub struct Cron {
    min: BTreeSet<u32>,
    hour: BTreeSet<u32>,
    dom: BTreeSet<u32>,
    mon: BTreeSet<u32>,
    dow: BTreeSet<u32>,
    dom_any: bool,
    dow_any: bool,
}

pub fn parse_cron(expr: &str) -> Result<Cron, String> {
    let f: Vec<&str> = expr.split_whitespace().collect();
    if f.len() != 5 {
        return Err("A schedule has five fields: minute hour day-of-month month day-of-week (e.g. \"0 9 1,15 * *\")".into());
    }
    let dow = crate::re!(r"\b7\b").replace_all(f[4], "0").into_owned();
    Ok(Cron {
        min: field(f[0], RANGES[0])?,
        hour: field(f[1], RANGES[1])?,
        dom: field(f[2], RANGES[2])?,
        mon: field(f[3], RANGES[3])?,
        dow: field(&dow, RANGES[4])?,
        dom_any: f[2] == "*",
        dow_any: f[4] == "*",
    })
}

fn day_matches(c: &Cron, d: NaiveDate) -> bool {
    if !c.mon.contains(&d.month()) {
        return false;
    }
    let dom = c.dom.contains(&d.day());
    let dow = c.dow.contains(&d.weekday().num_days_from_sunday());
    match (c.dom_any, c.dow_any) {
        (true, true) => true,
        (true, false) => dow,
        (false, true) => dom,
        _ => dom || dow,
    }
}

/// The first time strictly after `from` that the schedule names (searching up to ~2 years ahead).
pub fn next_run(expr: &str, from: DateTime<Local>) -> Result<Option<DateTime<Local>>, String> {
    let c = parse_cron(expr)?;
    let mut day = from.date_naive();
    for _ in 0..800 {
        if day_matches(&c, day) {
            for h in &c.hour {
                for m in &c.min {
                    let Some(naive) = day.and_hms_opt(*h, *m, 0) else { continue };
                    let Some(t) = Local.from_local_datetime(&naive).earliest() else { continue };
                    if t > from {
                        return Ok(Some(t));
                    }
                }
            }
        }
        day += Duration::days(1);
    }
    Ok(None)
}

/// The latest time at or before `now` that the schedule names, if it is after `since` (a run due or missed).
pub fn due_since(expr: &str, since: DateTime<Local>, now: DateTime<Local>) -> Result<Option<DateTime<Local>>, String> {
    let mut t = next_run(expr, since)?;
    let mut due = None;
    while let Some(x) = t {
        if x > now {
            break;
        }
        due = Some(x);
        t = next_run(expr, x)?;
    }
    Ok(due)
}

/// "on the 1st and 15th of every month at 09:00"-style words for the common schedules; the expression otherwise.
pub fn describe_cron(expr: &str) -> String {
    let f: Vec<&str> = expr.split_whitespace().collect();
    let num = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit());
    if f.len() != 5 || !num(f[0]) || !num(f[1]) {
        return expr.to_string();
    }
    let at = format!("{:0>2}:{:0>2}", f[1], f[0]);
    let ord = |n: &str| {
        let suf = if crate::re!(r"1[123]$").is_match(n) {
            "th"
        } else if n.ends_with('1') {
            "st"
        } else if n.ends_with('2') {
            "nd"
        } else if n.ends_with('3') {
            "rd"
        } else {
            "th"
        };
        format!("{n}{suf}")
    };
    let days = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
    if f[3] != "*" {
        return expr.to_string();
    }
    if f[2] == "*" && f[4] == "*" {
        return format!("every day at {at}");
    }
    if f[2] == "*" && crate::re!(r"^\d$").is_match(f[4]) {
        return format!("every {} at {at}", days.get(f[4].parse::<usize>().unwrap_or(0)).copied().unwrap_or("day"));
    }
    if f[4] == "*" && crate::re!(r"^\d+(,\d+)*$").is_match(f[2]) {
        let d: Vec<String> = f[2].split(',').map(ord).collect();
        let list = if d.len() > 1 { format!("{} and {}", d[..d.len() - 1].join(", "), d[d.len() - 1]) } else { d[0].clone() };
        return format!("on the {list} of every month at {at}");
    }
    expr.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn schedules() {
        let from = Local.with_ymd_and_hms(2026, 1, 1, 8, 30, 0).unwrap();
        assert_eq!(next_run("0 9 * * *", from).unwrap().unwrap(), Local.with_ymd_and_hms(2026, 1, 1, 9, 0, 0).unwrap());
        assert_eq!(describe_cron("0 9 1,15 * *"), "on the 1st and 15th of every month at 09:00");
        assert_eq!(describe_cron("30 7 * * 1"), "every Monday at 07:30");
        assert!(parse_cron("0 9 * *").is_err());
        let due = due_since("*/15 * * * *", from, Local.with_ymd_and_hms(2026, 1, 1, 9, 5, 0).unwrap()).unwrap().unwrap();
        assert_eq!(due, Local.with_ymd_and_hms(2026, 1, 1, 9, 0, 0).unwrap());
    }
    fn at(s: &str) -> DateTime<Local> {
        Local.from_local_datetime(&chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S").unwrap()).unwrap()
    }
    #[test]
    fn twice_a_month() {
        assert_eq!(next_run("0 9 1,15 * *", at("2026-10-09T12:00:00")).unwrap(), Some(at("2026-10-15T09:00:00")));
        assert_eq!(next_run("0 9 1,15 * *", at("2026-10-15T09:00:00")).unwrap(), Some(at("2026-11-01T09:00:00")));
    }
    #[test]
    fn weekdays_steps_ranges_dom_or_dow() {
        assert_eq!(next_run("*/15 8-9 * * 1-5", at("2026-10-10T10:00:00")).unwrap(), Some(at("2026-10-12T08:00:00")));
        assert_eq!(next_run("0 0 13 * 5", at("2026-10-10T00:00:00")).unwrap(), Some(at("2026-10-13T00:00:00")));
        assert!(parse_cron("0 9 32 * *").unwrap_err().contains("out of range"));
        assert!(parse_cron("0 9 *").unwrap_err().contains("five fields"));
    }
    #[test]
    fn a_missed_run_is_due_once() {
        assert_eq!(due_since("0 9 1,15 * *", at("2026-09-20T00:00:00"), at("2026-10-20T12:00:00")).unwrap(), Some(at("2026-10-15T09:00:00")));
        assert_eq!(due_since("0 9 1,15 * *", at("2026-10-15T09:00:00"), at("2026-10-20T12:00:00")).unwrap(), None);
    }
}