//! The GitHub Agent's weekly report: charts and one diagram about the project's GitHub repository, with links to the
//! details on GitHub. Uses only what GitHub Free offers (issues, pull requests, Dependabot, code and secret scanning
//! where the plan has them, commits, and — for an organization owner — members and billing).
//!
//! The report covers the last full week (Monday 00:00 to Monday 00:00, local time) and the eight weeks before it for
//! the trends. It is built as email-safe HTML (tables and sized blocks: no scripts, SVG, images or web fonts) and saved
//! in KOY's data folder, outside the repository. It is sent only to the addresses the user set for this project, through
//! their own mail app (Connections → Mail): never to an address that comes from the repository.

use crate::context::Ctx;
use crate::errors::{conflict, validation, ApiResult, HttpError};
use crate::events::EventMeta;
use crate::github::esc;
use crate::project::Rt;
use crate::util::{js_str, parse_ms, take};
use chrono::{Datelike, Duration as CDuration, Local, NaiveDate, TimeZone};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::PathBuf;

const DAY: i64 = 86_400_000;
const WEEK: i64 = 7 * DAY;
const WEEKS: usize = 8;
const STALE_DAYS: i64 = 14;
/// Monday 08:00, local time.
pub const DEFAULT_SCHEDULE: &str = "0 8 * * 1";

/// Where and when this project's report goes. Kept in the project's state on this device, never in the repository.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ReportConfig {
    /// Comma-separated addresses.
    pub to: String,
    /// Cron (minute hour day month weekday), local time.
    pub schedule: String,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_result: Option<String>,
}

/// A count from a GitHub feature the plan may not have.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", tag = "kind", content = "value")]
pub enum Avail {
    Count(usize),
    /// GitHub refused: not on this plan for this repository, or not turned on.
    NotOnPlan,
    /// Readable only by someone with more access (an organization owner).
    NeedsOwner,
    Failed(String),
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Severity {
    pub critical: usize,
    pub high: usize,
    pub moderate: usize,
    pub low: usize,
}
impl Severity {
    pub fn total(&self) -> usize {
        self.critical + self.high + self.moderate + self.low
    }
}

/// Where this week's new issues and alerts are now.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Flow {
    pub new_issues: usize,
    pub new_alerts: usize,
    pub fixed: usize,
    pub assigned: usize,
    pub needs_owner: usize,
    pub noise: usize,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Need {
    /// critical | stale | no-owner
    pub kind: String,
    pub text: String,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Weekly {
    pub repo: String,
    pub org: Option<String>,
    pub web: String,
    /// "Mon 30 Nov – Sun 6 Dec 2026"
    pub period: String,
    pub week_start: String,
    pub week_end: String,
    pub labels: Vec<String>,
    pub opened: Vec<usize>,
    pub closed: Vec<usize>,
    pub merged: Vec<usize>,
    pub open_issues: usize,
    pub open_prs: usize,
    pub stale_prs: usize,
    pub draft_prs: usize,
    /// 0–3 days, 4–7, 8–13, 14 and over, since the last update.
    pub pr_age: [usize; 4],
    pub alerts: Option<Severity>,
    pub alerts_fixed: usize,
    pub code_scanning: Avail,
    pub secret_scanning: Avail,
    pub commits: Vec<(String, usize)>,
    pub commits_total: usize,
    pub flow: Flow,
    pub needs: Vec<Need>,
    pub actions_minutes: Avail,
    pub spend_cents: Avail,
    pub members: Avail,
    pub two_fa_off: Avail,
}

/// What GitHub returned, before any counting. Filled by `fetch`; `build` is pure so tests can feed it directly.
#[derive(Debug, Clone, Default)]
pub struct Raw {
    pub repo: String,
    pub org: Option<String>,
    pub web: String,
    pub open_issues_count: usize,
    /// Issues and pull requests updated in the last nine weeks (the issues API returns both).
    pub items: Vec<Value>,
    pub pulls: Vec<Value>,
    pub alerts: Option<Vec<Value>>,
    pub code_scanning: Option<Result<Vec<Value>, HttpError>>,
    pub secret_scanning: Option<Result<Vec<Value>, HttpError>>,
    pub commits: Vec<Value>,
    pub billing: Option<Result<Value, HttpError>>,
    pub members: Option<Result<usize, HttpError>>,
    pub two_fa_off: Option<Result<usize, HttpError>>,
}

/// The last full week: (Monday 00:00 before it, Monday 00:00 that ends it), in local time, as epoch ms.
pub fn week_bounds(now: chrono::DateTime<Local>) -> (i64, i64) {
    let today = now.date_naive();
    let monday = today - CDuration::days(today.weekday().num_days_from_monday() as i64);
    let end = Local.from_local_datetime(&monday.and_hms_opt(0, 0, 0).unwrap()).earliest().unwrap_or(now).timestamp_millis();
    (end - WEEK, end)
}

fn date_of(ms: i64) -> NaiveDate {
    Local.timestamp_millis_opt(ms).single().map(|d| d.date_naive()).unwrap_or_default()
}
fn ms(v: &Value) -> Option<i64> {
    v.as_str().and_then(parse_ms)
}
/// Which of the eight weeks (0 = oldest, 7 = the report's week) a time falls in.
fn bucket(t: i64, end: i64) -> Option<usize> {
    if t >= end || t < end - WEEKS as i64 * WEEK {
        return None;
    }
    Some(WEEKS - 1 - ((end - 1 - t) / WEEK) as usize)
}

fn avail<T>(r: &Option<Result<T, HttpError>>, f: impl Fn(&T) -> Avail) -> Avail {
    match r {
        None => Avail::NotOnPlan,
        Some(Ok(v)) => f(v),
        Some(Err(e)) if e.code == "GITHUB_FORBIDDEN" => Avail::NotOnPlan,
        Some(Err(e)) => Avail::Failed(take(&e.message, 160).to_string()),
    }
}

pub fn build(raw: &Raw, start: i64, end: i64) -> Weekly {
    let in_week = |t: Option<i64>| t.is_some_and(|t| t >= start && t < end);
    let (mut opened, mut closed, mut merged) = (vec![0; WEEKS], vec![0; WEEKS], vec![0; WEEKS]);
    let mut flow = Flow::default();
    for it in &raw.items {
        let is_pr = !it["pull_request"].is_null();
        if is_pr {
            if let Some(b) = ms(&it["pull_request"]["merged_at"]).and_then(|t| bucket(t, end)) {
                merged[b] += 1;
            }
            continue;
        }
        if let Some(b) = ms(&it["created_at"]).and_then(|t| bucket(t, end)) {
            opened[b] += 1;
        }
        if let Some(b) = ms(&it["closed_at"]).and_then(|t| bucket(t, end)) {
            closed[b] += 1;
        }
        if in_week(ms(&it["created_at"])) {
            flow.new_issues += 1;
            let assigned = it["assignees"].as_array().is_some_and(|a| !a.is_empty());
            match (it["state"].as_str(), it["state_reason"].as_str()) {
                (Some("closed"), Some("not_planned" | "duplicate")) => flow.noise += 1,
                (Some("closed"), _) => flow.fixed += 1,
                _ if assigned => flow.assigned += 1,
                _ => flow.needs_owner += 1,
            }
        }
    }

    let now = end;
    let mut pr_age = [0; 4];
    let (mut stale, mut drafts) = (vec![], 0);
    for p in &raw.pulls {
        let days = (now - ms(&p["updated_at"]).unwrap_or(now)).max(0) / DAY;
        pr_age[match days {
            0..=3 => 0,
            4..=7 => 1,
            8..=13 => 2,
            _ => 3,
        }] += 1;
        if days >= STALE_DAYS {
            stale.push((days, p));
        }
        if p["draft"].as_bool() == Some(true) {
            drafts += 1;
        }
    }
    stale.sort_by(|a, b| b.0.cmp(&a.0));

    let mut needs = vec![];
    let mut alerts_fixed = 0;
    let alerts = raw.alerts.as_ref().map(|list| {
        let mut sev = Severity::default();
        for a in list {
            let created = ms(&a["created_at"]);
            if in_week(created) {
                flow.new_alerts += 1;
                match a["state"].as_str() {
                    Some("fixed") => flow.fixed += 1,
                    Some("dismissed" | "auto_dismissed") => flow.noise += 1,
                    _ => flow.needs_owner += 1,
                }
            }
            if a["state"] == "fixed" && in_week(ms(&a["fixed_at"])) {
                alerts_fixed += 1;
            }
            if a["state"] != "open" {
                continue;
            }
            let level = a["security_advisory"]["severity"].as_str().or(a["security_vulnerability"]["severity"].as_str()).unwrap_or("low");
            match level {
                "critical" => sev.critical += 1,
                "high" => sev.high += 1,
                "medium" | "moderate" => sev.moderate += 1,
                _ => sev.low += 1,
            }
            let no_fix = a["security_vulnerability"]["first_patched_version"].is_null();
            if no_fix && matches!(level, "critical" | "high") {
                needs.push(Need {
                    kind: "critical".into(),
                    text: format!("{} {} has no fix yet", js_str(&a["dependency"]["package"]["name"]), if level == "critical" { "(critical)" } else { "(high)" }),
                    url: js_str(&a["html_url"]),
                });
            }
        }
        sev
    });
    for (days, p) in stale.iter().take(2) {
        needs.push(Need { kind: "stale".into(), text: format!("PR #{} has waited {days} days", p["number"]), url: js_str(&p["html_url"]) });
    }
    let thumbs = |i: &Value| i["reactions"]["+1"].as_i64().unwrap_or(0);
    if let Some(top) = raw
        .items
        .iter()
        .filter(|i| i["pull_request"].is_null() && i["state"] == "open" && i["assignees"].as_array().is_none_or(|a| a.is_empty()) && thumbs(i) >= 3)
        .max_by_key(|i| thumbs(i))
    {
        needs.push(Need { kind: "no-owner".into(), text: format!("Issue #{} has {} 👍 and no owner", top["number"], thumbs(top)), url: js_str(&top["html_url"]) });
    }
    needs.truncate(5);

    let mut by: std::collections::BTreeMap<String, usize> = Default::default();
    for c in &raw.commits {
        let who = c["author"]["login"].as_str().map(str::to_string).unwrap_or_else(|| js_str(&c["commit"]["author"]["name"]));
        *by.entry(if who.is_empty() { "unknown".into() } else { who }).or_default() += 1;
    }
    let mut commits: Vec<(String, usize)> = by.into_iter().collect();
    commits.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let commits_total = raw.commits.len();
    if commits.len() > 6 {
        let rest: usize = commits[5..].iter().map(|c| c.1).sum();
        commits.truncate(5);
        commits.push(("others".into(), rest));
    }

    let billing = |v: &Value| -> (Avail, Avail) {
        let items = v["usageItems"].as_array().cloned().unwrap_or_default();
        let minutes: f64 = items.iter().filter(|i| i["product"] == "actions" && js_str(&i["unitType"]).to_lowercase().contains("minute")).filter_map(|i| i["quantity"].as_f64()).sum();
        let spend: f64 = items.iter().filter_map(|i| i["netAmount"].as_f64()).sum();
        (Avail::Count(minutes.round() as usize), Avail::Count((spend * 100.0).round() as usize))
    };
    let (actions_minutes, spend_cents) = match &raw.billing {
        None => (Avail::NotOnPlan, Avail::NotOnPlan),
        Some(Ok(v)) => billing(v),
        Some(Err(e)) if e.code == "GITHUB_FORBIDDEN" => (Avail::NeedsOwner, Avail::NeedsOwner),
        Some(Err(e)) => (Avail::Failed(take(&e.message, 160).to_string()), Avail::Failed(take(&e.message, 160).to_string())),
    };
    let owner_only = |r: &Option<Result<usize, HttpError>>| match r {
        Some(Err(e)) if e.code == "GITHUB_FORBIDDEN" => Avail::NeedsOwner,
        other => avail(other, |n| Avail::Count(*n)),
    };

    let labels = (0..WEEKS)
        .map(|i| if i == WEEKS - 1 { "This wk".to_string() } else { date_of(end - (WEEKS - i) as i64 * WEEK).format("%-d %b").to_string() })
        .collect();
    let (first, last) = (date_of(start), date_of(end - DAY));
    Weekly {
        repo: raw.repo.clone(),
        org: raw.org.clone(),
        web: raw.web.trim_end_matches('/').to_string(),
        period: format!("{} – {}", first.format("%a %-d %b"), last.format("%a %-d %b %Y")),
        week_start: first.to_string(),
        week_end: last.to_string(),
        labels,
        opened,
        closed,
        merged,
        open_issues: raw.open_issues_count.saturating_sub(raw.pulls.len()),
        open_prs: raw.pulls.len(),
        stale_prs: stale.len(),
        draft_prs: drafts,
        pr_age,
        alerts,
        alerts_fixed,
        code_scanning: avail(&raw.code_scanning, |l| Avail::Count(l.len())),
        secret_scanning: avail(&raw.secret_scanning, |l| Avail::Count(l.len())),
        commits,
        commits_total,
        flow,
        needs,
        actions_minutes,
        spend_cents,
        members: owner_only(&raw.members),
        two_fa_off: owner_only(&raw.two_fa_off),
    }
}

// ───────────────────────────── Fetching ─────────────────────────────

async fn get(ctx: &Ctx, path: &str) -> ApiResult<Value> {
    crate::github::request(ctx, "GET", path, None, false).await
}
/// Every page of a list endpoint, up to `max_pages` of 100.
async fn pages(ctx: &Ctx, path: &str, max_pages: usize) -> ApiResult<Vec<Value>> {
    let sep = if path.contains('?') { '&' } else { '?' };
    let mut all = vec![];
    for page in 1..=max_pages {
        let list = get(ctx, &format!("{path}{sep}per_page=100&page={page}")).await?;
        let list = list.as_array().cloned().unwrap_or_default();
        let n = list.len();
        all.extend(list);
        if n < 100 {
            break;
        }
    }
    Ok(all)
}

pub async fn fetch(ctx: &Ctx, repo: &str, start: i64, end: i64) -> ApiResult<Raw> {
    let iso = crate::util::iso_ms;
    let info = get(ctx, &format!("/repos/{repo}")).await?;
    let org = (info["owner"]["type"] == "Organization").then(|| js_str(&info["owner"]["login"]));
    let since = iso(end - WEEKS as i64 * WEEK);
    let mut raw = Raw {
        repo: repo.into(),
        org: org.clone(),
        web: ctx.cfg.github_endpoints.web.clone(),
        open_issues_count: info["open_issues_count"].as_u64().unwrap_or(0) as usize,
        items: pages(ctx, &format!("/repos/{repo}/issues?state=all&since={since}"), 10).await?,
        pulls: pages(ctx, &format!("/repos/{repo}/pulls?state=open"), 5).await?,
        commits: pages(ctx, &format!("/repos/{repo}/commits?since={}&until={}", iso(start), iso(end)), 5).await.unwrap_or_default(),
        ..Default::default()
    };
    raw.alerts = pages(ctx, &format!("/repos/{repo}/dependabot/alerts?state=open,fixed,dismissed,auto_dismissed"), 5).await.ok();
    raw.code_scanning = Some(pages(ctx, &format!("/repos/{repo}/code-scanning/alerts?state=open"), 1).await);
    raw.secret_scanning = Some(pages(ctx, &format!("/repos/{repo}/secret-scanning/alerts?state=open&hide_secret=true"), 1).await);
    if let Some(org) = &org {
        let month = date_of(end - 1);
        raw.billing = Some(get(ctx, &format!("/organizations/{org}/settings/billing/usage?year={}&month={}", month.year(), month.month())).await);
        raw.members = Some(pages(ctx, &format!("/orgs/{org}/members"), 5).await.map(|l| l.len()));
        raw.two_fa_off = Some(pages(ctx, &format!("/orgs/{org}/members?filter=2fa_disabled"), 2).await.map(|l| l.len()));
    }
    Ok(raw)
}

// ───────────────────────────── Rendering ─────────────────────────────

const BLUE: &str = "#257de0";
const ORANGE: &str = "#f47230";
const CRIT: &str = "#dc3c3d";
const SERIOUS: &str = "#f18a59";
const WARN: &str = "#fbb315";
const GOOD: &str = "#0aac23";
const NEUTRAL: &str = "#b8afa8";

const STYLE: &str = r#"
  body{margin:0;background:#f6f2ee;color:#201c1a;font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Inter,Roboto,Helvetica,Arial,sans-serif;font-size:14px;line-height:1.45}
  a{color:#A8433D;text-decoration:none}
  .wrap{padding:24px 0}
  .card{width:680px;max-width:100%;margin:0 auto;background:#fff;border:1px solid rgba(20,15,10,.09);border-radius:8px;border-collapse:separate}
  .pad{padding:18px 28px}
  .brand{font-weight:700;color:#A8433D;letter-spacing:.04em;font-size:13px}
  h1{font-size:20px;margin:0 0 2px;font-weight:600}
  h2{font-size:15px;margin:0;font-weight:600}
  .hd{width:100%;margin:0 0 12px} .hd td{vertical-align:baseline} .hd .go{text-align:right;font-size:12px;white-space:nowrap}
  .sub{font-size:12px;color:#5c5551;margin-top:2px}
  .muted{color:#756d67} .small{font-size:12px}
  hr{border:0;border-top:1px solid rgba(20,15,10,.09);margin:0}
  .tiles{width:100%;border-collapse:separate;border-spacing:8px;margin:-8px}
  .tile{background:#f2ede8;border-radius:6px;width:33%;vertical-align:top}
  .tl{display:block;padding:10px 12px;color:#201c1a}
  .tile .k{font-size:12px;color:#5c5551} .tile .v{font-size:26px;font-weight:600;line-height:1.15} .tile .d{font-size:12px;color:#5c5551}
  .st{display:inline-block;font-size:11px;font-weight:600;padding:0 6px;border-radius:9px;white-space:nowrap}
  .crit{background:rgba(220,60,61,.12);color:#a3271f} .warn{background:rgba(251,179,21,.2);color:#7d520a}
  .ok{background:rgba(10,172,35,.12);color:#17704c} .na{background:#e7e0d9;color:#5c5551}
  .chart{width:100%} .chart .grp{border-bottom:1px solid rgba(20,15,10,.18);padding:0 4px;height:112px}
  .bar{width:14px;border-radius:3px 3px 0 0} .val{font-size:10px;color:#5c5551;text-align:center;line-height:12px}
  .xl{font-size:11px;color:#756d67;text-align:center;padding-top:4px} .xl.now{color:#201c1a;font-weight:600}
  .legend{font-size:12px;color:#5c5551;margin:0 0 6px} .lg{margin-right:14px;white-space:nowrap}
  .sw{display:inline-block;width:10px;height:10px;border-radius:2px;margin-right:5px;vertical-align:-1px}
  .hchart{width:100%} .hl{width:96px;font-size:12px;color:#5c5551;padding:3px 8px 3px 0;white-space:nowrap}
  .ht{padding:3px 0} .hbar{height:12px;border-radius:0 3px 3px 0} .hzero{height:12px;border-left:1px solid rgba(20,15,10,.18)}
  .hv{width:110px;font-size:12px;padding-left:8px;white-space:nowrap}
  .two{width:100%} .two>tbody>tr>td{width:50%;vertical-align:top} .two .l{padding-right:14px} .two .r{padding-left:14px;border-left:1px solid rgba(20,15,10,.09)}
  .flow{width:100%} .src{background:#f2ede8;border-radius:6px;padding:12px;width:150px;vertical-align:middle}
  .src .v{font-size:26px;font-weight:600;line-height:1.1} .agent{vertical-align:middle;text-align:center;width:120px}
  .agent div{border:1.5px solid #A8433D;color:#A8433D;border-radius:18px;padding:6px 8px;font-weight:600;font-size:12px}
  .arr{color:#756d67;font-size:18px;text-align:center;width:22px;vertical-align:middle}
  .darrow{color:#756d67;width:18px;font-size:14px;vertical-align:top;padding-top:3px}
  .dbox{padding:3px 0 7px;font-size:13px} .dtrack{background:#f2ede8;border-radius:3px;height:8px;margin-top:4px}
  .dfill{height:8px;border-radius:3px} .dnum{width:28px;text-align:right;font-weight:600;font-size:15px;vertical-align:top}
  .need{padding:6px 0;border-bottom:1px solid rgba(20,15,10,.09);font-size:13px}
  .meters{width:100%} .ml{width:130px;font-size:13px;padding:5px 8px 5px 0} .mt{padding:5px 0}
  .mtrack{background:#f2ede8;border-radius:4px;height:10px} .mfill{background:#257de0;border-radius:4px;height:10px}
  .mv{width:210px;font-size:12px;color:#5c5551;padding-left:10px;white-space:nowrap}
  .foot{font-size:12px;color:#756d67;padding:16px 28px 22px}
"#;

fn vbars(series: &[(&[usize], &str, &str)], labels: &[String]) -> String {
    let max = series.iter().flat_map(|s| s.0.iter().copied()).max().unwrap_or(0).max(1) as f64;
    let unit = 96.0 / max;
    let mut cols = String::new();
    for (i, label) in labels.iter().enumerate() {
        let mut cells = String::new();
        for (data, color, name) in series {
            let v = data.get(i).copied().unwrap_or(0);
            cells += &format!(
                r#"<td valign="bottom" style="padding:0 1px"><div class="val">{}</div><div class="bar" title="{}: {v} {name}" style="height:{}px;background:{color}"></div></td>"#,
                if v == 0 { "&nbsp;".to_string() } else { v.to_string() },
                esc(label),
                ((v as f64 * unit).round() as i64).max(2)
            );
        }
        cols += &format!(r#"<td valign="bottom" class="grp"><table role="presentation" cellpadding="0" cellspacing="0" align="center"><tr>{cells}</tr></table></td>"#);
    }
    let xl: String = labels.iter().enumerate().map(|(i, l)| format!(r#"<td class="xl{}">{}</td>"#, if i == labels.len() - 1 { " now" } else { "" }, esc(l))).collect();
    format!(r#"<table class="chart" role="presentation" cellpadding="0" cellspacing="0"><tr>{cols}</tr><tr>{xl}</tr></table>"#)
}

fn hbars(rows: &[(String, usize, &str, String)]) -> String {
    let max = rows.iter().map(|r| r.1).max().unwrap_or(0).max(1) as f64;
    let body: String = rows
        .iter()
        .map(|(label, v, color, note)| {
            let bar = if *v == 0 {
                r#"<div class="hzero"></div>"#.to_string()
            } else {
                format!(r#"<div class="hbar" title="{}: {v}" style="width:{:.1}%;background:{color}"></div>"#, esc(label), (*v as f64 / max * 100.0).max(0.8))
            };
            format!(r#"<tr><td class="hl">{}</td><td class="ht">{bar}</td><td class="hv">{v}{note}</td></tr>"#, esc(label))
        })
        .collect();
    format!(r#"<table class="hchart" role="presentation" cellpadding="0" cellspacing="0">{body}</table>"#)
}

fn tile(label: &str, value: &str, delta: &str, href: &str) -> String {
    format!(r#"<td class="tile"><a href="{}" class="tl"><div class="k">{label} ›</div><div class="v">{value}</div><div class="d">{delta}</div></a></td>"#, esc(href))
}
fn hd(title: &str, sub: &str, link: Option<(&str, &str)>) -> String {
    let go = link.map(|(t, h)| format!(r#"<td class="go"><a href="{}">{t} ›</a></td>"#, esc(h))).unwrap_or_default();
    format!(r#"<table class="hd" role="presentation"><tr><td><h2>{title}</h2><div class="sub">{sub}</div></td>{go}</tr></table>"#)
}
fn delta(n: i64, what: &str) -> String {
    match n {
        0 => format!("no change {what}"),
        n if n > 0 => format!("▲ {n} {what}"),
        n => format!("▼ {} {what}", -n),
    }
}
fn avail_text(a: &Avail, f: impl Fn(usize) -> String) -> (String, String) {
    match a {
        Avail::Count(n) => (f(*n), String::new()),
        Avail::NotOnPlan => ("—".into(), r#"<span class="st na">○ not on Free</span>"#.into()),
        Avail::NeedsOwner => ("—".into(), r#"<span class="st na">○ owner only</span>"#.into()),
        Avail::Failed(_) => ("—".into(), r#"<span class="st na">○ couldn't read</span>"#.into()),
    }
}
fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

pub fn render_html(w: &Weekly) -> String {
    let gh = format!("{}/{}", w.web, w.repo);
    let org_url = w.org.as_ref().map(|o| format!("{}/orgs/{o}", w.web));
    let billing_url = w.org.as_ref().map(|o| format!("{}/organizations/{o}/settings/billing", w.web)).unwrap_or_else(|| format!("{}/settings/billing", w.web));
    let range = format!("{}..{}", w.week_start, w.week_end);
    let last = WEEKS - 1;
    let (opened, closed) = (w.opened[last], w.closed[last]);

    // Tiles
    let mut tiles = vec![
        tile("Open issues", &w.open_issues.to_string(), &delta(opened as i64 - closed as i64, "this week"), &format!("{gh}/issues")),
        tile(
            "Open pull requests",
            &w.open_prs.to_string(),
            &if w.stale_prs > 0 { format!(r#"<span class="st warn">▲ {} stale</span>"#, w.stale_prs) } else { r#"<span class="st ok">✓ none stale</span>"#.into() },
            &format!("{gh}/pulls?q=is%3Apr+is%3Aopen+sort%3Aupdated-asc"),
        ),
        tile("Merged", &w.merged[last].to_string(), &delta(w.merged[last] as i64 - w.merged[last - 1] as i64, "vs last week"), &format!("{gh}/pulls?q=is%3Apr+is%3Amerged+merged%3A{range}")),
    ];
    let (av, ad) = match &w.alerts {
        Some(s) if s.critical > 0 => (s.total().to_string(), format!(r#"<span class="st crit">● {} critical</span>"#, s.critical)),
        Some(s) if s.high > 0 => (s.total().to_string(), format!(r#"<span class="st warn">▲ {} high</span>"#, s.high)),
        Some(s) => (s.total().to_string(), r#"<span class="st ok">✓ none critical or high</span>"#.into()),
        None => ("—".into(), r#"<span class="st na">○ couldn't read</span>"#.into()),
    };
    tiles.push(tile("Dependabot alerts", &av, &ad, &format!("{gh}/security/dependabot")));
    let (cv, cd) = avail_text(&w.code_scanning, |n| n.to_string());
    let cd = if cd.is_empty() { if w.code_scanning == Avail::Count(0) { r#"<span class="st ok">✓ clear</span>"#.into() } else { r#"<span class="st warn">▲ open alerts</span>"#.into() } } else { cd };
    tiles.push(tile("Code scanning", &cv, &cd, &format!("{gh}/security/code-scanning")));
    let (sv, sd) = avail_text(&w.spend_cents, |c| format!("${}.{:02}", c / 100, c % 100));
    let sd = if sd.is_empty() { if w.spend_cents == Avail::Count(0) { r#"<span class="st ok">✓ no charges</span>"#.into() } else { r#"<span class="st warn">▲ paid usage this month</span>"#.into() } } else { sd };
    tiles.push(tile("Paid spend", &sv, &sd, &billing_url));
    let tiles = format!(r#"<table class="tiles" role="presentation"><tr>{}</tr><tr>{}</tr></table>"#, tiles[..3].concat(), tiles[3..].concat());

    // Diagram
    let f = &w.flow;
    let total = f.new_issues + f.new_alerts;
    let dest = [
        ("Fixed", "closed or patched", f.fixed, format!("{gh}/issues?q=is%3Aissue+is%3Aclosed+reason%3Acompleted+created%3A{range}"), GOOD),
        ("Assigned", "someone owns it", f.assigned, format!("{gh}/issues?q=is%3Aissue+is%3Aopen+assignee%3A*+created%3A{range}"), BLUE),
        ("Needs an owner", "open, nobody on it", f.needs_owner, format!("{gh}/issues?q=is%3Aissue+is%3Aopen+no%3Aassignee+created%3A{range}"), CRIT),
        ("Closed as noise", "duplicate, not planned or dismissed", f.noise, format!("{gh}/issues?q=is%3Aissue+is%3Aclosed+reason%3A%22not+planned%22+created%3A{range}"), NEUTRAL),
    ];
    let dmax = dest.iter().map(|d| d.2).max().unwrap_or(0).max(1) as f64;
    let dest_rows: String = dest
        .iter()
        .map(|(name, what, n, href, c)| {
            format!(
                r#"<tr><td class="darrow">→</td><td class="dbox"><a href="{}"><b>{name}</b></a> <span class="muted">· {what}</span><div class="dtrack"><div class="dfill" title="{name}: {n}" style="width:{:.0}%;background:{c}"></div></div></td><td class="dnum">{n}</td></tr>"#,
                esc(href),
                if *n == 0 { 0.0 } else { (*n as f64 / dmax * 100.0).max(3.0) }
            )
        })
        .collect();
    let flow = format!(
        r#"{}<table class="flow" role="presentation" cellpadding="0" cellspacing="0"><tr>
    <td class="src"><a href="{}" style="color:#201c1a"><div class="v">{total}</div><div class="small muted">new this week</div><div class="small">{} ›<br>{} ›</div></a></td>
    <td class="arr">→</td><td class="agent"><div>GitHub Agent<br><span style="font-weight:400">triage</span></div></td>
    <td style="padding-left:6px"><table role="presentation" cellpadding="0" cellspacing="0" width="100%">{dest_rows}</table></td></tr></table>"#,
        hd("Where this week’s work went", "New issues and Dependabot alerts, and where they are now", None),
        esc(&format!("{gh}/issues?q=is%3Aissue+created%3A{range}")),
        plural(f.new_issues, "issue", "issues"),
        plural(f.new_alerts, "alert", "alerts"),
    );

    // Needs you
    let needs = if w.needs.is_empty() {
        format!(r#"{}<div class="need" style="border:0"><span class="st ok">✓ nothing</span> No critical alert without a fix, no stale pull request, no popular issue without an owner.</div>"#, hd("Needs you", "", None))
    } else {
        let rows: Vec<String> = w
            .needs
            .iter()
            .enumerate()
            .map(|(i, n)| {
                let pill = match n.kind.as_str() {
                    "critical" => r#"<span class="st crit">● no fix</span>"#,
                    "stale" => r#"<span class="st warn">▲ stale</span>"#,
                    _ => r#"<span class="st na">○ no owner</span>"#,
                };
                format!(r#"<div class="need"{}>{pill} <a href="{}">{} ›</a></div>"#, if i + 1 == w.needs.len() { r#" style="border:0""# } else { "" }, esc(&n.url), esc(&n.text))
            })
            .collect();
        format!("{}{}", hd(&format!(r#"Needs you <span class="muted" style="font-weight:500">({})</span>"#, w.needs.len()), "", None), rows.concat())
    };

    // Issues chart
    let more_opened = (0..WEEKS).filter(|&i| w.opened[i] > w.closed[i]).count();
    let issues = format!(
        r#"{}<div class="legend"><span class="lg"><span class="sw" style="background:{BLUE}"></span>Opened</span><span class="lg"><span class="sw" style="background:{ORANGE}"></span>Closed</span></div>{}"#,
        hd("Issues opened and closed", &format!("Last 8 weeks · more opened than closed in {more_opened} of them"), Some(("Issues on GitHub", &format!("{gh}/issues")))),
        vbars(&[(&w.opened, BLUE, "opened"), (&w.closed, ORANGE, "closed")], &w.labels)
    );

    // Pull requests
    let short: Vec<String> = (0..WEEKS).map(|i| if i == WEEKS - 1 { "Now".into() } else { format!("−{}w", WEEKS - 1 - i) }).collect();
    let best = w.merged[last] > 0 && w.merged[last] >= *w.merged.iter().max().unwrap_or(&0);
    let age_rows = [
        ("0–3 days".to_string(), w.pr_age[0], BLUE, String::new()),
        ("4–7 days".to_string(), w.pr_age[1], BLUE, String::new()),
        ("8–13 days".to_string(), w.pr_age[2], BLUE, String::new()),
        ("14 days or more".to_string(), w.pr_age[3], WARN, if w.pr_age[3] > 0 { r#" <span class="st warn">▲ stale</span>"#.into() } else { String::new() }),
    ];
    let prs = format!(
        r#"<table class="two" role="presentation" cellpadding="0" cellspacing="0"><tr><td class="l">{}{}<div class="small" style="margin-top:6px"><a href="{}">Pulse on GitHub ›</a></div></td>
      <td class="r">{}{}<div class="small" style="margin-top:10px"><a href="{}">Oldest first on GitHub ›</a></div></td></tr></table>"#,
        hd("Pull requests merged", &format!("Last 8 weeks{}", if best { " · the best of them" } else { "" }), None),
        vbars(&[(&w.merged, BLUE, "merged")], &short),
        esc(&format!("{gh}/pulse")),
        hd("Open pull requests by age", &format!("Since the last update · {} open{}", w.open_prs, if w.draft_prs > 0 { format!(" · {}", plural(w.draft_prs, "draft", "drafts")) } else { String::new() }), None),
        hbars(&age_rows),
        esc(&format!("{gh}/pulls?q=is%3Apr+is%3Aopen+sort%3Aupdated-asc")),
    );

    // Dependabot + commits
    let dep = match &w.alerts {
        Some(s) if s.total() > 0 => {
            let sev = [("Critical", s.critical, CRIT, "●"), ("High", s.high, SERIOUS, "▲"), ("Moderate", s.moderate, WARN, "■"), ("Low", s.low, NEUTRAL, "○")];
            let seg: String = sev
                .iter()
                .filter(|x| x.1 > 0)
                .map(|(n, v, c, _)| format!(r#"<td title="{n}: {v}" style="width:{:.1}%;background:{c};height:18px;border-right:2px solid #fff"></td>"#, *v as f64 / s.total() as f64 * 100.0))
                .collect();
            let legend: String = sev.iter().map(|(n, v, c, i)| format!(r#"<span class="lg"><span class="sw" style="background:{c}"></span>{i} {n} <b>{v}</b></span>"#)).collect();
            format!(r#"<table role="presentation" cellpadding="0" cellspacing="0" width="100%"><tr>{seg}</tr></table><div class="legend" style="margin-top:8px;line-height:1.9">{legend}</div>"#)
        }
        Some(_) => r#"<div class="need" style="border:0"><span class="st ok">✓ no open alerts</span></div>"#.into(),
        None => r#"<div class="small muted">Couldn't read the alerts: Dependabot alerts need to be turned on, and the sign-in needs access to them.</div>"#.into(),
    };
    let commit_rows: Vec<(String, usize, &str, String)> = w.commits.iter().map(|(who, n)| (who.clone(), *n, BLUE, String::new())).collect();
    let commits = if commit_rows.is_empty() { r#"<div class="small muted">No commits on the default branch this week.</div>"#.into() } else { hbars(&commit_rows) };
    let sec = format!(
        r#"<table class="two" role="presentation" cellpadding="0" cellspacing="0"><tr><td class="l">{}{dep}<div class="small"><a href="{}">Alerts on GitHub ›</a></div></td>
      <td class="r">{}{commits}<div class="small" style="margin-top:10px"><a href="{}">Activity on GitHub ›</a></div></td></tr></table>"#,
        hd("Dependabot alerts", &format!("{} open · {} fixed this week", w.alerts.as_ref().map(|s| s.total()).unwrap_or(0), w.alerts_fixed), None),
        esc(&format!("{gh}/security/dependabot")),
        hd("Commits by person", &format!("This week · {}", plural(w.commits_total, "commit", "commits")), None),
        esc(&format!("{gh}/graphs/commit-activity")),
    );

    // Plan usage
    let mut meters = String::new();
    let (am, an) = avail_text(&w.actions_minutes, |m| format!("{m} min this month"));
    let actions_fill = match &w.actions_minutes {
        Avail::Count(m) if *m > 0 => format!(r#"<div class="mfill" style="width:{:.1}%"></div>"#, (*m as f64 / 2000.0 * 100.0).clamp(0.8, 100.0)),
        _ => String::new(),
    };
    meters += &format!(
        r#"<tr><td class="ml"><a href="{}">Actions</a></td><td class="mt"><div class="mtrack">{actions_fill}</div></td><td class="mv">{am}{} </td></tr>"#,
        esc(&format!("{gh}/actions")),
        if an.is_empty() { " of 2,000 included".to_string() } else { format!(" {an}") }
    );
    if let Some(org) = &org_url {
        let (mv, mn) = avail_text(&w.members, |n| plural(n, "member", "members"));
        let tfa = match &w.two_fa_off {
            Avail::Count(0) => r#" <span class="st ok">✓ 2FA for all</span>"#.to_string(),
            Avail::Count(n) => format!(r#" <span class="st warn">▲ {n} without 2FA</span>"#),
            _ => String::new(),
        };
        meters += &format!(r#"<tr><td class="ml"><a href="{}">Members</a></td><td class="mt small muted">No limit on Free</td><td class="mv">{mv}{}{tfa}</td></tr>"#, esc(&format!("{org}/people")), if mn.is_empty() { String::new() } else { format!(" {mn}") });
    }
    let usage = format!(r#"{}<table class="meters" role="presentation" cellpadding="0" cellspacing="0">{meters}</table>"#, hd("Plan usage", "GitHub Free · this billing month", Some(("Billing on GitHub", &billing_url))));

    let sections = [tiles, flow, needs, issues, prs, sec, usage];
    let body: String = sections.iter().map(|s| format!(r#"<tr><td class="pad">{s}</td></tr><tr><td><hr></td></tr>"#)).collect();
    format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="color-scheme" content="light">
<title>Weekly GitHub report · {repo} · {period}</title>
<style>{STYLE}</style>
</head>
<body>
<div class="wrap">
<table class="card" role="presentation" cellpadding="0" cellspacing="0">
<tr><td class="pad"><div class="brand">KOY · GITHUB AGENT</div><h1>Weekly GitHub report</h1><div class="muted"><a href="{gh_e}">{repo}</a> · {period} · GitHub Free</div></td></tr>
<tr><td><hr></td></tr>
{body}
<tr><td class="foot">Not on GitHub Free, so not in this report: code and secret scanning for private repositories, insights for private repositories, the security overview and the audit log API.<br><br>
Sent by KOY’s GitHub Agent. It only reads; it never changes your repositories. Change the recipients or stop these emails with <b>/report github</b> in KOY.</td></tr>
</table>
</div>
</body>
</html>
"#,
        repo = esc(&w.repo),
        period = esc(&w.period),
        gh_e = esc(&gh),
    )
}

/// A plain-text summary: the mail body when the report goes as an attachment, and the chat reply.
pub fn render_text(w: &Weekly) -> String {
    let last = WEEKS - 1;
    let mut l = vec![
        format!("Weekly GitHub report · {} · {}", w.repo, w.period),
        String::new(),
        format!("Issues: {} open · {} opened, {} closed this week", w.open_issues, w.opened[last], w.closed[last]),
        format!("Pull requests: {} open ({} stale) · {} merged this week", w.open_prs, w.stale_prs, w.merged[last]),
        match &w.alerts {
            Some(s) => format!("Dependabot: {} open ({} critical, {} high) · {} fixed this week", s.total(), s.critical, s.high, w.alerts_fixed),
            None => "Dependabot: couldn't read the alerts".into(),
        },
        format!("Commits: {} this week", w.commits_total),
    ];
    if !w.needs.is_empty() {
        l.push(String::new());
        l.push("Needs you:".into());
        l.extend(w.needs.iter().map(|n| format!("- {} — {}", n.text, n.url)));
    }
    l.push(String::new());
    l.push(format!("Details: {}/{}", w.web, w.repo));
    l.join("\n")
}

// ───────────────────────────── Saving, sending, scheduling ─────────────────────────────

pub struct Built {
    pub weekly: Weekly,
    pub html: String,
    pub path: PathBuf,
}

fn reports_dir(ctx: &Ctx, rt: &Rt) -> PathBuf {
    let state = crate::project::project_state_file(&ctx.cfg.data_dir, &rt.root());
    state.parent().map(|p| p.join("reports")).unwrap_or_else(|| ctx.cfg.data_dir.join("reports"))
}

/// Collect, render and save this project's report for the last full week.
pub async fn build_now(ctx: &Ctx, rt: &Rt, now: chrono::DateTime<Local>) -> ApiResult<Built> {
    if !crate::github::signed_in(ctx) {
        return Err(conflict("GITHUB_NOT_CONNECTED", "Sign in to GitHub first (Connections → GitHub)"));
    }
    let Some(repo) = crate::scan::signed_in_repo(ctx, rt).await else {
        return Err(conflict("GITHUB_REPO_UNKNOWN", "This project has no GitHub remote — push it to GitHub first"));
    };
    let (start, end) = week_bounds(now);
    let raw = fetch(ctx, &repo, start, end).await?;
    let weekly = build(&raw, start, end);
    let html = render_html(&weekly);
    let dir = reports_dir(ctx, rt);
    std::fs::create_dir_all(&dir).map_err(|e| conflict("REPORT_SAVE_FAILED", e.to_string()))?;
    let path = dir.join(format!("github-weekly-{}.html", weekly.week_start));
    std::fs::write(&path, &html).map_err(|e| conflict("REPORT_SAVE_FAILED", e.to_string()))?;
    Ok(Built { weekly, html, path })
}

pub fn subject(w: &Weekly) -> String {
    format!("Weekly GitHub report · {} · {}", w.repo, w.period)
}

/// Send a built report to `to` through the user's mail app.
pub async fn send(ctx: &Ctx, b: &Built, to: &str, meta: &EventMeta) -> ApiResult<Value> {
    crate::mail::send_html(ctx, to, &subject(&b.weekly), &render_text(&b.weekly), &b.html, &b.path, meta).await
}

pub fn valid_recipients(to: &str) -> bool {
    crate::re!(r"^[^\s@,;]+@[^\s@,;]+\.[^\s@,;]+(\s*[,;]\s*[^\s@,;]+@[^\s@,;]+\.[^\s@,;]+)*$").is_match(to.trim())
}

pub fn config(rt: &Rt) -> Option<ReportConfig> {
    rt.store.read(|d| d.github_report.clone())
}

/// Turn the weekly email on (with recipients and a schedule) or off. This is the user's explicit choice, made in KOY,
/// and the only place the recipients come from.
pub fn set_config(rt: &Rt, to: Option<&str>, schedule: Option<&str>, enabled: bool) -> ApiResult<ReportConfig> {
    let mut c = config(rt).unwrap_or_default();
    if let Some(to) = to {
        if !valid_recipients(to) {
            return Err(validation("to: Use email addresses separated by commas"));
        }
        c.to = to.trim().into();
    }
    if let Some(s) = schedule {
        crate::cron::parse_cron(s).map_err(|e| validation(format!("schedule: {e}")))?;
        c.schedule = s.trim().into();
    }
    if c.schedule.is_empty() {
        c.schedule = DEFAULT_SCHEDULE.into();
    }
    if enabled && c.to.is_empty() {
        return Err(validation("to: Who should get the report?"));
    }
    if enabled && !c.enabled {
        // Counts from now: turning it on never sends for a time that has already passed.
        c.last_at = Some(crate::util::now_iso());
    }
    c.enabled = enabled;
    let saved = c.clone();
    rt.store.write(|d| d.github_report = Some(c));
    Ok(saved)
}

/// Called every minute while the project is open: builds and sends the report when its schedule is due.
pub async fn tick(ctx: &Ctx, rt: &Rt, now: chrono::DateTime<Local>) -> Option<String> {
    let c = config(rt).filter(|c| c.enabled && !c.to.is_empty())?;
    let since = c.last_at.as_deref().and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok()).map(|d| d.with_timezone(&Local)).unwrap_or(now);
    let due = crate::cron::due_since(&c.schedule, since, now).ok().flatten()?;
    let mark = |result: String| {
        rt.store.write(|d| {
            if let Some(g) = d.github_report.as_mut() {
                g.last_at = Some(crate::util::iso_ms(due.timestamp_millis()));
                g.last_result = Some(result);
            }
        })
    };
    let result = match build_now(ctx, rt, now).await {
        Ok(b) => match send(ctx, &b, &c.to, &EventMeta::default().actor("schedule")).await {
            Ok(r) => format!("{} · {}", js_str(&r["message"]), b.weekly.period),
            Err(e) => format!("not sent: {}", e.message),
        },
        Err(e) => format!("not built: {}", e.message),
    };
    mark(result.clone());
    let kind = if result.starts_with("not ") { "warning" } else { "info" };
    crate::settings::notify(ctx, kind, &format!("Weekly GitHub report: {result}"), rt.name());
    Some(result)
}

pub fn status(rt: &Rt) -> Value {
    match config(rt) {
        Some(c) => json!(c),
        None => json!({ "to": "", "schedule": DEFAULT_SCHEDULE, "enabled": false }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> i64 {
        parse_ms(s).unwrap()
    }

    fn sample() -> (Raw, i64, i64) {
        let end = at("2026-12-07T00:00:00Z");
        let start = end - WEEK;
        let iso = |t: i64| crate::util::iso_ms(t);
        let mut items = vec![];
        // This week: 2 fixed, 1 assigned, 1 needs an owner (14 👍), 1 duplicate; 1 closed from earlier.
        items.push(json!({ "number": 1, "created_at": iso(start + DAY), "closed_at": iso(start + 2 * DAY), "state": "closed", "state_reason": "completed", "assignees": [] }));
        items.push(json!({ "number": 2, "created_at": iso(start + DAY), "closed_at": iso(start + 3 * DAY), "state": "closed", "state_reason": "completed", "assignees": [] }));
        items.push(json!({ "number": 3, "created_at": iso(start + 2 * DAY), "state": "open", "assignees": [{ "login": "minh" }] }));
        items.push(json!({ "number": 4, "created_at": iso(start + 3 * DAY), "state": "open", "assignees": [], "reactions": { "+1": 14 }, "html_url": "https://github.com/o/r/issues/4" }));
        items.push(json!({ "number": 5, "created_at": iso(start + 3 * DAY), "closed_at": iso(start + 4 * DAY), "state": "closed", "state_reason": "duplicate", "assignees": [] }));
        items.push(json!({ "number": 6, "created_at": iso(start - 3 * WEEK), "closed_at": iso(start + DAY), "state": "closed", "state_reason": "completed", "assignees": [] }));
        // Pull requests merged: 2 this week, 1 three weeks before.
        items.push(json!({ "number": 7, "pull_request": { "merged_at": iso(start + DAY) } }));
        items.push(json!({ "number": 8, "pull_request": { "merged_at": iso(start + 5 * DAY) } }));
        items.push(json!({ "number": 9, "pull_request": { "merged_at": iso(start - 2 * WEEK) } }));
        let pulls = vec![
            json!({ "number": 10, "updated_at": iso(end - DAY), "draft": false, "html_url": "https://github.com/o/r/pull/10" }),
            json!({ "number": 11, "updated_at": iso(end - 5 * DAY), "draft": true }),
            json!({ "number": 12, "updated_at": iso(end - 21 * DAY), "draft": false, "html_url": "https://github.com/o/r/pull/12" }),
        ];
        let alerts = vec![
            json!({ "state": "open", "created_at": iso(start + DAY), "security_advisory": { "severity": "critical" }, "security_vulnerability": { "first_patched_version": null }, "dependency": { "package": { "name": "left-pad" } }, "html_url": "https://github.com/o/r/security/dependabot/3" }),
            json!({ "state": "open", "created_at": iso(start - WEEK), "security_advisory": { "severity": "high" }, "security_vulnerability": { "first_patched_version": { "identifier": "4.17.21" } }, "dependency": { "package": { "name": "lodash" } } }),
            json!({ "state": "fixed", "created_at": iso(start + DAY), "fixed_at": iso(start + 2 * DAY), "security_advisory": { "severity": "high" } }),
            json!({ "state": "dismissed", "created_at": iso(start + 2 * DAY), "security_advisory": { "severity": "low" } }),
        ];
        let commits = vec![
            json!({ "author": { "login": "anh" } }),
            json!({ "author": { "login": "anh" } }),
            json!({ "author": null, "commit": { "author": { "name": "Minh" } } }),
        ];
        let raw = Raw {
            repo: "o/r".into(),
            org: Some("o".into()),
            web: "https://github.com".into(),
            open_issues_count: 5,
            items,
            pulls,
            alerts: Some(alerts),
            code_scanning: Some(Err(HttpError::new(409, "GITHUB_FORBIDDEN", "refused"))),
            secret_scanning: Some(Ok(vec![])),
            commits,
            billing: Some(Ok(json!({ "usageItems": [{ "product": "actions", "unitType": "Minutes", "quantity": 0.0, "netAmount": 0.0 }, { "product": "packages", "unitType": "GigabyteHours", "quantity": 3.0, "netAmount": 0.0 }] }))),
            members: Some(Ok(6)),
            two_fa_off: Some(Err(HttpError::new(409, "GITHUB_FORBIDDEN", "refused"))),
        };
        (raw, start, end)
    }

    #[test]
    fn counts_the_week_and_the_eight_week_trend() {
        let (raw, start, end) = sample();
        let w = build(&raw, start, end);
        assert_eq!(w.opened, vec![0, 0, 0, 0, 1, 0, 0, 5]);
        assert_eq!(w.closed[7], 4);
        assert_eq!(w.merged, vec![0, 0, 0, 0, 0, 1, 0, 2]);
        assert_eq!((w.open_issues, w.open_prs, w.stale_prs, w.draft_prs), (2, 3, 1, 1));
        assert_eq!(w.pr_age, [1, 1, 0, 1]);
        assert_eq!(w.alerts, Some(Severity { critical: 1, high: 1, moderate: 0, low: 0 }));
        assert_eq!(w.alerts_fixed, 1);
        assert_eq!(w.flow, Flow { new_issues: 5, new_alerts: 3, fixed: 3, assigned: 1, needs_owner: 2, noise: 2 });
        assert_eq!(w.code_scanning, Avail::NotOnPlan);
        assert_eq!(w.secret_scanning, Avail::Count(0));
        assert_eq!(w.commits, vec![("anh".to_string(), 2), ("Minh".to_string(), 1)]);
        assert_eq!((w.actions_minutes.clone(), w.spend_cents.clone()), (Avail::Count(0), Avail::Count(0)));
        assert_eq!((w.members.clone(), w.two_fa_off.clone()), (Avail::Count(6), Avail::NeedsOwner));
        let needs: Vec<&str> = w.needs.iter().map(|n| n.text.as_str()).collect();
        assert_eq!(needs, vec!["left-pad (critical) has no fix yet", "PR #12 has waited 21 days", "Issue #4 has 14 👍 and no owner"]);
    }

    #[test]
    fn renders_email_safe_html_with_links_and_no_markup_from_github() {
        let (mut raw, start, end) = sample();
        raw.alerts.as_mut().unwrap()[0]["dependency"]["package"]["name"] = json!("<script>x</script>");
        let w = build(&raw, start, end);
        let html = render_html(&w);
        assert!(html.starts_with("<!DOCTYPE html>"));
        assert!(!html.contains("<script") && !html.contains("<svg") && !html.contains("<img"), "no scripts, SVG or images");
        assert!(html.contains("&lt;script&gt;x&lt;/script&gt; (critical) has no fix yet"));
        assert!(html.contains(r#"href="https://github.com/o/r/security/dependabot""#));
        assert!(html.contains(r#"href="https://github.com/o/r/pull/12""#));
        assert!(html.contains("○ not on Free"), "code scanning refused reads as a plan limit");
        assert!(html.contains("$0.00") && html.contains("✓ no charges"));
        assert!(html.contains("Where this week’s work went") && html.contains(">8</div>"));
        let text = render_text(&w);
        assert!(text.contains("Pull requests: 3 open (1 stale) · 2 merged this week"), "{text}");
    }

    #[test]
    fn the_week_is_the_last_full_monday_to_monday() {
        let now = Local.with_ymd_and_hms(2026, 12, 9, 15, 0, 0).unwrap(); // a Wednesday
        let (s, e) = week_bounds(now);
        assert_eq!(date_of(s).to_string(), "2026-11-30");
        assert_eq!(date_of(e).to_string(), "2026-12-07");
        assert_eq!(bucket(e - 1, e), Some(7));
        assert_eq!(bucket(s, e), Some(7));
        assert_eq!(bucket(s - 1, e), Some(6));
        assert_eq!(bucket(e, e), None);
    }

    #[test]
    fn recipients_are_checked() {
        assert!(valid_recipients("a@b.co, c@d.org"));
        assert!(!valid_recipients("a@b.co, nope"));
        assert!(!valid_recipients(""));
    }
}
