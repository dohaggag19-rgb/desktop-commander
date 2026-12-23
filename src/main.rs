use chrono::Local;
use eframe::egui::{self, Align, Color32, FontId, RichText, ScrollArea, Stroke, TextStyle, Vec2};
use serde_json::Value;
use std::collections::VecDeque;
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread;
use std::time::Duration;

const MAX_LINES: usize = 12_000;
const BG: Color32 = Color32::from_rgb(13, 17, 26);
const PANEL: Color32 = Color32::from_rgb(20, 27, 39);
const CARD: Color32 = Color32::from_rgb(25, 34, 48);
const MUTED: Color32 = Color32::from_rgb(145, 158, 178);
const TEXT: Color32 = Color32::from_rgb(230, 237, 247);
const BLUE: Color32 = Color32::from_rgb(105, 167, 255);
const GREEN: Color32 = Color32::from_rgb(88, 205, 151);
const YELLOW: Color32 = Color32::from_rgb(245, 190, 91);
const RED: Color32 = Color32::from_rgb(255, 112, 123);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Severity { Info, Success, Warning, Error, Debug, Output }

impl Severity {
    fn label(self) -> &'static str {
        match self { Self::Info => "INFO", Self::Success => "OK", Self::Warning => "WARN", Self::Error => "ERROR", Self::Debug => "DEBUG", Self::Output => "OUTPUT" }
    }
    fn color(self) -> Color32 {
        match self { Self::Info => BLUE, Self::Success => GREEN, Self::Warning => YELLOW, Self::Error => RED, Self::Debug => MUTED, Self::Output => TEXT }
    }
}

struct LogLine {
    time: String,
    stream: String,
    severity: Severity,
    text: String,
}

enum Event {
    Line { stream: String, text: String },
    Status(String),
    Exited(String),
}

enum Control { Stop }

struct ConsoleApp {
    events_tx: Sender<Event>,
    events_rx: Receiver<Event>,
    control_tx: Option<Sender<Control>>,
    worker: Option<thread::JoinHandle<()>>,
    lines: VecDeque<LogLine>,
    pending_lines: VecDeque<(String, String)>,
    startup_command: String,
    search: String,
    status: String,
    running: bool,
    paused: bool,
    follow: bool,
    show_debug: bool,
    show_protocol_noise: bool,
    total_received: u64,
}

impl Default for ConsoleApp {
    fn default() -> Self {
        let (events_tx, events_rx) = mpsc::channel();
        Self {
            events_tx, events_rx, control_tx: None, worker: None,
            lines: VecDeque::new(),
            pending_lines: VecDeque::new(),
            startup_command: "npx.cmd @wonderwhy-er/desktop-commander@latest remote".to_owned(),
            search: String::new(),
            status: "Ready — agent not running".to_owned(),
            running: false, paused: false, follow: true,
            show_debug: false, show_protocol_noise: false, total_received: 0,
        }
    }
}

impl ConsoleApp {
    fn start(&mut self) {
        if self.running { return; }
        let command = self.startup_command.trim().to_owned();
        if command.is_empty() {
            self.status = "Enter an agent startup command first.".to_owned();
            return;
        }
        let (control_tx, control_rx) = mpsc::channel();
        let events_tx = self.events_tx.clone();
        self.status = "Starting agent…".to_owned();
        self.running = true;
        self.control_tx = Some(control_tx);
        self.worker = Some(thread::spawn(move || run_agent(command, events_tx, control_rx)));
    }

    fn stop(&mut self) {
        if let Some(tx) = &self.control_tx { let _ = tx.send(Control::Stop); }
        self.status = "Stopping agent…".to_owned();
    }

    fn drain_events(&mut self) {
        if !self.paused {
            for _ in 0..500 {
                if let Some((stream, text)) = self.pending_lines.pop_front() {
                    self.accept_line(stream, text);
                } else {
                    break;
                }
            }
        }
        loop {
            match self.events_rx.try_recv() {
                Ok(Event::Line { stream, text }) => {
                    if self.paused {
                        self.pending_lines.push_back((stream, text));
                        while self.pending_lines.len() > MAX_LINES { self.pending_lines.pop_front(); }
                    } else {
                        self.accept_line(stream, text);
                    }
                }
                Ok(Event::Status(s)) => self.status = s,
                Ok(Event::Exited(s)) => {
                    self.status = s;
                    self.running = false;
                    self.control_tx = None;
                    self.worker = None;
                }
                Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => break,
            }
        }
    }

    fn accept_line(&mut self, stream: String, raw_text: String) {
        self.total_received = self.total_received.saturating_add(1);
        let clean = strip_ansi(&raw_text);
        if clean.trim().is_empty() { return; }
        let (severity, text) = classify_and_format(&clean, &stream);
        self.lines.push_back(LogLine {
            time: Local::now().format("%H:%M:%S").to_string(),
            stream, severity, text,
        });
        while self.lines.len() > MAX_LINES { self.lines.pop_front(); }
    }

    fn export(&mut self) {
        let mut output = String::new();
        for line in &self.lines {
            output.push_str(&format!("{} [{}] [{}] {}\n", line.time, line.stream, line.severity.label(), line.text));
        }
        match std::fs::write("desktop-commander-console.log", output) {
            Ok(()) => self.status = "Exported to desktop-commander-console.log in the current working directory.".to_owned(),
            Err(e) => self.status = format!("Export failed: {e}"),
        }
    }

    fn visible_count(&self) -> usize {
        self.lines.iter().filter(|l| self.matches(l)).count()
    }

    fn matches(&self, line: &LogLine) -> bool {
        if !self.show_debug && line.severity == Severity::Debug { return false; }
        if !self.show_protocol_noise && looks_like_noise(&line.text) { return false; }
        self.search.trim().is_empty() || line.text.to_lowercase().contains(&self.search.to_lowercase())
            || line.stream.to_lowercase().contains(&self.search.to_lowercase())
    }
}

impl eframe::App for ConsoleApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain_events();
        ctx.request_repaint_after(Duration::from_millis(100));

        egui::TopBottomPanel::top("topbar").frame(egui::Frame::default().fill(PANEL).inner_margin(egui::Margin::symmetric(20, 14))).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("DC").size(22.0).strong().color(BLUE));
                ui.vertical(|ui| {
                    ui.label(RichText::new("Desktop Commander Console").size(20.0).strong().color(TEXT));
                    ui.label(RichText::new("Readable agent output • local-first viewer").size(12.0).color(MUTED));
                });
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    let (label, color) = if self.running { ("● AGENT RUNNING", GREEN) } else { ("● AGENT STOPPED", MUTED) };
                    ui.label(RichText::new(label).size(11.0).strong().color(color));
                });
            });
        });

        egui::SidePanel::left("controls").resizable(true).default_width(290.0).min_width(240.0)
            .frame(egui::Frame::default().fill(PANEL).inner_margin(egui::Margin::same(16))).show(ctx, |ui| {
                ui.label(RichText::new("SESSION").size(11.0).strong().color(MUTED));
                ui.add_space(8.0);
                ui.label(RichText::new("Agent startup command").color(TEXT).strong());
                ui.add(egui::TextEdit::singleline(&mut self.startup_command).desired_width(f32::INFINITY).font(TextStyle::Monospace));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if !self.running {
                        if ui.add_sized(Vec2::new(130.0, 34.0), egui::Button::new(RichText::new("▶  Start agent").strong()).fill(Color32::from_rgb(40, 104, 86))).clicked() {
                            self.start();
                        }
                    } else if ui.add_sized(Vec2::new(130.0, 34.0), egui::Button::new(RichText::new("■  Stop agent").strong()).fill(Color32::from_rgb(130, 55, 65))).clicked() {
                        self.stop();
                    }
                    if ui.add_sized(Vec2::new(90.0, 34.0), egui::Button::new("Clear view")).clicked() { self.lines.clear(); }
                });
                ui.add_space(18.0);
                ui.separator();
                ui.add_space(12.0);
                ui.label(RichText::new("DISPLAY").size(11.0).strong().color(MUTED));
                ui.add_space(6.0);
                ui.checkbox(&mut self.paused, "Pause display (queue output)");
                if !self.pending_lines.is_empty() {
                    ui.label(RichText::new(format!("{} queued lines", self.pending_lines.len())).size(11.0).color(YELLOW));
                }
                ui.checkbox(&mut self.follow, "Follow newest output");
                ui.checkbox(&mut self.show_debug, "Show debug messages");
                ui.checkbox(&mut self.show_protocol_noise, "Show protocol / transport noise");
                ui.add_space(12.0);
                ui.label(RichText::new("Search output").color(TEXT).strong());
                ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("Filter by text…").desired_width(f32::INFINITY));
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if ui.button("Export log").clicked() { self.export(); }
                    if ui.button("Copy visible").clicked() {
                        let text = self.lines.iter().filter(|l| self.matches(l))
                            .map(|l| format!("{} [{}] [{}] {}", l.time, l.stream, l.severity.label(), l.text))
                            .collect::<Vec<_>>().join("\n");
                        ctx.copy_text(text);
                        self.status = "Visible output copied to clipboard.".to_owned();
                    }
                });
                ui.add_space(18.0);
                ui.separator();
                ui.add_space(12.0);
                ui.label(RichText::new("SESSION STATUS").size(11.0).strong().color(MUTED));
                ui.add_space(6.0);
                ui.label(RichText::new(&self.status).color(TEXT).size(12.0));
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Captured").color(MUTED));
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(self.total_received.to_string()).strong().color(TEXT));
                    });
                });
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Visible").color(MUTED));
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(self.visible_count().to_string()).strong().color(TEXT));
                    });
                });
                ui.add_space(14.0);
                ui.label(RichText::new("Note").size(11.0).strong().color(YELLOW));
                ui.label(RichText::new("Only text emitted by the agent process appears here. MCP activity that is not logged locally cannot be reconstructed by this viewer.").size(11.0).color(MUTED));
            });

        egui::CentralPanel::default().frame(egui::Frame::default().fill(BG).inner_margin(egui::Margin::same(18))).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new("Activity feed").size(19.0).strong().color(TEXT));
                    ui.label(RichText::new("Readable, searchable, timestamped process output").size(12.0).color(MUTED));
                });
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new(format!("{} events retained", self.lines.len())).color(MUTED).size(12.0));
                });
            });
            ui.add_space(12.0);
            egui::Frame::default().fill(PANEL).stroke(Stroke::new(1.0, Color32::from_rgb(37, 48, 65))).rounding(egui::Rounding::same(10)).inner_margin(egui::Margin::same(10)).show(ui, |ui| {
                ScrollArea::vertical().auto_shrink([false, false]).stick_to_bottom(self.follow).show(ui, |ui| {
                    let filtered: Vec<usize> = (0..self.lines.len()).filter(|i| self.matches(&self.lines[*i])).collect();
                    if filtered.is_empty() {
                        ui.add_space(42.0);
                        ui.vertical_centered(|ui| {
                            ui.label(RichText::new(if self.lines.is_empty() { "Waiting for agent output" } else { "No output matches this filter" }).size(16.0).strong().color(TEXT));
                            ui.add_space(5.0);
                            ui.label(RichText::new(if self.lines.is_empty() { "Start the agent to begin capturing its output." } else { "Try a different search or enable more message types." }).size(12.0).color(MUTED));
                        });
                        ui.add_space(42.0);
                    } else {
                        for index in filtered {
                            let line = &self.lines[index];
                            egui::Frame::default().fill(CARD).rounding(egui::Rounding::same(7)).inner_margin(egui::Margin::symmetric(10, 8)).show(ui, |ui| {
                                ui.horizontal_top(|ui| {
                                    ui.label(RichText::new(&line.time).monospace().size(11.0).color(MUTED));
                                    ui.label(RichText::new(line.severity.label()).monospace().size(10.0).strong().color(line.severity.color()));
                                    ui.label(RichText::new(&line.stream).size(10.0).color(MUTED));
                                    ui.add_space(3.0);
                                    ui.vertical(|ui| {
                                        ui.add(egui::Label::new(RichText::new(&line.text).font(FontId::monospace(12.5)).color(TEXT)).wrap());
                                    });
                                });
                            });
                            ui.add_space(5.0);
                        }
                    }
                });
            });
        });
    }
}

fn run_agent(command_line: String, events: Sender<Event>, controls: Receiver<Control>) {
    let _ = events.send(Event::Status("Launching configured agent command…".to_owned()));
    #[cfg(target_os = "windows")]
    let child_result = Command::new("cmd.exe")
        .args(["/D", "/S", "/C", command_line.as_str()])
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();

    #[cfg(not(target_os = "windows"))]
    let child_result = Command::new("sh")
        .args(["-lc", command_line.as_str()])
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();

    let mut child = match child_result {
        Ok(child) => child,
        Err(e) => { let _ = events.send(Event::Exited(format!("Could not start process: {e}"))); return; }
    };

    let _ = events.send(Event::Status("Agent process started. Waiting for output…".to_owned()));
    if let Some(stdout) = child.stdout.take() { spawn_reader(stdout, "stdout", events.clone()); }
    if let Some(stderr) = child.stderr.take() { spawn_reader(stderr, "stderr", events.clone()); }

    loop {
        match controls.try_recv() {
            Ok(Control::Stop) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = events.send(Event::Exited("Agent process stopped by user.".to_owned()));
                return;
            }
            Err(TryRecvError::Disconnected) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = events.send(Event::Exited("Viewer closed; agent process stopped.".to_owned()));
                return;
            }
            Err(TryRecvError::Empty) => {}
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                let _ = events.send(Event::Exited(format!("Agent process exited with status {status}.")));
                return;
            }
            Ok(None) => thread::sleep(Duration::from_millis(100)),
            Err(e) => {
                let _ = events.send(Event::Exited(format!("Could not check process status: {e}")));
                return;
            }
        }
    }
}

fn spawn_reader<R: std::io::Read + Send + 'static>(reader: R, stream: &'static str, events: Sender<Event>) {
    thread::spawn(move || {
        let reader = BufReader::new(reader);
        for line in reader.lines() {
            match line {
                Ok(text) => { let _ = events.send(Event::Line { stream: stream.to_owned(), text }); }
                Err(e) => { let _ = events.send(Event::Line { stream: stream.to_owned(), text: format!("Read error: {e}") }); break; }
            }
        }
    });
}

fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for c in chars.by_ref() { if ('@'..='~').contains(&c) { break; } }
            } else if chars.peek() == Some(&']') {
                chars.next();
                for c in chars.by_ref() { if c == '\u{7}' { break; } }
            }
            continue;
        }
        if ch == '\r' { continue; }
        out.push(ch);
    }
    out
}

fn classify_and_format(input: &str, stream: &str) -> (Severity, String) {
    let trimmed = input.trim();
    if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
        if let Some(obj) = value.as_object() {
            let level = obj.get("level").or_else(|| obj.get("severity")).and_then(Value::as_str).unwrap_or("").to_lowercase();
            let message = obj.get("message").or_else(|| obj.get("msg")).or_else(|| obj.get("event")).and_then(Value::as_str);
            if let Some(message) = message {
                return (severity_from(&level, message, stream), message.to_owned());
            }
            if let Some(method) = obj.get("method").and_then(Value::as_str) {
                let detail = obj.get("params").map(compact_json).unwrap_or_default();
                let text = if detail.is_empty() { format!("MCP request · {method}") } else { format!("MCP request · {method} · {detail}") };
                return (Severity::Info, text);
            }
            if let Some(error) = obj.get("error") {
                return (Severity::Error, format!("Error: {}", compact_json(error)));
            }
            return (Severity::Output, serde_json::to_string_pretty(&value).unwrap_or_else(|_| trimmed.to_owned()));
        }
    }
    let lower = trimmed.to_lowercase();
    let severity = if lower.contains("error") || lower.contains("failed") || lower.contains("exception") {
        Severity::Error
    } else if lower.contains("warn") {
        Severity::Warning
    } else if lower.contains("debug") || lower.contains("trace") {
        Severity::Debug
    } else if lower.contains("ready") || lower.contains("connected") || lower.contains("success") {
        Severity::Success
    } else if lower.contains("info") {
        Severity::Info
    } else {
        Severity::Output
    };
    (severity, trimmed.to_owned())
}

fn severity_from(level: &str, message: &str, stream: &str) -> Severity {
    match level {
        "error" | "fatal" | "critical" => Severity::Error,
        "warn" | "warning" => Severity::Warning,
        "debug" | "trace" => Severity::Debug,
        "info" | "notice" => Severity::Info,
        _ if message.to_lowercase().contains("error") => Severity::Error,
        _ if stream == "stderr" => Severity::Warning,
        _ => Severity::Output,
    }
}

fn compact_json(value: &Value) -> String {
    let mut text = value.to_string();
    if text.len() > 180 { text.truncate(177); text.push_str("..."); }
    text
}

fn looks_like_noise(text: &str) -> bool {
    let lower = text.to_lowercase();
    lower.starts_with("debug:") || lower.starts_with("[trace]")
        || lower.contains("heartbeat") || lower.contains("keepalive")
        || lower.contains("transport ping")
}

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Desktop Commander Console")
            .with_inner_size([1180.0, 760.0])
            .with_min_inner_size([850.0, 560.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Desktop Commander Console",
        options,
        Box::new(|cc| {
            let mut style = (*cc.egui_ctx.style()).clone();
            style.visuals.dark_mode = true;
            style.visuals.window_fill = BG;
            style.visuals.panel_fill = PANEL;
            style.visuals.override_text_color = Some(TEXT);
            style.spacing.item_spacing = Vec2::new(8.0, 7.0);
            cc.egui_ctx.set_style(style);
            Ok(Box::<ConsoleApp>::default())
        }),
    )
}
