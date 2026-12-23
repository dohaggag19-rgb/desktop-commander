# Changelog

## 0.2.2

- Drain paused output before newer events on resume to preserve event order.
- Bound the inter-thread output channel to reduce unbounded memory growth during bursts.
- Share a single per-frame drain budget between queued and incoming events.
- Clear paused backlog when clearing the visible feed.
- Keep raw-event selection aligned as old retained lines are evicted.
- Add regression tests for terminal escape handling and nested JSON results.

## 0.2.1

- Pretty-print MCP tool arguments as indented JSON.
- Cache searchable event text for faster repeated filtering.

## 0.2.0

- Improved MCP/JSON-RPC tool-call and result formatting.
- Added raw-event detail view.
- Bounded event queues and line length for more predictable memory use.
- Improved ANSI escape handling and millisecond timestamps.
- Added unit tests and expanded CI checks.
- Refined spacing, typography, status, and counters.

## 0.1.0

- Initial native Rust activity viewer.
- Captured stdout/stderr, basic severity detection, search, pause, export, and copy.
