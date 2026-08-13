//! Application state and the update loop.
//!
//! Everything here is state and the transitions between states. The widget tree
//! built from that state lives in [`crate::ui`], which reads this module and is
//! never read by it — so a layout change cannot reach in and alter behaviour,
//! and the rules about what may drive a live rail stay in one file.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use iced::{Element, Subscription, Task, Theme};

use ppk2::{Mode, Ppk2, Stream};

use crate::export;
use crate::plot::Gesture;
use crate::prefs::{Prefs, Retention};
use crate::session;
use crate::style::Appearance;
use crate::trace::Trace;
use crate::trigger::{self, Edge, SourceKind, Trigger};
use crate::ui;
use crate::viewport::View;

/// How often the UI drains the reader thread. The thread itself never waits on
/// this, so a slow frame costs latency, not samples.
const REFRESH: Duration = Duration::from_millis(16);

/// What the PPK2 can be asked to source, in millivolts. The slider spans it and
/// the field is clamped to it, so neither control can name a voltage the device
/// would reject.
pub const VDD_RANGE_MV: std::ops::RangeInclusive<u16> = 800..=5000;

/// The supply the UI starts on: a common logic rail, and low enough that
/// connecting a board before looking at the setting is not a mistake.
const DEFAULT_VDD_MV: u16 = 3300;

#[derive(Debug)]
pub struct App {
    pub(crate) device: Option<Ppk2>,
    pub(crate) stream: Option<Stream>,
    pub(crate) trace: Trace,
    /// The supply setting the device has, or will be given on connect.
    pub(crate) vdd_mv: u16,
    /// What is in the supply field. Held apart from `vdd_mv` because a field
    /// being typed into passes through values nobody asked to apply — "5" on the
    /// way to "500" is a rail nobody wants energised, and an empty field is not
    /// a voltage at all.
    pub(crate) vdd_input: String,
    pub(crate) mode: Mode,
    pub(crate) dut_power: bool,
    /// Lets the supply slider move while the DUT is powered. Off by default and
    /// reset by anything that re-energises the rail, so it grants one session of
    /// live adjustment rather than a standing permission.
    pub(crate) live_supply: bool,
    pub(crate) trigger_enabled: bool,
    pub(crate) trigger_source: SourceKind,
    pub(crate) trigger_edge: Edge,
    pub(crate) trigger_level: String,
    pub(crate) trigger_post: String,
    /// Live trigger, present only while a triggered capture is running.
    pub(crate) trigger: Option<Trigger>,
    /// Bucket index the trigger fired at, for the plot marker.
    pub(crate) trigger_at: Option<u64>,
    /// Which slice of the trace is on screen, and what is marked in it.
    pub(crate) view: View,
    /// The settings that outlive the run. Held as one value so the thing that is
    /// written to disk and the thing the UI reads cannot drift apart.
    pub(crate) prefs: Prefs,
    pub(crate) settings_open: bool,
    /// Set while a connection attempt is in flight, so the button can say so
    /// rather than looking like it did nothing.
    pub(crate) connecting: bool,
    pub(crate) status: String,
}

/// A freshly opened device on its way from the connect worker back to
/// [`App::update`].
///
/// A [`Ppk2`] owns a serial port, so it is not `Clone` — but every iced
/// `Message` has to be, because widgets clone the message they will emit. The
/// handle is what travels; the device is lifted out of it exactly once, by the
/// first `Connected` to arrive. A second delivery finds `None` and is dropped
/// rather than opening a second connection to the same port.
pub type OpenedDevice = Arc<Mutex<Option<Ppk2>>>;

#[derive(Debug, Clone)]
pub enum Message {
    Connect,
    /// A connection attempt finished on its worker thread.
    Connected(Result<OpenedDevice, String>),
    Disconnect,
    VoltageChanged(u16),
    VoltageCommitted,
    VoltageTyped(String),
    VoltageEntered,
    LiveSupplyToggled(bool),
    ModeSelected(Mode),
    DutPowerToggled(bool),
    LogicToggled(bool),
    TriggerToggled(bool),
    TriggerSourceSelected(SourceKind),
    TriggerEdgeSelected(Edge),
    TriggerLevelChanged(String),
    TriggerPostChanged(String),
    Export,
    SaveSession,
    LoadSession,
    SessionSaved(Result<(String, usize), String>),
    SessionLoaded(Result<std::path::PathBuf, String>),
    Exported(Result<String, String>),
    TriggerComplete,
    Plot(Gesture),
    Start,
    Stop,
    Clear,
    SettingsOpened,
    SettingsClosed,
    AppearanceSelected(Appearance),
    RetentionSelected(Retention),
    Tick,
}

impl App {
    pub fn new() -> Self {
        let prefs = Prefs::load();

        Self {
            device: None,
            stream: None,
            trace: Trace::new(prefs.capacity()),
            vdd_mv: DEFAULT_VDD_MV,
            vdd_input: DEFAULT_VDD_MV.to_string(),
            mode: Mode::Ampere,
            dut_power: false,
            live_supply: false,
            trigger_enabled: false,
            trigger_source: SourceKind::Current,
            trigger_edge: Edge::Rising,
            trigger_level: "1000".into(),
            trigger_post: "1.0".into(),
            trigger: None,
            trigger_at: None,
            view: View::default(),
            prefs,
            settings_open: false,
            connecting: false,
            status: "No device".into(),
        }
    }

    pub fn theme(&self) -> Theme {
        self.prefs.appearance.theme()
    }

    /// Write the preferences out after a change.
    ///
    /// A failure costs the *next* launch rather than this one — the setting has
    /// already taken effect — so it reports through the status line and nothing
    /// else. A dialog over the settings window to say a config file could not be
    /// written would be the loudest possible reaction to the smallest problem.
    fn store_prefs(&mut self) {
        if let Err(e) = self.prefs.save() {
            self.status = format!("Settings not saved: {e}");
        }
    }

    pub fn title(&self) -> String {
        if self.is_measuring() {
            "shunt — measuring".into()
        } else {
            "shunt".into()
        }
    }

    pub(crate) fn is_measuring(&self) -> bool {
        self.stream.is_some()
    }

    /// Whether the supply *setting* is currently driving a rail the DUT is on.
    ///
    /// Only in [`Mode::Source`], where the PPK2's own regulator produces the
    /// voltage. In [`Mode::Ampere`] the rail comes from an external supply and
    /// this value only feeds the calibration polynomial, so moving it changes
    /// arithmetic rather than hardware — which is what makes it safe to drag.
    ///
    /// Not to be confused with whether VOUT is switched through: that is
    /// [`dut_power`](Self::dut_power), and per the PPK2 user guide it applies in
    /// *both* modes. In Ampere mode nothing reaches the DUT and the measurement
    /// reads zero until it is on.
    pub(crate) fn supply_is_live(&self) -> bool {
        self.mode == Mode::Source && self.dut_power
    }

    /// Whether the supply setting may be written to the device at all.
    ///
    /// Only in [`Mode::Source`]. `RegulatorSet` programs the PPK2's regulator
    /// whatever mode it is in — the mode does not gate the command — so writing
    /// it in [`Mode::Ampere`] stands the instrument's own supply up against the
    /// external one feeding VIN. Two regulators driving one rail fight, and the
    /// fight is slow: it shows up as a current that starts right and wanders off
    /// over seconds, not as an obvious fault.
    ///
    /// Nordic's app does not render the control in Ampere mode at all
    /// (`src/components/SidePanel/VoltageRegulator.tsx`: `isVoltageSettable`),
    /// so there is no path by which it can send the command there. The voltage
    /// its calibration uses is the one the device reports.
    pub(crate) fn supply_is_settable(&self) -> bool {
        self.mode == Mode::Source
    }

    /// Push the current supply setting to the device, if there is one.
    ///
    /// The one place the rail is actually written. Both ways of naming a voltage
    /// end here, so neither can grow its own idea of what applying means — and
    /// that includes the refusal to write it in Ampere mode.
    fn commit_voltage(&mut self) {
        if !self.supply_is_settable() {
            return;
        }
        if let Some(device) = &mut self.device {
            if let Err(e) = device.set_source_voltage(self.vdd_mv) {
                self.status = format!("Voltage: {e}");
            }
        }
    }

    /// Take the supply the device reports as our own.
    ///
    /// In Ampere mode the device's value is the authority: it is what the
    /// decoder will put into the calibration polynomial, and a sidebar showing
    /// something else is describing a capture that is not happening.
    fn adopt_device_voltage(&mut self) {
        if let Some(mv) = self.device.as_ref().and_then(Ppk2::vdd_mv) {
            self.vdd_mv = mv;
            self.vdd_input = mv.to_string();
        }
    }

    /// A live supply is locked unless the user has explicitly said otherwise.
    /// Dragging a slider is a cheap gesture; putting 5 V on a 1.8 V board is not
    /// a cheap mistake, and the two should not be one flick apart.
    ///
    /// Ampere mode locks it outright, and no override opens it: there the
    /// control has nothing legitimate to do — see
    /// [`supply_is_settable`](Self::supply_is_settable).
    pub(crate) fn supply_locked(&self) -> bool {
        !self.supply_is_settable() || (self.supply_is_live() && !self.live_supply)
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            // Opening a PPK2 probes every candidate serial path, and the one
            // that is not the command interface answers nothing at all — the
            // metadata read there runs to its full two-second deadline. Done
            // here that is a two-second freeze of the whole interface, so the
            // blocking part goes to a worker and comes back as `Connected`.
            Message::Connect => {
                if self.connecting {
                    return Task::none();
                }
                self.connecting = true;
                self.status = "Connecting...".into();

                return Task::perform(
                    async {
                        tokio::task::spawn_blocking(|| {
                            Ppk2::open_first()
                                .map(|device| Arc::new(Mutex::new(Some(device))))
                                // `Error::Display` already distinguishes a
                                // permission problem from an absent device, so
                                // the status line inherits that distinction
                                // without this having to re-classify it.
                                .map_err(|e| e.to_string())
                        })
                        .await
                        .unwrap_or_else(|e| Err(format!("connect task failed: {e}")))
                    },
                    Message::Connected,
                );
            }

            Message::Connected(result) => {
                self.connecting = false;
                match result {
                    Ok(handle) => {
                        // Taken, not borrowed: the device leaves the handle for
                        // good, so a duplicate message cannot install it twice.
                        let Some(mut device) = handle.lock().ok().and_then(|mut slot| slot.take())
                        else {
                            return Task::none();
                        };

                        // Push the current UI settings so device and UI agree
                        // from the start rather than after the first user
                        // interaction.
                        // `set_mode` carries the DUT switch with it, so the
                        // switch is not pushed separately here — doing both
                        // would let a stale `dut_power` undo the state the mode
                        // just established.
                        //
                        // The rail is pushed only where we are the one driving
                        // it. In Ampere mode the device keeps the voltage it
                        // already had, and we take that value instead of
                        // imposing ours — see `supply_is_settable`.
                        let applied = if self.mode == Mode::Source {
                            device
                                .set_source_voltage(self.vdd_mv)
                                .and_then(|()| device.set_mode(self.mode))
                        } else {
                            device.set_mode(self.mode)
                        };

                        match applied {
                            Ok(()) => {
                                self.dut_power = self.mode.dut_power();
                                self.status = "Ready".into();
                                self.device = Some(device);
                                if !self.supply_is_settable() {
                                    self.adopt_device_voltage();
                                }
                            }
                            Err(e) => self.status = format!("Setup failed: {e}"),
                        }
                    }
                    Err(e) => self.status = e,
                }
            }

            Message::Disconnect => {
                self.stream = None;
                self.device = None;
                self.status = "No device".into();
            }

            // Drag only moves the UI. Sending on every intermediate value would
            // sweep a powered DUT through the whole range on the way to the one
            // the user meant — see `Message::VoltageCommitted`.
            Message::VoltageChanged(mv) => {
                if !self.supply_locked() {
                    self.vdd_mv = mv;
                    // The field follows the slider, so the two never show
                    // different numbers for one setting.
                    self.vdd_input = mv.to_string();
                }
            }

            // The single write, on release.
            Message::VoltageCommitted => self.commit_voltage(),

            // Typing alone changes nothing but the field. The value is not the
            // setting until it is entered — see `Message::VoltageEntered`.
            Message::VoltageTyped(text) => {
                if !self.supply_locked() {
                    self.vdd_input = text;
                }
            }

            Message::VoltageEntered => {
                if self.supply_locked() {
                    return Task::none();
                }

                // Parsed wider than the field it lands in, so 12000 reads as the
                // out-of-range voltage it is rather than as gibberish — and the
                // clamp happens before the narrowing, so an entry above 65535
                // cannot wrap into the range and be applied as something else.
                match self.vdd_input.trim().parse::<u32>() {
                    Ok(mv) => {
                        let clamped = mv.clamp(
                            u32::from(*VDD_RANGE_MV.start()),
                            u32::from(*VDD_RANGE_MV.end()),
                        ) as u16;

                        if u32::from(clamped) != mv {
                            self.status = format!(
                                "{mv} mV is outside {}–{} mV — using {clamped}",
                                VDD_RANGE_MV.start(),
                                VDD_RANGE_MV.end()
                            );
                        }
                        self.vdd_mv = clamped;
                        self.commit_voltage();
                    }
                    // Nothing usable was typed, so nothing is applied and the
                    // field goes back to the setting that is actually in force.
                    // Leaving the text standing would show a supply the device
                    // does not have.
                    Err(_) => self.status = format!("Not a voltage: {}", self.vdd_input.trim()),
                }

                // Either way the field ends up showing what is in force.
                self.vdd_input = self.vdd_mv.to_string();
            }

            Message::LiveSupplyToggled(on) => self.live_supply = on,

            Message::ModeSelected(mode) => {
                self.mode = mode;
                // Entering source mode makes the slider an output again, so the
                // override does not carry over from whatever it was before.
                self.live_supply = false;
                // The switch moves with the mode, so the UI has to follow the
                // device rather than keep showing the state from before.
                // Tracked even with no device attached: the setting is what a
                // later connection pushes.
                self.dut_power = mode.dut_power();
                if let Some(device) = &mut self.device {
                    if let Err(e) = device.set_mode(mode) {
                        self.status = format!("Mode: {e}");
                    }
                }
                // Leaving Source mode hands the rail back to whatever is
                // driving it, and the number on screen has to follow.
                if !self.supply_is_settable() {
                    self.adopt_device_voltage();
                }
            }

            Message::DutPowerToggled(on) => {
                self.dut_power = on;
                // Re-arms the lock: unlocking once to make an adjustment should
                // not leave the slider live for the next time power comes up.
                if on {
                    self.live_supply = false;
                }
                if let Some(device) = &mut self.device {
                    if let Err(e) = device.set_dut_power(on) {
                        self.status = format!("DUT power: {e}");
                    }
                }
            }

            Message::Start => {
                // Built before the device is borrowed mutably.
                let armed = self.armed_trigger();

                if let Some(device) = &mut self.device {
                    self.trace.clear();
                    // A loaded session sizes the trace to its own length, which
                    // can be longer than the retention setting. A fresh capture
                    // is bound by the setting again.
                    self.trace.set_capacity(self.prefs.capacity());
                    self.trigger_at = None;
                    self.trigger = armed;
                    // Bucket indices restart at zero, so a view holding the old
                    // ones would name buckets from the previous capture.
                    self.view.reset();

                    match device.start_measuring() {
                        Ok(stream) => {
                            self.stream = Some(stream);
                            self.status = if self.trigger.is_some() {
                                "Armed — waiting for trigger".into()
                            } else {
                                "Measuring".into()
                            };
                        }
                        Err(e) => self.status = format!("Start failed: {e}"),
                    }
                }
            }

            Message::Stop => {
                self.stream = None;
                self.trigger = None;
                if let Some(device) = &mut self.device {
                    if let Err(e) = device.stop_measuring() {
                        self.status = format!("Stop: {e}");
                    } else {
                        self.status = "Stopped".into();
                    }
                }
            }

            Message::LogicToggled(show) => {
                self.prefs.show_logic = show;
                self.store_prefs();
            }

            Message::TriggerToggled(on) => self.trigger_enabled = on,
            Message::TriggerSourceSelected(source) => self.trigger_source = source,
            Message::TriggerEdgeSelected(edge) => self.trigger_edge = edge,
            Message::TriggerLevelChanged(level) => self.trigger_level = level,
            Message::TriggerPostChanged(post) => self.trigger_post = post,

            Message::SaveSession => {
                // A trace holding only an in-progress bucket is still worth
                // saving, so this cannot just test `buckets()`.
                let name = session::suggested_name();
                let staged = std::env::temp_dir().join(&name);

                // Serialized here, on the thread that owns the trace; the
                // dialog task only moves the finished file into place.
                let count = match session::save(&staged, &self.trace) {
                    Ok(0) => {
                        let _ = std::fs::remove_file(&staged);
                        self.status = "Nothing to save".into();
                        return Task::none();
                    }
                    Ok(count) => count,
                    Err(e) => {
                        self.status = format!("Save failed: {e}");
                        return Task::none();
                    }
                };

                return Task::perform(
                    async move {
                        let handle = rfd::AsyncFileDialog::new()
                            .set_file_name(name)
                            .add_filter("shunt session", &["ppk2"])
                            .save_file()
                            .await;

                        let result = match handle {
                            Some(handle) => std::fs::copy(&staged, handle.path())
                                .map(|_| {
                                    let name = handle
                                        .path()
                                        .file_name()
                                        .map(|n| n.to_string_lossy().into_owned())
                                        .unwrap_or_default();
                                    (name, count)
                                })
                                .map_err(|e| e.to_string()),
                            None => Err("Save cancelled".to_string()),
                        };
                        let _ = std::fs::remove_file(&staged);
                        result
                    },
                    Message::SessionSaved,
                );
            }

            Message::LoadSession => {
                if self.is_measuring() {
                    self.status = "Stop the capture before loading".into();
                    return Task::none();
                }

                return Task::perform(
                    async move {
                        let handle = rfd::AsyncFileDialog::new()
                            .add_filter("shunt session", &["ppk2"])
                            .pick_file()
                            .await
                            .ok_or_else(|| "Load cancelled".to_string())?;

                        // The dialog only picks the path; parsing happens on
                        // the GUI thread, which owns the trace.
                        Ok(handle.path().to_path_buf())
                    },
                    Message::SessionLoaded,
                );
            }

            Message::SessionSaved(result) => {
                self.status = match result {
                    Ok((name, count)) => format!("Saved {name} ({count} buckets)"),
                    Err(e) => e,
                };
            }

            Message::SessionLoaded(result) => {
                self.status = match result {
                    Ok(path) => match session::load(&path) {
                        Ok(trace) => {
                            let count = trace.buckets().len();
                            self.trace = trace;
                            self.trigger_at = None;
                            self.view.reset();
                            format!("Loaded {count} buckets")
                        }
                        Err(e) => format!("Load failed: {e}"),
                    },
                    Err(e) => e,
                };
            }

            Message::Export => {
                // Snapshot now, so a still-running capture cannot change what
                // gets written while the file dialog is open.
                let rows = export::snapshot(&self.trace);
                if rows.is_empty() {
                    self.status = "Nothing to export".into();
                    return Task::none();
                }

                let name = export::suggested_name();
                self.status = format!("Exporting {} rows...", rows.len());

                return Task::perform(
                    async move {
                        let handle = rfd::AsyncFileDialog::new()
                            .set_file_name(name)
                            .add_filter("CSV", &["csv"])
                            .save_file()
                            .await
                            .ok_or_else(|| "Export cancelled".to_string())?;

                        let csv = export::to_csv(&rows);
                        std::fs::write(handle.path(), csv).map_err(|e| e.to_string())?;

                        Ok(handle
                            .path()
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default())
                    },
                    Message::Exported,
                );
            }

            Message::Exported(result) => {
                self.status = match result {
                    Ok(name) => format!("Saved {name}"),
                    Err(e) => e,
                };
            }

            Message::Clear => {
                self.trace.clear();
                self.view.reset();
            }

            Message::SettingsOpened => self.settings_open = true,
            Message::SettingsClosed => self.settings_open = false,

            Message::AppearanceSelected(appearance) => {
                self.prefs.appearance = appearance;
                self.store_prefs();
            }

            Message::RetentionSelected(retention) => {
                self.prefs.retention = retention;
                // Applied to the trace in hand rather than only to the next
                // capture: someone shortening the window mid-measurement is
                // asking for less history now, and someone lengthening it wants
                // the room before the interesting part happens, not after.
                self.trace.set_capacity(self.prefs.capacity());
                self.view.reset();
                self.store_prefs();
            }

            Message::Tick => {
                let Some(stream) = &self.stream else {
                    return Task::none();
                };
                let samples = stream.drain();
                if samples.is_empty() {
                    return Task::none();
                }
                self.trace.extend(&samples);

                if let Some(trigger) = &mut self.trigger {
                    let outcome = trigger.feed(&samples);

                    if outcome.fired {
                        // Resolution is one drain batch (~16 ms), which is
                        // sub-pixel on any window worth plotting.
                        self.trigger_at = Some(self.trace.buckets_produced());
                        self.status = "Triggered — capturing".into();
                    }
                    if outcome.complete {
                        self.trigger = None;
                        return Task::done(Message::TriggerComplete);
                    }
                }
            }

            Message::Plot(gesture) => match gesture {
                Gesture::Zoom { factor, at } => self.view.zoom(&self.trace, factor, at),
                Gesture::Pan { by } => self.view.pan(&self.trace, by),
                Gesture::Select { from, to } => self.view.select(&self.trace, from, to),
                Gesture::ClearSelection => self.view.clear_selection(),
                Gesture::Reset => self.view.reset(),
            },

            Message::TriggerComplete => {
                self.stream = None;
                if let Some(device) = &mut self.device {
                    let _ = device.stop_measuring();
                }
                self.status = "Triggered — capture complete".into();
            }
        }

        Task::none()
    }

    /// What to show as the current state.
    ///
    /// While a trigger is live this is derived from it rather than from a
    /// string set at the last event, so the line cannot go stale.
    pub(crate) fn status_line(&self) -> &str {
        match &self.trigger {
            Some(t) if t.is_armed() => "Armed — waiting for trigger",
            Some(t) if t.is_capturing() => "Triggered — capturing",
            _ => &self.status,
        }
    }

    /// The samples the reader thread had to throw away because the UI stopped
    /// draining. Zero in every normal run — see [`ppk2::Stream::samples_dropped`].
    pub(crate) fn dropped_samples(&self) -> u64 {
        self.stream.as_ref().map_or(0, Stream::samples_dropped)
    }

    /// Build and arm a trigger from the current settings, or `None` if
    /// triggering is off or the entered numbers do not parse.
    fn armed_trigger(&self) -> Option<Trigger> {
        if !self.trigger_enabled {
            return None;
        }

        let source = match self.trigger_source {
            SourceKind::Current => trigger::Source::Current {
                level_ua: self.trigger_level.trim().parse().ok()?,
            },
            SourceKind::Digital(channel) => trigger::Source::Digital { channel },
        };
        let post_s: f64 = self.trigger_post.trim().parse().ok()?;

        let mut trigger = Trigger::new(source, self.trigger_edge, post_s);
        trigger.arm();
        Some(trigger)
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let tick = if self.is_measuring() {
            iced::time::every(REFRESH).map(|_| Message::Tick)
        } else {
            Subscription::none()
        };

        // Escape closes the settings window. Only subscribed while it is open,
        // so the key stays free for the plot's own gestures the rest of the
        // time.
        let escape = if self.settings_open {
            iced::keyboard::listen().filter_map(|event| {
                matches!(
                    event,
                    iced::keyboard::Event::KeyPressed {
                        key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape),
                        ..
                    }
                )
                .then_some(Message::SettingsClosed)
            })
        } else {
            Subscription::none()
        };

        Subscription::batch([tick, escape])
    }

    pub fn view(&self) -> Element<'_, Message> {
        ui::view(self)
    }
}

impl Default for App {
    fn default() -> Self {
        Self::new()
    }
}
