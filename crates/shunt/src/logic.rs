//! The eight digital channels, drawn as a strip beneath the current plot.
//!
//! The PPK2 ships the state of its eight logic pins inside every sample word,
//! so this costs no extra bandwidth — the data was already being decoded and
//! thrown away.
//!
//! The strip deliberately reuses the plot's horizontal padding so the two line
//! up column for column. A logic edge that does not sit directly under the
//! current spike it caused is worse than no logic display at all.

use iced::widget::canvas::{self, Frame, Geometry, Path, Stroke, Text};
use iced::{mouse, Color, Point, Rectangle, Renderer, Size, Theme};

use crate::plot::{PAD_LEFT, PAD_RIGHT};
use crate::style;
use crate::trace::{Logic, Trace};
use crate::viewport::Span;

pub const CHANNELS: u8 = 8;
/// Vertical room per channel.
const ROW_HEIGHT: f32 = 14.0;
/// Height of the "high" bar inside a row.
const BAR_HEIGHT: f32 = 8.0;
const PAD_TOP: f32 = 6.0;
const PAD_BOTTOM: f32 = 6.0;

/// Total height the strip wants, so the layout can reserve it.
pub fn height() -> f32 {
    PAD_TOP + PAD_BOTTOM + ROW_HEIGHT * CHANNELS as f32
}

#[derive(Debug)]
pub struct LogicStrip<'a> {
    trace: &'a Trace,
    /// The same span the plot above is showing. Passed in rather than derived
    /// here: the two must fold identical buckets into identical columns, and
    /// two independent derivations of "what is on screen" is exactly how they
    /// would drift apart.
    span: Span,
}

impl<'a> LogicStrip<'a> {
    pub fn new(trace: &'a Trace, span: Span) -> Self {
        Self { trace, span }
    }
}

impl<Message> canvas::Program<Message> for LogicStrip<'_> {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let palette = style::palette(theme);
        let mut frame = Frame::new(renderer, bounds.size());

        let high = palette.accent;
        // Edges inside a single column get their own weight so a burst of
        // toggling never masquerades as a steady high level.
        let toggling = palette.warning;

        // As in the plot: the card behind this canvas owns the background, and
        // painting it here would square off its rounded corners.

        let width = (bounds.width - PAD_LEFT - PAD_RIGHT).max(1.0);
        let columns = self.trace.columns_in(self.span, width as usize);
        let has_data = columns.iter().any(Option::is_some);

        for channel in 0..CHANNELS {
            let row_top = PAD_TOP + ROW_HEIGHT * channel as f32;
            let bar_top = row_top + (ROW_HEIGHT - BAR_HEIGHT) / 2.0;
            let baseline = bar_top + BAR_HEIGHT;

            frame.fill_text(Text {
                content: format!("D{channel}"),
                position: Point::new(PAD_LEFT - 12.0, row_top + ROW_HEIGHT / 2.0),
                color: palette.muted,
                size: 9.0.into(),
                font: style::MONO,
                align_x: iced::alignment::Horizontal::Right.into(),
                align_y: iced::alignment::Vertical::Center,
                ..Text::default()
            });

            // The low level is a hairline rather than an empty row, so an
            // idle channel still reads as "connected and low".
            frame.stroke(
                &Path::line(
                    Point::new(PAD_LEFT, baseline),
                    Point::new(PAD_LEFT + width, baseline),
                ),
                Stroke::default()
                    .with_color(palette.hairline)
                    .with_width(1.0),
            );

            if !has_data {
                continue;
            }

            for (index, column) in columns.iter().enumerate() {
                let Some(column) = column else { continue };
                let x = PAD_LEFT + index as f32;

                let (color, top, height) = match column.logic(channel) {
                    Logic::Low => continue,
                    Logic::High => (high, bar_top, BAR_HEIGHT),
                    Logic::Toggling => (toggling, bar_top, BAR_HEIGHT),
                };

                frame.fill_rectangle(Point::new(x, top), Size::new(1.0, height), color);
            }
        }

        vec![frame.into_geometry()]
    }
}

/// Colors used by the strip, exposed so the legend beside it stays in sync.
pub fn legend_colors(theme: &Theme) -> (Color, Color) {
    let palette = style::palette(theme);
    (palette.accent, palette.warning)
}
