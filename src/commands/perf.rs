//! Lightweight JSONL performance tracing for command paths where latency matters.
//!
//! The tracer intentionally mirrors the small in-process span model used by
//! Shiny: commands create one span, record named step timings, and emit one
//! structured log record on completion. Logging is best-effort so perf tracing
//! never changes command behavior.

use super::*;
use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{Map, Value};
use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant, SystemTime},
};

const DEFAULT_PERF_LOG_FILE: &str = "jx-perf.log";
static NEXT_SPAN_ID: AtomicU64 = AtomicU64::new(1);

/// Rotating diagnostic destination for command performance spans.
#[derive(Debug, Clone)]
pub(super) struct PerfLog {
    writer: Option<LogSink>,
}

impl PerfLog {
    /// Opens the configured perf log, falling back to a no-op tracer on failure.
    pub(super) fn from_environment(environment: &RuntimeEnvironment) -> Self {
        let Some(path) = perf_log_path(environment) else {
            return Self::disabled();
        };
        LogSink::open(path)
            .map(|writer| Self {
                writer: Some(writer),
            })
            .unwrap_or_else(|_| Self::disabled())
    }

    pub(super) fn disabled() -> Self {
        Self { writer: None }
    }

    /// Starts a span that will log one perf event when ended or dropped.
    pub(super) fn start(
        &self,
        op: impl Into<String>,
        attrs: impl IntoIterator<Item = PerfAttr>,
    ) -> PerfSpan {
        let span_id = next_span_id();
        PerfSpan {
            writer: self.writer.clone(),
            trace_id: span_id.clone(),
            span_id,
            parent_span_id: None,
            op: normalized_name(op.into(), "unknown"),
            started_at: SystemTime::now(),
            started_instant: Instant::now(),
            attrs: attrs.into_iter().collect(),
            steps: Vec::new(),
            error: None,
            ended: false,
        }
    }

    /// Records an async request, marking it canceled if its future is dropped before a result.
    pub(super) async fn measure_request<T, E: fmt::Display>(
        &self,
        op: &str,
        attrs: impl IntoIterator<Item = PerfAttr>,
        request: impl std::future::Future<Output = Result<T, E>>,
        success_attrs: impl FnOnce(&T) -> Vec<PerfAttr>,
    ) -> Result<T, E> {
        let mut span = self.start(op, attrs);
        span.record_error("request canceled before completion");
        let result = request.await;
        span.error = result.as_ref().err().map(ToString::to_string);
        if let Ok(value) = &result {
            span.set(success_attrs(value));
        }
        span.end();
        result
    }
}

/// One active traced operation.
pub(super) struct PerfSpan {
    writer: Option<LogSink>,
    trace_id: String,
    span_id: String,
    parent_span_id: Option<String>,
    op: String,
    started_at: SystemTime,
    started_instant: Instant,
    attrs: Vec<PerfAttr>,
    steps: Vec<PerfStep>,
    error: Option<String>,
    ended: bool,
}

impl PerfSpan {
    /// Starts a step timer that can wrap work which records nested steps.
    pub(super) fn start_step(
        &mut self,
        name: impl Into<String>,
        attrs: impl IntoIterator<Item = PerfAttr>,
    ) -> PerfStepTimer {
        PerfStepTimer {
            name: normalized_name(name.into(), "step"),
            started: Instant::now(),
            attrs: attrs.into_iter().collect(),
        }
    }

    /// Records a completed step timer.
    pub(super) fn finish_step<E>(
        &mut self,
        timer: PerfStepTimer,
        attrs: impl IntoIterator<Item = PerfAttr>,
        error: Option<&E>,
    ) where
        E: fmt::Display,
    {
        let mut step_attrs = timer.attrs;
        step_attrs.extend(attrs);
        self.record_step_us(
            timer.name,
            micros(timer.started.elapsed()),
            step_attrs,
            error,
        );
    }

    /// Records a step whose duration was measured below the command layer.
    pub(super) fn record_step_us<E>(
        &mut self,
        name: impl Into<String>,
        duration_us: u64,
        attrs: impl IntoIterator<Item = PerfAttr>,
        error: Option<&E>,
    ) where
        E: fmt::Display,
    {
        self.steps.push(PerfStep {
            name: normalized_name(name.into(), "step"),
            duration_us,
            attrs: attrs.into_iter().collect(),
            error: error.map(ToString::to_string),
        });
    }

    /// Records non-timing details with a timestamp for execution-order analysis.
    pub(super) fn record_diagnostic<E>(
        &mut self,
        name: impl Into<String>,
        attrs: impl IntoIterator<Item = PerfAttr>,
        error: Option<&E>,
    ) where
        E: fmt::Display,
    {
        let mut attrs = attrs.into_iter().collect::<Vec<_>>();
        attrs.extend([
            perf_attr("diagnostic", true),
            perf_attr("recorded_at", format_system_time(SystemTime::now())),
        ]);
        self.record_step_us(name, 0, attrs, error);
    }

    /// Records one named step around a fallible operation.
    pub(super) fn measure<T, E>(
        &mut self,
        name: impl Into<String>,
        attrs: impl IntoIterator<Item = PerfAttr>,
        operation: impl FnOnce() -> Result<T, E>,
    ) -> Result<T, E>
    where
        E: fmt::Display,
    {
        self.measure_with_result_attrs(name, attrs, operation, |_| Vec::new())
    }

    /// Records one named step and lets callers add attributes derived from its result.
    pub(super) fn measure_with_result_attrs<T, E>(
        &mut self,
        name: impl Into<String>,
        attrs: impl IntoIterator<Item = PerfAttr>,
        operation: impl FnOnce() -> Result<T, E>,
        result_attrs: impl FnOnce(&Result<T, E>) -> Vec<PerfAttr>,
    ) -> Result<T, E>
    where
        E: fmt::Display,
    {
        let timer = self.start_step(name, attrs);
        let result = operation();
        let attrs = result_attrs(&result);
        self.finish_step(timer, attrs, result.as_ref().err());
        result
    }

    /// Adds attributes to the span event.
    pub(super) fn set(&mut self, attrs: impl IntoIterator<Item = PerfAttr>) {
        self.attrs.extend(attrs);
    }

    /// Marks the span as failed when the command returns an error.
    pub(super) fn record_error(&mut self, error: impl fmt::Display) {
        if self.error.is_none() {
            self.error = Some(error.to_string());
        }
    }

    /// Emits the span immediately. Dropping an un-ended span emits it too.
    pub(super) fn end(mut self) {
        self.finish();
    }

    fn finish(&mut self) {
        if self.ended {
            return;
        }
        self.ended = true;
        let Some(writer) = &self.writer else {
            return;
        };

        let _ = writer.append_json(&self.event());
    }

    fn event(&self) -> Value {
        let mut event = Map::new();
        event.insert("event".to_owned(), Value::String("perf".to_owned()));
        event.insert("trace_id".to_owned(), Value::String(self.trace_id.clone()));
        event.insert("span_id".to_owned(), Value::String(self.span_id.clone()));
        event.insert(
            "parent_span_id".to_owned(),
            self.parent_span_id
                .clone()
                .map(Value::String)
                .unwrap_or(Value::Null),
        );
        event.insert("op".to_owned(), Value::String(self.op.clone()));
        event.insert(
            "pid".to_owned(),
            Value::Number(u64::from(std::process::id()).into()),
        );
        event.insert(
            "status".to_owned(),
            Value::String(if self.error.is_some() { "error" } else { "ok" }.to_owned()),
        );
        event.insert(
            "started_at".to_owned(),
            Value::String(format_system_time(self.started_at)),
        );
        event.insert(
            "duration_us".to_owned(),
            Value::Number(micros(self.started_instant.elapsed()).into()),
        );
        insert_attrs(&mut event, &self.attrs);
        if !self.steps.is_empty() {
            event.insert(
                "steps".to_owned(),
                Value::Array(self.steps.iter().map(PerfStep::event).collect()),
            );
        }
        if let Some(error) = &self.error {
            event.insert("err".to_owned(), Value::String(error.clone()));
        }
        Value::Object(event)
    }
}

impl Drop for PerfSpan {
    fn drop(&mut self) {
        self.finish();
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PerfAttr {
    key: String,
    value: PerfValue,
}

/// Creates a structured perf attribute.
pub(super) fn perf_attr(key: impl Into<String>, value: impl Into<PerfValue>) -> PerfAttr {
    PerfAttr {
        key: key.into(),
        value: value.into(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum PerfValue {
    String(String),
    U64(u64),
    I64(i64),
    Bool(bool),
}

impl From<&str> for PerfValue {
    fn from(value: &str) -> Self {
        Self::String(value.to_owned())
    }
}

impl From<String> for PerfValue {
    fn from(value: String) -> Self {
        Self::String(value)
    }
}

impl From<&String> for PerfValue {
    fn from(value: &String) -> Self {
        Self::String(value.clone())
    }
}

impl From<usize> for PerfValue {
    fn from(value: usize) -> Self {
        Self::U64(value as u64)
    }
}

impl From<u64> for PerfValue {
    fn from(value: u64) -> Self {
        Self::U64(value)
    }
}

impl From<i64> for PerfValue {
    fn from(value: i64) -> Self {
        Self::I64(value)
    }
}

impl From<bool> for PerfValue {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PerfStepTimer {
    name: String,
    started: Instant,
    attrs: Vec<PerfAttr>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PerfStep {
    name: String,
    duration_us: u64,
    attrs: Vec<PerfAttr>,
    error: Option<String>,
}

impl PerfStep {
    fn event(&self) -> Value {
        let mut event = Map::new();
        event.insert("name".to_owned(), Value::String(self.name.clone()));
        event.insert(
            "duration_us".to_owned(),
            Value::Number(self.duration_us.into()),
        );
        insert_attrs(&mut event, &self.attrs);
        if let Some(error) = &self.error {
            event.insert("err".to_owned(), Value::String(error.clone()));
        }
        Value::Object(event)
    }
}

fn perf_log_path(environment: &RuntimeEnvironment) -> Option<PathBuf> {
    if let Some(path) = environment
        .variable("JX_PERF_LOG")
        .map(str::trim)
        .filter(|path| !path.is_empty())
    {
        if matches!(path, "off" | "false" | "0") {
            return None;
        }
        return Some(PathBuf::from(path));
    }

    environment
        .variable("XDG_STATE_HOME")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            environment
                .home_dir()
                .map(|home| home.join(".local").join("state"))
        })
        .map(|root| root.join("jx").join(DEFAULT_PERF_LOG_FILE))
}

fn insert_attrs(event: &mut Map<String, Value>, attrs: &[PerfAttr]) {
    for attr in attrs {
        event.insert(attr.key.clone(), attr.value.clone().into_json());
    }
}

impl PerfValue {
    fn into_json(self) -> Value {
        match self {
            Self::String(value) => Value::String(value),
            Self::U64(value) => Value::Number(value.into()),
            Self::I64(value) => Value::Number(value.into()),
            Self::Bool(value) => Value::Bool(value),
        }
    }
}

fn next_span_id() -> String {
    format!("{:016x}", NEXT_SPAN_ID.fetch_add(1, Ordering::Relaxed))
}

fn normalized_name(name: String, fallback: &str) -> String {
    let name = name.trim();
    if name.is_empty() {
        fallback.to_owned()
    } else {
        name.to_owned()
    }
}

fn micros(duration: Duration) -> u64 {
    duration.as_micros().min(u128::from(u64::MAX)) as u64
}

fn format_system_time(time: SystemTime) -> String {
    DateTime::<Utc>::from(time).to_rfc3339_opts(SecondsFormat::Micros, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn perf_span_writes_json_event_with_steps() {
        // Verifies: command tracing emits one grep-friendly JSONL record per span.
        let (root, log_path) = temp_perf_log_path("steps");
        let environment = RuntimeEnvironment::new(
            &root,
            [("JX_PERF_LOG".to_owned(), log_path.display().to_string())],
        );
        let log = PerfLog::from_environment(&environment);

        let mut span = log.start(
            "stack.publish",
            [perf_attr("repo", "example-owner/example-repo")],
        );
        span.measure(
            "update_stack",
            [perf_attr("component_nodes", 2_usize)],
            || Ok::<_, CommandError>(()),
        )
        .expect("step succeeds");
        span.end();

        let line = fs::read_to_string(&log_path).expect("perf log writes");
        let event: Value = serde_json::from_str(line.trim()).expect("perf line is json");
        assert_eq!(event["event"], "perf");
        assert_eq!(event["op"], "stack.publish");
        assert_eq!(event["status"], "ok");
        assert_eq!(event["repo"], "example-owner/example-repo");
        assert_eq!(event["steps"][0]["name"], "update_stack");
        assert_eq!(event["steps"][0]["component_nodes"], 2);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn perf_span_records_errors() {
        // Verifies: failed spans carry status and error text without changing control flow.
        let (root, log_path) = temp_perf_log_path("errors");
        let environment = RuntimeEnvironment::new(
            &root,
            [("JX_PERF_LOG".to_owned(), log_path.display().to_string())],
        );
        let log = PerfLog::from_environment(&environment);

        let mut span = log.start("stack.publish", Vec::new());
        span.record_error("network timeout");
        span.end();

        let line = fs::read_to_string(&log_path).expect("perf log writes");
        let event: Value = serde_json::from_str(line.trim()).expect("perf line is json");
        assert_eq!(event["status"], "error");
        assert_eq!(event["err"], "network timeout");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn async_request_spans_distinguish_completion_and_cancellation() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("jx-perf.log");
        let env = RuntimeEnvironment::new(
            root.path(),
            [("JX_PERF_LOG".to_owned(), path.display().to_string())],
        );
        let log = PerfLog::from_environment(&env);
        pollster::block_on(async {
            let mut pending = Box::pin(log.measure_request(
                "test.pending",
                [],
                std::future::pending::<Result<usize, &str>>(),
                |_| panic!("pending request completed"),
            ));
            assert!(futures::poll!(&mut pending).is_pending());
            drop(pending);
            assert_eq!(
                log.measure_request(
                    "test.complete",
                    [],
                    async { Ok::<_, &str>(3usize) },
                    |count| vec![perf_attr("mr_count", *count)],
                )
                .await,
                Ok(3)
            );
        });
        let events = fs::read_to_string(path)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(events[0]["status"], "error");
        assert_eq!(events[0]["err"], "request canceled before completion");
        assert_eq!(events[1]["status"], "ok");
        assert_eq!(events[1]["mr_count"], 3);
    }

    fn temp_perf_log_path(label: &str) -> (PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!(
            "jx-perf-test-{label}-{}-{}",
            std::process::id(),
            NEXT_SPAN_ID.fetch_add(1, Ordering::Relaxed),
        ));
        fs::create_dir_all(&root).expect("create perf test dir");
        let log_path = root.join("jx-perf.log");
        (root, log_path)
    }
}
