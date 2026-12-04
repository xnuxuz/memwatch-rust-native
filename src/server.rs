//! Blocking HTTP server (tiny_http) exposing the dashboard and JSON API.
//!
//! API contract (see AGENTS.md §3 before changing):
//!   GET  /                   -> dashboard HTML
//!   GET  /api/state          -> { interval_ms, history_len, targets: [...] }
//!   POST /api/targets        -> { "name": "node" } | { "pid": 1234, "label"? }
//!   POST /api/targets/remove -> { "id": <u64> }
//! All memory values are bytes.

use crate::sampler::{Shared, State, TargetSpec};
use tiny_http::{Header, Method, Request, Response, Server};

pub fn run(shared: Shared, addr: &str) {
    let server = match Server::http(addr) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("memwatch: failed to bind {addr}: {e}");
            std::process::exit(1);
        }
    };
    println!("memwatch dashboard listening on http://{addr}");

    for mut req in server.incoming_requests() {
        let url = req.url().to_string();
        let path = url.split('?').next().unwrap_or("").to_string();
        let method = req.method().clone();

        match (&method, path.as_str()) {
            (Method::Get, "/") | (Method::Get, "/index.html") => {
                let html = include_str!("web/index.html");
                let header =
                    Header::from_bytes(&b"Content-Type"[..], &b"text/html; charset=utf-8"[..])
                        .unwrap();
                let _ = req.respond(Response::from_string(html).with_header(header));
            }
            (Method::Get, "/api/state") => {
                let body = {
                    let st = shared.lock().unwrap();
                    build_state_json(&st)
                };
                respond_json(req, 200, body);
            }
            (Method::Get, "/api/system") => {
                let si = crate::procmem::read_system_info();
                respond_json(
                    req,
                    200,
                    serde_json::to_string(&si).unwrap_or_else(|_| "{}".to_string()),
                );
            }
            (Method::Get, "/api/processes") => {
                let limit = query_param(&url, "limit")
                    .and_then(|s| s.parse::<usize>().ok())
                    .unwrap_or(150);
                let filter = query_param(&url, "q").unwrap_or_default().to_lowercase();
                let mut procs = crate::procmem::list_processes();
                if !filter.is_empty() {
                    procs.retain(|d| {
                        d.mem.comm.to_lowercase().contains(&filter)
                            || d.cmdline.to_lowercase().contains(&filter)
                    });
                }
                let total = procs.len();
                procs.truncate(limit);
                let body = serde_json::json!({
                    "procs": procs,
                    "shown": procs.len(),
                    "total": total,
                })
                .to_string();
                respond_json(req, 200, body);
            }
            (Method::Get, "/api/inspect") => {
                inspect_target(req, &shared, &url);
            }
            (Method::Post, "/api/targets") => {
                add_target(req, &shared);
            }
            (Method::Post, "/api/targets/remove") => {
                let body = read_body(&mut req);
                let v: serde_json::Value =
                    serde_json::from_str(&body).unwrap_or(serde_json::Value::Null);
                let id = v.get("id").and_then(|x| x.as_u64()).unwrap_or(0);
                let ok = shared.lock().unwrap().remove_target(id);
                respond_json(req, if ok { 200 } else { 404 }, format!("{{\"removed\":{ok}}}"));
            }
            _ => respond_json(req, 404, "{\"error\":\"not found\"}".to_string()),
        }
    }
}

fn add_target(mut req: Request, shared: &Shared) {
    let body = read_body(&mut req);
    let v: serde_json::Value = match serde_json::from_str(&body) {
        Ok(v) => v,
        Err(e) => {
            respond_json(req, 400, format!("{{\"error\":{}}}", json_str(&e.to_string())));
            return;
        }
    };

    let label = v
        .get("label")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();

    let (spec, label) = if let Some(pid) = v.get("pid").and_then(|x| x.as_i64()) {
        let label = if label.is_empty() {
            format!("pid {pid}")
        } else {
            label
        };
        (TargetSpec::Pid(pid as i32), label)
    } else if let Some(name) = v.get("name").and_then(|x| x.as_str()) {
        if name.trim().is_empty() {
            respond_json(req, 400, "{\"error\":\"empty name\"}".to_string());
            return;
        }
        let label = if label.is_empty() {
            name.to_string()
        } else {
            label
        };
        (TargetSpec::Name(name.to_string()), label)
    } else {
        respond_json(req, 400, "{\"error\":\"need pid or name\"}".to_string());
        return;
    };

    let id = shared.lock().unwrap().add_target(label, spec);
    respond_json(req, 200, format!("{{\"id\":{id}}}"));
}

/// Live per-PID breakdown for one target, plus its stored history and peaks.
/// Re-resolves name targets on the spot so you see exactly which PIDs match now.
fn inspect_target(req: Request, shared: &Shared, url: &str) {
    let id = query_param(url, "id")
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);

    let found = {
        let st = shared.lock().unwrap();
        st.targets.iter().find(|t| t.id == id).map(|t| {
            (
                t.label.clone(),
                t.spec.clone(),
                t.peak_rss,
                t.peak_anon,
                t.history.clone(),
                st.exclude_self,
            )
        })
    };

    let Some((label, spec, peak_rss, peak_anon, history, exclude_self)) = found else {
        respond_json(req, 404, "{\"error\":\"no such target\"}".to_string());
        return;
    };

    let pids = match &spec {
        TargetSpec::Pid(p) => vec![*p],
        TargetSpec::Name(n) => crate::procmem::find_pids_by_name(n, exclude_self),
    };
    let procs: Vec<_> = pids
        .iter()
        .filter_map(|p| crate::procmem::read_proc_detail(*p))
        .collect();

    let body = serde_json::json!({
        "id": id,
        "label": label,
        "spec": spec,
        "peak_rss": peak_rss,
        "peak_anon": peak_anon,
        "procs": procs,
        "history": history,
    })
    .to_string();
    respond_json(req, 200, body);
}

/// Minimal URL query extractor (`?key=value&...`) with percent/`+` decoding.
fn query_param(url: &str, key: &str) -> Option<String> {
    let q = url.split('?').nth(1)?;
    for pair in q.split('&') {
        let mut it = pair.splitn(2, '=');
        if it.next()? == key {
            return Some(urldecode(it.next().unwrap_or("")));
        }
    }
    None
}

fn urldecode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                match (hexval(bytes[i + 1]), hexval(bytes[i + 2])) {
                    (Some(h), Some(l)) => {
                        out.push(h * 16 + l);
                        i += 3;
                    }
                    _ => {
                        out.push(b'%');
                        i += 1;
                    }
                }
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

fn hexval(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn read_body(req: &mut Request) -> String {
    let mut body = String::new();
    let _ = req.as_reader().read_to_string(&mut body);
    body
}

fn build_state_json(st: &State) -> String {
    let obj = serde_json::json!({
        "interval_ms": st.interval_ms,
        "history_len": st.history_len,
        "targets": st.targets,
    });
    obj.to_string()
}

fn json_str(s: &str) -> String {
    serde_json::Value::String(s.to_string()).to_string()
}

fn respond_json(req: Request, status: u16, body: String) {
    let header =
        Header::from_bytes(&b"Content-Type"[..], &b"application/json; charset=utf-8"[..]).unwrap();
    let resp = Response::from_string(body)
        .with_status_code(status)
        .with_header(header);
    let _ = req.respond(resp);
}
