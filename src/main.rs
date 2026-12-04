//! memwatch — Linux /proc memory monitor with a live web dashboard.
//!
//! See AGENTS.md for rules and architecture. Build with `cargo build --release`.

mod procmem;
mod sampler;
mod server;

use sampler::{spawn_sampler, State, TargetSpec};
use std::sync::{Arc, Mutex};

fn main() {
    let args: Vec<String> = std::env::args().collect();

    let mut port: u16 = 8787;
    let mut interval_ms: u64 = 1000;
    let mut history_len: usize = 600;
    let mut exclude_self = true;
    let mut initial: Vec<(String, TargetSpec)> = Vec::new();

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--port" => {
                i += 1;
                port = args.get(i).and_then(|s| s.parse().ok()).unwrap_or(port);
            }
            "--interval" => {
                i += 1;
                interval_ms = args.get(i).and_then(|s| s.parse().ok()).unwrap_or(interval_ms);
            }
            "--history" => {
                i += 1;
                history_len = args.get(i).and_then(|s| s.parse().ok()).unwrap_or(history_len);
            }
            "--include-self" => exclude_self = false,
            "--pid" => {
                i += 1;
                if let Some(p) = args.get(i).and_then(|s| s.parse::<i32>().ok()) {
                    initial.push((format!("pid {p}"), TargetSpec::Pid(p)));
                }
            }
            "--name" => {
                i += 1;
                if let Some(n) = args.get(i) {
                    initial.push((n.clone(), TargetSpec::Name(n.clone())));
                }
            }
            "-h" | "--help" => {
                print_help();
                return;
            }
            other => eprintln!("memwatch: ignoring unknown arg: {other}"),
        }
        i += 1;
    }

    let mut state = State::new(interval_ms, history_len, exclude_self);
    for (label, spec) in initial {
        state.add_target(label, spec);
    }

    let shared = Arc::new(Mutex::new(state));
    spawn_sampler(shared.clone());

    let addr = format!("0.0.0.0:{port}");
    server::run(shared, &addr);
}

fn print_help() {
    println!(
        "memwatch — Linux /proc memory monitor with a web dashboard\n\
         \n\
         USAGE:\n\
         \u{20}   memwatch [OPTIONS]\n\
         \n\
         OPTIONS:\n\
         \u{20}   --port <PORT>        Dashboard port (default 8787)\n\
         \u{20}   --interval <MS>      Sampling interval in ms (default 1000)\n\
         \u{20}   --history <N>        Samples kept per target (default 600)\n\
         \u{20}   --pid <PID>          Watch a PID (repeatable)\n\
         \u{20}   --name <SUBSTR>      Watch processes whose comm/cmdline matches (repeatable)\n\
         \u{20}   --include-self       Allow name matches against memwatch itself\n\
         \u{20}   -h, --help           Show this help\n\
         \n\
         You can also add/remove targets live from the dashboard.\n\
         \n\
         EXAMPLE:\n\
         \u{20}   memwatch --name node --name php-fpm --pid 4242\n"
    );
}
