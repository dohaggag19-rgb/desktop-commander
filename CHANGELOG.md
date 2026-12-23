# Changelog

## 0.2.2

- Preserve paused-feed order and share one per-frame event-processing budget.
- Bound event queue capacity, paused backlog, retained history, raw line buffering, and formatted output size.
- Isolate process output and terminal status by session to prevent stale events after restart.
- Avoid repeated per-frame filter work by caching transport-noise classification and reusing visible indices and virtualizing rendered rows.
- Improve search clearing, copy feedback, process status wording, and command safety guidance.
- Add regression tests for ANSI handling, JSON formatting, queue pressure, oversized lines, session isolation, formatted-output bounds, and terminal status delivery.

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
