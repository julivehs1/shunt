//! The current-over-time plot.
//!
//! Drawing is driven by pixel columns rather than by samples: the trace is
//! folded to exactly as many min/max pairs as the canvas is wide. Cost per
//! frame is therefore a function of window size, not of how long the
//! measurement has been running.
//!
//! Two marks carry the data. The mean is a solid line — that is the signal you
//! read. The min/max envelope sits behind it as a wash, so a spike that the mean
//! averages away is still visible without the envelope becoming the chart.
//! Getting that weighting backwards turns a noisy trace into a solid block,
//! which is exactly what it looked like before.
//!
//! The envelope is a vertical gradient rather than one flat opacity. A constant
//! tint over a tall band reads as a slab of color — the eye gets a shape, not a
//! density. The gradient peaks at the mean and falls off toward both extremes,
//! which is roughly where the samples actually are, so the wash reads as a cloud
//! the line sits inside of.
//!
//! That gradient must be anchored to the *band*, never to the plot rectangle.
//! Anchored to the viewport it encodes screen height instead of data: a band
//! sitting low in the plot fades to nothing exactly where its own mean line runs,
//! and the chart then shows a solid slab with a line floating below it — outside
//! an envelope that by construction always contains it.

use std::time::Instant;

use iced::widget::canvas::{
    self, gradient, Fill, Frame, Geometry, LineCap, LineDash, LineJoin, Path, Stroke, Text,
};
use iced::{keyboard, mouse, Color, Event, Point, Rectangle, Renderer, Size, Theme};

use crate::style::{self, Palette};
use crate::trace::{Column, Trace};
use crate::viewport::Span;

/// Room for the current-axis labels. Shared with the logic strip below, which
/// must line up with this plot column for column.
pub const PAD_LEFT: f32 = 74.0;
/// Room for the direct label riding the right edge.
pub const PAD_RIGHT: f32 = 92.0;
const PAD_TOP: f32 = 16.0;
/// Room for the time-axis labels.
const PAD_BOTTOM: f32 = 24.0;

/// Roughly how many horizontal gridlines to aim for before snapping to a round
/// step. The actual count follows from the step.
const TARGET_GRID_LINES: f32 = 5.0;

/// Gridlines are dashed so they sit behind the signal without a solid rule
/// competing with it for the same horizontal reading.
const GRID_DASH: [f32; 2] = [2.0, 5.0];
/// The trigger rule is dashed on a longer beat, so it never reads as a gridline
/// that happens to be colored.
const MARKER_DASH: [f32; 2] = [5.0, 4.0];

/// The signal line itself, once the halo passes are done.
const LINE_WIDTH: f32 = 1.8;
/// Width and opacity of each halo pass under the signal line, widest first.
/// Layering a few translucent strokes is what a blur would do if canvas had
/// one; three passes is where adding more stopped being visible.
const GLOW_PASSES: [(f32, f32); 3] = [(10.0, 0.05), (6.0, 0.07), (3.2, 0.10)];

/// Longest gap between two presses that still counts as a double click.
const DOUBLE_CLICK: std::time::Duration = std::time::Duration::from_millis(400);
/// How far the pointer may travel and still have the press count as a click
/// rather than a drag. Without a threshold, the hand tremor in an ordinary click
/// registers as a one-pixel pan and the selection never clears.
const CLICK_SLOP: f32 = 3.0;
/// Zoom per wheel notch. Compounding, so three notches is roughly a halving.
const ZOOM_PER_NOTCH: f32 = 0.80;

/// What the user did to the plot. Named separately from the application's
/// messages so this module stays a widget rather than a piece of the app: the
/// caller decides what a zoom *means*.
#[derive(Debug, Clone, Copy)]
pub enum Gesture {
    /// Multiply the visible span by `factor`, holding the bucket at `at` — a
    /// `0..=1` fraction across the plot — in place.
    Zoom {
        factor: f32,
        at: f32,
    },
    /// Shift the view by a fraction of its own width; positive is forward.
    Pan {
        by: f32,
    },
    /// Mark a span, as two `0..=1` fractions across the visible window.
    Select {
        from: f32,
        to: f32,
    },
    ClearSelection,
    /// Back to showing everything, live.
    Reset,
}

/// What the pointer is currently in the middle of.
#[derive(Debug)]
enum Drag {
    /// Dragging the trace sideways. Holds the last x seen, so each move can be
    /// sent as a delta rather than an absolute the caller would have to
    /// difference itself.
    Pan { last_x: f32, travelled: f32 },
    /// Dragging out a measurement span, as fractions across the plot.
    Select { from: f32, to: f32 },
}

/// Per-canvas interaction state.
///
/// Only in-progress gestures live here. Everything the rest of the interface has
/// to agree with — the visible span, the committed selection — is application
/// state, because the logic strip below has to be drawn from the same numbers.
#[derive(Debug, Default)]
pub struct Interaction {
    drag: Option<Drag>,
    modifiers: keyboard::Modifiers,
    last_press: Option<Instant>,
}

impl Interaction {
    /// The selection being dragged right now, if any.
    fn pending_selection(&self) -> Option<(f32, f32)> {
        match self.drag {
            Some(Drag::Select { from, to }) => Some((from, to)),
            _ => None,
        }
    }
}

#[derive(Debug)]
pub struct Plot<'a, Message> {
    trace: &'a Trace,
    /// The slice of the timeline on screen.
    span: Span,
    /// The committed measurement span, if it overlaps the visible window.
    selection: Option<Span>,
    /// Where the trigger fired, as a 0..1 fraction of the window.
    marker: Option<f32>,
    on_gesture: fn(Gesture) -> Message,
}

impl<'a, Message> Plot<'a, Message> {
    pub fn new(trace: &'a Trace, span: Span, on_gesture: fn(Gesture) -> Message) -> Self {
        Self {
            trace,
            span,
            selection: None,
            marker: None,
            on_gesture,
        }
    }

    pub fn with_selection(mut self, selection: Option<Span>) -> Self {
        self.selection = selection;
        self
    }

    pub fn with_marker(mut self, marker: Option<f32>) -> Self {
        self.marker = marker;
        self
    }
}

/// The drawable rectangle inside the canvas, once the axis gutters are removed.
fn plot_area(bounds: Rectangle) -> Rectangle {
    Rectangle {
        x: PAD_LEFT,
        y: PAD_TOP,
        width: (bounds.width - PAD_LEFT - PAD_RIGHT).max(1.0),
        height: (bounds.height - PAD_TOP - PAD_BOTTOM).max(1.0),
    }
}

impl<Message> canvas::Program<Message> for Plot<'_, Message> {
    type State = Interaction;

    fn update(
        &self,
        state: &mut Self::State,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        // Modifiers arrive as their own event rather than on the mouse events,
        // so shift has to be remembered to be available when a press lands.
        if let Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) = event {
            state.modifiers = *modifiers;
            return None;
        }

        let Event::Mouse(event) = event else {
            return None;
        };
        let plot = plot_area(bounds);
        // Positions are relative to the canvas, matching the frame's own space.
        let position = cursor.position_in(bounds);
        let fraction = |x: f32| ((x - plot.x) / plot.width).clamp(0.0, 1.0);

        let publish =
            |gesture| Some(canvas::Action::publish((self.on_gesture)(gesture)).and_capture());

        match event {
            mouse::Event::WheelScrolled { delta } => {
                let position = position?;
                let notches = match delta {
                    mouse::ScrollDelta::Lines { y, .. } => *y,
                    // Trackpads report pixels; one notch of a wheel is about
                    // this much travel on every platform this runs on.
                    mouse::ScrollDelta::Pixels { y, .. } => y / 40.0,
                };
                if notches == 0.0 {
                    return None;
                }
                publish(Gesture::Zoom {
                    factor: ZOOM_PER_NOTCH.powf(notches),
                    at: fraction(position.x),
                })
            }

            mouse::Event::ButtonPressed(mouse::Button::Left) => {
                let position = position?;

                let now = Instant::now();
                let double = state
                    .last_press
                    .is_some_and(|last| now.duration_since(last) < DOUBLE_CLICK);
                state.last_press = Some(now);

                if double {
                    state.drag = None;
                    return publish(Gesture::Reset);
                }

                state.drag = Some(if state.modifiers.shift() {
                    let at = fraction(position.x);
                    Drag::Select { from: at, to: at }
                } else {
                    Drag::Pan {
                        last_x: position.x,
                        travelled: 0.0,
                    }
                });
                Some(canvas::Action::request_redraw().and_capture())
            }

            mouse::Event::CursorMoved { .. } => {
                let position = position?;
                match &mut state.drag {
                    Some(Drag::Pan { last_x, travelled }) => {
                        let dx = position.x - *last_x;
                        *last_x = position.x;
                        *travelled += dx.abs();
                        // Dragging right pulls older data into view, so the
                        // window moves backwards in time.
                        publish(Gesture::Pan {
                            by: -dx / plot.width,
                        })
                    }
                    Some(Drag::Select { to, .. }) => {
                        *to = fraction(position.x);
                        Some(canvas::Action::request_redraw().and_capture())
                    }
                    None => None,
                }
            }

            mouse::Event::ButtonReleased(mouse::Button::Left) => match state.drag.take() {
                Some(Drag::Select { from, to }) => publish(Gesture::Select { from, to }),
                // A press that never really moved was a click, and a click on
                // the plot is how a selection is dismissed.
                Some(Drag::Pan { travelled, .. }) if travelled <= CLICK_SLOP => {
                    publish(Gesture::ClearSelection)
                }
                Some(Drag::Pan { .. }) => Some(canvas::Action::request_redraw().and_capture()),
                None => None,
            },

            _ => None,
        }
    }

    fn mouse_interaction(
        &self,
        state: &Self::State,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if cursor.position_in(bounds).is_none() {
            return mouse::Interaction::None;
        }
        match state.drag {
            Some(Drag::Pan { .. }) => mouse::Interaction::Grabbing,
            Some(Drag::Select { .. }) => mouse::Interaction::ResizingHorizontally,
            None if state.modifiers.shift() => mouse::Interaction::Crosshair,
            None => mouse::Interaction::Grab,
        }
    }

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let palette = style::palette(theme);
        let mut frame = Frame::new(renderer, bounds.size());

        // Nothing paints the background: the card container behind this canvas
        // already does, and filling here would square off its rounded corners.

        let plot = plot_area(bounds);
        let columns = self.trace.columns_in(self.span, plot.width as usize);

        // An empty trace has no range to scale and no time span to label.
        // Inventing one would draw an axis that means nothing.
        if columns.iter().all(Option::is_none) {
            draw_empty_state(&mut frame, plot, palette);
            return vec![frame.into_geometry()];
        }

        let axis = Axis::for_columns(&columns);

        draw_grid(&mut frame, plot, &axis, palette);
        draw_time_axis(&mut frame, plot, self.trace, self.span, palette);
        draw_signal(&mut frame, plot, &columns, &axis, palette);

        // Over the signal, not under it. The scrim's whole job is to hold back
        // the trace outside the selection; drawn underneath it dims only the
        // gridlines and the data stays uniformly bright, which is how this was
        // wrong the first time.
        let selection = state.pending_selection().or_else(|| {
            let selection = self.selection?;
            Some((
                self.span.fraction_of(selection.start)?,
                self.span.fraction_of(selection.end)?,
            ))
        });
        if let Some((from, to)) = selection {
            draw_selection(&mut frame, plot, from, to, palette);
        }

        // Both sit above the scrim: a trigger and the live value are facts about
        // the capture, not about the region someone happens to have marked.
        if let Some(fraction) = self.marker {
            draw_trigger_marker(&mut frame, plot, fraction, palette);
        }
        draw_latest_label(&mut frame, plot, &columns, &axis, palette);

        vec![frame.into_geometry()]
    }
}

/// The marked measurement span: everything *outside* it is dimmed.
///
/// Tinting the selection instead is the obvious way round and does not work. A
/// fill light enough not to obscure the trace underneath is also light enough to
/// disappear against a busy plot, and the marking becomes invisible exactly when
/// the data is interesting. Scrimming the rest inverts that — the selected span
/// is the only part at full contrast, so it stands out more the more there is on
/// screen, and the data being measured is never drawn through anything.
fn draw_selection(frame: &mut Frame, plot: Rectangle, from: f32, to: f32, palette: &Palette) {
    let (lo, hi) = if from <= to { (from, to) } else { (to, from) };
    let x0 = plot.x + plot.width * lo.clamp(0.0, 1.0);
    let x1 = plot.x + plot.width * hi.clamp(0.0, 1.0);

    // The scrim is the page color rather than a neutral black or white, so it
    // reads as the surrounding chrome closing over the plot in both palettes.
    let scrim = style::alpha(palette.page, 0.72);

    for (x, width) in [(plot.x, x0 - plot.x), (x1, plot.x + plot.width - x1)] {
        if width > 0.0 {
            frame.fill_rectangle(Point::new(x, plot.y), Size::new(width, plot.height), scrim);
        }
    }

    for x in [x0, x1] {
        frame.stroke(
            &Path::line(Point::new(x, plot.y), Point::new(x, plot.y + plot.height)),
            Stroke::default()
                .with_color(style::alpha(palette.accent, 0.65))
                .with_width(1.0),
        );
    }
}

/// A value axis snapped to round tick values, with a single unit chosen for the
/// whole axis so ticks read as `0 / 200 / 400 nA` rather than mixed units.
struct Axis {
    lo: f32,
    hi: f32,
    step: f32,
    scale: f32,
    suffix: &'static str,
    decimals: usize,
}

impl Axis {
    fn for_columns(columns: &[Option<Column>]) -> Self {
        let mut lo = f32::INFINITY;
        let mut hi = f32::NEG_INFINITY;
        for column in columns.iter().flatten() {
            lo = lo.min(column.min);
            hi = hi.max(column.max);
        }

        // Nothing measured yet, or a perfectly flat trace with no span to scale.
        if !lo.is_finite() || !hi.is_finite() {
            lo = 0.0;
            hi = 1.0;
        } else if (hi - lo).abs() < f32::EPSILON {
            lo -= 0.5;
            hi += 0.5;
        }

        let step = nice_step((hi - lo) / TARGET_GRID_LINES);
        // Growing the range out to whole steps is what puts the ticks on round
        // numbers instead of wherever the data happened to end.
        let lo = (lo / step).floor() * step;
        let hi = (hi / step).ceil() * step;

        let (scale, suffix) = unit_for(hi.abs().max(lo.abs()));
        // Enough decimals to keep neighbouring ticks distinct, never more.
        let scaled_step = step / scale;
        let decimals = if scaled_step >= 10.0 {
            0
        } else if scaled_step >= 1.0 {
            1
        } else {
            2
        };

        Self {
            lo,
            hi,
            step,
            scale,
            suffix,
            decimals,
        }
    }

    fn y(&self, plot: Rectangle, value: f32) -> f32 {
        let span = (self.hi - self.lo).max(f32::EPSILON);
        plot.y + plot.height * (1.0 - (value - self.lo) / span)
    }

    fn ticks(&self) -> impl Iterator<Item = f32> + '_ {
        let first = (self.lo / self.step).round();
        let count = ((self.hi - self.lo) / self.step).round() as i32;
        (0..=count).map(move |i| (first + i as f32) * self.step)
    }

    fn label(&self, value: f32) -> String {
        format!("{:.*} {}", self.decimals, value / self.scale, self.suffix)
    }
}

/// Round a rough step up to the nearest 1, 2 or 5 times a power of ten.
fn nice_step(rough: f32) -> f32 {
    if rough <= 0.0 || !rough.is_finite() {
        return 1.0;
    }
    // powi on an integer exponent keeps 10^2 at exactly 100.0, which powf
    // does not, and the tick values inherit that error.
    let magnitude = 10f32.powi(rough.log10().floor() as i32);
    let normalized = rough / magnitude;
    let snapped = if normalized <= 1.0 {
        1.0
    } else if normalized <= 2.0 {
        2.0
    } else if normalized <= 5.0 {
        5.0
    } else {
        10.0
    };
    snapped * magnitude
}

/// Pick one unit for the whole axis from its largest value.
fn unit_for(magnitude: f32) -> (f32, &'static str) {
    if magnitude >= 1000.0 {
        (1000.0, "mA")
    } else if magnitude >= 1.0 {
        (1.0, "µA")
    } else {
        (0.001, "nA")
    }
}

fn draw_grid(frame: &mut Frame, plot: Rectangle, axis: &Axis, palette: &Palette) {
    let dashed = Stroke {
        line_dash: LineDash {
            segments: &GRID_DASH,
            offset: 0,
        },
        ..Stroke::default()
            .with_color(palette.hairline)
            .with_width(1.0)
    };

    for value in axis.ticks() {
        let y = axis.y(plot, value);
        if y < plot.y - 0.5 || y > plot.y + plot.height + 0.5 {
            continue;
        }

        frame.stroke(
            &Path::line(Point::new(plot.x, y), Point::new(plot.x + plot.width, y)),
            dashed,
        );

        frame.fill_text(Text {
            content: axis.label(value),
            position: Point::new(plot.x - 12.0, y),
            color: palette.muted,
            size: 10.0.into(),
            font: style::MONO,
            align_x: iced::alignment::Horizontal::Right.into(),
            align_y: iced::alignment::Vertical::Center,
            ..Text::default()
        });
    }
}

/// Marks where the trigger fired. Carries a label, so the line is not a bare
/// colored rule the reader has to guess at.
fn draw_trigger_marker(frame: &mut Frame, plot: Rectangle, fraction: f32, palette: &Palette) {
    let x = plot.x + plot.width * fraction.clamp(0.0, 1.0);
    let color = palette.warning;

    frame.stroke(
        &Path::line(Point::new(x, plot.y), Point::new(x, plot.y + plot.height)),
        Stroke {
            line_dash: LineDash {
                segments: &MARKER_DASH,
                offset: 0,
            },
            ..Stroke::default().with_color(color).with_width(1.0)
        },
    );
    draw_chip(frame, Point::new(x + 5.0, plot.y + 1.0), "trigger", color);
}

/// Shown instead of an axis when nothing has been measured yet.
fn draw_empty_state(frame: &mut Frame, plot: Rectangle, palette: &Palette) {
    let center = Point::new(plot.x + plot.width / 2.0, plot.y + plot.height / 2.0);

    frame.fill_text(Text {
        content: "No data yet".to_string(),
        position: Point::new(center.x, center.y - 9.0),
        color: palette.muted,
        size: 13.0.into(),
        font: style::SANS_STRONG,
        align_x: iced::alignment::Horizontal::Center.into(),
        align_y: iced::alignment::Vertical::Center,
        ..Text::default()
    });
    frame.fill_text(Text {
        content: "Connect a PPK2 and press Capture".to_string(),
        position: Point::new(center.x, center.y + 9.0),
        color: style::alpha(palette.muted, 0.7),
        size: 11.0.into(),
        align_x: iced::alignment::Horizontal::Center.into(),
        align_y: iced::alignment::Vertical::Center,
        ..Text::default()
    });
}

/// Label the time axis relative to the newest sample in the capture.
///
/// Not relative to the right edge of the view: once the view is panned back, its
/// right edge is not "now", and an axis that keeps claiming otherwise would put
/// the same label on two different moments depending on the scroll position.
/// Anchoring on the capture's own end means a labelled instant keeps its label
/// however the window moves over it.
fn draw_time_axis(
    frame: &mut Frame,
    plot: Rectangle,
    trace: &Trace,
    span: Span,
    palette: &Palette,
) {
    let bucket_s = Trace::bucket_duration_s();
    let newest = trace.buckets_produced();
    let visible_s = span.len() as f64 * bucket_s;

    // Sub-second windows in seconds would read as a column of zeros.
    let (scale, unit, decimals) = if visible_s < 1.0 {
        (1000.0, "ms", 0)
    } else {
        (1.0, "s", 1)
    };

    for i in 0..=4 {
        let t = i as f32 / 4.0;
        let x = plot.x + plot.width * t;

        let bucket = span.bucket_at(t);
        let seconds = (bucket as f64 - newest as f64) * bucket_s;

        // The right edge is "now" only while the view is actually against it.
        let content = if bucket >= newest {
            "now".to_string()
        } else {
            format!("{:.*} {unit}", decimals, seconds * scale)
        };

        frame.fill_text(Text {
            content,
            position: Point::new(x, plot.y + plot.height + 7.0),
            color: palette.muted,
            size: 10.0.into(),
            font: style::MONO,
            align_x: iced::alignment::Horizontal::Center.into(),
            ..Text::default()
        });
    }
}

/// A contiguous span of columns that carry data.
struct Run {
    start: usize,
    points: Vec<Column>,
}

/// Split the columns into runs, so gaps in the data become gaps in the line
/// rather than a straight segment bridging missing time.
fn runs(columns: &[Option<Column>]) -> Vec<Run> {
    let mut runs: Vec<Run> = Vec::new();
    let mut current: Option<Run> = None;

    for (index, column) in columns.iter().enumerate() {
        match column {
            Some(column) => current
                .get_or_insert_with(|| Run {
                    start: index,
                    points: Vec::new(),
                })
                .points
                .push(*column),
            None => {
                if let Some(run) = current.take() {
                    runs.push(run);
                }
            }
        }
    }
    runs.extend(current);
    runs
}

/// Opacity at the mean, where the samples are densest.
const WASH_PEAK: f32 = 0.26;
/// Opacity at the extremes, where a single outlying sample may be all there is.
const WASH_EDGE: f32 = 0.04;
/// How far the peak is kept off either end of the band. Without this a trace
/// pinned to its own maximum puts the peak stop on top of the edge stop, and the
/// falloff collapses into a hard boundary on that side.
const WASH_PEAK_MARGIN: f32 = 0.12;

/// The envelope's fill: a vertical gradient spanning the band's own extent.
struct Wash {
    gradient: gradient::Linear,
    /// Where the peak landed within the band, `0..=1` from top. Kept for the
    /// tests, which are the only thing that can check the anchoring — the
    /// gradient itself packs its stops away where nothing can read them back.
    #[cfg_attr(not(test), allow(dead_code))]
    peak: f32,
}

impl Wash {
    /// Build the wash from the whole column set rather than per run, so a gap in
    /// the data cannot make two stretches of the same band shade differently.
    fn across(
        plot: Rectangle,
        columns: &[Option<Column>],
        axis: &Axis,
        color: Color,
        weight: f32,
    ) -> Self {
        let mut top = f32::NEG_INFINITY;
        let mut bottom = f32::INFINITY;
        let mut mean_sum = 0.0f64;
        let mut mean_count = 0u32;

        for column in columns.iter().flatten() {
            top = top.max(column.max);
            bottom = bottom.min(column.min);
            mean_sum += column.mean() as f64;
            mean_count += 1;
        }

        // The band's extent in pixels. `y` is inverted, so the largest value is
        // the smallest coordinate.
        let y_top = axis.y(plot, top);
        let y_bottom = axis.y(plot, bottom);
        let height = y_bottom - y_top;

        // A band with no height has no direction to fade along; a flat tint is
        // the only honest thing to draw, and the degenerate gradient would
        // otherwise divide by zero placing the peak.
        let peak = if height > 1.0 && mean_count > 0 {
            let mean = (mean_sum / mean_count as f64) as f32;
            ((axis.y(plot, mean) - y_top) / height).clamp(WASH_PEAK_MARGIN, 1.0 - WASH_PEAK_MARGIN)
        } else {
            0.5
        };

        let gradient = gradient::Linear::new(
            Point::new(0.0, y_top),
            Point::new(0.0, y_top + height.max(1.0)),
        )
        .add_stop(0.0, style::alpha(color, WASH_EDGE * weight))
        .add_stop(peak, style::alpha(color, WASH_PEAK * weight))
        .add_stop(1.0, style::alpha(color, WASH_EDGE * weight));

        Self { gradient, peak }
    }
}

fn draw_signal(
    frame: &mut Frame,
    plot: Rectangle,
    columns: &[Option<Column>],
    axis: &Axis,
    palette: &Palette,
) {
    let color = palette.accent;
    let wash = Wash::across(plot, columns, axis, color, palette.wash);

    for run in runs(columns) {
        let x_at = |offset: usize| plot.x + (run.start + offset) as f32;

        // A one-column run has no path to stroke: a subpath holding a single
        // `move_to` tessellates to nothing, so an isolated sample would be drawn
        // as empty space. A dot says "one column of data here", which is true.
        if run.points.len() == 1 {
            frame.fill(
                &Path::circle(Point::new(x_at(0), axis.y(plot, run.points[0].mean())), 1.5),
                color,
            );
            continue;
        }

        // The envelope is one closed shape: out along the maxima, back along
        // the minima.
        if run.points.len() > 1 {
            let band = Path::new(|builder| {
                builder.move_to(Point::new(x_at(0), axis.y(plot, run.points[0].max)));
                for (offset, column) in run.points.iter().enumerate().skip(1) {
                    builder.line_to(Point::new(x_at(offset), axis.y(plot, column.max)));
                }
                for (offset, column) in run.points.iter().enumerate().rev() {
                    builder.line_to(Point::new(x_at(offset), axis.y(plot, column.min)));
                }
                builder.close();
            });
            frame.fill(&band, Fill::from(wash.gradient));
        }

        let mean = Path::new(|builder| {
            for (offset, column) in run.points.iter().enumerate() {
                let point = Point::new(x_at(offset), axis.y(plot, column.mean()));
                if offset == 0 {
                    builder.move_to(point);
                } else {
                    builder.line_to(point);
                }
            }
        });

        for (width, opacity) in GLOW_PASSES {
            frame.stroke(
                &mean,
                Stroke::default()
                    .with_color(style::alpha(color, opacity * palette.glow))
                    .with_width(width)
                    .with_line_join(LineJoin::Round)
                    .with_line_cap(LineCap::Round),
            );
        }

        frame.stroke(
            &mean,
            Stroke::default()
                .with_color(color)
                .with_width(LINE_WIDTH)
                .with_line_join(LineJoin::Round)
                .with_line_cap(LineCap::Round),
        );
    }
}

/// One direct label, on the value that is actually being asked about: the
/// current draw. Everything else is left to the axis.
fn draw_latest_label(
    frame: &mut Frame,
    plot: Rectangle,
    columns: &[Option<Column>],
    axis: &Axis,
    palette: &Palette,
) {
    let Some(latest) = columns.iter().flatten().last() else {
        return;
    };

    let y = axis.y(plot, latest.mean());
    let x = plot.x + plot.width;
    let color = palette.accent;

    // A halo, then the dot, so the marker carries the same light as the line
    // that leads into it.
    frame.fill(
        &Path::circle(Point::new(x, y), 7.0),
        style::alpha(color, 0.18 * palette.glow),
    );
    frame.fill(&Path::circle(Point::new(x, y), 3.0), color);

    draw_chip(
        frame,
        Point::new(x + 9.0, y - CHIP_HEIGHT / 2.0),
        &format_current(latest.mean()),
        color,
    );
}

const CHIP_HEIGHT: f32 = 18.0;
/// Advance width of one `JetBrains Mono` glyph at [`CHIP_TEXT_SIZE`]. The font is
/// monospaced, so the string width is exactly this times the character count —
/// no measurement pass needed to size the chip around it.
const CHIP_ADVANCE: f32 = 0.6 * CHIP_TEXT_SIZE;
const CHIP_TEXT_SIZE: f32 = 11.0;
const CHIP_PAD_X: f32 = 7.0;

/// A filled pill carrying one short value. Used for the live readout and the
/// trigger marker, so both name themselves the same way.
fn draw_chip(frame: &mut Frame, top_left: Point, content: &str, color: Color) {
    let width = content.chars().count() as f32 * CHIP_ADVANCE + CHIP_PAD_X * 2.0;

    frame.fill(
        &Path::rounded_rectangle(
            top_left,
            Size::new(width, CHIP_HEIGHT),
            (CHIP_HEIGHT / 2.0).into(),
        ),
        color,
    );
    frame.fill_text(Text {
        content: content.to_string(),
        position: Point::new(top_left.x + CHIP_PAD_X, top_left.y + CHIP_HEIGHT / 2.0),
        color: style::ink_on(color),
        size: CHIP_TEXT_SIZE.into(),
        font: style::MONO,
        align_y: iced::alignment::Vertical::Center,
        ..Text::default()
    });
}

/// Split an accumulated charge into number and unit, scaling the unit so a short
/// measurement does not read as a row of leading zeros.
///
/// The two halves are returned separately because the readout sets them at
/// different sizes: a unit at full size competes with the digit it qualifies.
pub fn charge_parts(uah: f64) -> (String, &'static str) {
    let magnitude = uah.abs();
    if magnitude >= 1000.0 {
        (format!("{:.3}", uah / 1000.0), "mAh")
    } else if magnitude >= 1.0 {
        (format!("{uah:.3}"), "µAh")
    } else {
        (format!("{:.1}", uah * 1000.0), "nAh")
    }
}

/// Split a current into number and unit, with a unit that keeps the number
/// readable across the PPK2's full nine-decade range.
pub fn current_parts(ua: f32) -> (String, &'static str) {
    let magnitude = ua.abs();
    if magnitude >= 1000.0 {
        (format!("{:.3}", ua / 1000.0), "mA")
    } else if magnitude >= 1.0 {
        (format!("{ua:.2}"), "µA")
    } else {
        (format!("{:.1}", ua * 1000.0), "nA")
    }
}

/// A current as one string, for places with no room to set the unit apart.
pub fn format_current(ua: f32) -> String {
    let (value, unit) = current_parts(ua);
    format!("{value} {unit}")
}

/// Split a span of time into number and unit.
///
/// Sub-second windows in seconds would read as a column of zeros, and the two
/// places that report a span — the view extent and the selection beside it —
/// have to switch units at the same threshold or the pair reads as a
/// discrepancy rather than as two scales.
pub fn duration_parts(seconds: f64) -> (String, &'static str) {
    if seconds < 1.0 {
        (format!("{:.0}", seconds * 1000.0), "ms")
    } else {
        (format!("{seconds:.2}"), "s")
    }
}

#[cfg(test)]
mod gestures {
    //! The translation from pointer events to [`Gesture`]s.
    //!
    //! Worth testing directly because the parts most easily got backwards — the
    //! sign of a pan, which end of the plot a fraction is measured from — are
    //! invisible in a screenshot until someone drags the wrong way.

    use super::*;
    use canvas::Program;

    const BOUNDS: Rectangle = Rectangle {
        x: 0.0,
        y: 0.0,
        width: 1000.0,
        height: 400.0,
    };

    fn plot() -> Plot<'static, Gesture> {
        // Leaked so the borrow can be 'static; these live for the test binary.
        let trace: &'static Trace = Box::leak(Box::new(Trace::default()));
        Plot::new(trace, Span { start: 0, end: 100 }, |gesture| gesture)
    }

    fn at(x: f32) -> mouse::Cursor {
        mouse::Cursor::Available(Point::new(x, 200.0))
    }

    /// Feed one event and report the gesture it produced, if any.
    fn feed(state: &mut Interaction, event: &Event, cursor: mouse::Cursor) -> Option<Gesture> {
        plot()
            .update(state, event, BOUNDS, cursor)
            .and_then(|action| action.into_inner().0)
    }

    fn mouse_event(event: mouse::Event) -> Event {
        Event::Mouse(event)
    }

    fn press() -> Event {
        mouse_event(mouse::Event::ButtonPressed(mouse::Button::Left))
    }

    fn release() -> Event {
        mouse_event(mouse::Event::ButtonReleased(mouse::Button::Left))
    }

    fn moved(x: f32) -> Event {
        mouse_event(mouse::Event::CursorMoved {
            position: Point::new(x, 200.0),
        })
    }

    /// The centre of the drawable area, in canvas coordinates.
    fn middle_x() -> f32 {
        let plot = plot_area(BOUNDS);
        plot.x + plot.width / 2.0
    }

    #[test]
    fn the_wheel_zooms_around_the_pointer() {
        let mut state = Interaction::default();
        let plot = plot_area(BOUNDS);
        let quarter = plot.x + plot.width * 0.25;

        let gesture = feed(
            &mut state,
            &mouse_event(mouse::Event::WheelScrolled {
                delta: mouse::ScrollDelta::Lines { x: 0.0, y: 1.0 },
            }),
            at(quarter),
        );

        match gesture {
            Some(Gesture::Zoom { factor, at }) => {
                assert!(factor < 1.0, "scrolling up must zoom in, got {factor}");
                assert!((at - 0.25).abs() < 0.01, "anchored at {at}, not 0.25");
            }
            other => panic!("expected a zoom, got {other:?}"),
        }
    }

    /// Dragging the trace to the right pulls older data into view, so the window
    /// has to move *backwards* in time. Getting this sign wrong is the classic
    /// way a pan ends up feeling inverted.
    #[test]
    fn dragging_right_moves_the_window_back_in_time() {
        let mut state = Interaction::default();
        let start = middle_x();

        assert!(feed(&mut state, &press(), at(start)).is_none());

        match feed(&mut state, &moved(start + 100.0), at(start + 100.0)) {
            Some(Gesture::Pan { by }) => assert!(by < 0.0, "dragging right panned forward: {by}"),
            other => panic!("expected a pan, got {other:?}"),
        }
        match feed(&mut state, &moved(start - 50.0), at(start - 50.0)) {
            Some(Gesture::Pan { by }) => assert!(by > 0.0, "dragging left panned backward: {by}"),
            other => panic!("expected a pan, got {other:?}"),
        }
    }

    #[test]
    fn shift_dragging_marks_a_span_rather_than_panning() {
        let mut state = Interaction {
            modifiers: keyboard::Modifiers::SHIFT,
            ..Interaction::default()
        };

        let plot = plot_area(BOUNDS);
        let from = plot.x + plot.width * 0.2;
        let to = plot.x + plot.width * 0.7;

        assert!(feed(&mut state, &press(), at(from)).is_none());
        assert!(
            feed(&mut state, &moved(to), at(to)).is_none(),
            "an in-progress selection must not reach the application yet"
        );

        match feed(&mut state, &release(), at(to)) {
            Some(Gesture::Select { from, to }) => {
                assert!((from - 0.2).abs() < 0.01, "from was {from}");
                assert!((to - 0.7).abs() < 0.01, "to was {to}");
            }
            other => panic!("expected a selection, got {other:?}"),
        }
    }

    /// A press and release that never really moved is a click, and a click is
    /// how a selection gets dismissed — but only if the slop threshold absorbs
    /// the pixel or two of travel an ordinary click carries.
    #[test]
    fn a_click_clears_the_selection_instead_of_panning() {
        let mut state = Interaction::default();
        let x = middle_x();

        feed(&mut state, &press(), at(x));
        feed(&mut state, &moved(x + 1.0), at(x + 1.0));

        assert!(matches!(
            feed(&mut state, &release(), at(x + 1.0)),
            Some(Gesture::ClearSelection)
        ));
    }

    #[test]
    fn a_real_drag_does_not_end_in_a_stray_clear() {
        let mut state = Interaction::default();
        let x = middle_x();

        feed(&mut state, &press(), at(x));
        feed(&mut state, &moved(x + 60.0), at(x + 60.0));

        assert!(
            feed(&mut state, &release(), at(x + 60.0)).is_none(),
            "finishing a pan cleared the selection"
        );
    }

    #[test]
    fn a_second_press_in_quick_succession_resets_the_view() {
        let mut state = Interaction::default();
        let x = middle_x();

        feed(&mut state, &press(), at(x));
        feed(&mut state, &release(), at(x));

        assert!(matches!(
            feed(&mut state, &press(), at(x)),
            Some(Gesture::Reset)
        ));
    }

    /// Events with the pointer outside the canvas must not be acted on — the
    /// canvas still receives them while a drag is in flight elsewhere.
    #[test]
    fn an_unavailable_cursor_produces_nothing() {
        let mut state = Interaction::default();

        assert!(feed(&mut state, &press(), mouse::Cursor::Unavailable).is_none());
        assert!(feed(
            &mut state,
            &mouse_event(mouse::Event::WheelScrolled {
                delta: mouse::ScrollDelta::Lines { x: 0.0, y: 1.0 },
            }),
            mouse::Cursor::Unavailable
        )
        .is_none());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_snap_to_one_two_or_five() {
        assert_eq!(nice_step(0.9), 1.0);
        assert_eq!(nice_step(1.5), 2.0);
        assert_eq!(nice_step(3.0), 5.0);
        assert_eq!(nice_step(7.0), 10.0);
        assert_eq!(nice_step(230.0), 500.0);
        // Sub-unity steps cannot land on the literal exactly in f32.
        assert!((nice_step(0.03) - 0.05).abs() < 1e-7);
    }

    #[test]
    fn axis_ticks_are_round_multiples_of_the_step() {
        let columns = vec![Some(Column::for_test(-161.6, 584.7, 224.3))];
        let axis = Axis::for_columns(&columns);

        for tick in axis.ticks() {
            let multiple = tick / axis.step;
            assert!(
                (multiple - multiple.round()).abs() < 1e-3,
                "tick {tick} is not a multiple of step {}",
                axis.step
            );
        }
        assert!(
            axis.lo <= -161.6 && axis.hi >= 584.7,
            "range must cover data"
        );
    }

    #[test]
    fn gaps_split_the_line_into_runs() {
        let columns = vec![
            Some(Column::for_test(0.0, 1.0, 0.5)),
            None,
            Some(Column::for_test(0.0, 1.0, 0.5)),
            Some(Column::for_test(0.0, 1.0, 0.5)),
        ];
        let runs = runs(&columns);
        assert_eq!(runs.len(), 2);
        assert_eq!(runs[0].start, 0);
        assert_eq!(runs[1].start, 2);
        assert_eq!(runs[1].points.len(), 2);
    }

    #[test]
    fn a_span_switches_to_milliseconds_below_one_second() {
        assert_eq!(duration_parts(2.5), ("2.50".to_string(), "s"));
        assert_eq!(duration_parts(1.0), ("1.00".to_string(), "s"));
        assert_eq!(duration_parts(0.25), ("250".to_string(), "ms"));
        assert_eq!(duration_parts(0.0), ("0".to_string(), "ms"));
    }

    #[test]
    fn value_and_unit_split_at_every_decade() {
        assert_eq!(current_parts(0.5), ("500.0".to_string(), "nA"));
        assert_eq!(current_parts(12.5), ("12.50".to_string(), "µA"));
        assert_eq!(current_parts(2500.0), ("2.500".to_string(), "mA"));
        // The joined form must stay exactly the two halves with one space.
        assert_eq!(format_current(12.5), "12.50 µA");
    }

    /// The envelope's gradient must follow the data, not the viewport.
    ///
    /// Anchoring it to the plot rectangle is what made the wash fade out exactly
    /// where the mean line ran, leaving a solid slab at the top of the chart and
    /// the line apparently outside its own envelope. The peak has to land on the
    /// mean wherever the band sits.
    #[test]
    fn the_wash_peaks_on_the_mean_wherever_the_band_sits() {
        let plot = Rectangle {
            x: 0.0,
            y: 0.0,
            width: 100.0,
            height: 400.0,
        };

        // A band low in the plot: the axis is grown to whole steps, so the data
        // occupies only the bottom part of the drawn range.
        let columns = vec![Some(Column::for_test(0.0, 100.0, 90.0)); 4];
        let axis = Axis::for_columns(&columns);
        let wash = Wash::across(plot, &columns, &axis, Color::WHITE, 1.0);

        // 90 of the 0..100 band is nine tenths of the way up, so one tenth down.
        assert!(
            (wash.peak - 0.1).abs() < 0.02,
            "peak landed at {} rather than on the mean",
            wash.peak
        );

        // Same shape, an order of magnitude higher: the peak is a property of
        // the band, so it must not move.
        let higher = vec![Some(Column::for_test(1000.0, 1100.0, 1090.0)); 4];
        let higher_axis = Axis::for_columns(&higher);
        let higher_wash = Wash::across(plot, &higher, &higher_axis, Color::WHITE, 1.0);
        assert!(
            (higher_wash.peak - wash.peak).abs() < 0.02,
            "an offset band moved the peak from {} to {}",
            wash.peak,
            higher_wash.peak
        );
    }

    /// A perfectly flat trace has a zero-height band and no direction to fade
    /// along. Placing the peak divides by that height.
    #[test]
    fn a_flat_trace_does_not_divide_by_a_zero_height_band() {
        let plot = Rectangle {
            x: 0.0,
            y: 0.0,
            width: 100.0,
            height: 400.0,
        };
        let columns = vec![Some(Column::for_test(5.0, 5.0, 5.0)); 4];
        let axis = Axis::for_columns(&columns);

        let wash = Wash::across(plot, &columns, &axis, Color::WHITE, 1.0);
        assert!(wash.peak.is_finite(), "peak is {}", wash.peak);
    }

    /// The chip is sized from a glyph advance rather than a measurement pass,
    /// so the padding reserved for it has to cover the widest label the plot
    /// can produce.
    #[test]
    fn the_widest_chip_fits_the_right_padding() {
        let widest = format_current(-1234.5);
        let width = widest.chars().count() as f32 * CHIP_ADVANCE + CHIP_PAD_X * 2.0;
        assert!(
            9.0 + width <= PAD_RIGHT,
            "chip for {widest:?} is {width} wide and does not fit {PAD_RIGHT}"
        );
    }
}
