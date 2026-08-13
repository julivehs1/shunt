//! The figures strip under the plot.

use iced::widget::{column, row, text};
use iced::{Element, Fill};

use crate::app::App;
use crate::plot::{charge_parts, current_parts, duration_parts};
use crate::style;
use crate::trace;
use crate::ui::widgets::{caption, card};
use crate::Message;

/// Turns one set of statistics into the number and unit for a readout cell.
type Readout = fn(&trace::Stats) -> (String, &'static str);

/// The readout: one row per scope worth reporting.
///
/// The second row and the scope labels appear only once the measured span is
/// actually narrower than the capture. Showing them unconditionally prints the
/// same figures twice under two labels that both read "all", which is noise at
/// best and an invitation to look for a difference that is not there. The layout
/// does shift on that transition — but it shifts at the moment the plot itself
/// re-scales around a zoom, so it reads as part of that change rather than as
/// the readout twitching on its own.
pub fn readout(app: &App) -> Element<'_, Message> {
    let all = app.trace.stats();

    // `Some` exactly when a second row would say something new.
    let narrowed = app.view.is_narrowed(&app.trace).then(|| {
        let scope = if app.view.selection().is_some() {
            "Sel"
        } else {
            "View"
        };
        (scope, app.trace.stats_in(app.view.measured(&app.trace)))
    });

    let cells: Vec<(&str, Readout)> = vec![
        ("Average", |s| current_parts(s.mean_ua as f32)),
        ("Max", |s| current_parts(s.max_ua as f32)),
        ("Min", |s| current_parts(s.min_ua as f32)),
        ("Charge", |s| charge_parts(s.charge_uah)),
        ("Window", |s| duration_parts(s.duration_s)),
        ("Samples", |s| count_parts(s.samples)),
        ("Captured", |s| {
            // Against the device's own sample numbering, not against the
            // elapsed time — which is derived from the sample count and so
            // made this ratio a tautology that read 100.0 % however much
            // data had been lost.
            let taken = (s.samples + s.missing).max(1);
            (
                format!("{:.1}", s.samples as f64 / taken as f64 * 100.0),
                "%",
            )
        }),
    ];

    let mut table = row![].spacing(16);

    if let Some((scope, _)) = &narrowed {
        table = table.push(
            column![
                // Blank cell under the captions, so the value rows below
                // line up with the ones in every other column.
                text(" ").size(11),
                row_label(scope),
                row_label("All"),
            ]
            .spacing(4)
            .width(38),
        );
    }

    for (name, format) in cells {
        let mut cell = column![caption(name)].spacing(4).width(Fill);
        if let Some((_, stats)) = &narrowed {
            cell = cell.push(value(format(stats)));
        }
        table = table.push(cell.push(value(format(&all))));
    }

    card(table).padding([10, 18]).into()
}

/// One measured figure: number in mono, unit set smaller beside it.
///
/// Unit and number are split rather than run together — at one size the unit
/// competes with the digits it qualifies, and the pair was wide enough to wrap
/// the cell onto a second line.
fn value<'a>((number, unit): (String, &'a str)) -> Element<'a, Message> {
    row![
        text(number).size(15).font(style::MONO),
        text(unit).size(10).style(style::caption),
    ]
    .spacing(3)
    .align_y(iced::alignment::Vertical::Bottom)
    .into()
}

/// Names which span a row of the readout covers.
fn row_label(content: &str) -> Element<'_, Message> {
    text(content.to_uppercase())
        .size(9)
        .font(style::SANS_STRONG)
        .style(style::caption)
        .into()
}

/// Split a sample count into number and suffix.
///
/// Exact below a million, where the individual digits are still worth reading
/// when a drop is being chased. Above it they are not, and the grouped form is
/// wide enough to wrap its cell onto a second line — which costs the whole
/// readout strip a row of height for digits nobody reads.
fn count_parts(value: u64) -> (String, &'static str) {
    if value >= 1_000_000 {
        (format!("{:.2}", value as f64 / 1_000_000.0), "M")
    } else {
        (grouped(value), "")
    }
}

/// Digit-group a sample count so five- and six-figure numbers stay readable.
fn grouped(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(' ');
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_group_below_a_million_and_abbreviate_above() {
        assert_eq!(count_parts(42), ("42".to_string(), ""));
        assert_eq!(count_parts(123_456), ("123 456".to_string(), ""));
        assert_eq!(count_parts(2_500_000), ("2.50".to_string(), "M"));
    }

    #[test]
    fn grouping_splits_on_thousands_from_the_right() {
        assert_eq!(grouped(1), "1");
        assert_eq!(grouped(1000), "1 000");
        assert_eq!(grouped(999_999), "999 999");
    }
}
