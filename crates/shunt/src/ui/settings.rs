//! The settings window.

use iced::widget::{button, column, container, pick_list, radio, row, space, text};
use iced::{Alignment, Element, Fill};

use crate::app::App;
use crate::prefs::{self, Retention};
use crate::style::{self, Appearance};
use crate::ui::widgets::{caption, divider, section};
use crate::Message;

/// Everything that is a preference rather than part of a measurement, in the one
/// place it is written down.
pub fn settings(app: &App) -> Element<'_, Message> {
    let header = row![
        text("Settings").size(16).font(style::SANS_STRONG),
        space().width(Fill),
        button(text("✕").size(14))
            .on_press(Message::SettingsClosed)
            .style(style::ghost)
            .padding([2, 8]),
    ]
    .align_y(Alignment::Center);

    let appearance = column![
        section("Appearance"),
        row(Appearance::ALL.map(|option| {
            radio(
                option.label(),
                option,
                Some(app.prefs.appearance),
                Message::AppearanceSelected,
            )
            .size(15)
            .text_size(13)
            .into()
        }))
        .spacing(18),
    ]
    .spacing(8);

    let retention = column![
        section("Retained window"),
        pick_list(
            Retention::ALL,
            Some(app.prefs.retention),
            Message::RetentionSelected
        )
        .text_size(13)
        .width(Fill),
        caption(
            "How much of a capture is kept. Everything older is dropped as \
             it scrolls out — shortening this discards it now.",
        ),
    ]
    .spacing(8);

    // Named, not just implied by "these persist": the point of the window is
    // that there is one place the settings live, and this is where it is.
    let stored = match prefs::path() {
        Some(path) => format!("Stored in {}", path.display()),
        None => "Not stored — no config directory on this system".into(),
    };

    let about = column![
        section("About"),
        caption(format!("shunt {}", env!("CARGO_PKG_VERSION"))),
        caption("Bundled licenses: run shunt --licenses"),
        caption(stored),
    ]
    .spacing(4);

    container(
        column![header, divider(), appearance, retention, divider(), about,]
            .spacing(16)
            .padding(20),
    )
    .width(380)
    .style(style::modal)
    .into()
}
