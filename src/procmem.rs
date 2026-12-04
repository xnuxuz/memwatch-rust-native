//! Linux `/proc` parsing and process discovery.
//!
//! This is the ONLY OS-specific file. Everything else works in bytes and does
//! not know where the numbers came from. A future macOS/Windows backend can be
//! slotted in behind the same two functions: `read_proc_mem` and
//! `find_pids_by_name`.
//!
//! Safety/privacy: we only read the aggregate size counters from
//! `/proc/<pid>/status` and the command name/line for matching. We never touch
//! `/proc/<pid>/mem` or `/proc/<pid>/environ`. Every read fails soft because a
//! process can exit between discovery and sampling.

use std::fs;
use std::io::Read;

/// Memory counters for a single process, in **bytes**.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct ProcMem {
    pub pid: i32,
    pub comm: String,
    /// Current resident set size (VmRSS).
    pub vm_rss: u64,
    /// Peak resident set size the kernel has observed (VmHWM).
    pub vm_hwm: u64,
    /// Peak virtual memory size (VmPeak).
    pub vm_peak: u64,
    /// Current virtual memory size (VmSize).
    pub vm_size: u64,
    /// Swapped-out memory (VmSwap).
    pub vm_swap: u64,
    /// Anonymous resident memory (RssAnon) — heap/stack, our "heap-ish" proxy.
    pub rss_anon: u64,
    /// File-backed resident memory (RssFile).
    pub rss_file: u64,
    /// Shared resident memory (RssShmem).
    pub rss_shmem: u64,
}

/// Read memory counters for one PID. Returns `None` if the process is gone or
/// unreadable (e.g. permission denied, exited mid-read).
pub fn read_proc_mem(pid: i32) -> Option<ProcMem> {
    let content = fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let mut m = ProcMem {
        pid,
        ..Default::default()
    };
    for line in content.lines() {
        if let Some(rest) = line.strip_prefix("Name:") {
            m.comm = rest.trim().to_string();
            continue;
        }
        let mut parts = line.split_whitespace();
        let key = parts.next().unwrap_or("");
        let field = match key {
            "VmRSS:" => &mut m.vm_rss,
            "VmHWM:" => &mut m.vm_hwm,
            "VmPeak:" => &mut m.vm_peak,
            "VmSize:" => &mut m.vm_size,
            "VmSwap:" => &mut m.vm_swap,
            "RssAnon:" => &mut m.rss_anon,
            "RssFile:" => &mut m.rss_file,
            "RssShmem:" => &mut m.rss_shmem,
            _ => continue,
        };
        // Values are reported in kB; convert to bytes.
        *field = parts
            .next()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0)
            .saturating_mul(1024);
    }
    Some(m)
}

/// Find all PIDs whose command name or full command line contains `needle`
/// (case-insensitive). Optionally excludes our own PID so a `--name memwatch`
/// target does not match the monitor itself.
pub fn find_pids_by_name(needle: &str, exclude_self: bool) -> Vec<i32> {
    let me = std::process::id() as i32;
    let needle_lc = needle.to_lowercase();
    let mut out = Vec::new();

    let Ok(entries) = fs::read_dir("/proc") else {
        return out;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let Ok(pid) = name.parse::<i32>() else { continue };
        if exclude_self && pid == me {
            continue;
        }
        if proc_matches(pid, &needle_lc) {
            out.push(pid);
        }
    }
    out.sort_unstable();
    out
}

fn proc_matches(pid: i32, needle_lc: &str) -> bool {
    // `comm` is the (possibly truncated, 15-char) command name.
    if let Ok(comm) = fs::read_to_string(format!("/proc/{pid}/comm")) {
        if comm.trim().to_lowercase().contains(needle_lc) {
            return true;
        }
    }
    // `cmdline` is the full, NUL-separated argv — lets us match e.g. the script
    // a `node` or `php` process is running, not just the interpreter name.
    if let Ok(mut f) = fs::File::open(format!("/proc/{pid}/cmdline")) {
        let mut buf = Vec::new();
        if f.read_to_end(&mut buf).is_ok() {
            let joined = String::from_utf8_lossy(&buf)
                .replace('\0', " ")
                .to_lowercase();
            if joined.contains(needle_lc) {
                return true;
            }
        }
    }
    false
}

/// Full command line (NUL-separated argv joined with spaces). Falls back to
/// `[comm]` for kernel threads / processes with an empty cmdline.
pub fn read_cmdline(pid: i32) -> String {
    if let Ok(buf) = fs::read(format!("/proc/{pid}/cmdline")) {
        let s = String::from_utf8_lossy(&buf).replace('\0', " ");
        let s = s.trim().to_string();
        if !s.is_empty() {
            return s;
        }
    }
    fs::read_to_string(format!("/proc/{pid}/comm"))
        .map(|c| format!("[{}]", c.trim()))
        .unwrap_or_default()
}

/// A process's memory counters plus its command line, for the explorer and the
/// per-PID detail view.
#[derive(Debug, Clone, serde::Serialize)]
pub struct ProcDetail {
    #[serde(flatten)]
    pub mem: ProcMem,
    pub cmdline: String,
}

pub fn read_proc_detail(pid: i32) -> Option<ProcDetail> {
    let mem = read_proc_mem(pid)?;
    let cmdline = read_cmdline(pid);
    Some(ProcDetail { mem, cmdline })
}

/// Every process on the machine, sorted by current RSS (largest first). Used by
/// the "Explorer" so the user never has to know a PID up front.
pub fn list_processes() -> Vec<ProcDetail> {
    let mut out = Vec::new();
    if let Ok(entries) = fs::read_dir("/proc") {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let Ok(pid) = name.parse::<i32>() else { continue };
            if let Some(d) = read_proc_detail(pid) {
                out.push(d);
            }
        }
    }
    out.sort_by(|a, b| b.mem.vm_rss.cmp(&a.mem.vm_rss));
    out
}

/// Host/device specifications and overall resource usage, in **bytes** (memory)
/// and seconds (uptime). Includes memwatch's own footprint.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct SystemInfo {
    pub hostname: String,
    pub cpu_model: String,
    pub cpu_cores: usize,
    pub mem_total: u64,
    pub mem_free: u64,
    pub mem_available: u64,
    pub mem_used: u64,
    pub buffers: u64,
    pub cached: u64,
    pub swap_total: u64,
    pub swap_free: u64,
    pub swap_used: u64,
    pub load1: f64,
    pub load5: f64,
    pub load15: f64,
    pub uptime_s: u64,
    pub procs_total: usize,
    pub self_pid: i32,
    pub self_rss: u64,
    pub self_anon: u64,
}

pub fn read_system_info() -> SystemInfo {
    let mut si = SystemInfo::default();

    if let Ok(mi) = fs::read_to_string("/proc/meminfo") {
        for line in mi.lines() {
            let mut parts = line.split_whitespace();
            let key = parts.next().unwrap_or("");
            let val = parts
                .next()
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0)
                .saturating_mul(1024);
            match key {
                "MemTotal:" => si.mem_total = val,
                "MemFree:" => si.mem_free = val,
                "MemAvailable:" => si.mem_available = val,
                "Buffers:" => si.buffers = val,
                "Cached:" => si.cached = val,
                "SwapTotal:" => si.swap_total = val,
                "SwapFree:" => si.swap_free = val,
                _ => {}
            }
        }
    }
    si.mem_used = si.mem_total.saturating_sub(si.mem_available);
    si.swap_used = si.swap_total.saturating_sub(si.swap_free);

    if let Ok(ci) = fs::read_to_string("/proc/cpuinfo") {
        for line in ci.lines() {
            if line.starts_with("processor") {
                si.cpu_cores += 1;
            } else if si.cpu_model.is_empty()
                && (line.starts_with("model name")
                    || line.starts_with("Model")
                    || line.starts_with("Hardware"))
            {
                if let Some((_, v)) = line.split_once(':') {
                    si.cpu_model = v.trim().to_string();
                }
            }
        }
    }

    if let Ok(la) = fs::read_to_string("/proc/loadavg") {
        let mut p = la.split_whitespace();
        si.load1 = p.next().and_then(|s| s.parse().ok()).unwrap_or(0.0);
        si.load5 = p.next().and_then(|s| s.parse().ok()).unwrap_or(0.0);
        si.load15 = p.next().and_then(|s| s.parse().ok()).unwrap_or(0.0);
    }

    if let Ok(up) = fs::read_to_string("/proc/uptime") {
        si.uptime_s = up
            .split_whitespace()
            .next()
            .and_then(|s| s.parse::<f64>().ok())
            .unwrap_or(0.0) as u64;
    }

    si.hostname = fs::read_to_string("/proc/sys/kernel/hostname")
        .map(|s| s.trim().to_string())
        .unwrap_or_default();

    si.procs_total = list_pid_count();

    let me = std::process::id() as i32;
    si.self_pid = me;
    if let Some(m) = read_proc_mem(me) {
        si.self_rss = m.vm_rss;
        si.self_anon = m.rss_anon;
    }

    si
}

fn list_pid_count() -> usize {
    let mut n = 0;
    if let Ok(entries) = fs::read_dir("/proc") {
        for e in entries.flatten() {
            if let Some(name) = e.file_name().to_str() {
                if !name.is_empty() && name.bytes().all(|b| b.is_ascii_digit()) {
                    n += 1;
                }
            }
        }
    }
    n
}
