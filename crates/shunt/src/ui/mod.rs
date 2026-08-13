//! The widget tree.
//!
//! Every function here is a pure reading of [`App`]: state goes
//! in, an `Element` comes out, and nothing is mutated on the way. That is what
//! keeps the rules about a live rail — which control is locked, which needs an
//! explicit override — in `app.rs` where they can be reasoned about, instead of
//! spread across the layout that happens to render them.

mod readout;
mod settings;
mod sidebar;
mod widgets;

use iced::widget::{canvas, center, column, container, mouse_area, opaque, space, stack};
use iced::{Element, Fill};

use crate::app::App;
use crate::logic::{self, LogicStrip};
use crate::plot::Plot;
use crate::style::{self, GAP};
use crate::Message;

use widgets::card;

pub fn view(app: &App) -> Element<'_, Message> {
    // Resolved once and handed to both canvases. Deriving it twice is how the
    // logic strip would end up a column out of step with the plot.
    let span = app.view.span(&app.trace);

    let chart = card(
        canvas(
            Plot::new(&app.trace, span, Message::Plot)
                .with_selection(app.view.selection())
                .with_marker(app.trigger_at.and_then(|at| span.fraction_of(at))),
        )
        .width(Fill)
        .height(Fill),
    )
    .height(Fill);

    let mut main = column![chart].spacing(GAP);

    if app.prefs.show_logic {
        main = main.push(card(
            canvas(LogicStrip::new(&app.trace, span))
                .width(Fill)
                .height(logic::height()),
        ));
    }

    // The page is a gutter the panels float in, rather than a seam they are
    // butted against. Every separation in the layout is now that gutter — there
    // is no rule left anywhere between two panels.
    let page = container(
        iced::widget::row![sidebar::sidebar(app), main.push(readout::readout(app))].spacing(GAP),
    )
    .padding(GAP)
    .width(Fill)
    .height(Fill)
    .style(style::page);

    if !app.settings_open {
        return page.into();
    }

    // Three layers. The scrim is opaque so nothing behind it can be clicked
    // while the settings are open, and carries the dismiss; the window is opaque
    // so a click *inside* it is not also a click on the scrim. The centering
    // layer between them is neither, which is what lets a click beside the
    // window fall through to the scrim and close it.
    stack![
        page,
        opaque(
            mouse_area(
                container(space())
                    .width(Fill)
                    .height(Fill)
                    .style(style::scrim)
            )
            .on_press(Message::SettingsClosed)
        ),
        center(opaque(settings::settings(app))),
    ]
    .into()
}
