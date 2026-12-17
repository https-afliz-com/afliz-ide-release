//! KOY Robotics (KOY Pro): the project's robots, read from and saved to `robot.yaml` (docs/robotics/PRD.md, F1.2).
//!
//! `robot.yaml` is the one place a robot is described: its deck, parts, where they sit, its pins and its limits. KOY
//! reads it, says what is wrong with it (with the line where it can), and saves a robot from the robot builder by
//! merging that robot's entry into the file. Saved files are ordinary project files: they appear in Source Control to
//! review and commit like code.

use crate::errors::{bad_request, ApiResult};
use serde_json::{json, Map, Value};
use std::path::Path;

pub const FILE: &str = "robot.yaml";
const SLOTS: &[&str] = &["frame", "battery", "brain", "motor", "wheel", "driver", "buck", "estop", "bump", "front", "down", "imu", "extra"];
const HEADER: &str = "# robot.yaml: the robots in this project (KOY Robotics). Review changes like code.\n";

fn err(line: Option<usize>, message: impl Into<String>) -> Value {
    json!({ "line": line, "message": message.into() })
}
fn num(v: &Value) -> Option<f64> {
    v.as_f64()
}

/// Check one robot entry; problems are pushed to `errors`.
fn check_robot(r: &Value, i: usize, seen: &mut Vec<String>, errors: &mut Vec<Value>) {
    let Some(m) = r.as_object() else {
        errors.push(err(None, format!("robots[{i}] must be a mapping with an id")));
        return;
    };
    let id = m.get("id").and_then(Value::as_str).unwrap_or("");
    if !crate::re!(r"^[a-z0-9][a-z0-9_-]{0,40}$").is_match(id) {
        errors.push(err(None, format!("robots[{i}]: id must be lowercase letters, digits, - or _ (got {:?})", id)));
    } else if seen.iter().any(|s| s == id) {
        errors.push(err(None, format!("Two robots are called {id}")));
    } else {
        seen.push(id.to_string());
    }
    let who = if id.is_empty() { format!("robots[{i}]") } else { id.to_string() };
    if let Some(d) = m.get("deck_m") {
        match d.as_array().map(|a| a.iter().filter_map(num).collect::<Vec<_>>()) {
            Some(v) if v.len() == 2 && (0.4..=1.0).contains(&v[0]) && (0.3..=0.7).contains(&v[1]) => {}
            _ => errors.push(err(None, format!("{who}: deck_m must be [length, width] in metres, length 0.4–1.0 and width 0.3–0.7"))),
        }
    }
    for key in ["parts", "mounts", "positions_m"] {
        if let Some(map) = m.get(key).and_then(Value::as_object) {
            for (slot, v) in map {
                if !SLOTS.contains(&slot.as_str()) {
                    errors.push(err(None, format!("{who}: {key}.{slot} is not a part slot ({})", SLOTS.join(", "))));
                } else if key == "positions_m" && v.as_array().map(|a| a.iter().filter_map(num).count()) != Some(3) {
                    errors.push(err(None, format!("{who}: positions_m.{slot} must be [forward, up, right] in metres")));
                } else if key != "positions_m" && !v.is_string() {
                    errors.push(err(None, format!("{who}: {key}.{slot} must be text")));
                }
            }
        } else if m.contains_key(key) {
            errors.push(err(None, format!("{who}: {key} must be a mapping")));
        }
    }
    if let Some(pins) = m.get("pins") {
        match pins.as_object() {
            None => errors.push(err(None, format!("{who}: pins must map a name to a GPIO number"))),
            Some(p) => {
                let mut used: Vec<(i64, &String)> = vec![];
                for (name, v) in p {
                    let gpios: Vec<i64> = match v {
                        Value::Number(n) => n.as_i64().into_iter().collect(),
                        Value::Array(a) => a.iter().filter_map(Value::as_i64).collect(),
                        _ => vec![],
                    };
                    if gpios.is_empty() || gpios.iter().any(|g| !(0..=48).contains(g)) {
                        errors.push(err(None, format!("{who}: pins.{name} must be a GPIO number 0–48, or a list of them")));
                    }
                    for g in gpios {
                        if let Some((_, other)) = used.iter().find(|(x, _)| *x == g) {
                            errors.push(err(None, format!("{who}: GPIO {g} is used by both {other} and {name}")));
                        } else {
                            used.push((g, name));
                        }
                    }
                }
            }
        }
    }
    if let Some(l) = m.get("limits") {
        match l.as_object() {
            None => errors.push(err(None, format!("{who}: limits must map a name to [min, max]"))),
            Some(map) => {
                for (name, v) in map {
                    let ok = v.as_array().map(|a| a.iter().filter_map(num).collect::<Vec<_>>()).is_some_and(|x| x.len() == 2 && x[0] <= x[1]);
                    if !ok {
                        errors.push(err(None, format!("{who}: limits.{name} must be [min, max] with min ≤ max")));
                    }
                }
            }
        }
    }
}

/// Parse robot.yaml text: the robots and every problem found.
pub fn parse(text: &str) -> (Vec<Value>, Vec<Value>) {
    let doc: serde_yaml::Value = match serde_yaml::from_str(text) {
        Ok(v) => v,
        Err(e) => return (vec![], vec![err(e.location().map(|l| l.line()), e.to_string())]),
    };
    let doc: Value = match serde_json::to_value(&doc) {
        Ok(v) => v,
        Err(e) => return (vec![], vec![err(None, e.to_string())]),
    };
    if doc.is_null() {
        return (vec![], vec![]);
    }
    let Some(robots) = doc.get("robots") else {
        return (vec![], vec![err(Some(1), "robot.yaml needs a top-level `robots:` list")]);
    };
    let Some(list) = robots.as_array() else {
        return (vec![], vec![err(None, "`robots` must be a list")]);
    };
    let (mut seen, mut errors) = (vec![], vec![]);
    for (i, r) in list.iter().enumerate() {
        check_robot(r, i, &mut seen, &mut errors);
    }
    (list.clone(), errors)
}

/// The project's robots and the problems in robot.yaml.
pub fn status(root: &Path) -> Value {
    let path = root.join(FILE);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return json!({ "file": FILE, "exists": false, "robots": [], "errors": [] });
    };
    let (robots, errors) = parse(&text);
    json!({ "file": FILE, "exists": true, "robots": robots, "errors": errors })
}

/// Save one robot: replace the entry with the same id, or add it; write its bill of materials to bom/<id>.csv.
/// Refused when robot.yaml can't be read as robots (fix it first, so nothing in it is lost).
pub fn save(root: &Path, id: &str, robot: &Value, bom: Option<&str>) -> ApiResult<Value> {
    let mut entry: Map<String, Value> = robot.as_object().cloned().ok_or_else(|| bad_request("INVALID_ROBOT", "robot must be an object"))?;
    entry.insert("id".into(), json!(id));
    let entry = Value::Object(entry);
    let (_, problems) = parse(&serde_yaml::to_string(&json!({ "robots": [entry.clone()] })).unwrap_or_default());
    if !problems.is_empty() {
        return Err(bad_request("INVALID_ROBOT", problems[0]["message"].as_str().unwrap_or("invalid robot").to_string()).details(json!({ "errors": problems })));
    }
    let path = root.join(FILE);
    let mut robots: Vec<Value> = match std::fs::read_to_string(&path) {
        Err(_) => vec![],
        Ok(text) => {
            let (list, errors) = parse(&text);
            if errors.iter().any(|e| e["message"].as_str().is_some_and(|m| !m.starts_with("Two robots"))) && list.is_empty() {
                return Err(bad_request("INVALID_ROBOT_YAML", "robot.yaml has problems: fix them before saving a robot into it").details(json!({ "errors": errors })));
            }
            list
        }
    };
    match robots.iter_mut().find(|r| r["id"] == json!(id)) {
        Some(r) => *r = entry,
        None => robots.push(entry),
    }
    let yaml = serde_yaml::to_string(&json!({ "robots": robots })).map_err(|e| bad_request("INVALID_ROBOT", e.to_string()))?;
    crate::files::write(root, FILE, &format!("{HEADER}{yaml}"))?;
    let mut written = vec![FILE.to_string()];
    if let Some(csv) = bom.filter(|b| !b.trim().is_empty()) {
        let rel = format!("bom/{id}.csv");
        crate::files::write(root, &rel, csv)?;
        written.push(rel);
    }
    Ok(json!({ "written": written, "robots": robots.len() }))
}

/// `/robot` and `/robot status`: the robots in robot.yaml, one line each.
pub fn summary(root: &Path) -> String {
    let s = status(root);
    let robots = s["robots"].as_array().cloned().unwrap_or_default();
    let errors = s["errors"].as_array().cloned().unwrap_or_default();
    if !s["exists"].as_bool().unwrap_or(false) {
        return "No `robot.yaml` in this project yet. Open **Robotics** to build a robot, or type `/robot build <what it is for>`.".into();
    }
    let mut out = if robots.is_empty() { "`robot.yaml` has no robots yet.".to_string() } else { format!("Robots in `robot.yaml`: {}", robots.len()) };
    for r in &robots {
        let parts = r["parts"].as_object().map(|p| p.len()).unwrap_or(0);
        let kind = if r["virtual"].as_bool().unwrap_or(false) { "virtual" } else { "real" };
        out.push_str(&format!("\n- `{}`: {kind}, {parts} parts", r["id"].as_str().unwrap_or("?")));
    }
    for e in &errors {
        let at = e["line"].as_u64().map(|l| format!(" (line {l})")).unwrap_or_default();
        out.push_str(&format!("\n- Problem{at}: {}", e["message"].as_str().unwrap_or("")));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp() -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("koy-robotics-{}", crate::util::rand_hex(6)));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn reads_robots_and_reports_problems() {
        let (robots, errors) = parse("robots:\n  - id: agv-01\n    deck_m: [0.6, 0.44]\n    parts: { frame: f_al, motor: m_24 }\n    pins: { left_pwm: 4, right_pwm: 5 }\n    limits: { pan_deg: [50, 130] }\n");
        assert_eq!(robots.len(), 1);
        assert!(errors.is_empty(), "{errors:?}");
        let (_, errors) = parse("robots:\n  - id: a\n    pins: { pan: 11, tilt: 11 }\n  - id: a\n    deck_m: [2, 0.4]\n    parts: { wings: x }\n");
        let text: Vec<&str> = errors.iter().filter_map(|e| e["message"].as_str()).collect();
        assert!(text.iter().any(|m| m.contains("GPIO 11 is used by both")), "{text:?}");
        assert!(text.iter().any(|m| m.contains("Two robots are called a")), "{text:?}");
        assert!(text.iter().any(|m| m.contains("deck_m")), "{text:?}");
        assert!(text.iter().any(|m| m.contains("parts.wings is not a part slot")), "{text:?}");
    }

    #[test]
    fn a_broken_file_says_which_line() {
        let (_, errors) = parse("robots:\n  - id: a\n    parts: [unclosed\n");
        assert_eq!(errors.len(), 1);
        assert!(errors[0]["line"].as_u64().is_some());
        let (_, errors) = parse("bots: []\n");
        assert!(errors[0]["message"].as_str().unwrap().contains("robots"));
    }

    #[test]
    fn saving_merges_by_id_and_writes_the_bom() {
        let root = tmp();
        let r = save(&root, "build-a", &json!({ "virtual": true, "deck_m": [0.6, 0.44], "parts": { "frame": "f_al" } }), Some("slot,part\nframe,x\n")).unwrap();
        assert_eq!(r["written"], json!(["robot.yaml", "bom/build-a.csv"]));
        save(&root, "build-b", &json!({ "virtual": true, "parts": { "frame": "f_st" } }), None).unwrap();
        save(&root, "build-a", &json!({ "virtual": true, "parts": { "frame": "f_ply" } }), None).unwrap();
        let s = status(&root);
        let robots = s["robots"].as_array().unwrap();
        assert_eq!(robots.len(), 2);
        assert_eq!(robots[0]["parts"]["frame"], "f_ply");
        assert!(std::fs::read_to_string(root.join(FILE)).unwrap().starts_with("# robot.yaml"));
        assert!(save(&root, "build-c", &json!({ "parts": { "wings": "x" } }), None).is_err());
    }
}
