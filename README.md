# memwatch

A small **Rust web dashboard for monitoring process memory on Linux**. It samples
`/proc/<pid>/status` on an interval and shows, per watched target, current and
peak memory with a live comparison chart. Built to compare footprints of
different apps side by side (e.g. a Laravel/PHP service vs. Node.js), but it is
generic — point it at any PIDs or process names.

> Agents and contributors: read **[AGENTS.md](./AGENTS.md)** first.

## What it measures (OS-level, no app changes needed)

| Metric            | Source (`/proc/<pid>/status`) | Meaning                                  |
|-------------------|-------------------------------|------------------------------------------|
| RSS               | `VmRSS`                       | Current resident (physical) memory       |
| Peak RSS          | `VmHWM`                       | Highest resident memory seen             |
| Anon (heap-ish)   | `RssAnon`                     | Anonymous memory — closest OS heap proxy |
| Virtual           | `VmSize` / `VmPeak`           | Address-space size                       |
| Swap              | `VmSwap`                      | Swapped-out memory                       |

A **name** target aggregates every matching process (all `php-fpm` workers, a
Node cluster, etc.), so the numbers reflect the whole service.

> True runtime heap (`memory_get_peak_usage` in PHP, `heapUsed` in Node) needs an
> in-app hook — that's an optional item on the roadmap in AGENTS.md.

## Build

```bash
cargo build --release
```

## Run

```bash
./target/release/memwatch --name node --name php-fpm --pid 4242
# then open http://localhost:8787
```

Options: `--port`, `--interval <ms>`, `--history <n>`, `--pid`, `--name`,
`--include-self`. Targets can also be added/removed live from the dashboard.

## Status

Scaffolded. Not yet built or run — see the Changes log in AGENTS.md.

Linux only (requires `/proc`).
# memwatch-rust-native
