//! Which slice of the trace is on screen, and which slice is being measured.
//!
//! Both are held in **absolute bucket indices** — the monotonic count the trace
//! keeps in `buckets_produced` — never as positions within the retained window.
//! The retained window is a ring buffer whose oldest end is constantly being
//! dropped, so a relative position silently means something different one moment
//! to the next: a frozen view stored that way drifts backwards through the data
//! at exactly the sample rate, and a selection stored that way slides off the
//! burst it was drawn around. Absolute indices simply expire, which is a state
//! that can be detected and clamped.

use crate::trace::Trace;

/// The narrowest span the view can be zoomed to, in buckets.
///
/// One bucket is 1 ms and holds only min/max/sum/count — the raw samples behind
/// it are already gone by the time it reaches the trace. Below roughly one
/// bucket per pixel column, zooming therefore stops revealing anything and only
/// magnifies; this floor keeps that magnification bounded rather than pretending
/// there is more detail to reach.
const MIN_SPAN: u64 = 10;

/// A half-open window over the bucket timeline, in absolute bucket indices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start: u64,
    pub end: u64,
}

impl Span {
    pub fn len(self) -> u64 {
        self.end.saturating_sub(self.start)
    }

    pub fn is_empty(self) -> bool {
        self.len() == 0
    }

    /// Where an absolute bucket sits inside this span, as a `0..=1` fraction.
    /// `None` once it falls outside.
    pub fn fraction_of(self, bucket: u64) -> Option<f32> {
        if self.is_empty() || bucket < self.start || bucket > self.end {
            return None;
        }
        Some((bucket - self.start) as f32 / self.len() as f32)
    }

    /// The absolute bucket at a `0..=1` fraction across this span.
    pub fn bucket_at(self, fraction: f32) -> u64 {
        let offset = (self.len() as f64 * fraction.clamp(0.0, 1.0) as f64).round() as u64;
        self.start.saturating_add(offset)
    }

    /// Shrink to the part that is still retained, or `None` if all of it has
    /// aged out.
    fn clamped_to(self, bounds: Span) -> Option<Self> {
        let start = self.start.max(bounds.start);
        let end = self.end.min(bounds.end);
        (start < end).then_some(Span { start, end })
    }
}

/// The visible window, plus whatever the user has marked for measurement.
#[derive(Debug, Clone, Copy, Default)]
pub struct View {
    /// Width of the visible window in buckets. `None` shows everything retained.
    width: Option<u64>,
    /// Left edge of the visible window. `None` pins the *right* edge to the
    /// newest bucket, so the view keeps up with a running capture.
    start: Option<u64>,
    selection: Option<Span>,
}

impl View {
    /// Everything retained, following the live end.
    pub fn is_live(&self) -> bool {
        self.start.is_none()
    }

    /// Showing the whole retained history rather than a zoomed slice.
    pub fn is_full(&self) -> bool {
        self.width.is_none()
    }

    pub fn selection(&self) -> Option<Span> {
        self.selection
    }

    /// Back to showing everything, live, with nothing marked.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// The whole retained history.
    fn bounds(trace: &Trace) -> Span {
        Span {
            start: trace.oldest_bucket(),
            end: trace.buckets_produced(),
        }
    }

    /// The visible window, resolved against what the trace currently holds.
    pub fn span(&self, trace: &Trace) -> Span {
        let bounds = Self::bounds(trace);
        let Some(width) = self.width else {
            return bounds;
        };
        if bounds.is_empty() {
            return bounds;
        }

        let width = width.clamp(MIN_SPAN, bounds.len().max(MIN_SPAN));

        match self.start {
            // Tailing: the right edge rides the newest bucket.
            None => Span {
                start: bounds.end.saturating_sub(width).max(bounds.start),
                end: bounds.end,
            },
            // Frozen. Sliding rather than shrinking when the window runs past
            // an edge keeps the zoom level the user chose; only a window wider
            // than the whole history has to give any of it back.
            Some(start) => {
                let start = start.min(bounds.end.saturating_sub(width));
                let start = start.max(bounds.start);
                Span {
                    start,
                    end: (start + width).min(bounds.end),
                }
            }
        }
    }

    /// The span the readout should measure: the selection if there is one, the
    /// visible window otherwise.
    pub fn measured(&self, trace: &Trace) -> Span {
        self.selection
            .and_then(|span| span.clamped_to(Self::bounds(trace)))
            .unwrap_or_else(|| self.span(trace))
    }

    /// Whether the measured span is narrower than the whole retained history.
    ///
    /// Exactly the question "would a second readout row say anything the first
    /// does not" — so it is asked this way rather than inferred from the zoom
    /// and selection flags, which can both be set while still covering
    /// everything.
    pub fn is_narrowed(&self, trace: &Trace) -> bool {
        self.measured(trace) != Self::bounds(trace)
    }

    /// Zoom by `factor` (below 1 zooms in) keeping the bucket under `at` — a
    /// `0..=1` fraction across the plot — under `at` afterwards.
    ///
    /// Anchoring on the cursor rather than the centre is what makes repeated
    /// wheel steps feel like they are pulling a point closer instead of
    /// wandering off it.
    pub fn zoom(&mut self, trace: &Trace, factor: f32, at: f32) {
        let bounds = Self::bounds(trace);
        if bounds.is_empty() {
            return;
        }

        let visible = self.span(trace);
        let at = at.clamp(0.0, 1.0);
        let focus = visible.bucket_at(at);

        let width = (visible.len() as f64 * factor as f64).round() as u64;
        let width = width.clamp(MIN_SPAN, bounds.len().max(MIN_SPAN));

        // Zoomed back out far enough to cover everything: drop to the "whole
        // history" state rather than holding a width that merely happens to
        // equal it, so the view resumes growing as the capture does.
        if width >= bounds.len() {
            self.width = None;
            self.start = None;
            return;
        }

        let offset = (width as f64 * at as f64).round() as u64;
        let start = focus.saturating_sub(offset);

        self.width = Some(width);
        // Still against the live end after zooming, so stay attached to it.
        self.start = (start + width < bounds.end).then_some(start.max(bounds.start));
    }

    /// Shift the view by a fraction of its own width. Positive moves forward in
    /// time. Panning always detaches from the live end — that is the whole
    /// point of dragging backwards during a running capture.
    pub fn pan(&mut self, trace: &Trace, by: f32) {
        let bounds = Self::bounds(trace);
        let visible = self.span(trace);
        if bounds.is_empty() || visible.is_empty() {
            return;
        }

        // A pan on the un-zoomed view has nowhere to go, but it does fix the
        // width, so a later pan back has something to slide within.
        let width = visible.len();
        let delta = (width as f64 * by as f64).round() as i64;

        let start = (visible.start as i64 + delta).max(bounds.start as i64) as u64;
        let start = start.min(bounds.end.saturating_sub(width));

        self.width = Some(width);
        self.start = Some(start.max(bounds.start));
    }

    /// Mark a span for measurement from two `0..=1` fractions across the
    /// visible window, in either order. A zero-width drag clears instead, so a
    /// stray click on the plot does not leave an invisible selection behind.
    pub fn select(&mut self, trace: &Trace, from: f32, to: f32) {
        let visible = self.span(trace);
        let (lo, hi) = if from <= to { (from, to) } else { (to, from) };

        let start = visible.bucket_at(lo);
        let end = visible.bucket_at(hi);

        self.selection = (end > start).then_some(Span { start, end });
    }

    pub fn clear_selection(&mut self) {
        self.selection = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::full_bucket;
    use crate::trace::Trace;

    /// A trace holding exactly `buckets` completed buckets.
    fn trace_of(buckets: u64) -> Trace {
        let mut trace = Trace::default();
        let samples = full_bucket(1.0);
        for _ in 0..buckets {
            trace.extend(&samples);
        }
        trace
    }

    #[test]
    fn a_fresh_view_shows_everything() {
        let trace = trace_of(500);
        let view = View::default();

        assert_eq!(view.span(&trace), Span { start: 0, end: 500 });
        assert!(view.is_live() && view.is_full());
    }

    #[test]
    fn zooming_keeps_the_bucket_under_the_cursor_in_place() {
        let trace = trace_of(1000);
        let mut view = View::default();

        // Zoom in on a quarter across, twice.
        let focus = view.span(&trace).bucket_at(0.25);
        view.zoom(&trace, 0.5, 0.25);
        view.zoom(&trace, 0.5, 0.25);

        let span = view.span(&trace);
        let landed = span.bucket_at(0.25);
        assert!(
            landed.abs_diff(focus) <= 2,
            "focus moved from {focus} to {landed}"
        );
        assert_eq!(span.len(), 250);
    }

    /// A zoomed, frozen view must stay on the same buckets as new data arrives
    /// and old data ages out — that is the reason it is stored absolutely.
    #[test]
    fn a_frozen_view_does_not_drift_as_the_capture_runs() {
        let mut trace = trace_of(1000);
        let mut view = View::default();
        view.zoom(&trace, 0.2, 0.5);
        view.pan(&trace, -0.2);

        let before = view.span(&trace);

        let samples = full_bucket(1.0);
        for _ in 0..200 {
            trace.extend(&samples);
        }

        assert_eq!(view.span(&trace), before, "the frozen window moved");
    }

    #[test]
    fn zooming_all_the_way_out_returns_to_following_the_live_end() {
        let trace = trace_of(1000);
        let mut view = View::default();

        view.zoom(&trace, 0.25, 0.5);
        view.pan(&trace, -0.5);
        assert!(!view.is_live());

        for _ in 0..10 {
            view.zoom(&trace, 2.0, 0.5);
        }

        assert!(view.is_live() && view.is_full());
        assert_eq!(
            view.span(&trace),
            Span {
                start: 0,
                end: 1000
            }
        );
    }

    #[test]
    fn the_view_cannot_be_panned_outside_the_retained_history() {
        let trace = trace_of(1000);
        let mut view = View::default();
        view.zoom(&trace, 0.1, 0.5);

        for _ in 0..50 {
            view.pan(&trace, -1.0);
        }
        let span = view.span(&trace);
        assert_eq!(span.start, 0, "panned past the oldest bucket");
        assert_eq!(span.len(), 100, "the zoom level was not preserved");

        for _ in 0..100 {
            view.pan(&trace, 1.0);
        }
        let span = view.span(&trace);
        assert_eq!(span.end, 1000, "panned past the newest bucket");
        assert_eq!(span.len(), 100, "the zoom level was not preserved");
    }

    /// Zooming in cannot go below the resolution the buckets actually carry.
    #[test]
    fn zoom_stops_at_the_bucket_floor() {
        let trace = trace_of(1000);
        let mut view = View::default();

        for _ in 0..40 {
            view.zoom(&trace, 0.5, 0.5);
        }

        assert_eq!(view.span(&trace).len(), MIN_SPAN);
    }

    #[test]
    fn a_selection_expires_rather_than_sliding_when_it_ages_out() {
        let mut trace = trace_of(100);
        let mut view = View::default();
        view.select(&trace, 0.0, 0.2);

        let selected = view.selection().expect("a span was dragged");
        assert_eq!(selected, Span { start: 0, end: 20 });
        assert_eq!(view.measured(&trace), selected);

        // Push the whole selection out of a deliberately tiny retention.
        let samples = full_bucket(1.0);
        let mut small = Trace::new(50);
        for _ in 0..200 {
            small.extend(&samples);
        }
        trace = small;

        // Nothing of it is retained any more, so the readout falls back to the
        // visible window rather than measuring buckets that no longer exist.
        assert_eq!(view.measured(&trace), view.span(&trace));
    }

    /// The readout hangs a second row off this. Reporting "narrowed" while the
    /// measured span still covers everything prints the same figures twice.
    #[test]
    fn nothing_counts_as_narrowed_until_the_measured_span_actually_shrinks() {
        let trace = trace_of(1000);
        let mut view = View::default();

        assert!(!view.is_narrowed(&trace), "a fresh view is not narrowed");

        view.zoom(&trace, 0.25, 0.5);
        assert!(
            view.is_narrowed(&trace),
            "a zoom must narrow the measurement"
        );

        view.zoom(&trace, 100.0, 0.5);
        assert!(
            !view.is_narrowed(&trace),
            "zooming back out must widen it again"
        );

        view.select(&trace, 0.2, 0.5);
        assert!(view.is_narrowed(&trace), "a selection must narrow it");

        view.clear_selection();
        assert!(!view.is_narrowed(&trace));
    }

    #[test]
    fn a_zero_width_drag_clears_the_selection_instead_of_marking_nothing() {
        let trace = trace_of(1000);
        let mut view = View::default();

        view.select(&trace, 0.2, 0.6);
        assert!(view.selection().is_some());

        view.select(&trace, 0.4, 0.4);
        assert!(
            view.selection().is_none(),
            "a click left a selection behind"
        );
    }

    #[test]
    fn an_empty_trace_survives_every_gesture() {
        let trace = Trace::default();
        let mut view = View::default();

        view.zoom(&trace, 0.5, 0.5);
        view.pan(&trace, -1.0);
        view.select(&trace, 0.1, 0.9);

        assert!(view.span(&trace).is_empty());
        assert!(view.measured(&trace).is_empty());
    }
}
