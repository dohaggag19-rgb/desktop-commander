# Desktop Commander Console

**Current version: 0.2.1**

A small native Rust/egui Windows desktop app that turns the text emitted by the Desktop Commander process into a cleaner, searchable activity feed.

## Version 0.2.1

- Pretty-print tool-call arguments as indented JSON instead of a dense single-line blob.
- Cache lowercase search text per event to reduce repeated string allocations during filtering.

## Version 0.2.0

- More readable MCP/JSON-RPC event labels, including tool names, call IDs, arguments, and text results where present.
- Optional raw-event details for inspecting the original source line.
- Bounded feed and pause queue to limit memory use during noisy sessions.
- ANSI escape-sequence removal and oversized-line truncation.
- More precise timestamps, visible/retained counters, and improved dark UI.
- Unit tests for ANSI stripping, JSON-RPC tool calls/results/errors, and long-line handling.
- CI now runs `cargo check`, `cargo test`, and a Windows release build.

## Important limitation

The app can only format events that are emitted to the local process's standard output or standard error. Desktop Commander or its remote transport may keep actual AI tool calls and command results inside the MCP connection without printing them locally. No log viewer can reconstruct events it never receives. If those events are absent, the next step is an authenticated MCP proxy or supported activity API, not more log formatting.

## Requirements

- Windows 10/11
- Node.js and npm/npx for the default agent command
- Rust stable only if building from source

## Build from source

```powershell
cargo test
cargo build --release
```

The executable is created at `target/release/desktop-commander-console.exe`.

## Use

1. Launch the app.
2. Review the configured agent startup command.
3. Click **Start** to launch it.
4. Use search, pause, and filters to inspect the output.
5. Select an event or double-click it to open raw details.
6. Export the retained feed when needed.

The default command is `npx.cmd @wonderwhy-er/desktop-commander@latest remote`. It is editable in the app. The app launches the configured process and displays its stdout/stderr; it does not grant itself independent access to the AI conversation or intercept remote traffic.

## Versioning

Versions follow semantic versioning. The current source version is defined in `Cargo.toml`. Release tags should use the form `v0.2.0`.

## License

MIT
