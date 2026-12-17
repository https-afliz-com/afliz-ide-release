//! Settings and in-app notifications. External messages never carry raw diffs or logs (UI spec §7.3).

use crate::context::Ctx;
use crate::errors::{bad_request, validation, ApiResult};
use crate::events::EventMeta;
use crate::types::*;
use serde_json::{json, Map, Value};

pub fn get(ctx: &Ctx) -> Settings {
    ctx.global.read(|g| g.settings.clone())
}

fn check_patch(p: &Map<String, Value>) -> ApiResult<Map<String, Value>> {
    let mut out = Map::new();
    let one_of = |k: &str, v: &Value, opts: &[&str]| -> ApiResult<()> {
        match v.as_str() {
            Some(s) if opts.contains(&s) => Ok(()),
            _ => Err(validation(format!("{k}: Invalid option: expected one of {}", opts.iter().map(|o| format!("\"{o}\"")).collect::<Vec<_>>().join("|")))),
        }
    };
    let boolean = |k: &str, v: &Value, nullable: bool| -> ApiResult<()> {
        if v.is_boolean() || (nullable && v.is_null()) { Ok(()) } else { Err(validation(format!("{k}: Invalid input: expected boolean"))) }
    };
    let string = |k: &str, v: &Value, nullable: bool| -> ApiResult<()> {
        if v.is_string() || (nullable && v.is_null()) { Ok(()) } else { Err(validation(format!("{k}: Invalid input: expected string"))) }
    };
    let int_range = |k: &str, v: &Value, lo: i64, hi: i64, nullable: bool| -> ApiResult<()> {
        if nullable && v.is_null() {
            return Ok(());
        }
        match v.as_f64() {
            Some(n) if n.fract() == 0.0 && n >= lo as f64 && n <= hi as f64 => Ok(()),
            Some(n) if n.fract() != 0.0 => Err(validation(format!("{k}: Invalid input: expected int, received number"))),
            Some(n) if n < lo as f64 => Err(validation(format!("{k}: Too small: expected number to be >={lo}"))),
            Some(_) => Err(validation(format!("{k}: Too big: expected number to be <={hi}"))),
            None => Err(validation(format!("{k}: Invalid input: expected number"))),
        }
    };
    for (k, v) in p {
        match k.as_str() {
            "theme" => one_of(k, v, &["dark", "light"])?,
            "textScale" => one_of(k, v, &["small", "medium", "large"])?,
            "telemetryConsent" => boolean(k, v, true)?,
            "tier" => one_of(k, v, &["community", "startup", "enterprise"])?,
            "railOrder" => {
                if !v.as_array().is_some_and(|a| a.iter().all(Value::is_string)) {
                    return Err(validation("railOrder: Invalid input: expected array"));
                }
            }
            "selectedModelId" | "githubClientId" | "jiraClientId" | "mailNotifyTo" | "projectsDir" => string(k, v, true)?,
            "routingProfile" => one_of(k, v, PROFILE_KEYS)?,
            "modelMode" => one_of(k, v, &[crate::router::ROUTER, crate::router::MANUAL])?,
            "notifications" => {
                let ok = v.as_object().is_some_and(|o| ["approvalNeeded", "changeRejected", "warningRaised", "taskFailed"].iter().all(|f| o.get(*f).is_some_and(Value::is_boolean)));
                if !ok {
                    return Err(validation("notifications: Invalid input: expected object with approvalNeeded, changeRejected, warningRaised, taskFailed"));
                }
            }
            "deviceCheckDone" | "issueWatch" | "agentMemory" | "autoRetry" | "orchestratorAdvice" | "autoscale" | "paidFallback" | "privacyMode" => boolean(k, v, false)?,
            // đồng per US dollar for the cost meter (null: the default)
            "usdVndRate" => {
                if !(v.is_null() || v.as_f64().is_some_and(|n| n.is_finite() && (1.0..=1_000_000.0).contains(&n))) {
                    return Err(validation("usdVndRate: Invalid input: expected a number from 1 to 1000000, or null"));
                }
            }
            "maxLocalRunners" => int_range(k, v, 1, 8, false)?,
            "taskArchiveDays" | "taskTrashDays" => int_range(k, v, 1, 365, true)?,
            "issuesRepo" => {
                if !(v.is_null() || v.as_str().is_some_and(|s| crate::re!(r"^[\w.-]+/[\w.-]+$").is_match(s))) {
                    return Err(validation("issuesRepo: Invalid string: must match pattern /^[\\w.-]+\\/[\\w.-]+$/"));
                }
            }
            "gaMeasurementId" => {
                if !(v.is_null() || v.as_str().is_some_and(|s| crate::re!(r"^G-[A-Z0-9]{4,20}$").is_match(s))) {
                    return Err(validation("gaMeasurementId: Invalid string: must match pattern /^G-[A-Z0-9]{4,20}$/"));
                }
            }
            _ => continue, // unknown keys are dropped
        }
        out.insert(k.clone(), v.clone());
    }
    Ok(out)
}

pub fn patch(ctx: &Ctx, p: &Value) -> ApiResult<Settings> {
    let p = p.as_object().ok_or_else(|| validation("body: Invalid input: expected object"))?;
    let p = check_patch(p)?;
    if let Some(r) = p.get("railOrder").and_then(Value::as_array) {
        let order: Vec<&str> = r.iter().filter_map(Value::as_str).collect();
        let ok = order.len() == RAIL_DESTINATIONS.len() && RAIL_DESTINATIONS.iter().all(|k| order.contains(k));
        if !ok {
            return Err(bad_request("BAD_RAIL_ORDER", format!("railOrder must be a permutation of {}", RAIL_DESTINATIONS.join(", "))));
        }
    }
    ctx.global.write(|g| -> ApiResult<Settings> {
        let mut cur = serde_json::to_value(&g.settings).unwrap();
        for (k, v) in p {
            cur[k] = v;
        }
        g.settings = serde_json::from_value(cur).map_err(|e| validation(e.to_string()))?;
        Ok(g.settings.clone())
    })
}

/// Patch from inside KOY (already-validated values).
pub fn patch_internal(ctx: &Ctx, p: Value) -> Settings {
    patch(ctx, &p).unwrap_or_else(|_| get(ctx))
}

fn toggle(kind: &str) -> Option<fn(&NotificationToggles) -> bool> {
    match kind {
        "approval-needed" => Some(|n| n.approval_needed),
        "change-rejected" => Some(|n| n.change_rejected),
        "warning" => Some(|n| n.warning_raised),
        "task-failed" => Some(|n| n.task_failed),
        _ => None,
    }
}

/// In-app notification (and, opt-in, an email through the user's own mail app — text only, never diffs or logs).
pub fn notify(ctx: &Ctx, kind: &str, text: &str, project: &str) {
    let off = toggle(kind).is_some_and(|f| !ctx.global.read(|g| f(&g.settings.notifications)));
    if off {
        return;
    }
    let n = Notification { id: crate::util::uuid(), kind: kind.into(), text: text.into(), project: project.into(), at: crate::util::now_iso(), read: false };
    ctx.global.write(|g| {
        g.notifications.insert(0, n.clone());
        g.notifications.truncate(100);
    });
    ctx.bus.emit("notification.created", json!({ "id": n.id, "kind": kind }), &EventMeta::default());
    let (to, mail) = ctx.global.read(|g| (g.settings.mail_notify_to.clone(), g.apps.get("mail").cloned()));
    if let (Some(to), Some(mail)) = (to, mail) {
        if mail.connected && mail.granted_perms.iter().any(|p| p == "send") {
            let ctx2 = ctx.clone();
            let subject = format!("KOY · {}: {}", n.project, crate::util::take(&crate::re!(r"^\W+").replace(&n.text, ""), 80));
            let body = format!("{}\n\nProject: {}\n— sent by KOY", n.text, n.project);
            tokio::spawn(async move {
                let _ = crate::mail::send(&ctx2, &to, &subject, &body, &EventMeta::default()).await;
            });
        }
    }
}
pub fn list(ctx: &Ctx) -> Vec<Notification> {
    ctx.global.read(|g| g.notifications.clone())
}
pub fn read_all(ctx: &Ctx) {
    ctx.global.write(|g| g.notifications.iter_mut().for_each(|n| n.read = true));
}
