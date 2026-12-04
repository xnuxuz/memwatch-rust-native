//! Shared state, the Target/Sample data model, and the background sampling
//! thread. All memory values are **bytes**.

use crate::procmem::{find_pids_by_name, read_proc_mem};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// What a target watches: a single PID, or a name substring matching possibly
/// many processes.
#[derive(Clone, serde::Serialize)]
#[serde(tag = "kind", content = "value", rename_all = "lowercase")]
pub enum TargetSpec {
    Pid(i32),
    Name(String),
}

/// One point in a target's history: aggregated memory across all matched PIDs.
#[derive(Clone, serde::Serialize)]
pub struct Sample {
    /// Milliseconds since the Unix epoch.
    pub ts: u128,
    pub proc_count: usize,
    pub pids: Vec<i32>,
    pub rss: u64,
    pub hwm: u64,
    pub vpeak: u64,
    pub vsize: u64,
    pub swap: u64,
    pub anon: u64,
    pub file: u64,
}

/// A watched target plus its rolling history and observed peaks.
#[derive(Clone, serde::Serialize)]
pub struct Target {
    pub id: u64,
    pub label: String,
    pub spec: TargetSpec,
    /// Highest aggregate RSS memwatch itself has observed.
    pub peak_rss: u64,
    /// Highest aggregate anonymous (heap-ish) memory observed.
    pub peak_anon: u64,
    pub history: VecDeque<Sample>,
}

pub struct State {
    pub interval_ms: u64,
    pub history_len: usize,
    pub exclude_self: bool,
    pub next_id: u64,
    pub targets: Vec<Target>,
}

pub type Shared = Arc<Mutex<State>>;

impl State {
    pub fn new(interval_ms: u64, history_len: usize, exclude_self: bool) -> Self {
        State {
            interval_ms,
            history_len,
            exclude_self,
            next_id: 1,
            targets: Vec::new(),
        }
    }

    pub fn add_target(&mut self, label: String, spec: TargetSpec) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.targets.push(Target {
            id,
            label,
            spec,
            peak_rss: 0,
            peak_anon: 0,
            history: VecDeque::new(),
        });
        id
    }

    pub fn remove_target(&mut self, id: u64) -> bool {
        let before = self.targets.len();
        self.targets.retain(|t| t.id != id);
        self.targets.len() != before
    }
}

pub fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

/// Spawn the sampling thread. It copies target specs out of the lock, samples
/// `/proc` without holding the lock, then re-takes the lock to append results.
pub fn spawn_sampler(shared: Shared) {
    std::thread::spawn(move || loop {
        let (interval, history_len, exclude_self, specs) = {
            let st = shared.lock().unwrap();
            let specs: Vec<(u64, TargetSpec)> =
                st.targets.iter().map(|t| (t.id, t.spec.clone())).collect();
            (st.interval_ms, st.history_len, st.exclude_self, specs)
        };

        let mut results: Vec<(u64, Sample)> = Vec::with_capacity(specs.len());
        for (id, spec) in specs {
            let pids = match &spec {
                TargetSpec::Pid(p) => vec![*p],
                TargetSpec::Name(n) => find_pids_by_name(n, exclude_self),
            };
            let mut s = Sample {
                ts: now_ms(),
                proc_count: 0,
                pids: Vec::new(),
                rss: 0,
                hwm: 0,
                vpeak: 0,
                vsize: 0,
                swap: 0,
                anon: 0,
                file: 0,
            };
            for pid in pids {
                if let Some(m) = read_proc_mem(pid) {
                    s.pids.push(pid);
                    s.rss += m.vm_rss;
                    s.hwm += m.vm_hwm;
                    s.vpeak += m.vm_peak;
                    s.vsize += m.vm_size;
                    s.swap += m.vm_swap;
                    s.anon += m.rss_anon;
                    s.file += m.rss_file;
                }
            }
            s.proc_count = s.pids.len();
            results.push((id, s));
        }

        {
            let mut st = shared.lock().unwrap();
            let hl = history_len.max(1);
            for (id, s) in results {
                if let Some(t) = st.targets.iter_mut().find(|t| t.id == id) {
                    t.peak_rss = t.peak_rss.max(s.rss);
                    t.peak_anon = t.peak_anon.max(s.anon);
                    t.history.push_back(s);
                    while t.history.len() > hl {
                        t.history.pop_front();
                    }
                }
            }
        }

        std::thread::sleep(Duration::from_millis(interval.max(100)));
    });
}
