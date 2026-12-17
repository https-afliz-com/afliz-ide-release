//! This computer (CPU, RAM, GPU, storage) and what KOY recommends running on it.

use serde_json::{json, Value};
use std::path::Path;
use std::time::Duration;

const GB: f64 = 1024.0 * 1024.0 * 1024.0;
fn round1(n: f64) -> f64 {
    (n * 10.0).round() / 10.0
}

async fn sh(cmd: &str, args: &[&str]) -> String {
    let mut c = tokio::process::Command::new(cmd);
    c.args(args).kill_on_drop(true);
    match tokio::time::timeout(Duration::from_secs(6), c.output()).await {
        Ok(Ok(o)) if o.status.success() => String::from_utf8_lossy(&o.stdout).into_owned(),
        _ => String::new(),
    }
}
/// "8 GB" / "1536 MB" → GB.
fn size_gb(s: &Value) -> Option<f64> {
    let s = crate::util::js_str(s);
    let c = crate::re!(r"(?i)([\d.]+)\s*(GB|MB)").captures(&s)?;
    let n: f64 = c[1].parse().ok()?;
    Some(round1(n / if c[2].eq_ignore_ascii_case("MB") { 1024.0 } else { 1.0 }))
}

async fn nvidia() -> Vec<Value> {
    sh("nvidia-smi", &["--query-gpu=name,memory.total", "--format=csv,noheader,nounits"])
        .await
        .lines()
        .map(|l| l.split(',').map(|x| x.trim().to_string()).collect::<Vec<_>>())
        .filter(|p| p.first().is_some_and(|n| !n.is_empty()))
        .map(|p| json!({ "name": p[0], "vramGb": p.get(1).and_then(|m| m.parse::<f64>().ok()).map(|m| round1(m / 1024.0)), "unified": false, "acceleration": "cuda" }))
        .collect()
}

/// Graphics adapters, best first. Every probe is optional — a missing tool just means "unknown".
pub async fn detect_gpus(platform: &str, arm: bool, mem_gb: f64) -> Vec<Value> {
    if platform == "darwin" {
        let out = sh("system_profiler", &["SPDisplaysDataType", "-json"]).await;
        let items: Vec<Value> = serde_json::from_str::<Value>(&out).ok().and_then(|j| j["SPDisplaysDataType"].as_array().cloned()).unwrap_or_default();
        // Apple silicon shares RAM with the GPU (Metal); Intel Macs report their discrete/integrated VRAM.
        let gpus: Vec<Value> = items
            .iter()
            .map(|g| {
                let apple = arm || crate::re!(r"(?i)apple").is_match(g["sppci_model"].as_str().unwrap_or(""));
                let mut name = vec![];
                if let Some(m) = g["sppci_model"].as_str() {
                    name.push(m.to_string());
                }
                if let Some(c) = g["sppci_cores"].as_str().or(g["sppci_cores"].as_i64().map(|_| "")).filter(|s| !s.is_empty()) {
                    name.push(format!("({c}-core GPU)"));
                }
                let name = if name.is_empty() { "GPU".to_string() } else { name.join(" ") };
                let vram = if apple { Some(round1(mem_gb)) } else { size_gb(if g["spdisplays_vram"].is_null() { &g["spdisplays_vram_shared"] } else { &g["spdisplays_vram"] }) };
                json!({ "name": name, "vramGb": vram, "unified": apple, "acceleration": if apple { "metal" } else { "none" } })
            })
            .collect();
        if !gpus.is_empty() {
            return gpus;
        }
        return if arm { vec![json!({ "name": "Apple silicon GPU", "vramGb": round1(mem_gb), "unified": true, "acceleration": "metal" })] } else { vec![] };
    }
    let nv = nvidia().await;
    if !nv.is_empty() {
        return nv;
    }
    if platform == "win32" {
        let out = sh("powershell.exe", &["-NoProfile", "-Command", "Get-CimInstance Win32_VideoController | Select-Object Name,AdapterRAM | ConvertTo-Json -Compress"]).await;
        let rows: Value = serde_json::from_str(&out).unwrap_or(Value::Null);
        let rows = if rows.is_array() { rows.as_array().cloned().unwrap_or_default() } else { vec![rows] };
        return rows
            .iter()
            .filter(|r| r["Name"].is_string())
            .map(|r| {
                let name = crate::util::js_str(&r["Name"]);
                let ram = r["AdapterRAM"].as_f64().unwrap_or(0.0);
                json!({ "name": name, "vramGb": if ram > 0.0 { Some(round1(ram / GB)) } else { None }, "unified": false,
                    "acceleration": if crate::re!(r"(?i)radeon|amd").is_match(&name) { "rocm" } else { "none" } })
            })
            .collect();
    }
    sh("lspci", &[])
        .await
        .lines()
        .filter(|l| crate::re!(r"(?i)VGA|3D controller|Display controller").is_match(l))
        .map(|l| {
            let name = crate::re!(r"(?i)^.*?:\s*(VGA compatible controller|3D controller|Display controller):\s*").replace(l, "").trim().to_string();
            let amd = crate::re!(r"(?i)amd|radeon").is_match(&name);
            json!({ "name": name, "vramGb": null, "unified": false, "acceleration": if amd { "rocm" } else { "none" } })
        })
        .collect()
}

/// Free / total bytes of the volume holding `dir` (where models are stored).
pub fn storage(dir: &Path) -> Option<Value> {
    let home = crate::util::home_dir();
    let mut p = dir.to_path_buf();
    while !p.exists() && p != home && p.parent().is_some() {
        p = p.parent().unwrap().to_path_buf();
    }
    let (free, total) = fs_space(&p)?;
    Some(json!({ "path": p.to_string_lossy(), "freeGb": round1(free / GB), "totalGb": round1(total / GB) }))
}

#[cfg(unix)]
fn fs_space(p: &Path) -> Option<(f64, f64)> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(p.as_os_str().as_bytes()).ok()?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
        return None;
    }
    Some((s.f_bavail as f64 * s.f_frsize as f64, s.f_blocks as f64 * s.f_frsize as f64))
}
#[cfg(not(unix))]
fn fs_space(p: &Path) -> Option<(f64, f64)> {
    let disks = sysinfo::Disks::new_with_refreshed_list();
    let d = disks.list().iter().filter(|d| p.starts_with(d.mount_point())).max_by_key(|d| d.mount_point().as_os_str().len())?;
    Some((d.available_space() as f64, d.total_space() as f64))
}

static CACHE: parking_lot::Mutex<Option<(i64, Value)>> = parking_lot::Mutex::new(None);

pub async fn detect_device(models_dir: &Path) -> Value {
    if let Some((at, info)) = CACHE.lock().clone() {
        if crate::util::now_ms() - at < 60_000 {
            let mut i = info;
            i["storage"] = storage(models_dir).unwrap_or(Value::Null);
            return i;
        }
    }
    let mut sys = sysinfo::System::new();
    sys.refresh_memory();
    sys.refresh_cpu_all();
    let mem_gb = round1(sys.total_memory() as f64 / GB);
    let arm = cfg!(target_arch = "aarch64");
    let platform = crate::config::platform();
    let cpu = sys.cpus().first().map(|c| c.brand().trim().to_string()).unwrap_or_else(|| "Unknown CPU".into());
    let info = json!({
        "platform": platform, "arch": if arm { "arm64" } else { "x64" }, "osVersion": sysinfo::System::kernel_version().unwrap_or_default(),
        "cpu": { "model": cpu, "cores": std::thread::available_parallelism().map(|n| n.get()).unwrap_or(sys.cpus().len()) },
        "memoryGb": mem_gb, "gpus": detect_gpus(platform, arm, mem_gb).await, "storage": storage(models_dir),
    });
    *CACHE.lock() = Some((crate::util::now_ms(), info.clone()));
    info
}

/// The local model ladder KOY recommends from (Qwen2.5-Coder, 4-bit): parameters (B) and download size (GB).
pub const LADDER: &[(&str, f64, f64)] = &[("qwen2.5-coder:32b", 32.0, 20.0), ("qwen2.5-coder:14b", 14.0, 9.0), ("qwen2.5-coder:7b", 7.0, 4.7), ("qwen2.5-coder:3b", 3.0, 1.9), ("qwen2.5-coder:1.5b", 1.5, 1.0)];
/// The same Ollama model, however it is written: `qwen2.5-coder:7b`, `registry.ollama.ai/library/qwen2.5-coder:7b`,
/// any case; `name` and `name:latest` are one model.
pub fn same_model(a: &str, b: &str) -> bool {
    let norm = |s: &str| {
        let s = s.trim().to_lowercase();
        let s = s.rsplit('/').next().unwrap_or(&s).to_string();
        if s.contains(':') { s } else { format!("{s}:latest") }
    };
    norm(a) == norm(b)
}
/// Memory one loaded model needs while answering (≈0.6 GB per billion params + 1.5 GB).
pub fn mem_need_gb(size_b: f64) -> f64 {
    size_b * 0.6 + 1.5
}
const DISK_HEADROOM_GB: f64 = 5.0;

/// What to run on this machine: the biggest model that fits the memory budget and the free disk, and how many runners.
pub fn recommend(d: &Value, installed: &[String]) -> Value {
    let mut reasons: Vec<String> = vec![];
    let mut warnings: Vec<String> = vec![];
    let mem = d["memoryGb"].as_f64().unwrap_or(0.0);
    let cores = d["cpu"]["cores"].as_f64().unwrap_or(1.0);
    let gpus = d["gpus"].as_array().cloned().unwrap_or_default();
    let unified = gpus.iter().find(|g| g["unified"] == true);
    let mut discrete: Vec<&Value> = gpus.iter().filter(|g| g["unified"] != true && g["acceleration"] != "none" && g["vramGb"].as_f64().unwrap_or(0.0) >= 4.0).collect();
    discrete.sort_by(|a, b| b["vramGb"].as_f64().unwrap_or(0.0).partial_cmp(&a["vramGb"].as_f64().unwrap_or(0.0)).unwrap());
    let fmt = |n: f64| if n.fract() == 0.0 { format!("{}", n as i64) } else { format!("{n}") };
    let (budget, gpu) = if let Some(u) = unified {
        let b = mem * 0.6;
        reasons.push(format!("{}: the GPU shares {} GB of memory, so about {} GB can hold models next to KOY IDE 2.", crate::util::js_str(&u["name"]), fmt(mem), fmt(round1(b))));
        (b, true)
    } else if let Some(g) = discrete.first() {
        let v = g["vramGb"].as_f64().unwrap_or(0.0);
        reasons.push(format!("{} with {} GB of video memory runs local models on the GPU.", crate::util::js_str(&g["name"]), fmt(v)));
        (v * 0.9, true)
    } else {
        warnings.push("No GPU acceleration found — local models run on the CPU and answer slowly. Cloud models will feel much faster.".into());
        (mem * 0.4, false)
    };
    let cap = if gpu { 32.0 } else if cores >= 8.0 { 7.0 } else { 3.0 }; // CPU inference beyond these sizes is too slow to be useful
    let free = d["storage"]["freeGb"].as_f64().unwrap_or(f64::INFINITY);
    if !d["storage"].is_null() && free < 10.0 {
        warnings.push(format!("Only {} GB free on {} — local models need several GB each.", fmt(free), crate::util::js_str(&d["storage"]["path"])));
    }
    if mem < 8.0 {
        warnings.push(format!("{} GB of RAM is tight for local models; use cloud models.", fmt(mem)));
    }
    // Shared memory also holds the model's context (KV cache) and the OS, so leave a quarter of the budget free there.
    let fit = if unified.is_some() { budget * 0.75 } else { budget };
    let pick = if mem < 8.0 { None } else { LADDER.iter().find(|(_, s, disk)| *s <= cap && mem_need_gb(*s) <= fit && disk + DISK_HEADROOM_GB <= free) };
    let runners = match pick {
        Some((_, s, _)) => 1f64.max((4f64).min((budget / mem_need_gb(*s)).floor()).min(if gpu { 1f64.max((cores / 4.0).floor()) } else { 1.0 })) as i64,
        None => 1,
    };
    // What is already installed: a coding model that fits means no download is needed (a bigger one is optional); one
    // that is installed but needs more memory than this machine has is worth knowing about.
    let has = |name: &str| installed.iter().any(|i| same_model(i, name));
    let fits = |size: f64| mem >= 8.0 && size <= cap && mem_need_gb(size) <= fit;
    let installed_fits: Vec<&str> = LADDER.iter().filter(|(n, size, _)| has(n) && fits(*size)).map(|(n, _, _)| *n).collect();
    let installed_too_big: Vec<&str> = LADDER.iter().filter(|(n, size, _)| has(n) && !fits(*size)).map(|(n, _, _)| *n).collect();
    for n in &installed_too_big {
        let size = LADDER.iter().find(|(x, _, _)| x == n).map(|(_, s, _)| *s).unwrap_or(0.0);
        warnings.push(format!("{n} is installed but needs about {} GB of memory to answer — more than this computer can give it, so it would be very slow.", fmt(round1(mem_need_gb(size)))));
    }
    let pick_installed = pick.is_some_and(|p| has(p.0));
    if let Some((name, s, disk)) = pick {
        if pick_installed {
            reasons.push(format!("{name} is already installed — the largest coding model that fits{}. No download needed.", if gpu { String::new() } else { format!(" comfortably on {} CPU cores", fmt(cores)) }));
        } else if let Some(best) = installed_fits.first() {
            reasons.push(format!("{best} is already installed and fits — no download needed. {name} ({} GB download) would fit too and gives better results.", fmt(*disk)));
        } else {
            reasons.push(format!("{name} ({} GB download) is the largest coding model that fits{}.", fmt(*disk), if gpu { String::new() } else { format!(" comfortably on {} CPU cores", fmt(cores)) }));
        }
        reasons.push(if runners > 1 {
            format!("{runners} agent tasks can run on local models at the same time ({} cores, ≈{} GB each).", fmt(cores), fmt(round1(mem_need_gb(*s))))
        } else {
            "One agent task at a time on local models; others wait their turn (cloud tasks still run in parallel).".into()
        });
    } else {
        reasons.push("This machine is better served by cloud models — add a model key (e.g. DeepSeek, Anthropic, OpenAI).".into());
    }
    let tier = match pick {
        None => "cloud",
        Some((_, s, _)) if *s >= 14.0 => "performance",
        Some((_, s, _)) if *s >= 7.0 => "standard",
        _ => "light",
    };
    let profile = if pick.is_none() { "fast" } else { "auto" };
    reasons.push(if profile == "auto" {
        "Routing: Auto — KOY picks the best model per task (local for simple edits, cloud for hard ones when a key is set).".into()
    } else {
        "Routing: Fast — cloud models first.".into()
    });
    json!({ "tier": tier, "localModel": pick.map(|p| p.0), "localModelInstalled": pick_installed,
        // A download is suggested (ticked) only when no installed coding model fits.
        "downloadSuggested": pick.is_some() && !pick_installed && installed_fits.is_empty(),
        "installedFits": installed_fits, "installedTooBig": installed_too_big,
        "downloadGb": if pick_installed { 0.0 } else { pick.map(|p| p.2).unwrap_or(0.0) }, "maxLocalRunners": runners, "routingProfile": profile, "acceleration": if gpu { "gpu" } else { "cpu" },
        "reasons": reasons, "warnings": warnings })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn mac(gb: f64) -> serde_json::Value {
        json!({ "platform": "darwin", "arch": "arm64", "osVersion": "25", "cpu": { "model": "Apple M3 Pro", "cores": 12 }, "storage": { "path": "/", "freeGb": 200, "totalGb": 500 },
            "memoryGb": gb, "gpus": [{ "name": "Apple M3 Pro", "vramGb": gb, "unified": true, "acceleration": "metal" }] })
    }
    fn has(v: &serde_json::Value, want: serde_json::Value) {
        for (k, x) in want.as_object().unwrap() {
            assert_eq!(&v[k], x, "{k} in {v}");
        }
    }
    #[test]
    fn sizes_the_local_model_and_runners() {
        has(&recommend(&mac(36.0), &[]), json!({ "tier": "performance", "localModel": "qwen2.5-coder:14b", "maxLocalRunners": 2, "routingProfile": "auto", "acceleration": "gpu" }));
        has(&recommend(&mac(16.0), &[]), json!({ "tier": "standard", "localModel": "qwen2.5-coder:7b", "maxLocalRunners": 1 }));
        assert_eq!(recommend(&mac(64.0), &[])["localModel"], "qwen2.5-coder:32b");
        assert_eq!(recommend(&mac(16.0), &["qwen2.5-coder:7b".into()])["localModelInstalled"], true);
    }
    #[test]
    fn knows_what_is_already_installed() {
        // Nothing installed: the best fit is suggested (ticked).
        has(&recommend(&mac(8.0), &[]), json!({ "localModel": "qwen2.5-coder:3b", "localModelInstalled": false, "downloadSuggested": true, "downloadGb": 1.9, "installedFits": [] }));
        // The recommended one is installed: no download.
        has(&recommend(&mac(8.0), &["registry.ollama.ai/library/qwen2.5-coder:3b".into()]), json!({ "localModelInstalled": true, "downloadSuggested": false, "downloadGb": 0.0 }));
        // A smaller one that fits is installed (and a bigger one that doesn't): no download suggested, a warning for the big one.
        let r = recommend(&mac(8.0), &["qwen2.5-coder:1.5b".into(), "Qwen2.5-Coder:7B".into()]);
        has(&r, json!({ "localModel": "qwen2.5-coder:3b", "localModelInstalled": false, "downloadSuggested": false, "installedFits": ["qwen2.5-coder:1.5b"], "installedTooBig": ["qwen2.5-coder:7b"] }));
        assert!(r["reasons"].to_string().contains("qwen2.5-coder:1.5b is already installed and fits — no download needed"));
        assert!(r["warnings"].to_string().contains("qwen2.5-coder:7b is installed but needs about 5.7 GB"));
        // Not a coding model of the ladder: doesn't count.
        has(&recommend(&mac(8.0), &["llama3:8b".into()]), json!({ "downloadSuggested": true, "installedFits": [] }));
        assert!(same_model("qwen2.5-coder", "qwen2.5-coder:latest") && !same_model("qwen2.5-coder:3b", "qwen2.5-coder:7b"));
    }
    #[test]
    fn discrete_gpus_and_cpu_only() {
        let mut pc = mac(32.0);
        pc["platform"] = json!("win32");
        pc["arch"] = json!("x64");
        pc["cpu"] = json!({ "model": "Ryzen 9", "cores": 16 });
        pc["gpus"] = json!([{ "name": "RTX 4090", "vramGb": 24, "unified": false, "acceleration": "cuda" }]);
        has(&recommend(&pc, &[]), json!({ "localModel": "qwen2.5-coder:32b", "acceleration": "gpu" }));
        pc["gpus"] = json!([]);
        let cpu = recommend(&pc, &[]);
        has(&cpu, json!({ "localModel": "qwen2.5-coder:7b", "maxLocalRunners": 1, "acceleration": "cpu" }));
        assert!(cpu["warnings"].to_string().contains("No GPU acceleration"));
    }
    #[test]
    fn cloud_models_when_ram_or_disk_is_short() {
        has(&recommend(&mac(4.0), &[]), json!({ "tier": "cloud", "localModel": null, "routingProfile": "fast" }));
        let mut full = mac(16.0);
        full["storage"] = json!({ "path": "/", "freeGb": 3, "totalGb": 256 });
        let r = recommend(&full, &[]);
        assert!(r["localModel"].is_null());
        assert!(r["warnings"].to_string().contains("3 GB free"), "{r}");
    }
}
