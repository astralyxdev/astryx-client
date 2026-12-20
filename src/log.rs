//! The app's log: what developer mode shows. Written from any thread, kept
//! in memory (the newest `CAPACITY` lines) and echoed to stderr.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

const CAPACITY: usize = 2000;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Debug,
    Info,
    Warn,
    Error,
}

impl Level {
    pub fn label(self) -> &'static str {
        match self {
            Level::Debug => "DEBUG",
            Level::Info => "INFO",
            Level::Warn => "WARN",
            Level::Error => "ERROR",
        }
    }
}

#[derive(Clone)]
pub struct Entry {
    /// Since the app started.
    pub at: Duration,
    pub level: Level,
    pub target: &'static str,
    pub message: String,
}

static START: LazyLock<Instant> = LazyLock::new(Instant::now);
static ENTRIES: Mutex<VecDeque<Entry>> = Mutex::new(VecDeque::new());
static VERSION: AtomicU64 = AtomicU64::new(0);

pub fn write(level: Level, target: &'static str, message: impl Into<String>) {
    let entry = Entry {
        at: START.elapsed(),
        level,
        target,
        message: message.into(),
    };
    eprintln!("{:>10.3} {:<5} {}: {}", entry.at.as_secs_f64(), level.label(), target, entry.message);
    let mut entries = ENTRIES.lock().unwrap_or_else(|e| e.into_inner());
    if entries.len() >= CAPACITY {
        entries.pop_front();
    }
    entries.push_back(entry);
    VERSION.fetch_add(1, Ordering::Relaxed);
}

pub fn debug(target: &'static str, message: impl Into<String>) {
    write(Level::Debug, target, message)
}

pub fn info(target: &'static str, message: impl Into<String>) {
    write(Level::Info, target, message)
}

pub fn warn(target: &'static str, message: impl Into<String>) {
    write(Level::Warn, target, message)
}

pub fn error(target: &'static str, message: impl Into<String>) {
    write(Level::Error, target, message)
}

/// Bumps on every new line, so the UI knows when to redraw.
pub fn version() -> u64 {
    VERSION.load(Ordering::Relaxed)
}

pub fn entries() -> Vec<Entry> {
    ENTRIES.lock().unwrap_or_else(|e| e.into_inner()).clone().into()
}

/// Every line, as plain text.
pub fn as_text() -> String {
    entries()
        .iter()
        .map(|e| format!("{:>9.3} {:<5} {}: {}", e.at.as_secs_f64(), e.level.label(), e.target, e.message))
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn clear() {
    ENTRIES.lock().unwrap_or_else(|e| e.into_inner()).clear();
    VERSION.fetch_add(1, Ordering::Relaxed);
}

/// Starts the clock, so times count from launch, and takes in the proxy
/// core's logs (it reports through `tracing`).
pub fn init() {
    use tracing_subscriber::prelude::*;
    LazyLock::force(&START);
    tracing_subscriber::registry().with(CoreLogs).try_init().ok();
}

/// Passes the core's `tracing` events (info and up) on as "core" lines.
struct CoreLogs;

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for CoreLogs {
    // Decided once per call site, and the max level tells `tracing` to skip
    // debug and trace events outright: the core's hot paths are full of
    // them, and asking per event costs throughput.
    fn register_callsite(&self, metadata: &'static tracing::Metadata<'static>) -> tracing::subscriber::Interest {
        if *metadata.level() <= tracing::Level::INFO {
            tracing::subscriber::Interest::always()
        } else {
            tracing::subscriber::Interest::never()
        }
    }

    fn max_level_hint(&self) -> Option<tracing::level_filters::LevelFilter> {
        Some(tracing::level_filters::LevelFilter::INFO)
    }

    fn enabled(
        &self,
        metadata: &tracing::Metadata<'_>,
        _: tracing_subscriber::layer::Context<'_, S>,
    ) -> bool {
        *metadata.level() <= tracing::Level::INFO
    }

    fn on_event(&self, event: &tracing::Event<'_>, _: tracing_subscriber::layer::Context<'_, S>) {
        let mut message = Message::default();
        event.record(&mut message);
        let level = match *event.metadata().level() {
            tracing::Level::ERROR => Level::Error,
            tracing::Level::WARN => Level::Warn,
            tracing::Level::INFO => Level::Info,
            _ => Level::Debug,
        };
        write(level, "core", message.text);
    }
}

#[derive(Default)]
struct Message {
    text: String,
}

impl tracing::field::Visit for Message {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            self.text.insert_str(0, &format!("{value:?}"));
        } else {
            self.text.push_str(&format!(" {}={value:?}", field.name()));
        }
    }

    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        if field.name() == "message" {
            self.text.insert_str(0, value);
        } else {
            self.text.push_str(&format!(" {}={value}", field.name()));
        }
    }
}
