//! Debounced async checking engine with cancellation and per-paragraph caching.

use std::{
    collections::{HashMap, VecDeque},
    future::Future,
    pin::Pin,
    sync::Arc,
    time::Duration,
};

use slacker_ui::UnderlineCategory;
use tokio::{
    runtime::Handle,
    sync::mpsc,
    task::JoinHandle,
    time::{Instant, Sleep},
};

use crate::{
    ax::{AppInstance, joined_offset, paragraph_lengths, utf16_slice, word_edits},
    backend::{Correction, FixBackend, FixError},
};

/// Default pause after an edit before sending changed paragraphs to the backend.
pub(crate) const DEFAULT_DEBOUNCE: Duration = Duration::from_millis(200);
/// Default upper bound on cached paragraph corrections.
const DEFAULT_CACHE_CAPACITY: usize = 256;

/// Classification of the observed draft produced by the AX reader.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DraftKind {
    Plain,
    Rich,
}

/// Snapshot of a focused draft read from Accessibility without mutating selection or clipboard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DraftSnapshot {
    pub(crate) app: AppInstance,
    pub(crate) field_id: u64,
    pub(crate) paragraphs: Vec<String>,
    pub(crate) full_text: String,
    pub(crate) kind: DraftKind,
}

/// Localized edit suggestion anchored in full-draft UTF-16 offsets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SuggestionSpan {
    pub(crate) paragraph_index: usize,
    pub(crate) start_utf16: usize,
    pub(crate) end_utf16: usize,
    pub(crate) original: String,
    pub(crate) replacement: String,
    pub(crate) alternatives: Vec<String>,
    pub(crate) category: UnderlineCategory,
}

/// Localized edit suggestion anchored in paragraph-local UTF-16 offsets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParagraphSpan {
    pub(crate) start_utf16: usize,
    pub(crate) end_utf16: usize,
    pub(crate) original: String,
    pub(crate) replacement: String,
    pub(crate) alternatives: Vec<String>,
    pub(crate) category: UnderlineCategory,
}

const GRAMMAR_WORD_SWAPS: &[(&str, &str)] = &[
    ("a", "an"),
    ("is", "are"),
    ("was", "were"),
    ("has", "have"),
    ("do", "does"),
    ("this", "these"),
    ("that", "those"),
    ("who", "whom"),
    ("their", "there"),
    ("their", "they're"),
    ("there", "they're"),
    ("your", "you're"),
    ("affect", "effect"),
    ("then", "than"),
    ("fewer", "less"),
];

fn is_punctuation_only(value: &str) -> bool {
    !value.is_empty() && value.chars().all(|ch| ch.is_ascii_punctuation())
}

fn eq_ignoring_whitespace_ascii_case(a: &str, b: &str) -> bool {
    a.chars()
        .filter(|ch| !ch.is_whitespace())
        .map(|ch| ch.to_ascii_lowercase())
        .eq(b
            .chars()
            .filter(|ch| !ch.is_whitespace())
            .map(|ch| ch.to_ascii_lowercase()))
}

fn eq_ignoring_punctuation_and_case(a: &str, b: &str) -> bool {
    a.chars()
        .filter(|ch| ch.is_alphanumeric())
        .map(|ch| ch.to_ascii_lowercase())
        .eq(b
            .chars()
            .filter(|ch| ch.is_alphanumeric())
            .map(|ch| ch.to_ascii_lowercase()))
}

fn is_grammar_word_swap(orig: &str, repl: &str) -> bool {
    let a = orig.to_ascii_lowercase();
    let b = repl.to_ascii_lowercase();
    GRAMMAR_WORD_SWAPS
        .iter()
        .any(|&(left, right)| (a == left && b == right) || (a == right && b == left))
}

/// Classifies a localized edit into [`UnderlineCategory::Spelling`],
/// [`UnderlineCategory::Grammar`], or [`UnderlineCategory::Clarity`].
pub(crate) fn classify_suggestion_category(original: &str, replacement: &str) -> UnderlineCategory {
    let orig = original.trim();
    let repl = replacement.trim();
    if orig.is_empty() && !repl.is_empty() {
        return UnderlineCategory::Grammar;
    }
    if !orig.is_empty() && repl.is_empty() {
        return if is_punctuation_only(orig) {
            UnderlineCategory::Grammar
        } else {
            UnderlineCategory::Clarity
        };
    }

    let orig_words = orig.split_whitespace().count();
    let repl_words = repl.split_whitespace().count();
    if orig_words > 1 || repl_words > 1 {
        if eq_ignoring_whitespace_ascii_case(orig, repl) {
            return UnderlineCategory::Spelling;
        }
        if eq_ignoring_punctuation_and_case(orig, repl) {
            return UnderlineCategory::Grammar;
        }
        return if orig_words >= 3 || repl_words >= 3 {
            UnderlineCategory::Clarity
        } else {
            UnderlineCategory::Grammar
        };
    }

    if orig.eq_ignore_ascii_case(repl) || eq_ignoring_punctuation_and_case(orig, repl) {
        return UnderlineCategory::Grammar;
    }
    if is_grammar_word_swap(orig, repl) {
        return UnderlineCategory::Grammar;
    }
    UnderlineCategory::Spelling
}

/// Complete set of suggestions emitted for one checked draft snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SuggestionSnapshot {
    pub(crate) app: AppInstance,
    pub(crate) field_id: u64,
    pub(crate) checked_text: String,
    pub(crate) kind: DraftKind,
    pub(crate) suggestions: Vec<SuggestionSpan>,
    /// Populated with the full corrected draft when any checked paragraph triggered
    /// the >30% word-level edit-distance guardrail.
    pub(crate) large_rewrite: Option<String>,
}

/// Structured event stream emitted by [`ActiveEditorEngine`] for the overlay layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ObserverEvent {
    Suggestions(SuggestionSnapshot),
    Cleared,
    Preparing(AppInstance),
    CheckFailed { app: AppInstance, error: FixError },
}

/// Boxed `Send` future returned by [`TextChecker::check`].
pub(crate) type CheckFuture<'a> =
    Pin<Box<dyn Future<Output = Result<Correction, FixError>> + Send + 'a>>;

/// Boxed `Send` future returned by [`TextChecker::check_paragraph`].
pub(crate) type CheckParagraphFuture<'a> =
    Pin<Box<dyn Future<Output = Result<CachedParagraph, FixError>> + Send + 'a>>;

/// Async text-checking backend abstracted so unit tests can inject controllable fakes.
pub(crate) trait TextChecker: Send + Sync {
    fn check<'a>(&'a self, text: &'a str) -> CheckFuture<'a>;

    fn check_paragraph<'a>(&'a self, text: &'a str) -> CheckParagraphFuture<'a> {
        let original = text.to_owned();
        let fut = self.check(text);
        Box::pin(async move {
            let correction = fut.await?;
            Ok(CachedParagraph::from_correction(&original, correction))
        })
    }
}

impl TextChecker for FixBackend {
    fn check<'a>(&'a self, text: &'a str) -> CheckFuture<'a> {
        Box::pin(self.fix(text))
    }
}

/// Cached correction result for a single paragraph string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CachedParagraph {
    pub(crate) spans: Vec<ParagraphSpan>,
    pub(crate) large_rewrite: Option<String>,
}

impl CachedParagraph {
    /// Builds a [`CachedParagraph`] by diffing a full-paragraph [`Correction`] against `original`.
    pub(crate) fn from_correction(original: &str, correction: Correction) -> Self {
        let spans = if original == correction.text {
            Vec::new()
        } else {
            let orig_units: Vec<u16> = original.encode_utf16().collect();
            word_edits(original, &correction.text)
                .into_iter()
                .filter_map(|edit| {
                    let orig_slice = utf16_slice(&orig_units, edit.start, edit.end);
                    if orig_slice == edit.replacement {
                        return None;
                    }
                    let category = classify_suggestion_category(&orig_slice, &edit.replacement);
                    Some(ParagraphSpan {
                        start_utf16: edit.start,
                        end_utf16: edit.end,
                        original: orig_slice,
                        replacement: edit.replacement,
                        alternatives: Vec::new(),
                        category,
                    })
                })
                .collect()
        };
        let large_rewrite = correction.large_rewrite.then_some(correction.text);
        Self {
            spans,
            large_rewrite,
        }
    }
}

/// Bounded FIFO cache mapping unchanged paragraph text to its last correction.
#[derive(Debug)]
pub(crate) struct ParagraphCache {
    capacity: usize,
    entries: HashMap<String, CachedParagraph>,
    order: VecDeque<String>,
}

impl Default for ParagraphCache {
    fn default() -> Self {
        Self::with_capacity(DEFAULT_CACHE_CAPACITY)
    }
}

impl ParagraphCache {
    /// Creates a cache holding at most `capacity` distinct paragraph entries.
    pub(crate) fn with_capacity(capacity: usize) -> Self {
        Self {
            capacity,
            entries: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    pub(crate) fn get(&self, paragraph: &str) -> Option<&CachedParagraph> {
        self.entries.get(paragraph)
    }

    pub(crate) fn insert(&mut self, paragraph: String, value: CachedParagraph) {
        if self.capacity == 0 {
            return;
        }
        if let Some(existing) = self.entries.get_mut(&paragraph) {
            *existing = value;
            return;
        }
        while self.entries.len() >= self.capacity {
            if let Some(oldest) = self.order.pop_front() {
                self.entries.remove(&oldest);
            } else {
                break;
            }
        }
        self.order.push_back(paragraph.clone());
        self.entries.insert(paragraph, value);
    }

    #[cfg(test)]
    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }
}

/// Maps per-paragraph original/corrected pairs into localized UTF-16 [`SuggestionSpan`]s
/// anchored against `paragraphs.join("\n")`.
#[cfg(test)]
pub(crate) fn diff_paragraph_suggestions(
    paragraphs: &[String],
    corrected_paragraphs: &[String],
) -> Vec<SuggestionSpan> {
    let lengths = paragraph_lengths(paragraphs);
    let mut spans = Vec::new();
    for (paragraph_index, (original, corrected)) in paragraphs
        .iter()
        .zip(corrected_paragraphs.iter())
        .enumerate()
    {
        if original == corrected {
            continue;
        }
        let orig_units: Vec<u16> = original.encode_utf16().collect();
        for edit in word_edits(original, corrected) {
            let orig_slice = utf16_slice(&orig_units, edit.start, edit.end);
            if orig_slice == edit.replacement {
                continue;
            }
            let category = classify_suggestion_category(&orig_slice, &edit.replacement);
            spans.push(SuggestionSpan {
                paragraph_index,
                start_utf16: joined_offset(&lengths, paragraph_index, edit.start),
                end_utf16: joined_offset(&lengths, paragraph_index, edit.end),
                original: orig_slice,
                replacement: edit.replacement,
                alternatives: Vec::new(),
                category,
            });
        }
    }
    spans
}

enum EngineCommand {
    DraftObserved(DraftSnapshot),
    FocusCleared,
    Preparing(AppInstance),
    #[cfg(test)]
    SetChecker(Option<Arc<dyn TextChecker>>),
}

struct CheckCompletion {
    generation: u64,
    draft: DraftSnapshot,
    outcome: Result<Vec<(String, CachedParagraph)>, FixError>,
}

/// Coordinates debounced AX draft checks on Tokio with cancellation and paragraph caching.
pub(crate) struct ActiveEditorEngine {
    cmd_tx: mpsc::UnboundedSender<EngineCommand>,
    task: JoinHandle<()>,
}

impl std::fmt::Debug for ActiveEditorEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ActiveEditorEngine")
            .field("finished", &self.task.is_finished())
            .finish_non_exhaustive()
    }
}

impl ActiveEditorEngine {
    /// Spawns the coordinator task on `handle` using `debounce` and returns its event stream.
    ///
    /// Passing `None` starts the engine with AI checking disabled so no backend
    /// requests are dispatched until a backend is enabled (ADR 0012).
    pub(crate) fn new(
        checker: Option<Arc<dyn TextChecker>>,
        debounce: Duration,
        handle: &Handle,
    ) -> (Self, mpsc::UnboundedReceiver<ObserverEvent>) {
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let (event_tx, event_rx) = mpsc::unbounded_channel();
        let coordinator = Coordinator::new(checker, debounce, cmd_rx, event_tx);
        let task = handle.spawn(coordinator.run());
        (Self { cmd_tx, task }, event_rx)
    }

    /// Submits a newly observed draft snapshot, resetting the debounce timer and
    /// cancelling any stale in-flight check.
    pub(crate) fn observe(&self, draft: DraftSnapshot) {
        let _ = self.cmd_tx.send(EngineCommand::DraftObserved(draft));
    }

    /// Cancels any pending or in-flight check and emits [`ObserverEvent::Cleared`].
    pub(crate) fn clear_focus(&self) {
        let _ = self.cmd_tx.send(EngineCommand::FocusCleared);
    }

    /// Reports that an Electron app instance is waiting for its AX tree to initialize.
    pub(crate) fn emit_preparing(&self, app: AppInstance) {
        let _ = self.cmd_tx.send(EngineCommand::Preparing(app));
    }

    /// Swaps or disables the active checker, cancels in-flight checks, clears the
    /// paragraph cache, and emits [`ObserverEvent::Cleared`] when disabled.
    #[cfg(test)]
    pub(crate) fn set_checker(&self, checker: Option<Arc<dyn TextChecker>>) {
        let _ = self.cmd_tx.send(EngineCommand::SetChecker(checker));
    }
}

impl Drop for ActiveEditorEngine {
    fn drop(&mut self) {
        self.task.abort();
    }
}

struct InFlightCheck {
    task: JoinHandle<()>,
}

impl InFlightCheck {
    fn cancel(self) {
        self.task.abort();
    }
}

struct Coordinator {
    checker: Option<Arc<dyn TextChecker>>,
    debounce: Duration,
    cmd_rx: mpsc::UnboundedReceiver<EngineCommand>,
    event_tx: mpsc::UnboundedSender<ObserverEvent>,
    done_tx: mpsc::UnboundedSender<CheckCompletion>,
    done_rx: mpsc::UnboundedReceiver<CheckCompletion>,
    cache: ParagraphCache,
    pending_draft: Option<DraftSnapshot>,
    pending_deadline: Option<Pin<Box<Sleep>>>,
    in_flight: Option<InFlightCheck>,
    last_checked: Option<(AppInstance, u64, String)>,
    generation: u64,
}

impl Coordinator {
    fn new(
        checker: Option<Arc<dyn TextChecker>>,
        debounce: Duration,
        cmd_rx: mpsc::UnboundedReceiver<EngineCommand>,
        event_tx: mpsc::UnboundedSender<ObserverEvent>,
    ) -> Self {
        let (done_tx, done_rx) = mpsc::unbounded_channel();
        Self {
            checker,
            debounce,
            cmd_rx,
            event_tx,
            done_tx,
            done_rx,
            cache: ParagraphCache::default(),
            pending_draft: None,
            pending_deadline: None,
            in_flight: None,
            last_checked: None,
            generation: 0,
        }
    }

    async fn run(mut self) {
        loop {
            tokio::select! {
                cmd = self.cmd_rx.recv() => {
                    let Some(cmd) = cmd else {
                        self.cancel_in_flight();
                        break;
                    };
                    self.handle_command(cmd);
                }
                () = wait_opt(self.pending_deadline.as_mut()) => {
                    self.pending_deadline = None;
                    if let Some(draft) = self.pending_draft.take() {
                        self.start_check(draft);
                    }
                }
                done = self.done_rx.recv() => {
                    if let Some(completion) = done {
                        self.handle_completion(completion);
                    }
                }
            }
        }
    }

    fn handle_command(&mut self, cmd: EngineCommand) {
        match cmd {
            EngineCommand::DraftObserved(draft) => self.handle_draft(draft),
            EngineCommand::FocusCleared => self.handle_clear(),
            EngineCommand::Preparing(app) => {
                let _ = self.event_tx.send(ObserverEvent::Preparing(app));
            }
            #[cfg(test)]
            EngineCommand::SetChecker(checker) => {
                self.generation = self.generation.wrapping_add(1);
                self.cancel_in_flight();
                self.pending_draft = None;
                self.pending_deadline = None;
                let disabled = checker.is_none();
                self.checker = checker;
                self.cache.clear();
                self.last_checked = None;
                if disabled {
                    let _ = self.event_tx.send(ObserverEvent::Cleared);
                }
            }
        }
    }

    fn handle_draft(&mut self, draft: DraftSnapshot) {
        if self.checker.is_none() {
            return;
        }
        let matches_last = self
            .last_checked
            .as_ref()
            .is_some_and(|(app, field, text)| {
                app == &draft.app && *field == draft.field_id && text == &draft.full_text
            });
        if matches_last && self.in_flight.is_none() && self.pending_draft.is_none() {
            return;
        }
        self.generation = self.generation.wrapping_add(1);
        self.cancel_in_flight();
        if matches_last {
            self.pending_draft = None;
            self.pending_deadline = None;
            return;
        }
        self.pending_draft = Some(draft);
        self.pending_deadline = Some(Box::pin(tokio::time::sleep_until(
            Instant::now() + self.debounce,
        )));
    }

    fn handle_clear(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.cancel_in_flight();
        self.pending_draft = None;
        self.pending_deadline = None;
        self.last_checked = None;
        let _ = self.event_tx.send(ObserverEvent::Cleared);
    }

    fn start_check(&mut self, draft: DraftSnapshot) {
        let Some(checker) = self.checker.as_ref().map(Arc::clone) else {
            return;
        };
        let uncached = collect_uncached_paragraphs(&draft.paragraphs, &self.cache);
        if uncached.is_empty() {
            self.emit_snapshot_from_cache(draft);
            return;
        }

        let generation = self.generation;
        let done_tx = self.done_tx.clone();
        let task = tokio::spawn(async move {
            let mut results = Vec::with_capacity(uncached.len());
            for paragraph in uncached {
                match checker.check_paragraph(&paragraph).await {
                    Ok(cached) => {
                        results.push((paragraph, cached));
                    }
                    Err(error) => {
                        let _ = done_tx.send(CheckCompletion {
                            generation,
                            draft,
                            outcome: Err(error),
                        });
                        return;
                    }
                }
            }
            let _ = done_tx.send(CheckCompletion {
                generation,
                draft,
                outcome: Ok(results),
            });
        });
        self.in_flight = Some(InFlightCheck { task });
    }

    fn handle_completion(&mut self, completion: CheckCompletion) {
        if completion.generation != self.generation {
            return;
        }
        self.in_flight = None;
        match completion.outcome {
            Ok(results) => {
                for (paragraph, entry) in results {
                    self.cache.insert(paragraph, entry);
                }
                self.emit_snapshot_from_cache(completion.draft);
            }
            Err(error) => {
                let _ = self.event_tx.send(ObserverEvent::CheckFailed {
                    app: completion.draft.app,
                    error,
                });
            }
        }
    }

    fn emit_snapshot_from_cache(&mut self, draft: DraftSnapshot) {
        let lengths = paragraph_lengths(&draft.paragraphs);
        let mut any_large_rewrite = false;
        let mut suggestions = Vec::new();
        let mut rewritten_paragraphs = Vec::with_capacity(draft.paragraphs.len());

        for (paragraph_index, paragraph) in draft.paragraphs.iter().enumerate() {
            if paragraph.trim().is_empty() {
                rewritten_paragraphs.push(paragraph.as_str());
                continue;
            }
            if let Some(cached) = self.cache.get(paragraph) {
                if let Some(rewritten) = cached.large_rewrite.as_deref() {
                    any_large_rewrite = true;
                    rewritten_paragraphs.push(rewritten);
                } else {
                    rewritten_paragraphs.push(paragraph.as_str());
                }
                for span in &cached.spans {
                    suggestions.push(SuggestionSpan {
                        paragraph_index,
                        start_utf16: joined_offset(&lengths, paragraph_index, span.start_utf16),
                        end_utf16: joined_offset(&lengths, paragraph_index, span.end_utf16),
                        original: span.original.clone(),
                        replacement: span.replacement.clone(),
                        alternatives: span.alternatives.clone(),
                        category: span.category,
                    });
                }
            } else {
                rewritten_paragraphs.push(paragraph.as_str());
            }
        }

        let large_rewrite = any_large_rewrite.then(|| rewritten_paragraphs.join("\n"));
        self.last_checked = Some((draft.app.clone(), draft.field_id, draft.full_text.clone()));

        let snapshot = SuggestionSnapshot {
            app: draft.app,
            field_id: draft.field_id,
            checked_text: draft.full_text,
            kind: draft.kind,
            suggestions,
            large_rewrite,
        };
        let _ = self.event_tx.send(ObserverEvent::Suggestions(snapshot));
    }

    fn cancel_in_flight(&mut self) {
        if let Some(in_flight) = self.in_flight.take() {
            in_flight.cancel();
        }
    }
}

fn collect_uncached_paragraphs(paragraphs: &[String], cache: &ParagraphCache) -> Vec<String> {
    let mut uncached = Vec::new();
    for paragraph in paragraphs {
        if paragraph.trim().is_empty() || cache.get(paragraph).is_some() {
            continue;
        }
        if !uncached.contains(paragraph) {
            uncached.push(paragraph.clone());
        }
    }
    uncached
}

async fn wait_opt(sleep: Option<&mut Pin<Box<Sleep>>>) {
    if let Some(timer) = sleep {
        timer.as_mut().await;
    } else {
        std::future::pending::<()>().await;
    }
}

#[cfg(test)]
mod tests {
    use std::{
        sync::{Arc, Mutex},
        time::Duration,
    };

    use tokio::sync::Notify;

    use super::*;

    type FakeHandler = Box<dyn Fn(&str) -> Result<Correction, FixError> + Send + Sync>;

    struct FakeChecker {
        calls: Mutex<Vec<String>>,
        handler: FakeHandler,
    }

    impl FakeChecker {
        fn new(
            handler: impl Fn(&str) -> Result<Correction, FixError> + Send + Sync + 'static,
        ) -> Self {
            Self {
                calls: Mutex::new(Vec::new()),
                handler: Box::new(handler),
            }
        }

        fn calls(&self) -> Vec<String> {
            self.calls.lock().expect("fake checker calls lock").clone()
        }
    }

    impl TextChecker for FakeChecker {
        fn check<'a>(&'a self, text: &'a str) -> CheckFuture<'a> {
            self.calls
                .lock()
                .expect("fake checker calls lock")
                .push(text.to_owned());
            let result = (self.handler)(text);
            Box::pin(async move { result })
        }
    }

    struct DelayedChecker {
        started: Arc<Notify>,
        release: Arc<Notify>,
        calls: Mutex<Vec<String>>,
    }

    impl DelayedChecker {
        fn new(started: Arc<Notify>, release: Arc<Notify>) -> Self {
            Self {
                started,
                release,
                calls: Mutex::new(Vec::new()),
            }
        }
    }

    impl TextChecker for DelayedChecker {
        fn check<'a>(&'a self, text: &'a str) -> CheckFuture<'a> {
            let text_owned = text.to_owned();
            self.calls
                .lock()
                .expect("delayed calls lock")
                .push(text_owned.clone());
            let started = Arc::clone(&self.started);
            let release = Arc::clone(&self.release);
            Box::pin(async move {
                if text_owned == "slow" {
                    started.notify_one();
                    release.notified().await;
                    return Ok(Correction {
                        text: String::from("SLOW-STALE"),
                        large_rewrite: false,
                    });
                }
                Ok(Correction {
                    text: text_owned.replace("teh", "the"),
                    large_rewrite: false,
                })
            })
        }
    }

    fn draft(paragraphs: &[&str], field_id: u64) -> DraftSnapshot {
        let paragraphs: Vec<String> = paragraphs.iter().map(|p| (*p).to_owned()).collect();
        let full_text = paragraphs.join("\n");
        DraftSnapshot {
            app: AppInstance {
                pid: 42,
                bundle_id: String::from("com.tinyspeck.slackmacgap"),
            },
            field_id,
            paragraphs,
            full_text,
            kind: DraftKind::Plain,
        }
    }

    #[tokio::test]
    async fn debounces_rapid_edits_into_single_check() {
        let checker = Arc::new(FakeChecker::new(|text| {
            Ok(Correction::from_non_empty(text, text.replace("teh", "the")))
        }));
        let checker_dyn: Arc<dyn TextChecker> = Arc::<FakeChecker>::clone(&checker);
        let (engine, mut events) = ActiveEditorEngine::new(
            Some(checker_dyn),
            Duration::from_millis(60),
            &Handle::current(),
        );

        engine.observe(draft(&["t"], 1));
        tokio::time::sleep(Duration::from_millis(15)).await;
        engine.observe(draft(&["te"], 1));
        tokio::time::sleep(Duration::from_millis(15)).await;
        engine.observe(draft(&["teh cat"], 1));

        let event = tokio::time::timeout(Duration::from_secs(1), events.recv())
            .await
            .expect("debounce event should arrive")
            .expect("channel should remain open");

        assert_eq!(
            checker.calls(),
            vec![String::from("teh cat")],
            "expected only the final debounced draft to be checked"
        );
        match event {
            ObserverEvent::Suggestions(snapshot) => {
                assert_eq!(snapshot.checked_text, "teh cat", "checked text mismatch");
                assert_eq!(snapshot.suggestions.len(), 1, "expected one suggestion");
                assert_eq!(
                    snapshot.suggestions[0].replacement, "the",
                    "replacement mismatch"
                );
            }
            other => panic!("expected Suggestions event, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn cancels_in_flight_check_on_new_edit() {
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let checker: Arc<dyn TextChecker> = Arc::new(DelayedChecker::new(
            Arc::clone(&started),
            Arc::clone(&release),
        ));
        let (engine, mut events) =
            ActiveEditorEngine::new(Some(checker), Duration::from_millis(15), &Handle::current());

        engine.observe(draft(&["slow"], 1));
        tokio::time::timeout(Duration::from_secs(1), started.notified())
            .await
            .expect("slow check should start");

        engine.observe(draft(&["teh fix"], 1));
        release.notify_waiters();

        let event = tokio::time::timeout(Duration::from_secs(1), events.recv())
            .await
            .expect("replacement check event should arrive")
            .expect("channel should remain open");

        match event {
            ObserverEvent::Suggestions(snapshot) => {
                assert_eq!(
                    snapshot.checked_text, "teh fix",
                    "stale slow check must not be emitted"
                );
                assert_eq!(
                    snapshot.suggestions[0].replacement, "the",
                    "fix replacement"
                );
            }
            other => panic!("expected Suggestions event for new edit, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn cancels_in_flight_check_on_focus_loss() {
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let checker: Arc<dyn TextChecker> = Arc::new(DelayedChecker::new(
            Arc::clone(&started),
            Arc::clone(&release),
        ));
        let (engine, mut events) =
            ActiveEditorEngine::new(Some(checker), Duration::from_millis(15), &Handle::current());

        engine.observe(draft(&["slow"], 1));
        tokio::time::timeout(Duration::from_secs(1), started.notified())
            .await
            .expect("slow check should start");

        engine.clear_focus();
        release.notify_waiters();

        let event = tokio::time::timeout(Duration::from_secs(1), events.recv())
            .await
            .expect("Cleared event should arrive")
            .expect("channel should remain open");
        assert_eq!(
            event,
            ObserverEvent::Cleared,
            "expected Cleared on focus loss"
        );

        let stray = tokio::time::timeout(Duration::from_millis(80), events.recv()).await;
        assert!(stray.is_err(), "stale check must not emit after focus loss");
    }

    #[tokio::test]
    async fn caches_unchanged_paragraphs_across_edits() {
        let checker = Arc::new(FakeChecker::new(|text| {
            Ok(Correction::from_non_empty(
                text,
                text.replace("wrng", "wrong"),
            ))
        }));
        let checker_dyn: Arc<dyn TextChecker> = Arc::<FakeChecker>::clone(&checker);
        let (engine, mut events) = ActiveEditorEngine::new(
            Some(checker_dyn),
            Duration::from_millis(15),
            &Handle::current(),
        );

        engine.observe(draft(&["first ok", "second wrng"], 1));
        let first_event = tokio::time::timeout(Duration::from_secs(1), events.recv())
            .await
            .expect("first event")
            .expect("channel open");
        assert!(
            matches!(first_event, ObserverEvent::Suggestions(_)),
            "expected Suggestions"
        );
        assert_eq!(
            checker.calls(),
            vec![String::from("first ok"), String::from("second wrng")],
            "both paragraphs should be checked initially"
        );

        engine.observe(draft(&["first ok", "second still wrng"], 1));
        let second_event = tokio::time::timeout(Duration::from_secs(1), events.recv())
            .await
            .expect("second event")
            .expect("channel open");
        assert!(
            matches!(second_event, ObserverEvent::Suggestions(_)),
            "expected Suggestions"
        );
        assert_eq!(
            checker.calls(),
            vec![
                String::from("first ok"),
                String::from("second wrng"),
                String::from("second still wrng"),
            ],
            "unchanged first paragraph must be served from cache"
        );
    }

    #[tokio::test]
    async fn propagates_large_rewrite_and_errors() {
        let checker: Arc<dyn TextChecker> = Arc::new(FakeChecker::new(|text| {
            if text == "fail" {
                return Err(FixError::Timeout);
            }
            Ok(Correction {
                text: String::from("completely rewritten text here now"),
                large_rewrite: true,
            })
        }));
        let (engine, mut events) =
            ActiveEditorEngine::new(Some(checker), Duration::from_millis(15), &Handle::current());

        engine.observe(draft(&["short draft"], 1));
        let event = tokio::time::timeout(Duration::from_secs(1), events.recv())
            .await
            .expect("large rewrite event")
            .expect("channel open");
        match event {
            ObserverEvent::Suggestions(snapshot) => {
                assert_eq!(
                    snapshot.large_rewrite.as_deref(),
                    Some("completely rewritten text here now"),
                    "large_rewrite text should propagate"
                );
            }
            other => panic!("expected Suggestions with large_rewrite, got {other:?}"),
        }

        engine.observe(draft(&["fail"], 1));
        let err_event = tokio::time::timeout(Duration::from_secs(1), events.recv())
            .await
            .expect("error event")
            .expect("channel open");
        assert_eq!(
            err_event,
            ObserverEvent::CheckFailed {
                app: AppInstance {
                    pid: 42,
                    bundle_id: String::from("com.tinyspeck.slackmacgap"),
                },
                error: FixError::Timeout,
            },
            "expected CheckFailed event on backend error"
        );
    }

    #[test]
    fn paragraph_cache_evicts_oldest_when_full() {
        let mut cache = ParagraphCache::with_capacity(2);
        cache.insert(
            String::from("a"),
            CachedParagraph {
                spans: Vec::new(),
                large_rewrite: None,
            },
        );
        cache.insert(
            String::from("b"),
            CachedParagraph {
                spans: Vec::new(),
                large_rewrite: None,
            },
        );
        cache.insert(
            String::from("c"),
            CachedParagraph {
                spans: Vec::new(),
                large_rewrite: None,
            },
        );
        assert_eq!(cache.len(), 2, "cache should respect capacity");
        assert!(cache.get("a").is_none(), "oldest entry should be evicted");
        assert!(cache.get("b").is_some(), "second entry should remain");
        assert!(cache.get("c").is_some(), "newest entry should remain");
    }

    #[test]
    fn diff_paragraph_suggestions_maps_utf16_offsets_across_paragraphs() {
        let paragraphs = vec![
            String::from("🚀 teh launch"),
            String::new(),
            String::from("plz ship"),
        ];
        let corrected = vec![
            String::from("🚀 the launch"),
            String::new(),
            String::from("please ship"),
        ];
        let spans = diff_paragraph_suggestions(&paragraphs, &corrected);
        // "🚀" is 2 UTF-16 code units, space is 1 -> "teh" starts at 3, ends at 6.
        // Paragraph 0 len: 2 + 1 + 3 + 1 + 6 = 13, newline -> 14.
        // Paragraph 1 len: 0, newline -> 15.
        // "plz" in paragraph 2 -> start 15, end 18.
        assert_eq!(
            spans,
            vec![
                SuggestionSpan {
                    paragraph_index: 0,
                    start_utf16: 3,
                    end_utf16: 6,
                    original: String::from("teh"),
                    replacement: String::from("the"),
                    alternatives: Vec::new(),
                    category: UnderlineCategory::Spelling,
                },
                SuggestionSpan {
                    paragraph_index: 2,
                    start_utf16: 15,
                    end_utf16: 18,
                    original: String::from("plz"),
                    replacement: String::from("please"),
                    alternatives: Vec::new(),
                    category: UnderlineCategory::Spelling,
                },
            ],
            "UTF-16 suggestion spans should account for surrogate pairs and blank paragraphs"
        );
    }

    #[tokio::test]
    async fn disabled_checker_dispatches_no_requests_and_clears_overlays() {
        let checker = Arc::new(FakeChecker::new(|text| {
            Ok(Correction::from_non_empty(text, text.replace("teh", "the")))
        }));
        let (engine, mut events) =
            ActiveEditorEngine::new(None, Duration::from_millis(10), &Handle::current());

        engine.observe(draft(&["teh cat"], 1));
        let stray = tokio::time::timeout(Duration::from_millis(50), events.recv()).await;
        assert!(stray.is_err(), "disabled engine must not emit suggestions");

        let checker_dyn: Arc<dyn TextChecker> = Arc::<FakeChecker>::clone(&checker);
        engine.set_checker(Some(checker_dyn));
        engine.observe(draft(&["teh dog"], 1));
        let event = tokio::time::timeout(Duration::from_secs(1), events.recv())
            .await
            .expect("enabled check event")
            .expect("channel open");
        assert!(
            matches!(event, ObserverEvent::Suggestions(_)),
            "expected Suggestions after enabling checker"
        );

        engine.set_checker(None);
        let cleared = tokio::time::timeout(Duration::from_secs(1), events.recv())
            .await
            .expect("Cleared event")
            .expect("channel open");
        assert_eq!(cleared, ObserverEvent::Cleared);
        assert_eq!(
            checker.calls(),
            vec![String::from("teh dog")],
            "no requests dispatched while disabled"
        );
    }

    #[test]
    fn classifies_suggestions_into_spelling_grammar_and_clarity() {
        assert_eq!(
            classify_suggestion_category("teh", "the"),
            UnderlineCategory::Spelling
        );
        assert_eq!(
            classify_suggestion_category("alot", "a lot"),
            UnderlineCategory::Spelling
        );
        assert_eq!(
            classify_suggestion_category("", "very"),
            UnderlineCategory::Grammar
        );
        assert_eq!(
            classify_suggestion_category(",", ""),
            UnderlineCategory::Grammar
        );
        assert_eq!(
            classify_suggestion_category("a", "an"),
            UnderlineCategory::Grammar
        );
        assert_eq!(
            classify_suggestion_category("monday", "Monday"),
            UnderlineCategory::Grammar
        );
        assert_eq!(
            classify_suggestion_category("hello", "hello,"),
            UnderlineCategory::Grammar
        );
        assert_eq!(
            classify_suggestion_category("extra", ""),
            UnderlineCategory::Clarity
        );
        assert_eq!(
            classify_suggestion_category("in order to", "to"),
            UnderlineCategory::Clarity
        );
        assert_eq!(
            classify_suggestion_category("very big problem", "major issue"),
            UnderlineCategory::Clarity
        );
    }
}
