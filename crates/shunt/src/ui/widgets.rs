//! The small building blocks every panel is assembled from.
//!
//! They exist so that a surface, a caption or a separator is defined once. A
//! card that invents its own padding or a caption that picks its own size is how
//! an interface drifts into looking assembled out of parts, and that drift is
//! invisible in any single diff.

use iced::widget::{button, container, space, text};
use iced::{Element, Fill, Theme};

use crate::style;
use crate::Message;

/// Wraps a data panel in the shared card surface. Every panel in the layout is
/// one of these, so none of them can drift into its own elevation.
pub fn card<'a>(content: impl Into<Element<'a, Message>>) -> container::Container<'a, Message> {
    // The padding keeps a canvas off its own rounded corners; the plot's own
    // axis padding sits inside this.
    container(content).padding(4).width(Fill).style(style::card)
}

/// A section header inside the sidebar.
pub fn section(label: &str) -> Element<'_, Message> {
    text(label.to_uppercase())
        .size(10)
        .font(style::SANS_STRONG)
        .style(style::caption)
        .into()
}

/// Muted supporting text.
pub fn caption<'a>(content: impl text::IntoFragment<'a>) -> Element<'a, Message> {
    text(content).size(12).style(style::caption).into()
}

/// A button label that actually centers.
///
/// `text(..).center()` alone does nothing here: the text widget shrinks to its
/// own width first, so there is no room left inside it to center within, and
/// every label ends up hugging the button's left edge.
pub fn label(content: &str) -> text::Text<'_, Theme> {
    text(content)
        .size(13)
        .font(style::SANS_STRONG)
        .width(Fill)
        .center()
}

/// One of the sidebar's secondary actions.
pub fn secondary<'a>(content: &'a str, message: Message) -> Element<'a, Message> {
    button(text(content).size(13).width(Fill).center())
        .on_press(message)
        .style(style::ghost)
        .padding([7, 12])
        .width(Fill)
        .into()
}

/// Horizontal hairline separator, used only *within* the sidebar. Panels are
/// separated by the page gutter instead.
pub fn divider<'a>() -> Element<'a, Message> {
    container(space())
        .width(Fill)
        .height(1)
        .style(style::divider)
        .into()
}

/// A small color key that lets a label name a mark's color without the text
/// itself wearing it.
pub fn swatch<'a>(pick: fn(&Theme) -> iced::Color) -> Element<'a, Message> {
    container(space())
        .width(9)
        .height(9)
        .style(move |theme: &Theme| container::Style {
            background: Some(iced::Background::Color(pick(theme))),
            border: iced::Border {
                radius: 2.0.into(),
                ..Default::default()
            },
            ..container::Style::default()
        })
        .into()
}

/// Connection indicator. Paired with the status text beside it, so state is
/// never carried by color alone.
///
/// The ring is drawn as a wide, translucent border rather than a second
/// element: a live indicator wants a halo, and one container cannot hold two
/// backgrounds.
pub fn status_dot<'a>(connected: bool) -> Element<'a, Message> {
    container(space())
        .width(8)
        .height(8)
        .style(move |theme: &Theme| {
            let palette = style::palette(theme);
            let color = if connected {
                palette.success
            } else {
                style::mix(palette.muted, palette.sidebar, 0.4)
            };
            container::Style {
                background: Some(iced::Background::Color(color)),
                border: iced::Border {
                    color: style::alpha(color, if connected { 0.28 } else { 0.0 }),
                    width: 3.0,
                    radius: 7.0.into(),
                },
                ..container::Style::default()
            }
        })
        .into()
}
