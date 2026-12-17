//! Autoscale: agent tasks scale with how busy this computer is (Settings → This computer, on by default).
//!
//! Every few seconds KOY reads the CPU and the free memory. While the computer stays busy — the CPU nearly full, or
//! little memory left — it lowers how many agent tasks may run at once, and pauses the task that started last back to
//! the queue ("Paused: the computer is busy …"; one every half minute, never the last one running). New tasks wait in
//! the queue while the limit is reached. Once the computer has room again, the limit rises one step at a time and the
//! queue starts moving: a paused task carries on in its own worktree, with the work it had done.

use crate::context::Ctx;
use crate::project::Rt;
use crate::util::now_ms;
use parking_lot::Mutex;
use serde_json::{json, Value};
use std::sync::LazyLock;
use std::time::Duration;

/// Busy: the CPU at or above this (%), or less memory free than `LOW_FREE_MEM` of it.
const HIGH_CPU: f64 = 90.0;
const LOW_FREE_MEM: f64 = 0.08;
/// Room again: the CPU below this (%), and at least `ROOMY_FREE_MEM` of the memory free.
const LOW_CPU: f64 = 70.0;
const ROOMY_FREE_MEM: f64 = 0.15;
/// How many samples in a row before acting (a sample every `EVERY`): busy for ~10 s, room for ~15 s.
const BUSY_SAMPLES: u32 = 2;
const ROOMY_SAMPLES: u32 = 3;
const EVERY: Duration = Duration::from_secs(5);
/// At most one task paused per this long, so the computer has time to settle.
const PAUSE_COOLDOWN_MS: i64 = 30_000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Load {
    /// CPU use, % of all cores.
    pub cpu: f64,
    /// Memory free (available), as a fraction of the total.
    pub free_mem: f64,
}
impl Load {
    fn busy(&self) -> bool {
        self.cpu >= HIGH_CPU || self.free_mem < LOW_FREE_MEM
    }
    fn roomy(&self) -> bool {
        self.cpu < LOW_CPU && self.free_mem >= ROOMY_FREE_MEM
    }
    fn describe(&self) -> String {
        format!("CPU {:.0}%, {:.0}% of memory free", self.cpu, self.free_mem * 100.0)
    }
}

struct State {
    sys: Option<sysinfo::System>,
    load: Option<Load>,
    /// A load the tests set (instead of reading the computer).
    fake: Option<Load>,
    /// How many agent tasks may run now; None = not limited yet (the most).
    limit: Option<usize>,
    busy: u32,
    roomy: u32,
    last_pause: i64,
}
static STATE: LazyLock<Mutex<State>> = LazyLock::new(|| Mutex::new(State { sys: None, load: None, fake: None, limit: None, busy: 0, roomy: 0, last_pause: 0 }));

/// The most agent tasks at once when the computer has room: one per core, at least 2, at most 16.
pub fn max_tasks() -> usize {
    std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(2, 16)
}
pub fn enabled(ctx: &Ctx) -> bool {
    ctx.global.read(|g| g.settings.autoscale != Some(false))
}
fn limit() -> usize {
    STATE.lock().limit.unwrap_or_else(max_tasks)
}

/// Agent tasks running now, in every open project: (project, task id, started at).
fn running(ctx: &Ctx) -> Vec<(Rt, String, String)> {
    let mut out = vec![];
    for rt in ctx.projects.all() {
        let live: Vec<String> = rt.runners.lock().keys().cloned().collect();
        let tasks: Vec<(String, String)> = rt.store.read(|d| d.tasks.iter().filter(|t| t.status == "running" && live.contains(&t.id)).map(|t| (t.id.clone(), t.started_at.clone().unwrap_or_default())).collect());
        out.extend(tasks.into_iter().map(|(id, at)| (rt.clone(), id, at)));
    }
    out
}

/// Why a queued task can't start yet (None: it may). Asked by the scheduler before it starts one.
pub fn wait_reason(ctx: &Ctx) -> Option<String> {
    if !enabled(ctx) {
        return None;
    }
    let (n, max) = (running(ctx).len(), limit());
    if n < max {
        return None;
    }
    let load = STATE.lock().load.map(|l| format!(" ({})", l.describe())).unwrap_or_default();
    Some(format!("Waiting for the computer: {n} agent task{} running, the most it has room for now{load} — starts when it frees up", if n == 1 { "" } else { "s" }))
}

fn read_load() -> Load {
    let mut s = STATE.lock();
    if let Some(f) = s.fake {
        return f;
    }
    let sys = s.sys.get_or_insert_with(|| {
        let mut x = sysinfo::System::new();
        x.refresh_cpu_usage();
        x
    });
    sys.refresh_cpu_usage();
    sys.refresh_memory();
    let total = sys.total_memory().max(1) as f64;
    Load { cpu: sys.global_cpu_usage() as f64, free_mem: sys.available_memory() as f64 / total }
}

/// One look at the computer, and what follows from it. Returns what it did (for the tests and the activity log).
pub fn step(ctx: &Ctx) -> Value {
    let load = read_load();
    let (busy, roomy) = {
        let mut s = STATE.lock();
        s.load = Some(load);
        if load.busy() {
            s.busy += 1;
            s.roomy = 0;
        } else if load.roomy() {
            s.roomy += 1;
            s.busy = 0;
        } else {
            s.busy = 0;
            s.roomy = 0;
        }
        (s.busy, s.roomy)
    };
    if !enabled(ctx) {
        STATE.lock().limit = None;
        return json!({ "action": "off" });
    }
    let now = running(ctx);
    if busy >= BUSY_SAMPLES {
        // Busy: no more than are running now, one fewer — but always one.
        let lower = now.len().saturating_sub(1).max(1);
        let mut s = STATE.lock();
        let next = s.limit.unwrap_or_else(max_tasks).min(lower).max(1);
        s.limit = Some(next);
        let can_pause = now.len() > next && now_ms() - s.last_pause >= PAUSE_COOLDOWN_MS;
        if can_pause {
            s.last_pause = now_ms();
        }
        drop(s);
        if can_pause {
            // The task that started last has done the least: it goes back to the queue.
            if let Some((rt, id, _)) = now.iter().max_by(|a, b| a.2.cmp(&b.2)) {
                crate::tasks::pause_for_load(ctx, rt, id, &format!("Paused: the computer is busy ({}) — it goes on when the computer has room", load.describe()));
                return json!({ "action": "paused", "taskId": id, "limit": next });
            }
        }
        if move_queue(ctx, now.len()) {
            return json!({ "action": "resumed", "limit": next });
        }
        return json!({ "action": "lowered", "limit": next });
    }
    if roomy >= ROOMY_SAMPLES {
        let mut s = STATE.lock();
        let cur = s.limit.unwrap_or_else(max_tasks);
        if cur < max_tasks() {
            s.limit = Some(cur + 1);
            s.roomy = 0;
            drop(s);
            for rt in ctx.projects.all() {
                crate::tasks::tick(ctx, &rt);
            }
            return json!({ "action": "raised", "limit": cur + 1 });
        }
    }
    if move_queue(ctx, now.len()) {
        return json!({ "action": "resumed", "limit": limit() });
    }
    json!({ "action": "none", "limit": limit() })
}

/// Room under the limit (a task finished, or none runs) while tasks wait for the computer: the queue moves now — not
/// only when the limit rises, which a computer that stays busy (little free memory) never lets happen.
fn move_queue(ctx: &Ctx, running: usize) -> bool {
    if running >= limit() || waiting(ctx) == 0 {
        return false;
    }
    for rt in ctx.projects.all() {
        crate::tasks::tick(ctx, &rt);
    }
    true
}

/// Tasks queued for the computer: waiting for room, or paused because it was busy.
fn waiting(ctx: &Ctx) -> usize {
    ctx.projects.all().iter().map(|rt| rt.store.read(|d| d.tasks.iter().filter(|t| t.status == "queued" && (t.next_action.starts_with("Waiting for the computer") || t.next_action.starts_with("Paused: the computer is busy"))).count())).sum()
}

/// What Settings and Tasks show.
pub fn status(ctx: &Ctx) -> Value {
    let load = STATE.lock().load;
    let waiting = waiting(ctx);
    json!({
        "enabled": enabled(ctx), "running": running(ctx).len(), "limit": limit(), "max": max_tasks(), "waiting": waiting,
        "cpu": load.map(|l| (l.cpu * 10.0).round() / 10.0), "freeMemory": load.map(|l| (l.free_mem * 1000.0).round() / 10.0),
    })
}

/// The tests set the load (None: read the computer again); `reset` also starts the limit over.
pub fn set_fake(load: Option<Load>, reset: bool) {
    let mut s = STATE.lock();
    s.fake = load;
    s.busy = 0;
    s.roomy = 0;
    if reset {
        s.last_pause = 0;
        s.limit = None;
    }
}

pub fn start(ctx: &Ctx) {
    // Sandbox runs (`npm run sandbox`) and test gateways (test hooks on, whatever KOY_ENV says) don't follow the real
    // machine — a busy computer (another build, little memory free) would hold other tests' tasks in the queue until
    // they time out — unless KOY_AUTOSCALE=1. The autoscale tests step it by hand with a fake load.
    let test_run = ctx.cfg.env == crate::config::KoyEnv::Sandbox || crate::test_hooks::enabled();
    if test_run && std::env::var("KOY_AUTOSCALE").as_deref() != Ok("1") {
        return;
    }
    let ctx = ctx.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(EVERY).await;
            // The tests step it by hand (a fake load).
            if STATE.lock().fake.is_none() {
                step(&ctx);
            }
        }
    });
}
