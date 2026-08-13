//! Appearance: two palettes, each designed on its own terms, and the surface
//! and control styles the layout is built from.
//!
//! Dark is not an inverted light mode, but the two are built on the same
//! three-surface relationship — page, sidebar, card — with the card as the
//! *extreme* in each: the darkest surface in dark mode, the brightest in light.
//! That inversion is the point. It makes the plot read as a screen inset into a
//! chassis rather than as one more panel that happens to contain a chart, and it
//! holds in both modes without either being a mechanical negation of the other.
//!
//! Every color below was checked for contrast against the surface it actually
//! appears on, not against a generic white or black:
//!
//! | text on surface              | ratio |
//! |------------------------------|-------|
//! | dark muted on dark sidebar   | 4.8:1 |
//! | light muted on light sidebar | 4.6:1 |
//! | dark accent on dark card     | 9.0:1 |
//! | light accent on light card   | 5.5:1 |
//!
//! Text drawn *on* a filled control is absent from the table because it is not
//! fixed: [`ink_on`] derives it from the fill's luminance, so changing an accent
//! cannot silently leave a button unreadable.

use iced::widget::{button, checkbox, container, scrollable, slider, text, text_input};
use iced::{Background, Border, Color, Font, Shadow, Theme, Vector};

// --- type ------------------------------------------------------------------

/// Interface text. Inter at small sizes is the reason labels stopped looking
/// like a system dialog.
pub const SANS: Font = Font::with_name("Inter");

/// Section headers and button labels, where a little more weight does the
/// separating that a heavier size or another rule would otherwise have to.
pub const SANS_STRONG: Font = Font {
    family: iced::font::Family::Name("Inter"),
    weight: iced::font::Weight::Semibold,
    stretch: iced::font::Stretch::Normal,
    style: iced::font::Style::Normal,
};

/// Measured values. Monospaced so a changing digit does not shift the ones
/// beside it — a readout that jitters at 60 Hz is unreadable however good the
/// numbers behind it are.
pub const MONO: Font = Font::with_name("JetBrains Mono NL");

// --- metrics ---------------------------------------------------------------

/// Corner radius for cards. One value everywhere; a mix of radii is the fastest
/// way to make an interface look assembled out of parts.
pub const RADIUS: f32 = 10.0;
/// Radius for controls inside a card, one step tighter so a button never looks
/// rounder than the surface holding it.
pub const RADIUS_CONTROL: f32 = 7.0;
/// The gutter between cards, and the page padding around them. The same number
/// on purpose: the outer margin should not read as a different kind of gap.
pub const GAP: f32 = 8.0;

// --- palettes --------------------------------------------------------------

/// Which of the two palettes is active.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Appearance {
    Dark,
    Light,
}

impl Appearance {
    pub const ALL: [Appearance; 2] = [Appearance::Dark, Appearance::Light];

    /// What the setting names itself in the UI.
    pub fn label(self) -> &'static str {
        match self {
            Appearance::Dark => "Dark",
            Appearance::Light => "Light",
        }
    }

    /// What it is written as on disk. Deliberately not the label: one is text
    /// for people and free to change, the other is a stored value and is not.
    pub fn key(self) -> &'static str {
        match self {
            Appearance::Dark => "dark",
            Appearance::Light => "light",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "dark" => Some(Appearance::Dark),
            "light" => Some(Appearance::Light),
            _ => None,
        }
    }

    fn palette(self) -> &'static Palette {
        match self {
            Appearance::Dark => &DARK,
            Appearance::Light => &LIGHT,
        }
    }

    pub fn theme(self) -> Theme {
        let palette = self.palette();

        // iced derives slider, radio, checkbox, pick_list and text_input from
        // this. `background` is the *sidebar* rather than the page because that
        // is the surface every one of those controls actually sits on — handing
        // iced the page color would have it generating hover and border steps
        // against a surface it never draws on.
        Theme::custom(
            match self {
                Appearance::Dark => "shunt dark".to_string(),
                Appearance::Light => "shunt light".to_string(),
            },
            iced::theme::Palette {
                background: palette.sidebar,
                text: palette.text,
                primary: palette.accent,
                success: palette.success,
                warning: palette.warning,
                danger: palette.danger,
            },
        )
    }
}

/// The named surfaces and inks of one appearance.
#[derive(Debug)]
pub struct Palette {
    /// The window itself — the gutter the cards sit in, never a text surface.
    pub page: Color,
    /// The settings column.
    pub sidebar: Color,
    /// Plot, logic strip and readout: the surfaces that carry data.
    pub card: Color,
    /// The one-pixel edge that closes a card against the page.
    pub outline: Color,
    /// Gridlines and in-sidebar separators — visible, never assertive.
    pub hairline: Color,
    pub text: Color,
    pub muted: Color,
    pub accent: Color,
    pub success: Color,
    pub warning: Color,
    pub danger: Color,
    /// Cast under a raised surface.
    pub shadow: Color,
    /// How much halo the signal line and its marks carry, `0..=1`. A glow reads
    /// as emitted light on a dark surface and as a smudge on a light one, so the
    /// two modes cannot share one value.
    pub glow: f32,
    /// Scales the envelope's opacity. The same alpha does not read the same on
    /// both cards: a mid accent composited over white covers far more than the
    /// same alpha over near-black, so light mode needs less of it to land at the
    /// same visual weight.
    pub wash: f32,
}

pub static DARK: Palette = Palette {
    page: Color::from_rgb8(0x0f, 0x13, 0x19),
    sidebar: Color::from_rgb8(0x15, 0x1b, 0x24),
    card: Color::from_rgb8(0x0a, 0x0e, 0x14),
    outline: Color::from_rgb8(0x21, 0x2a, 0x36),
    hairline: Color::from_rgb8(0x1b, 0x23, 0x30),
    text: Color::from_rgb8(0xe5, 0xea, 0xf2),
    muted: Color::from_rgb8(0x7d, 0x88, 0x99),
    accent: Color::from_rgb8(0x38, 0xbd, 0xf8),
    success: Color::from_rgb8(0x34, 0xd3, 0x99),
    warning: Color::from_rgb8(0xfb, 0xbf, 0x24),
    danger: Color::from_rgb8(0xf8, 0x71, 0x71),
    shadow: Color::from_rgba8(0x00, 0x00, 0x00, 0.55),
    glow: 1.0,
    wash: 1.0,
};

pub static LIGHT: Palette = Palette {
    page: Color::from_rgb8(0xec, 0xee, 0xf2),
    sidebar: Color::from_rgb8(0xf6, 0xf7, 0xf9),
    card: Color::from_rgb8(0xff, 0xff, 0xff),
    outline: Color::from_rgb8(0xdd, 0xe1, 0xe8),
    hairline: Color::from_rgb8(0xe9, 0xec, 0xf1),
    text: Color::from_rgb8(0x13, 0x18, 0x20),
    muted: Color::from_rgb8(0x66, 0x70, 0x85),
    accent: Color::from_rgb8(0x0b, 0x6f, 0xa8),
    success: Color::from_rgb8(0x0f, 0x76, 0x6e),
    warning: Color::from_rgb8(0xb4, 0x53, 0x09),
    danger: Color::from_rgb8(0xb4, 0x23, 0x18),
    shadow: Color::from_rgba8(0x0f, 0x17, 0x2a, 0.10),
    glow: 0.30,
    wash: 0.70,
};

/// The palette behind a theme.
///
/// Style callbacks are handed a `&Theme` and nothing else, so the appearance has
/// to be recovered from it. `is_dark` is the one bit that survives the trip, and
/// it is exactly the bit that distinguishes the two.
pub fn palette(theme: &Theme) -> &'static Palette {
    if theme.extended_palette().is_dark {
        &DARK
    } else {
        &LIGHT
    }
}

// --- color helpers ---------------------------------------------------------

/// The same color at a different opacity.
pub fn alpha(color: Color, a: f32) -> Color {
    Color { a, ..color }
}

/// Linear blend. Hover and pressed states all derive through this, so no
/// control invents its own shade.
pub fn mix(from: Color, to: Color, t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    Color {
        r: from.r + (to.r - from.r) * t,
        g: from.g + (to.g - from.g) * t,
        b: from.b + (to.b - from.b) * t,
        a: from.a + (to.a - from.a) * t,
    }
}

/// Perceived brightness, sRGB-corrected.
fn luminance(color: Color) -> f32 {
    let channel = |c: f32| {
        if c <= 0.040_45 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(color.r) + 0.7152 * channel(color.g) + 0.0722 * channel(color.b)
}

/// Text and marks to put *on* a filled control, chosen from what the fill can
/// carry rather than fixed per palette. A changed accent then cannot quietly
/// produce a button nobody can read.
pub fn ink_on(fill: Color) -> Color {
    if luminance(fill) > 0.32 {
        Color::from_rgb8(0x06, 0x0a, 0x0f)
    } else {
        Color::WHITE
    }
}

// --- surfaces --------------------------------------------------------------

/// The window background — the gutter every card sits in.
pub fn page(theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(palette(theme).page)),
        ..container::Style::default()
    }
}

/// A raised surface: every data panel.
///
/// The border is what actually separates a card from the page in dark mode,
/// where a shadow has almost no room to show; the shadow is what does it in
/// light mode, where the border is nearly the page color. Both are always
/// present, so neither mode is a special case.
pub fn card(theme: &Theme) -> container::Style {
    let palette = palette(theme);

    container::Style {
        background: Some(Background::Color(palette.card)),
        border: Border {
            color: palette.outline,
            width: 1.0,
            radius: RADIUS.into(),
        },
        shadow: Shadow {
            color: palette.shadow,
            offset: Vector::new(0.0, 1.0),
            blur_radius: 4.0,
        },
        ..container::Style::default()
    }
}

/// The settings column. Same elevation as a card, its own surface.
pub fn sidebar(theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(palette(theme).sidebar)),
        ..card(theme)
    }
}

/// The settings window: a card lifted clear of the page it covers.
///
/// It takes the sidebar surface rather than the card one — it holds controls,
/// not data, and those are drawn against the sidebar everywhere else. The shadow
/// is the card's, deepened and dropped further, because this is the one surface
/// that has to read as being *above* the whole window rather than in it.
pub fn modal(theme: &Theme) -> container::Style {
    let palette = palette(theme);

    container::Style {
        background: Some(Background::Color(palette.sidebar)),
        border: Border {
            color: palette.outline,
            width: 1.0,
            radius: RADIUS.into(),
        },
        shadow: Shadow {
            color: alpha(palette.shadow, palette.shadow.a * 1.6),
            offset: Vector::new(0.0, 8.0),
            blur_radius: 32.0,
        },
        ..container::Style::default()
    }
}

/// What the settings window is laid over.
///
/// Dark mode dims what is behind; light mode cannot — dimming a bright page is
/// what makes a light interface look broken rather than covered — so it veils
/// with the page color instead. Both leave the layout underneath legible: the
/// plot is still what the settings are being changed for.
pub fn scrim(theme: &Theme) -> container::Style {
    let palette = palette(theme);
    let is_dark = theme.extended_palette().is_dark;

    container::Style {
        background: Some(Background::Color(if is_dark {
            Color::from_rgba(0.0, 0.0, 0.0, 0.55)
        } else {
            alpha(palette.page, 0.66)
        })),
        ..container::Style::default()
    }
}

/// A hairline divider between sidebar sections.
pub fn divider(theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(palette(theme).hairline)),
        ..container::Style::default()
    }
}

// --- text ------------------------------------------------------------------

/// Section headers and unit captions: small, muted, never wearing a data color.
pub fn caption(theme: &Theme) -> text::Style {
    text::Style {
        color: Some(palette(theme).muted),
    }
}

/// Full-contrast body text.
pub fn body(theme: &Theme) -> text::Style {
    text::Style {
        color: Some(palette(theme).text),
    }
}

// --- buttons ---------------------------------------------------------------

/// The one affirmative action on screen.
pub fn primary(theme: &Theme, status: button::Status) -> button::Style {
    let palette = palette(theme);
    filled(palette, palette.accent, status)
}

/// Stopping a running capture. Filled, because it has to be as easy to hit as
/// Capture was.
pub fn destructive(theme: &Theme, status: button::Status) -> button::Style {
    let palette = palette(theme);
    filled(palette, palette.danger, status)
}

/// The DUT output switch while the rail is live.
///
/// Filled, so that "there is voltage on the board" is visible from across the
/// desk rather than being a tick in a list. Green rather than the accent: the
/// accent belongs to Capture, and the two are not the same kind of on.
pub fn power_on(theme: &Theme, status: button::Status) -> button::Style {
    let palette = palette(theme);
    filled(palette, palette.success, status)
}

/// A bordered button for actions that are neither the main one nor throwaway.
pub fn outline(theme: &Theme, status: button::Status) -> button::Style {
    let palette = palette(theme);

    let (background, border, text_color) = match status {
        button::Status::Active => (
            Color::TRANSPARENT,
            mix(palette.outline, palette.text, 0.10),
            palette.text,
        ),
        button::Status::Hovered => (
            alpha(palette.text, 0.06),
            mix(palette.outline, palette.text, 0.28),
            palette.text,
        ),
        button::Status::Pressed => (
            alpha(palette.text, 0.11),
            mix(palette.outline, palette.text, 0.28),
            palette.text,
        ),
        button::Status::Disabled => (
            Color::TRANSPARENT,
            palette.hairline,
            alpha(palette.muted, 0.55),
        ),
    };

    button::Style {
        background: Some(Background::Color(background)),
        text_color,
        border: Border {
            color: border,
            width: 1.0,
            radius: RADIUS_CONTROL.into(),
        },
        ..button::Style::default()
    }
}

/// Secondary actions that should stay reachable without competing for
/// attention: no chrome at rest, a surface only under the pointer.
pub fn ghost(theme: &Theme, status: button::Status) -> button::Style {
    let palette = palette(theme);

    let (background, text_color) = match status {
        button::Status::Active => (Color::TRANSPARENT, palette.muted),
        button::Status::Hovered => (alpha(palette.text, 0.06), palette.text),
        button::Status::Pressed => (alpha(palette.text, 0.11), palette.text),
        button::Status::Disabled => (Color::TRANSPARENT, alpha(palette.muted, 0.45)),
    };

    button::Style {
        background: Some(Background::Color(background)),
        text_color,
        border: Border {
            radius: RADIUS_CONTROL.into(),
            ..Border::default()
        },
        ..button::Style::default()
    }
}

/// Shared body of the filled variants.
///
/// Hover moves the fill *toward the text color* and pressed moves it toward the
/// page. In dark mode that lightens then darkens; in light mode it darkens then
/// lightens. Both times the pointer gains contrast and the press loses it, which
/// is the behaviour being described — the direction is a consequence of the
/// palette, not a decision taken twice.
fn filled(palette: &Palette, fill: Color, status: button::Status) -> button::Style {
    let (background, shadow_alpha) = match status {
        button::Status::Active => (fill, 0.28),
        button::Status::Hovered => (mix(fill, palette.text, 0.14), 0.42),
        button::Status::Pressed => (mix(fill, palette.page, 0.16), 0.0),
        button::Status::Disabled => (mix(palette.sidebar, fill, 0.16), 0.0),
    };

    let text_color = if status == button::Status::Disabled {
        alpha(palette.muted, 0.7)
    } else {
        ink_on(background)
    };

    button::Style {
        background: Some(Background::Color(background)),
        text_color,
        border: Border {
            radius: RADIUS_CONTROL.into(),
            ..Border::default()
        },
        shadow: Shadow {
            color: alpha(fill, shadow_alpha),
            offset: Vector::new(0.0, 2.0),
            blur_radius: 10.0,
        },
        ..button::Style::default()
    }
}

// --- scrolling -------------------------------------------------------------

/// Width reserved for the sidebar's scrollbar. The scrollbar is an overlay, so
/// without matching padding on the content it lands on top of the right edge of
/// every control it passes.
pub const SCROLLBAR_WIDTH: f32 = 5.0;

/// A scrollbar thin enough to read as an indicator rather than a control, with
/// no rail behind it — the sidebar is short enough that a permanent track would
/// be a line down the panel for nothing.
pub fn scrollbar(theme: &Theme, status: scrollable::Status) -> scrollable::Style {
    let palette = palette(theme);

    let active = matches!(
        status,
        scrollable::Status::Dragged { .. } | scrollable::Status::Hovered { .. }
    );

    let rail = scrollable::Rail {
        background: None,
        border: Border::default(),
        scroller: scrollable::Scroller {
            background: Background::Color(alpha(palette.muted, if active { 0.55 } else { 0.28 })),
            border: Border {
                radius: (SCROLLBAR_WIDTH / 2.0).into(),
                ..Border::default()
            },
        },
    };

    // Only the rails are ours. The auto-scroll overlay never appears here — the
    // widget has it switched off — and inventing colors for something that is
    // never drawn is how a style ends up with values nobody can verify.
    scrollable::Style {
        container: container::Style::default(),
        vertical_rail: rail,
        horizontal_rail: rail,
        gap: None,
        ..scrollable::default(theme, status)
    }
}

// --- inputs ----------------------------------------------------------------

/// Text fields, rounded to match the buttons beside them. iced's default is a
/// near-square 2 px, which would leave these the one boxy control on screen.
pub fn input(theme: &Theme, status: text_input::Status) -> text_input::Style {
    let palette = palette(theme);
    let disabled = status == text_input::Status::Disabled;

    let border_color = match status {
        text_input::Status::Focused { .. } => palette.accent,
        text_input::Status::Hovered => mix(palette.outline, palette.text, 0.20),
        // A field that cannot be typed into keeps its value legible and loses
        // its edge: the number is still information, the box is no longer an
        // invitation.
        text_input::Status::Disabled => palette.hairline,
        _ => palette.outline,
    };

    text_input::Style {
        // Fields sit on the sidebar, so they take the card color to read as
        // recessed into it rather than as another panel laid on top.
        background: Background::Color(if disabled {
            mix(palette.card, palette.sidebar, 0.6)
        } else {
            palette.card
        }),
        border: Border {
            color: border_color,
            width: 1.0,
            radius: RADIUS_CONTROL.into(),
        },
        icon: palette.muted,
        placeholder: alpha(palette.muted, 0.8),
        value: if disabled {
            palette.muted
        } else {
            palette.text
        },
        selection: alpha(palette.accent, 0.35),
    }
}

/// The supply slider while it is locked: a rail with no fill and a handle that
/// does not invite a grab.
///
/// Deliberately not just the default at reduced opacity. A dimmed accent still
/// reads as "the control you were about to use", and this one has to read as a
/// control that is *not* currently yours to move.
pub fn slider_locked(theme: &Theme, _status: slider::Status) -> slider::Style {
    let palette = palette(theme);
    let track = mix(palette.muted, palette.sidebar, 0.55);

    slider::Style {
        rail: slider::Rail {
            backgrounds: (
                Background::Color(track),
                Background::Color(palette.hairline),
            ),
            width: 4.0,
            border: Border {
                radius: 2.0.into(),
                ..Border::default()
            },
        },
        handle: slider::Handle {
            shape: slider::HandleShape::Circle { radius: 6.0 },
            background: Background::Color(palette.sidebar),
            border_color: track,
            border_width: 2.0,
        },
    }
}

/// The supply slider while it is unlocked *and* the DUT is powered — every
/// movement lands on a live rail. Wears the danger color for exactly as long as
/// that is true.
pub fn slider_live(theme: &Theme, status: slider::Status) -> slider::Style {
    let palette = palette(theme);
    let color = match status {
        slider::Status::Active => palette.danger,
        _ => mix(palette.danger, palette.text, 0.25),
    };

    slider::Style {
        rail: slider::Rail {
            backgrounds: (
                Background::Color(color),
                Background::Color(alpha(palette.danger, 0.25)),
            ),
            width: 4.0,
            border: Border {
                radius: 2.0.into(),
                ..Border::default()
            },
        },
        handle: slider::Handle {
            shape: slider::HandleShape::Circle { radius: 7.0 },
            background: Background::Color(color),
            border_color: Color::TRANSPARENT,
            border_width: 0.0,
        },
    }
}

/// Text that names a live, unlocked supply.
pub fn danger_text(theme: &Theme) -> text::Style {
    text::Style {
        color: Some(palette(theme).danger),
    }
}

/// A checkbox that removes a guard rather than setting a preference.
///
/// Unchecked it looks like any other option — it is not a warning until it is
/// armed. Checked, the label goes red with the box, so the state is not carried
/// by a 15 px mark alone.
pub fn danger_checkbox(theme: &Theme, status: checkbox::Status) -> checkbox::Style {
    let checked = matches!(
        status,
        checkbox::Status::Active { is_checked: true }
            | checkbox::Status::Hovered { is_checked: true }
            | checkbox::Status::Disabled { is_checked: true }
    );

    checkbox::Style {
        text_color: checked.then(|| palette(theme).danger),
        ..checkbox::danger(theme, status)
    }
}
