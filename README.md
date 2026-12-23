# Desktop Commander Console

**Current version: 0.2.2**

A small native Rust/egui Windows desktop application that turns output emitted by a Desktop Commander process into a cleaner, searchable activity feed.

## Version 0.2.2

- Drain paused output before newer events on resume and cap per-frame processing to keep the interface responsive.
- Bound the event channel, paused backlog, retained history, raw line buffering, and formatted output; use lower defaults to limit memory use.
- Read stdout/stderr incrementally so a single oversized line cannot allocate an unbounded buffer.
- Isolate process events by session so late output from an older process cannot contaminate a restarted session.
- Virtualize feed rows and reuse cached search/noise data to reduce rendering and filtering work.
- Keep selected-event indexing stable as retained history is evicted and refresh filtering immediately after control changes.
- Show distinct starting, running, stopping, and stopped states; clarify that stdin is disabled.
- Support copying visible results and the selected cleaned source line; label export as exporting all retained entries.
- Count capture drops separately from retained/paused history evictions.
- Add regression tests for ANSI handling, JSON formatting, queue pressure, oversized lines, session isolation, formatted-output bounds, and terminal status delivery.

## Version 0.2.1

- Pretty-print tool-call arguments as indented JSON.
- Cache lowercase search text per event to reduce repeated string allocations during filtering.

## Version 0.2.0

- Format MCP/JSON-RPC event labels, including tool names, call IDs, arguments, and text results where present.
- Inspect the cleaned source line on demand.
- Bound the retained feed and paused queue.
- Remove ANSI escape sequences and truncate oversized lines.
- Show timestamps and retained/visible counters.
- Include unit tests for ANSI stripping, JSON-RPC tool calls/results/errors, and long-line handling.

## Important limitation

The application can only format events emitted to the local process's standard output or standard error. Desktop Commander or its remote transport may keep AI tool calls and command results inside the MCP connection without printing them locally. A log viewer cannot reconstruct events it never receives. If those events are absent, investigate an authenticated MCP proxy or a supported activity API rather than adding more log-formatting rules.

## Requirements

- Windows 10 or 11
- Node.js and npm/npx for the default agent command
- Rust stable only when building from source

## Build from source

Run these commands from the repository root in PowerShell:

```powershell
cargo check --all-targets
cargo test
cargo build --release
```

The executable is created at `target/release/desktop-commander-console.exe`.

## Use

1. Launch the application.
2. Review the configured startup command.
3. Select **Start** to launch the process.
4. Use search, pause, and filters to inspect output. Press **Ctrl+F** to focus search and **Esc** to clear the current query. Filter results are cached until the feed or filter settings change. The feed is virtualized so only visible rows are rendered.
5. Select an event or double-click it to open cleaned source details; the source view removes ANSI control sequences and is bounded to avoid excessive memory use.
6. Use **Copy visible** for the current filter, **Copy source** for a selected entry, or **Export all** to write the retained feed.

The default command is `npx.cmd --yes @wonderwhy-er/desktop-commander@latest remote`; `--yes` prevents an interactive package-install confirmation from blocking the captured process. It is editable in the application. The app launches the configured process and displays its stdout/stderr; it does not independently access the AI conversation or intercept remote traffic.

When output exceeds queue capacity, some lines may be dropped to avoid blocking the reader threads. The application reports those capture drops separately from older entries evicted from its retained history.

## Versioning

Versions follow semantic versioning. The current source version is defined in `Cargo.toml`. Release tags should use the form `v0.2.2`.

## License

MIT
