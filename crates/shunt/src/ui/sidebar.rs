//! The settings column down the left-hand side.

use iced::widget::{
    button, checkbox, column, container, pick_list, radio, row, scrollable, slider, space, text,
    text_input,
};
use iced::{Alignment, Element, Fill, Theme};

use ppk2::Mode;

use crate::app::{App, VDD_RANGE_MV};
use crate::logic;
use crate::plot::{duration_parts, Gesture};
use crate::style;
use crate::trace::Trace;
use crate::trigger::{Edge, SourceKind};
use crate::ui::widgets::{caption, divider, label, secondary, section, status_dot, swatch};
use crate::Message;

/// Settings column width. Wide enough for the longest control label without
/// wrapping.
pub const SIDEBAR_WIDTH: f32 = 236.0;

pub fn sidebar(app: &App) -> Element<'_, Message> {
    let connected = app.device.is_some();

    let connection = if connected {
        button(label("Disconnect"))
            .on_press(Message::Disconnect)
            .style(style::outline)
    } else {
        button(label(if app.connecting {
            "Connecting..."
        } else {
            "Connect"
        }))
        // Dropped while a probe is in flight rather than left live: opening
        // runs on a worker and takes seconds against the silent CDC interface,
        // and a second press would start a second probe of the same ports.
        .on_press_maybe((!app.connecting).then_some(Message::Connect))
        .style(style::outline)
    }
    .padding([7, 12])
    .width(Fill);

    let transport = if app.is_measuring() {
        button(label("Stop"))
            .on_press(Message::Stop)
            .style(style::destructive)
    } else {
        button(label("Capture"))
            .on_press_maybe(connected.then_some(Message::Start))
            .style(style::primary)
    }
    .padding([9, 12])
    .width(Fill);

    let device_lines = match &app.device {
        Some(device) => column![
            caption(device.port_name().unwrap_or_default()),
            caption(format!(
                "HW {}",
                device.calibration().hw.clone().unwrap_or_default()
            )),
        ],
        None => column![caption("Not connected")],
    }
    .spacing(2);

    let settings = column![
        section("Device"),
        row![
            status_dot(connected),
            text(app.status_line()).size(13).style(style::body)
        ]
        .spacing(8)
        .align_y(Alignment::Center),
        device_lines,
        connection,
        backlog_warning(app),
        divider(),
        section(match app.mode {
            Mode::Source => "Supply",
            Mode::Ampere => "Rail voltage",
        }),
        supply(app),
        divider(),
        section("Output"),
        dut_power_switch(app),
        divider(),
        section("Mode"),
        radio(
            "Ampere meter",
            Mode::Ampere,
            Some(app.mode),
            Message::ModeSelected
        )
        .size(15)
        .text_size(13),
        radio(
            "Source meter",
            Mode::Source,
            Some(app.mode),
            Message::ModeSelected
        )
        .size(15)
        .text_size(13),
        wiring_hint(app),
        divider(),
        section("Logic"),
        checkbox(app.prefs.show_logic)
            .label("Show channels")
            .size(15)
            .text_size(13)
            .on_toggle(Message::LogicToggled),
        logic_legend(app),
        divider(),
        section("Trigger"),
        checkbox(app.trigger_enabled)
            .label("Enable")
            .size(15)
            .text_size(13)
            .on_toggle(Message::TriggerToggled),
        trigger_settings(app),
        divider(),
        section("View"),
        view_state(app),
    ]
    .spacing(10);

    let actions = column![
        transport,
        secondary("Clear", Message::Clear),
        secondary("Export CSV", Message::Export),
        secondary("Save session", Message::SaveSession),
        secondary("Load session", Message::LoadSession),
        divider(),
        secondary("Settings", Message::SettingsOpened),
    ]
    .spacing(4);

    // The scrollbar is drawn as an overlay, so the padding beside it is what
    // keeps it off the right edge of the controls it scrolls past.
    let settings = scrollable(container(settings).padding(iced::Padding::ZERO.right(10)))
        .direction(scrollable::Direction::Vertical(
            scrollable::Scrollbar::new()
                .width(style::SCROLLBAR_WIDTH)
                .scroller_width(style::SCROLLBAR_WIDTH)
                .margin(1),
        ))
        .style(style::scrollbar)
        .height(Fill);

    container(column![settings, actions].spacing(14).padding(16))
        .width(SIDEBAR_WIDTH)
        .height(Fill)
        .style(style::sidebar)
        .into()
}

/// Says so when the reader thread had to discard decoded samples.
///
/// This is the one loss the device's own sample numbering cannot account for —
/// the samples arrived and were thrown away on this side — so nothing else on
/// screen would reveal it. `Captured` would still read 100 %, because every
/// sample it knows about did arrive.
fn backlog_warning(app: &App) -> Element<'_, Message> {
    let dropped = app.dropped_samples();
    if dropped == 0 {
        return space().height(0).into();
    }

    text(format!(
        "{dropped} samples dropped — the display fell behind the device"
    ))
    .size(11)
    .style(style::danger_text)
    .into()
}

/// How ampere meter mode has to be wired.
///
/// Stated in the panel rather than left to the manual because both ways of
/// getting it wrong produce a reading instead of a failure, and a plausible
/// number is not something a user goes looking for a cause of.
///
/// Without GND the return path runs through the USB ground and the trace swings
/// slowly between two levels. With the load ahead of VIN instead of behind VOUT,
/// the measurement sits at the wrong potential and reads about a decade low —
/// Nordic diagnoses that exact symptom as wiring in
/// <https://devzone.nordicsemi.com/f/nordic-q-a/69981>. Source meter mode is
/// immune to both, which is what makes them look like an instrument fault.
fn wiring_hint(app: &App) -> Element<'_, Message> {
    if app.mode != Mode::Ampere {
        return space().height(0).into();
    }

    column![
        caption("Needs all three wires:"),
        caption("supply + \u{2192} VIN"),
        caption("VOUT \u{2192} load \u{2192} GND"),
        caption("supply \u{2212} \u{2192} GND"),
        caption("The load goes behind VOUT. Ahead of VIN it reads ~10x low."),
    ]
    .spacing(2)
    .into()
}

/// The DUT output switch.
///
/// This is the control that puts voltage on somebody's board, and as a checkbox
/// in a list it carried no more weight than "show channels". It is a button the
/// width of the panel instead, filled while the rail is live.
///
/// The label states the state it is *in*, not the one it would move to: a switch
/// that reads "turn on" while the rail is hot is the one misreading that matters
/// here. The word carries it as well as the fill does, so the state never rests
/// on color alone.
fn dut_power_switch(app: &App) -> Element<'_, Message> {
    let connected = app.device.is_some();
    let on = app.dut_power;

    let face = row![
        text("DUT power").size(13).font(style::SANS_STRONG),
        space().width(Fill),
        text(if on { "ON" } else { "OFF" })
            .size(12)
            .font(style::SANS_STRONG),
    ]
    .align_y(Alignment::Center);

    let appearance: fn(&Theme, button::Status) -> button::Style =
        if on { style::power_on } else { style::outline };

    let switch = button(face)
        .on_press_maybe(connected.then_some(Message::DutPowerToggled(!on)))
        .style(appearance)
        .padding([10, 12])
        .width(Fill);

    // VOUT is switched in both modes, so a capture running with the output off
    // measures an open circuit and reads flat zero. That is the one state where
    // the trace looks like a working measurement of a dead board, and nothing
    // else on screen distinguishes the two.
    if on || app.stream.is_none() {
        return switch.into();
    }

    column![
        switch,
        text("Output off — VOUT is open, the capture reads zero")
            .size(11)
            .style(style::caption),
    ]
    .spacing(6)
    .into()
}

/// The supply slider, its readout, and whatever the current state has to say
/// about it.
///
/// The control is the same in both modes because the device needs the value in
/// both — but it means two different things, and only one of them is dangerous,
/// so the wording and the guard both follow the mode.
fn supply(app: &App) -> Element<'_, Message> {
    let locked = app.supply_locked();

    let appearance: fn(&Theme, slider::Status) -> slider::Style = if locked {
        style::slider_locked
    } else if app.supply_is_live() {
        style::slider_live
    } else {
        slider::default
    };

    // A locked slider still receives events; `update` drops them. Removing the
    // handler instead would need a second widget for the locked case, and a rail
    // that changes shape as it locks reads as a layout glitch.
    let control = slider(VDD_RANGE_MV, app.vdd_mv, Message::VoltageChanged)
        .on_release(Message::VoltageCommitted)
        .style(appearance);

    let state_note: Element<'_, Message> = if locked {
        text("locked").size(11).style(style::caption).into()
    } else if app.supply_is_live() {
        text("live").size(11).style(style::danger_text).into()
    } else {
        space().into()
    };

    // The readout is the entry. A slider is the right control for finding a
    // voltage and the wrong one for naming a known one — 1 mV is a third of a
    // pixel here — and a number that can be read but not typed into is the kind
    // of thing you end up nudging twenty times to hit 1800.
    //
    // Locked, it loses its handler rather than its shape: `update` would drop
    // the value anyway, and a field that still takes text it will not apply is a
    // worse lie than one that will not take it.
    let field = text_input("", &app.vdd_input)
        .on_input_maybe((!locked).then_some(Message::VoltageTyped))
        .on_submit(Message::VoltageEntered)
        .font(style::MONO)
        .size(14)
        .padding([3, 7])
        .width(76)
        .style(style::input);

    let readout = row![
        field,
        text("mV").size(11).style(style::caption),
        space().width(Fill),
        state_note,
    ]
    .spacing(5)
    .align_y(Alignment::Center);

    let mut supply = column![control, readout].spacing(6);

    // Typing is not applying, and the gap between the two is exactly where a
    // supply gets set to a number nobody entered. Said only while the field
    // actually disagrees with the rail, so the sidebar is not carrying a
    // permanent instruction.
    if !locked && app.vdd_input.trim() != app.vdd_mv.to_string() {
        supply = supply.push(caption("Press Enter to apply."));
    }

    // Nothing is being sourced in ampere mode, and the number is not ours to
    // set: writing it would start the PPK2's own regulator against the external
    // supply. It is shown because it is the offset term the decoder applies —
    // read from the device, not chosen here.
    if !app.supply_is_settable() {
        supply = supply.push(caption(
            "Read from the device. The external rail drives the DUT here, so \
             this is not an output — setting it would put the PPK2's regulator \
             against your supply.",
        ));
    }

    // The decoder is handed its voltage when the reader thread starts and owns
    // it from then on, so a change now cannot reach the capture in progress.
    // Saying so beats a control that looks like it worked.
    if app.is_measuring() {
        supply = supply.push(caption("Applies to the next capture."));
    }

    if app.supply_is_live() {
        supply = supply.push(
            checkbox(app.live_supply)
                .label("Live adjust (unsafe)")
                .size(15)
                .text_size(13)
                .style(style::danger_checkbox)
                .on_toggle(Message::LiveSupplyToggled),
        );
    }

    supply.into()
}

/// The trigger's parameters. Hidden while triggering is off, so the sidebar does
/// not carry controls that do nothing.
fn trigger_settings(app: &App) -> Element<'_, Message> {
    if !app.trigger_enabled {
        return space().height(0).into();
    }

    let mut settings = column![
        pick_list(
            SourceKind::all(),
            Some(app.trigger_source),
            Message::TriggerSourceSelected
        )
        .text_size(13)
        .width(Fill),
        pick_list(
            Edge::ALL,
            Some(app.trigger_edge),
            Message::TriggerEdgeSelected
        )
        .text_size(13)
        .width(Fill),
    ]
    .spacing(6);

    // A digital trigger has no level to cross.
    if app.trigger_source == SourceKind::Current {
        settings = settings.push(
            row![
                text_input("level", &app.trigger_level)
                    .on_input(Message::TriggerLevelChanged)
                    .style(style::input)
                    .padding([5, 8])
                    .size(13)
                    .width(Fill),
                container(caption("µA")).width(46),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        );
    }

    settings
        .push(
            row![
                text_input("post", &app.trigger_post)
                    .on_input(Message::TriggerPostChanged)
                    .style(style::input)
                    .padding([5, 8])
                    .size(13)
                    .width(Fill),
                container(caption("s after")).width(46),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .into()
}

/// What the plot is currently showing, and the way back out of it.
///
/// A zoomed, panned plot is a mode, and a mode with no visible indicator is how
/// someone ends up convinced the capture has stopped when it has only scrolled
/// off the right edge.
fn view_state(app: &App) -> Element<'_, Message> {
    /// One span, set as a number in mono with its unit and role beside it.
    fn span_line<'a>(seconds: f64, role: &'a str) -> Element<'a, Message> {
        let (number, unit) = duration_parts(seconds);
        row![
            text(format!("{number} {unit}")).size(13).font(style::MONO),
            text(role).size(11).style(style::caption),
        ]
        .spacing(4)
        .align_y(iced::alignment::Vertical::Bottom)
        .into()
    }

    let span = app.view.span(&app.trace);

    let state = if app.view.is_full() && app.view.is_live() {
        caption("Everything, live")
    } else if app.view.is_live() {
        caption("Zoomed, following now")
    } else {
        caption("Zoomed, paused")
    };

    let mut column = column![
        span_line(span.len() as f64 * Trace::bucket_duration_s(), "wide"),
        state,
    ]
    .spacing(4);

    if let Some(selection) = app.view.selection() {
        column = column.push(span_line(
            selection.len() as f64 * Trace::bucket_duration_s(),
            "selected",
        ));
    }

    // Offered only when there is something to undo, so the sidebar does not
    // carry a control that would do nothing.
    if !app.view.is_full() || !app.view.is_live() || app.view.selection().is_some() {
        column = column.push(
            button(text("Reset view").size(12).width(Fill).center())
                .on_press(Message::Plot(Gesture::Reset))
                .style(style::outline)
                .padding([5, 10])
                .width(Fill),
        );
    }

    column.into()
}

/// Names the two states the strip can show. Color alone never carries which is
/// which.
fn logic_legend(app: &App) -> Element<'_, Message> {
    if !app.prefs.show_logic {
        return space().height(0).into();
    }

    let item = |pick: fn(&Theme) -> iced::Color, label: &'static str| {
        row![swatch(pick), caption(label)]
            .spacing(6)
            .align_y(Alignment::Center)
    };

    column![
        item(|theme| logic::legend_colors(theme).0, "high"),
        item(|theme| logic::legend_colors(theme).1, "toggling"),
    ]
    .spacing(4)
    .into()
}
