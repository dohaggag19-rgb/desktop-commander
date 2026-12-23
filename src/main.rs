use chrono::Local;
use eframe::egui::{self, Align, Color32, FontId, Key, RichText, ScrollArea, Stroke, TextStyle, Vec2};
use serde_json::Value;
use std::collections::VecDeque;
use std::io::{self, BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc::{self, Receiver, Sender, SyncSender, TryRecvError}, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
const MAX_LINES: usize = 2_000;
const MAX_PENDING: usize = 1_000;
const EVENT_QUEUE_CAPACITY: usize = 1_024;
const MAX_LINE_CHARS: usize = 4_000;
const MAX_LINE_BYTES: usize = MAX_LINE_CHARS * 4;
const BG: Color32 = Color32::from_rgb(12, 16, 24);
const PANEL: Color32 = Color32::from_rgb(19, 26, 38);
const CARD: Color32 = Color32::from_rgb(25, 34, 49);
const MUTED: Color32 = Color32::from_rgb(143, 158, 180);
const TEXT: Color32 = Color32::from_rgb(231, 237, 247);
const BLUE: Color32 = Color32::from_rgb(105, 167, 255);
const GREEN: Color32 = Color32::from_rgb(88, 205, 151);
const YELLOW: Color32 = Color32::from_rgb(245, 190, 91);
const RED: Color32 = Color32::from_rgb(255, 112, 123);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Severity { Info, Success, Warning, Error, Debug, Output }
impl Severity {
    fn label(self) -> &'static str {
        match self { Self::Info => "INFO", Self::Success => "OK", Self::Warning => "WARN", Self::Error => "ERROR", Self::Debug => "DEBUG", Self::Output => "EVENT" }
    }
    fn color(self) -> Color32 {
        match self { Self::Info => BLUE, Self::Success => GREEN, Self::Warning => YELLOW, Self::Error => RED, Self::Debug => MUTED, Self::Output => TEXT }
    }
}

#[derive(Clone)]
struct LogLine { time: String, stream: String, severity: Severity, text: String, raw: String, searchable: String, transport_noise: bool }
enum Event { Line { session: u64, stream: String, text: String }, Status { session: u64, text: String }, Exited { session: u64, text: String } }
enum Control { Stop }

struct FilterCache {
    revision: u64,
    query: String,
    show_debug: bool,
    show_transport_noise: bool,
    indices: Arc<Vec<usize>>,
}

struct ConsoleApp {
    events_tx: SyncSender<Event>,
    events_rx: Receiver<Event>,
    control_tx: Option<Sender<Control>>,
    lines: VecDeque<LogLine>,
    pending_lines: VecDeque<(String, String)>,
    startup_command: String,
    search: String,
    status: String,
    running: bool,
    paused: bool,
    follow: bool,
    show_debug: bool,
    show_transport_noise: bool,
    pretty_json: bool,
    total_received: u64,
    dropped_lines: u64,
    capture_drops: Arc<AtomicU64>,
    terminal_status: Arc<Mutex<Option<(u64, String)>>>,
    current_session: u64,
    selected: Option<usize>,
    show_details: bool,
    filter_revision: u64,
    filter_cache: Option<FilterCache>,
}

impl Default for ConsoleApp {
    fn default() -> Self {
        let (events_tx, events_rx) = mpsc::sync_channel(EVENT_QUEUE_CAPACITY);
        let capture_drops = Arc::new(AtomicU64::new(0));
        let terminal_status = Arc::new(Mutex::new(None));
        Self {
            events_tx, events_rx, control_tx: None, lines: VecDeque::new(), pending_lines: VecDeque::new(),
            startup_command: "npx.cmd --yes @wonderwhy-er/desktop-commander@latest remote".to_owned(),
            search: String::new(), status: "Ready".to_owned(), running: false, paused: false, follow: true,
            show_debug: false, show_transport_noise: false, pretty_json: true, total_received: 0,
            dropped_lines: 0, capture_drops, terminal_status, current_session: 0, selected: None, show_details: false,
            filter_revision: 0, filter_cache: None,
        }
    }
}

impl ConsoleApp {
    fn start(&mut self) {
        if self.running { return; }
        let command = self.startup_command.trim().to_owned();
        if command.is_empty() { self.status = "Enter a startup command.".to_owned(); return; }
        let (control_tx, control_rx) = mpsc::channel();
        self.current_session = self.current_session.wrapping_add(1).max(1);
        let session = self.current_session;
        // Give every run a fresh bounded queue. Dropping the previous receiver
        // disconnects stale reader threads so they cannot consume the new run's
        // queue capacity or delay its first events.
        let (events_tx, events_rx) = mpsc::sync_channel(EVENT_QUEUE_CAPACITY);
        self.events_tx = events_tx;
        self.events_rx = events_rx;
        let tx = self.events_tx.clone();
        let capture_drops = Arc::clone(&self.capture_drops);
        let terminal_status = Arc::clone(&self.terminal_status);
        if let Ok(mut terminal) = self.terminal_status.lock() { *terminal = None; }
        self.status = "Starting process…".to_owned();
        self.running = true;
        self.control_tx = Some(control_tx);
        thread::spawn(move || run_agent(command, session, tx, control_rx, capture_drops, terminal_status));
    }

    fn stop(&mut self) {
        if let Some(tx) = &self.control_tx { let _ = tx.send(Control::Stop); }
        self.status = "Stopping process tree…".to_owned();
    }

    fn drain_events(&mut self) {
        // Use one per-frame budget across both queues. Drain older paused events first
        // so newly received output can never overtake the backlog on resume.
        let mut budget = 300usize;
        if !self.paused {
            while budget > 0 {
                match self.pending_lines.pop_front() {
                    Some((stream, text)) => { self.accept_line(stream, text); budget -= 1; }
                    None => break,
                }
            }
        }
        while budget > 0 {
            match self.events_rx.try_recv() {
                Ok(Event::Line { session, stream, text }) if session == self.current_session => {
                    if self.paused {
                        if self.pending_lines.len() >= MAX_PENDING {
                            self.pending_lines.pop_front();
                            self.dropped_lines = self.dropped_lines.saturating_add(1);
                        }
                        self.pending_lines.push_back((stream, text));
                    } else {
                        self.accept_line(stream, text);
                    }
                    budget -= 1;
                }
                Ok(Event::Status { session, text }) if session == self.current_session => { self.status = text; budget -= 1; }
                Ok(Event::Exited { session, text }) if session == self.current_session => { self.status = text; self.running = false; self.control_tx = None; budget -= 1; }
                Ok(_) => { budget -= 1; }
                Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => break,
            }
        }
        self.sync_terminal_status();
    }

    fn clear_feed(&mut self) {
        self.lines.clear();
        self.pending_lines.clear();
        self.selected = None;
        self.filter_revision = self.filter_revision.wrapping_add(1);
        // Bound the drain so continuous output cannot keep the UI callback here forever.
        for _ in 0..EVENT_QUEUE_CAPACITY {
            match self.events_rx.try_recv() {
                Ok(Event::Line { .. }) => {},
                Ok(Event::Status { session, text }) if session == self.current_session => self.status = text,
                Ok(Event::Exited { session, text }) if session == self.current_session => {
                    self.status = text;
                    self.running = false;
                    self.control_tx = None;
                }
                Ok(_) => {},
                Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => break,
            }
        }
        self.sync_terminal_status();
    }

    fn sync_terminal_status(&mut self) {
        let terminal = self.terminal_status.lock().ok().and_then(|mut status| status.take());
        if let Some((session, status)) = terminal {
            if session == self.current_session {
                self.status = status;
                self.running = false;
                self.control_tx = None;
            }
        }
    }

    fn accept_line(&mut self, stream: String, raw_text: String) {
        self.total_received = self.total_received.saturating_add(1);
        let clean = strip_ansi(&raw_text);
        if clean.trim().is_empty() { return; }
        let bounded = truncate_chars(&clean, MAX_LINE_CHARS);
        let (severity, formatted) = classify_and_format(&bounded, &stream, self.pretty_json);
        // Pretty-printed JSON can be much larger than its compact source.
        let text = truncate_chars(&formatted, MAX_LINE_CHARS);
        if self.lines.len() >= MAX_LINES {
            self.lines.pop_front();
            self.dropped_lines = self.dropped_lines.saturating_add(1);
            self.selected = match self.selected {
                Some(0) => None,
                Some(index) => Some(index - 1),
                None => None,
            };
        }
        let searchable = format!("{} {} {}", text.to_lowercase(), bounded.to_lowercase(), stream.to_lowercase());
        let transport_noise = looks_like_noise(&text);
        self.lines.push_back(LogLine { time: Local::now().format("%H:%M:%S%.3f").to_string(), stream, severity, text, raw: bounded, searchable, transport_noise });
        self.filter_revision = self.filter_revision.wrapping_add(1);
    }

    fn matches(&self, line: &LogLine, query: &str) -> bool {
        if !self.show_debug && line.severity == Severity::Debug { return false; }
        if !self.show_transport_noise && line.transport_noise { return false; }
        query.is_empty() || line.searchable.contains(query)
    }

    fn visible_indices(&mut self) -> Arc<Vec<usize>> {
        let query = self.search.trim().to_lowercase();
        if let Some(cache) = &self.filter_cache {
            if cache.revision == self.filter_revision
                && cache.query == query
                && cache.show_debug == self.show_debug
                && cache.show_transport_noise == self.show_transport_noise
            {
                return Arc::clone(&cache.indices);
            }
        }
        let indices = Arc::new(self.lines.iter().enumerate()
            .filter_map(|(index, line)| self.matches(line, &query).then_some(index))
            .collect());
        self.filter_cache = Some(FilterCache {
            revision: self.filter_revision,
            query,
            show_debug: self.show_debug,
            show_transport_noise: self.show_transport_noise,
            indices: Arc::clone(&indices),
        });
        indices
    }

    fn export(&mut self) {
        let body = self.lines.iter().map(|l| format!("{} [{}] [{}] {}\n", l.time, l.stream, l.severity.label(), l.text)).collect::<String>();
        let stamp = Local::now().format("%Y%m%d-%H%M%S-%3f").to_string();
        let directory = std::env::current_exe().ok().and_then(|p| p.parent().map(|p| p.to_path_buf()))
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from(".")));
        let header = format!(
            "# Desktop Commander Console v{APP_VERSION}\n# Exported: {}\n# Retained entries: {}\n# Capture drops: {}\n# Retained/paused evictions: {}\n\n",
            Local::now().format("%Y-%m-%d %H:%M:%S%.3f %:z"),
            self.lines.len(),
            self.capture_drops.load(Ordering::Relaxed),
            self.dropped_lines
        );
        let output = format!("{header}{body}");
        // Create exclusively so even repeated exports in the same millisecond never overwrite a prior log.
        let mut created = None;
        for suffix in 0..1_000u32 {
            let filename = if suffix == 0 {
                format!("desktop-commander-console-{stamp}.log")
            } else {
                format!("desktop-commander-console-{stamp}-{suffix}.log")
            };
            let candidate = directory.join(filename);
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&candidate) {
                Ok(file) => { created = Some((candidate, file)); break; }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => { self.status = format!("Export failed: {e}"); return; }
            }
        }
        let Some((path, mut file)) = created else {
            self.status = "Export failed: could not allocate a unique filename.".to_owned();
            return;
        };
        match file.write_all(output.as_bytes()) {
            Ok(()) => self.status = format!("Log exported: {}", path.display()),
            Err(e) => self.status = format!("Export failed: {e}"),
        }
    }
}

impl eframe::App for ConsoleApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain_events();
        let search_id = egui::Id::new("console_search");
        let focus_search = ctx.input(|input| input.modifiers.command && input.key_pressed(Key::F));
        let clear_search = ctx.input(|input| input.key_pressed(Key::Escape) && !self.search.is_empty());
        if focus_search { ctx.memory_mut(|memory| memory.request_focus(search_id)); }
        if clear_search { self.search.clear(); }
        // Compute the filtered index once per frame; both the sidebar and feed use it.
        let mut visible_indices = self.visible_indices();
        let mut visible_count = visible_indices.len();
        ctx.request_repaint_after(if self.running {
            Duration::from_millis(100)
        } else {
            Duration::from_millis(500)
        });

        egui::TopBottomPanel::top("header").frame(egui::Frame::default().fill(PANEL).inner_margin(egui::Margin::symmetric(20, 13))).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("DC").size(23.0).strong().color(BLUE));
                ui.vertical(|ui| {
                    ui.label(RichText::new("Desktop Commander Console").size(19.0).strong().color(TEXT));
                    ui.label(RichText::new(format!("Readable activity monitor  ·  v{APP_VERSION}")).size(11.5).color(MUTED));
                });
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    let (label, color) = if !self.running {
                        ("● PROCESS STOPPED", MUTED)
                    } else if self.status.starts_with("Starting") || self.status.starts_with("Launching") {
                        ("● STARTING", YELLOW)
                    } else if self.status.starts_with("Stopping") {
                        ("● STOPPING", YELLOW)
                    } else {
                        ("● PROCESS RUNNING", GREEN)
                    };
                    ui.label(RichText::new(label).size(10.5).strong().color(color));
                });
            });
        });

        egui::SidePanel::left("sidebar").resizable(true).default_width(280.0).min_width(230.0)
            .frame(egui::Frame::default().fill(PANEL).inner_margin(egui::Margin::same(15))).show(ctx, |ui| {
                ui.label(RichText::new("AGENT").size(10.0).strong().color(MUTED));
                ui.add_space(7.0);
                ui.label(RichText::new("Startup command").strong().color(TEXT));
                ui.add(egui::TextEdit::singleline(&mut self.startup_command)
                    .desired_width(f32::INFINITY).font(TextStyle::Monospace)
                    .hint_text("Command to run locally"))
                    .on_hover_text("Runs this command through the local system shell with stdin disabled. Interactive prompts will not work. Only use commands you trust.");
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if !self.running {
                        if ui.add_sized(Vec2::new(124.0, 34.0), egui::Button::new(RichText::new("▶  Start").strong()).fill(Color32::from_rgb(38, 100, 82))).clicked() { self.start(); }
                    } else if ui.add_sized(Vec2::new(124.0, 34.0), egui::Button::new(RichText::new("■  Stop").strong()).fill(Color32::from_rgb(125, 53, 63))).clicked() { self.stop(); }
                    if ui.add_sized(Vec2::new(88.0, 34.0), egui::Button::new("Clear feed").fill(CARD))
                        .on_hover_text("Clears retained and paused output without stopping the process or resetting cumulative counters.")
                        .clicked() {
                        self.clear_feed();
                        // The feed is cleared mid-frame, so discard the index snapshot too.
                        visible_indices = Arc::new(Vec::new());
                        visible_count = 0;
                    }
                });
                ui.add_space(15.0);
                ui.separator();
                ui.add_space(10.0);
                ui.label(RichText::new("DISPLAY").size(10.0).strong().color(MUTED));
                ui.checkbox(&mut self.paused, "Pause feed");
                if !self.pending_lines.is_empty() { ui.label(RichText::new(format!("{} queued lines", self.pending_lines.len())).size(10.5).color(YELLOW)); }
                ui.checkbox(&mut self.follow, "Follow newest");
                ui.checkbox(&mut self.pretty_json, "Format JSON / tool calls");
                ui.checkbox(&mut self.show_debug, "Show debug");
                ui.checkbox(&mut self.show_transport_noise, "Show transport noise");
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Filter").strong().color(TEXT));
                    if !self.search.is_empty() && ui.small_button("Clear").clicked() { self.search.clear(); }
                });
                ui.add(egui::TextEdit::singleline(&mut self.search).id(search_id).hint_text("Search messages…").desired_width(f32::INFINITY))
                    .on_hover_text("Case-insensitive search across formatted and source text. Ctrl+F focuses this field; Esc clears the search.");
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Export all").clicked() { self.export(); }
                    if ui.button("Copy visible").clicked() {
                        let current_visible = self.visible_indices();
                        if current_visible.is_empty() {
                            self.status = "No visible entries to copy.".to_owned();
                        } else {
                            let text = current_visible.iter().map(|i| { let l=&self.lines[*i]; format!("{} [{}] [{}] {}", l.time,l.stream,l.severity.label(),l.text) }).collect::<Vec<_>>().join("\n");
                            ctx.copy_text(text);
                            self.status = format!("Copied {} visible entries.", current_visible.len());
                        }
                    }
                });
                ui.add_space(13.0);
                ui.separator();
                ui.add_space(10.0);
                ui.label(RichText::new("STATUS").size(10.0).strong().color(MUTED));
                ui.label(RichText::new(&self.status).size(11.5).color(TEXT));
                ui.add_space(8.0);
                ui.horizontal(|ui| { ui.label(RichText::new("Lines received").color(MUTED)); ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| { ui.label(RichText::new(self.total_received.to_string()).strong().color(TEXT)); }); });
                ui.horizontal(|ui| { ui.label(RichText::new("Retained").color(MUTED)); ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| { ui.label(RichText::new(self.lines.len().to_string()).strong().color(TEXT)); }); });
                if self.dropped_lines > 0 { ui.label(RichText::new(format!("{} retained/paused entries evicted at limit", self.dropped_lines)).size(10.0).color(YELLOW)); }
                let capture_drops = self.capture_drops.load(Ordering::Relaxed);
                if capture_drops > 0 { ui.label(RichText::new(format!("{} output lines could not be queued", capture_drops)).size(10.0).color(RED)); }
            });
        // Controls above may change filters or clear history; refresh the snapshot
        // before drawing the activity panel in this same frame.
        visible_indices = self.visible_indices();
        visible_count = visible_indices.len();

        egui::TopBottomPanel::bottom("details").resizable(true).default_height(if self.show_details { 165.0_f32 } else { 0.0_f32 }).show_animated(ctx, self.show_details, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("CLEANED SOURCE LINE").size(10.0).strong().color(MUTED))
                    .on_hover_text("ANSI control sequences are removed and long source lines are truncated for safety.");
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Close details").clicked() { self.show_details = false; }
                    if ui.button("Copy source").clicked() {
                        if let Some(line) = self.selected.and_then(|index| self.lines.get(index)) {
                            ctx.copy_text(line.raw.clone());
                            self.status = "Source line copied.".to_owned();
                        } else {
                            self.status = "Select an event first.".to_owned();
                        }
                    }
                });
            });
            ui.separator();
            if let Some(index) = self.selected {
                if let Some(line) = self.lines.get(index) {
                    ScrollArea::vertical().show(ui, |ui| {
                        ui.add(egui::Label::new(RichText::new(&line.raw).font(FontId::monospace(11.5)).color(TEXT)).wrap());
                    });
                } else { ui.label(RichText::new("Select an entry to inspect its raw source.").color(MUTED)); }
            } else { ui.label(RichText::new("Select an entry to inspect its raw source.").color(MUTED)); }
        });

        egui::CentralPanel::default().frame(egui::Frame::default().fill(BG).inner_margin(egui::Margin::same(17))).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new("Activity").size(19.0).strong().color(TEXT));
                    ui.label(RichText::new("Structured events first; raw source remains available on demand").size(11.5).color(MUTED));
                });
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new(format!("{} shown / {} retained", visible_count, self.lines.len())).size(11.0).color(MUTED));
                    if ui.button(if self.show_details { "Hide raw" } else { "Raw details" }).clicked() { self.show_details = !self.show_details; }
                });
            });
            ui.add_space(10.0);
            egui::Frame::default().fill(PANEL).stroke(Stroke::new(1.0_f32, Color32::from_rgb(36, 47, 64))).corner_radius(egui::CornerRadius::same(9)).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
                if visible_indices.is_empty() {
                    ui.add_space(38.0);
                    ui.vertical_centered(|ui| {
                        ui.label(RichText::new(if self.lines.is_empty() { "Waiting for agent output" } else { "No events match this filter" }).size(15.0).strong().color(TEXT));
                        ui.label(RichText::new(if self.lines.is_empty() { "Start the agent to capture its local process output." } else { "Adjust the search or enable additional message types." }).size(11.5).color(MUTED));
                    });
                    ui.add_space(38.0);
                } else {
                    // Virtualize the feed: only build widgets for rows currently in view.
                    ScrollArea::vertical().auto_shrink([false, false]).stick_to_bottom(self.follow)
                        .show_rows(ui, 30.0, visible_indices.len(), |ui, row_range| {
                            for row in row_range {
                                let index = visible_indices[row];
                                let line = &self.lines[index];
                                let is_selected = self.selected == Some(index);
                                let preview = line.text.lines().next().unwrap_or(&line.text);
                                let preview = if line.text.contains('\n') {
                                    format!("{preview}  …")
                                } else {
                                    preview.to_owned()
                                };
                                let response = egui::Frame::default()
                                    .fill(if is_selected { Color32::from_rgb(34, 51, 75) } else { CARD })
                                    .corner_radius(egui::CornerRadius::same(6))
                                    .inner_margin(egui::Margin::symmetric(10, 4))
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            ui.label(RichText::new(&line.time).monospace().size(10.5).color(MUTED));
                                            ui.label(RichText::new(line.severity.label()).monospace().size(9.5).strong().color(line.severity.color()));
                                            ui.label(RichText::new(&line.stream).size(9.5).color(MUTED));
                                            ui.add_space(2.0);
                                            ui.add(egui::Label::new(RichText::new(preview).font(FontId::monospace(12.0)).color(TEXT)).truncate());
                                        });
                                    }).response.on_hover_text(&line.text);
                                if response.clicked() { self.selected = Some(index); }
                                if response.double_clicked() { self.selected = Some(index); self.show_details = true; }
                            }
                        });
                }
            });
        });
    }
}

fn run_agent(command_line: String, session: u64, events: SyncSender<Event>, controls: Receiver<Control>, capture_drops: Arc<AtomicU64>, terminal_status: Arc<Mutex<Option<(u64, String)>>>) {
    let _ = events.try_send(Event::Status { session, text: "Launching configured command…".to_owned() });
    #[cfg(target_os = "windows")]
    let child_result = Command::new("cmd.exe").args(["/D", "/S", "/C", command_line.as_str()])
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
    #[cfg(not(target_os = "windows"))]
    let child_result = Command::new("sh").args(["-lc", command_line.as_str()])
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();

    let mut child = match child_result {
        Ok(child) => child,
        Err(e) => { finish_agent(&events, &terminal_status, session, format!("Could not start process: {e}")); return; }
    };
    let _ = events.try_send(Event::Status { session, text: "Process started; waiting for output…".to_owned() });
    let (reader_done_tx, reader_done_rx) = mpsc::channel();
    let mut reader_count = 0usize;
    if let Some(stdout) = child.stdout.take() {
        spawn_reader(stdout, session, "stdout", events.clone(), Arc::clone(&capture_drops), reader_done_tx.clone());
        reader_count += 1;
    }
    if let Some(stderr) = child.stderr.take() {
        spawn_reader(stderr, session, "stderr", events.clone(), Arc::clone(&capture_drops), reader_done_tx.clone());
        reader_count += 1;
    }
    drop(reader_done_tx);

    loop {
        match controls.try_recv() {
            Ok(Control::Stop) => {
                stop_process_tree(&mut child);
                wait_for_readers(&reader_done_rx, reader_count, Duration::from_millis(250));
                finish_agent(&events, &terminal_status, session, "Process stopped by user.".to_owned());
                return;
            }
            Err(TryRecvError::Disconnected) => {
                stop_process_tree(&mut child);
                wait_for_readers(&reader_done_rx, reader_count, Duration::from_millis(250));
                finish_agent(&events, &terminal_status, session, "Viewer closed; process stopped.".to_owned());
                return;
            }
            Err(TryRecvError::Empty) => {}
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                wait_for_readers(&reader_done_rx, reader_count, Duration::from_millis(250));
                finish_agent(&events, &terminal_status, session, format!("Process exited: {status}"));
                return;
            }
            Ok(None) => thread::sleep(Duration::from_millis(70)),
            Err(e) => {
                stop_process_tree(&mut child);
                wait_for_readers(&reader_done_rx, reader_count, Duration::from_millis(250));
                finish_agent(&events, &terminal_status, session, format!("Could not check process status: {e}"));
                return;
            }
        }
    }
}

fn wait_for_readers(done: &Receiver<()>, count: usize, timeout: Duration) -> usize {
    let deadline = Instant::now() + timeout;
    let mut completed = 0usize;
    while completed < count {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() { break; }
        match done.recv_timeout(remaining) {
            Ok(()) => completed += 1,
            Err(mpsc::RecvTimeoutError::Timeout) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    completed
}

fn finish_agent(events: &SyncSender<Event>, terminal_status: &Arc<Mutex<Option<(u64, String)>>>, session: u64, status: String) {
    // The terminal mailbox is independent of the bounded output queue, so a full
    // log queue cannot leave the UI stuck in the running state after process exit.
    if let Ok(mut terminal) = terminal_status.lock() {
        // A delayed older worker must not overwrite a newer session's final state.
        let should_replace = terminal.as_ref().map_or(true, |(existing, _)| session >= *existing);
        if should_replace {
            *terminal = Some((session, status.clone()));
        }
    }
    let _ = events.try_send(Event::Exited { session, text: status });
}

#[cfg(target_os = "windows")]
fn stop_process_tree(child: &mut Child) {
    let _ = Command::new("taskkill").args(["/PID", &child.id().to_string(), "/T", "/F"]).stdout(Stdio::null()).stderr(Stdio::null()).status();
    let _ = child.kill();
    let _ = child.wait();
}
#[cfg(not(target_os = "windows"))]
fn stop_process_tree(child: &mut Child) { let _ = child.kill(); let _ = child.wait(); }

fn try_send_line(
    events: &SyncSender<Event>,
    session: u64,
    stream: &str,
    text: String,
    capture_drops: &AtomicU64,
) -> Result<(), mpsc::TrySendError<Event>> {
    // Truncate before enqueueing so oversized lines cannot occupy unbounded space
    // while waiting in the bounded event queue.
    let text = truncate_chars(&text, MAX_LINE_CHARS);
    let result = events.try_send(Event::Line { session, stream: stream.to_owned(), text });
    if matches!(&result, Err(mpsc::TrySendError::Full(_))) {
        capture_drops.fetch_add(1, Ordering::Relaxed);
    }
    result
}

// Read one line without ever buffering more than MAX_LINE_BYTES from it.
// If the limit is reached, keep draining until newline so the next read starts
// at the next logical line rather than treating the remainder as another event.
fn read_bounded_line<R: BufRead>(reader: &mut R, buffer: &mut Vec<u8>) -> io::Result<Option<String>> {
    buffer.clear();
    let mut truncated = false;
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            if buffer.is_empty() { return Ok(None); }
            break;
        }
        let newline = available.iter().position(|byte| *byte == b'\n');
        let take = newline.map_or(available.len(), |index| index + 1);
        let content_len = newline.map_or(take, |index| index);
        let room = MAX_LINE_BYTES.saturating_sub(buffer.len());
        let copy_len = room.min(content_len);
        buffer.extend_from_slice(&available[..copy_len]);
        if copy_len < content_len { truncated = true; }
        reader.consume(take);
        if newline.is_some() { break; }
    }
    let mut line = String::from_utf8_lossy(buffer).into_owned();
    if truncated { line.push('…'); }
    Ok(Some(line))
}

fn spawn_reader<R: std::io::Read + Send + 'static>(reader: R, session: u64, stream: &'static str, events: SyncSender<Event>, capture_drops: Arc<AtomicU64>, done: Sender<()>) {
    thread::spawn(move || {
        let mut reader = BufReader::new(reader);
        let mut buffer = Vec::with_capacity(MAX_LINE_BYTES.min(8_192));
        loop {
            match read_bounded_line(&mut reader, &mut buffer) {
                Ok(Some(text)) => match try_send_line(&events, session, stream, text, &capture_drops) {
                    Ok(()) => {},
                    Err(mpsc::TrySendError::Full(_)) => {},
                    Err(mpsc::TrySendError::Disconnected(_)) => break,
                },
                Ok(None) => break,
                Err(e) => {
                    // Reader errors are best-effort status output; never block a pipe reader.
                    let _ = events.try_send(Event::Line { session, stream: stream.to_owned(), text: format!("Read error: {e}") });
                    break;
                }
            }
        }
        let _ = done.send(());
    });
}

fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\u{1b}' {
            match chars.peek() {
                Some('[') => { chars.next(); for c in chars.by_ref() { if ('@'..='~').contains(&c) { break; } } }
                Some(']') => {
                    chars.next();
                    while let Some(c) = chars.next() {
                        if c == '\u{7}' { break; }
                        if c == '\u{1b}' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                },
                Some('P') | Some('^') | Some('_') => { chars.next(); while let Some(c) = chars.next() { if c == '\u{1b}' && chars.peek() == Some(&'\\') { chars.next(); break; } } }
                _ => {}
            }
            continue;
        }
        if ch != '\r' { out.push(ch); }
    }
    out
}

fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max { return s.to_owned(); }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn classify_and_format(input: &str, stream: &str, pretty_json: bool) -> (Severity, String) {
    let trimmed = input.trim();
    if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
        return format_json_event(&value, stream, pretty_json);
    }
    // Some transports prefix JSON with a timestamp or logger label. Try a bounded first-object parse.
    if let Some(start) = trimmed.find('{') {
        if let Ok(value) = serde_json::from_str::<Value>(&trimmed[start..]) {
            let (severity, text) = format_json_event(&value, stream, pretty_json);
            return (severity, text);
        }
    }
    let lower = trimmed.to_lowercase();
    let severity = if ["error", "failed", "exception", "panic"].iter().any(|x| lower.contains(x)) {
        Severity::Error
    } else if lower.contains("warn") { Severity::Warning
    } else if lower.contains("debug") || lower.contains("trace") { Severity::Debug
    } else if ["ready", "connected", "success", "listening"].iter().any(|x| lower.contains(x)) { Severity::Success
    } else if lower.contains("info") { Severity::Info
    } else if stream == "stderr" { Severity::Warning
    } else { Severity::Output };
    (severity, trimmed.to_owned())
}

fn format_json_event(value: &Value, stream: &str, pretty_json: bool) -> (Severity, String) {
    if let Some(obj) = value.as_object() {
        let level = obj.get("level").or_else(|| obj.get("severity").or_else(|| obj.get("logLevel"))).and_then(Value::as_str).unwrap_or("").to_lowercase();
        let message = obj.get("message").or_else(|| obj.get("msg")).or_else(|| obj.get("event")).and_then(Value::as_str);
        if let Some(message) = message {
            let severity = severity_from(&level, message, stream);
            let details = obj.get("data").or_else(|| obj.get("details")).or_else(|| obj.get("params"));
            let text = if let Some(details) = details {
                if details.is_null() { message.to_owned() } else { format!("{message}  ·  {}", compact_json(details, 240)) }
            } else { message.to_owned() };
            return (severity, text);
        }
        if let Some(method) = obj.get("method").and_then(Value::as_str) {
            let id = obj.get("id").map(|v| format!(" · id {}", v)).unwrap_or_default();
            if method == "tools/call" {
                if let Some(params) = obj.get("params") {
                    let name = params.get("name").and_then(Value::as_str).unwrap_or("unnamed tool");
                    let args = params.get("arguments").map(|v| pretty_json_bounded(v, 1_000)).unwrap_or_else(|| "{}".to_owned());
                    return (Severity::Info, format!("Tool call · {name}{id}\nArguments:\n{args}"));
                }
            }
            let params = obj.get("params").map(|v| format!("  ·  {}", compact_json(v, 280))).unwrap_or_default();
            return (Severity::Info, format!("Request · {method}{id}{params}"));
        }
        if let Some(result) = obj.get("result") {
            let id = obj.get("id").map(|v| format!(" · id {}", v)).unwrap_or_default();
            if let Some(items) = result.get("content").and_then(Value::as_array) {
                let texts: Vec<String> = items.iter().filter_map(|item| {
                    if item.get("type").and_then(Value::as_str) == Some("text") {
                        item.get("text").and_then(Value::as_str).map(str::to_owned)
                    } else { None }
                }).collect();
                if !texts.is_empty() {
                    return (Severity::Success, format!("Tool result{id}\n{}", truncate_chars(&texts.join("\n"), 700)));
                }
            }
            return (Severity::Success, format!("Tool result{id} · {}", compact_json(result, 420)));
        }
        if let Some(error) = obj.get("error") {
            let id = obj.get("id").map(|v| format!(" · id {}", v)).unwrap_or_default();
            return (Severity::Error, format!("Tool error{id} · {}", compact_json(error, 280)));
        }
        if obj.contains_key("jsonrpc") {
            return (Severity::Info, format!("JSON-RPC message · {}", compact_json(value, 320)));
        }
        let formatted = if pretty_json { serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string()) } else { value.to_string() };
        return (Severity::Output, formatted);
    }
    if value.is_array() {
        return (Severity::Output, format!("JSON array · {}", compact_json(value, 320)));
    }
    (Severity::Output, value.to_string())
}

fn severity_from(level: &str, message: &str, stream: &str) -> Severity {
    match level {
        "error" | "fatal" | "critical" => Severity::Error,
        "warn" | "warning" => Severity::Warning,
        "debug" | "trace" => Severity::Debug,
        "info" | "notice" => Severity::Info,
        "success" => Severity::Success,
        _ if message.to_lowercase().contains("error") => Severity::Error,
        _ if stream == "stderr" => Severity::Warning,
        _ => Severity::Output,
    }
}

fn pretty_json_bounded(value: &Value, limit: usize) -> String {
    let pretty = serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string());
    truncate_chars(&pretty, limit)
}

fn compact_json(value: &Value, limit: usize) -> String {
    let mut text = value.to_string();
    if text.chars().count() > limit { text = text.chars().take(limit.saturating_sub(1)).collect::<String>() + "…"; }
    text
}

fn looks_like_noise(text: &str) -> bool {
    let lower = text.to_lowercase();
    lower.starts_with("debug:") || lower.starts_with("[trace]") || lower.contains("heartbeat")
        || lower.contains("keepalive") || lower.contains("transport ping")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_ansi_color_sequences() {
        assert_eq!(strip_ansi("\u{1b}[31mERROR\u{1b}[0m test"), "ERROR test");
    }
    #[test]
    fn formats_jsonrpc_tool_call() {
        let value = serde_json::json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"filesystem.read_file","arguments":{"path":"notes.txt"}}});
        let (severity, text) = format_json_event(&value, "stdout", true);
        assert_eq!(severity, Severity::Info);
        assert!(text.contains("Tool call"));
        assert!(text.contains("filesystem.read_file"));
        assert!(text.contains("\n  \"path\""));
    }
    #[test]
    fn formats_tool_result() {
        let value = serde_json::json!({"jsonrpc":"2.0","id":7,"result":{"content":[{"type":"text","text":"file read"}]}});
        let (severity, text) = format_json_event(&value, "stdout", true);
        assert_eq!(severity, Severity::Success);
        assert!(text.contains("Tool result"));
    }
    #[test]
    fn formats_errors_as_errors() {
        let value = serde_json::json!({"jsonrpc":"2.0","id":7,"error":{"message":"permission denied"}});
        let (severity, text) = format_json_event(&value, "stdout", true);
        assert_eq!(severity, Severity::Error);
        assert!(text.contains("permission denied"));
    }
    #[test]
    fn truncates_long_lines_without_panicking() {
        assert_eq!(truncate_chars("abcdef", 4), "abc…");
    }
    #[test]
    fn terminal_status_survives_full_event_queue() {
        let (tx, _rx) = mpsc::sync_channel(0);
        let terminal_status = Arc::new(Mutex::new(None));
        finish_agent(&tx, &terminal_status, 7, "Process exited: success".to_owned());
        assert_eq!(terminal_status.lock().unwrap().as_ref(), Some(&(7, "Process exited: success".to_owned())));
    }

    #[test]
    fn ignores_events_from_previous_process_sessions() {
        let mut app = ConsoleApp::default();
        app.current_session = 2;
        app.events_tx.try_send(Event::Line {
            session: 1,
            stream: "stdout".to_owned(),
            text: "stale output".to_owned(),
        }).unwrap();
        app.events_tx.try_send(Event::Status {
            session: 1,
            text: "stale status".to_owned(),
        }).unwrap();

        app.drain_events();

        assert!(app.lines.is_empty());
        assert_eq!(app.status, "Ready");
        assert!(!app.running);
    }

    #[test]
    fn search_is_case_insensitive_and_includes_source_fields() {
        let mut app = ConsoleApp::default();
        app.accept_line(
            "stdout".to_owned(),
            r#"{"message":"Ready","data":{"secret_key":"TokenValue"}}"#.to_owned(),
        );
        app.search = "SECRET_KEY".to_owned();
        assert_eq!(app.visible_indices().len(), 1);
        app.search = "tokenvalue".to_owned();
        assert_eq!(app.visible_indices().len(), 1);
        app.search = "missing-value".to_owned();
        assert!(app.visible_indices().is_empty());
    }

    #[test]
    fn filter_cache_reuses_results_and_invalidates_on_new_lines() {
        let mut app = ConsoleApp::default();
        app.accept_line("stdout".to_owned(), "first".to_owned());
        let first = app.visible_indices();
        let second = app.visible_indices();
        assert!(Arc::ptr_eq(&first, &second));
        app.search = "second".to_owned();
        assert!(app.visible_indices().is_empty());
        app.accept_line("stdout".to_owned(), "second".to_owned());
        assert_eq!(app.visible_indices().len(), 1);
    }

    #[test]
    fn retained_formatted_text_is_bounded() {
        let mut app = ConsoleApp::default();
        let values = vec![1; 2_000];
        let input = serde_json::json!({"values": values}).to_string();
        app.accept_line("stdout".to_owned(), input);
        assert_eq!(app.lines.len(), 1);
        assert!(app.lines[0].text.chars().count() <= MAX_LINE_CHARS);
    }

    #[test]
    fn older_session_cannot_overwrite_newer_terminal_status() {
        let (tx, _rx) = mpsc::sync_channel(0);
        let terminal_status = Arc::new(Mutex::new(None));
        finish_agent(&tx, &terminal_status, 2, "new session finished".to_owned());
        finish_agent(&tx, &terminal_status, 1, "old session finished late".to_owned());
        assert_eq!(
            terminal_status.lock().unwrap().as_ref(),
            Some(&(2, "new session finished".to_owned()))
        );
    }

    #[test]
    fn truncates_oversized_lines_before_queueing() {
        let (tx, rx) = mpsc::sync_channel(1);
        let dropped = AtomicU64::new(0);
        let oversized = "x".repeat(MAX_LINE_CHARS + 100);
        try_send_line(&tx, 1, "stdout", oversized, &dropped).unwrap();
        match rx.try_recv().unwrap() {
            Event::Line { text, .. } => {
                assert_eq!(text.chars().count(), MAX_LINE_CHARS);
                assert!(text.ends_with('…'));
            }
            _ => panic!("expected a line event"),
        }
    }

    #[test]
    fn bounded_reader_caps_oversized_line_and_keeps_next_line_aligned() {
        let input = format!("{}\nnext line\n", "x".repeat(MAX_LINE_BYTES * 5));
        let mut reader = BufReader::new(std::io::Cursor::new(input.into_bytes()));
        let mut buffer = Vec::new();
        let first = read_bounded_line(&mut reader, &mut buffer).unwrap().unwrap();
        assert!(first.len() <= MAX_LINE_BYTES + '…'.len_utf8());
        assert!(first.ends_with('…'));
        assert_eq!(read_bounded_line(&mut reader, &mut buffer).unwrap().as_deref(), Some("next line"));
        assert!(read_bounded_line(&mut reader, &mut buffer).unwrap().is_none());
    }

    #[test]
    fn reader_wait_returns_when_no_readers_exist() {
        let (_tx, rx) = mpsc::channel::<()>();
        assert_eq!(wait_for_readers(&rx, 0, Duration::from_millis(1)), 0);
    }

    #[test]
    fn reader_wait_is_bounded_when_a_pipe_never_closes() {
        let (_tx, rx) = mpsc::channel::<()>();
        let start = Instant::now();
        assert_eq!(wait_for_readers(&rx, 1, Duration::from_millis(10)), 0);
        assert!(start.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn full_event_queue_drops_and_counts_line_without_blocking() {
        let (tx, _rx) = mpsc::sync_channel(0);
        let dropped = AtomicU64::new(0);
        let result = try_send_line(&tx, 1, "stdout", "line".to_owned(), &dropped);
        assert!(matches!(result, Err(mpsc::TrySendError::Full(_))));
        assert_eq!(dropped.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn strips_carriage_returns_and_terminal_sequences() {
        assert_eq!(strip_ansi("first\r\n\u{1b}]0;title\u{7}second"), "first\nsecond");
        assert_eq!(strip_ansi("before\u{1b}]title\u{1b}\\after"), "beforeafter");
        assert_eq!(strip_ansi("left\u{1b}Pignored payload\u{1b}\\right"), "leftright");
    }
    #[test]
    fn formats_json_without_panicking_on_nested_values() {
        let value = serde_json::json!({"jsonrpc":"2.0","id":"x","result":{"content":[{"type":"text","text":"ok"}],"metadata":{"items":[1,2,3]}}});
        let (severity, text) = format_json_event(&value, "stdout", true);
        assert_eq!(severity, Severity::Success);
        assert!(text.contains("Tool result"));
    }
}


fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(format!("Desktop Commander Console v{APP_VERSION}"))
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
