# Changelog

## 0.2.2

- Preserve paused-feed order and cap per-frame event processing to protect UI responsiveness.
- Tighten memory ceilings for the event queue, paused backlog, retained history, raw line buffering, and formatted output.
- Isolate process output and terminal status by session to prevent stale events after restart.
- Virtualize feed rendering, cache filtered indices until the feed/query/filter state changes, and refresh results immediately after filter/history controls change.
- Add Ctrl+F search focus and Esc query clearing shortcuts.
- Improve ANSI OSC/DCS stripping and add regression coverage for both terminators.
- Add copy-source support, timestamped exports with metadata, clearer export semantics, explicit startup/stopping states, lower idle repaint frequency, and a noninteractive default package command.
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
