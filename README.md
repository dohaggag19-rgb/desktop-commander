# Desktop Commander Console

A native Rust desktop application for viewing Desktop Commander agent output in a readable, searchable activity feed.

## Features

- Launch the Remote Desktop Commander agent from the app.
- Capture standard output and standard error in one readable timeline.
- Strip ANSI terminal control sequences.
- Detect common log levels and format simple JSON/MCP log records when possible.
- Search the visible log, pause/resume updates, clear the view, and export logs to a text file.
- Dark interface designed for long-running sessions.

## Important limitation

This app displays text emitted by the local agent process. Some AI tool calls and their terminal results may travel through the remote MCP service without being printed to the local process output. This viewer cannot show events that the agent does not emit. A future version could integrate with a supported activity API or an MCP proxy if the protocol and authentication flow are available.

## Requirements

- Windows 10/11
- Rust toolchain (stable) to build from source
- Node.js 22.12+ and npm/npx for the default Remote Desktop Commander launch command

## Build

```powershell
cargo build --release
```

Run the application:

```powershell
cargo run --release
```

## Usage

1. Open Desktop Commander Console.
2. Review the startup command in the header.
3. Click **Start agent** to launch `npx @wonderwhy-er/desktop-commander@latest remote`.
4. Pair/authenticate the agent in the browser if prompted.
5. Use the search field and pause control to inspect output at your own pace.
6. Click **Export** to save the currently captured feed as a text file.

The app does not execute arbitrary commands requested by the AI itself; it only starts the configured agent process and displays that process's output.

## License

MIT
