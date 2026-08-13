//! The `shunt` binary: bootstrap only.
//!
//! Everything the program does lives in the library beside this file. What is
//! left here is the part that is genuinely about being an executable — the one
//! flag handled before a window exists, the fonts baked into the image, and the
//! iced application wiring.

use shunt::App;

/// Licenses of everything bundled into this binary.
///
/// The fonts are embedded, so the binary — not the repository — is what most
/// people will ever receive, and the OFL requires the license to travel with
/// each copy of the Font Software. The TTFs do carry it in their `name` table,
/// but the OFL only accepts machine-readable metadata "as long as those fields
/// can be easily viewed by the user", and nobody reads a `name` table. This is
/// that route made actually viewable.
const LICENSES: &[(&str, &str)] = &[
    ("shunt", include_str!("../../../LICENSE")),
    (
        "Inter (SIL Open Font License 1.1)",
        include_str!("../assets/fonts/Inter-LICENSE.txt"),
    ),
    (
        "JetBrains Mono (SIL Open Font License 1.1)",
        include_str!("../assets/fonts/JetBrainsMono-LICENSE.txt"),
    ),
];

fn main() -> iced::Result {
    // Handled before the window opens: this is the one thing the program does
    // that has to work without a display.
    if std::env::args().skip(1).any(|arg| arg == "--licenses") {
        for (name, text) in LICENSES {
            println!("=== {name} ===\n\n{}\n", text.trim_end());
        }
        return Ok(());
    }

    iced::application(App::new, App::update, App::view)
        .title(App::title)
        .subscription(App::subscription)
        .theme(App::theme)
        // Bundled rather than resolved by name: falling back to whatever
        // sans-serif the host happens to have would silently undo most of the
        // typographic work, and on the machines this is likely to run on that
        // fallback is a wide, dated default.
        .font(include_bytes!("../assets/fonts/Inter-Regular.ttf").as_slice())
        .font(include_bytes!("../assets/fonts/Inter-SemiBold.ttf").as_slice())
        .font(include_bytes!("../assets/fonts/JetBrainsMonoNL-Regular.ttf").as_slice())
        .default_font(shunt::style::SANS)
        // Off by default in iced. The plot is one long polyline at a shallow
        // angle, which is the worst case for it being off.
        .antialiasing(true)
        .window_size((1120.0, 720.0))
        .run()
}
