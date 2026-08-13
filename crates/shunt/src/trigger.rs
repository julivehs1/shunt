//! Host-side capture trigger.
//!
//! Nordic's own application triggers on the PC rather than in the device, and
//! so does this: the PPK2 streams everything at 100 kHz anyway, and evaluating
//! the condition here avoids depending on firmware opcodes whose behaviour is
//! undocumented.
//!
//! Pre-trigger history costs nothing: the rolling window already retains
//! everything since the capture started, so arming only has to decide when to
//! *stop*. Note that this spans capture-start-to-fire, not further — the device
//! streams nothing before the capture starts, so a trigger that fires
//! immediately has no run-up.

use std::fmt;

use ppk2::{Sample, SAMPLE_RATE_HZ};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Rising,
    Falling,
}

impl Edge {
    pub const ALL: [Edge; 2] = [Edge::Rising, Edge::Falling];
}

impl fmt::Display for Edge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Edge::Rising => "Rising",
            Edge::Falling => "Falling",
        })
    }
}

/// What the condition watches.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Source {
    /// Current crossing a level, in microamps.
    Current { level_ua: f32 },
    /// One of the eight digital channels changing level.
    Digital { channel: u8 },
}

/// The selectable sources, as shown in the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    Current,
    Digital(u8),
}

impl SourceKind {
    pub fn all() -> Vec<SourceKind> {
        let mut all = vec![SourceKind::Current];
        all.extend((0..8).map(SourceKind::Digital));
        all
    }
}

impl fmt::Display for SourceKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SourceKind::Current => f.write_str("Current"),
            SourceKind::Digital(channel) => write!(f, "D{channel}"),
        }
    }
}

/// What happened while consuming a batch of samples.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Outcome {
    /// The condition was met during this batch.
    pub fired: bool,
    /// The post-trigger window elapsed; the capture should stop.
    pub complete: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Disarmed,
    /// Waiting for an edge. Holds the condition's value at the previous
    /// sample, so the first sample after arming cannot be mistaken for a
    /// transition.
    Armed {
        previous: Option<bool>,
    },
    /// Fired; counting down the post-trigger window.
    Capturing {
        samples_left: u64,
    },
}

#[derive(Debug)]
pub struct Trigger {
    source: Source,
    edge: Edge,
    post_samples: u64,
    state: State,
}

impl Trigger {
    pub fn new(source: Source, edge: Edge, post_s: f64) -> Self {
        Self {
            source,
            edge,
            post_samples: (post_s.max(0.0) * SAMPLE_RATE_HZ as f64) as u64,
            state: State::Disarmed,
        }
    }

    pub fn arm(&mut self) {
        self.state = State::Armed { previous: None };
    }

    pub fn is_armed(&self) -> bool {
        matches!(self.state, State::Armed { .. })
    }

    pub fn is_capturing(&self) -> bool {
        matches!(self.state, State::Capturing { .. })
    }

    /// Evaluate the condition for one sample.
    fn holds(&self, sample: &Sample) -> bool {
        match self.source {
            Source::Current { level_ua } => sample.current_ua as f32 >= level_ua,
            Source::Digital { channel } => sample.digital & (1 << channel) != 0,
        }
    }

    fn is_wanted_transition(&self, previous: bool, current: bool) -> bool {
        match self.edge {
            Edge::Rising => !previous && current,
            Edge::Falling => previous && !current,
        }
    }

    /// Count `available` samples against the post-trigger window, moving to
    /// `Disarmed` once it is exhausted.
    fn consume_post(&mut self, available: u64, outcome: &mut Outcome) {
        let left = match self.state {
            State::Capturing { samples_left } => samples_left,
            // Just fired: the whole window is still outstanding.
            _ => self.post_samples,
        };

        let left = left.saturating_sub(available.min(left));
        if left == 0 {
            outcome.complete = true;
            self.state = State::Disarmed;
        } else {
            self.state = State::Capturing { samples_left: left };
        }
    }

    /// Consume a batch of samples, in order.
    pub fn feed(&mut self, samples: &[Sample]) -> Outcome {
        let mut outcome = Outcome::default();

        for (index, sample) in samples.iter().enumerate() {
            // Read the state by value; evaluating the condition needs `&self`,
            // which a live `&mut` borrow of the state would rule out.
            match self.state {
                State::Disarmed => return outcome,

                State::Armed { previous } => {
                    let current = self.holds(sample);
                    let fired = previous
                        .map(|p| self.is_wanted_transition(p, current))
                        .unwrap_or(false);

                    if fired {
                        outcome.fired = true;
                        // Everything after the crossing counts toward the
                        // post-trigger window, including the rest of this batch.
                        let remaining_in_batch = (samples.len() - index - 1) as u64;
                        self.consume_post(remaining_in_batch, &mut outcome);
                        return outcome;
                    }

                    self.state = State::Armed {
                        previous: Some(current),
                    };
                }

                State::Capturing { .. } => {
                    let remaining_in_batch = (samples.len() - index) as u64;
                    self.consume_post(remaining_in_batch, &mut outcome);
                    return outcome;
                }
            }
        }

        outcome
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn current(ua: f64) -> Sample {
        Sample {
            current_ua: ua,
            digital: 0,
            ..Sample::default()
        }
    }

    fn digital(bits: u8) -> Sample {
        Sample {
            current_ua: 0.0,
            digital: bits,
            ..Sample::default()
        }
    }

    fn trigger_on_current(edge: Edge, post_s: f64) -> Trigger {
        let mut t = Trigger::new(Source::Current { level_ua: 100.0 }, edge, post_s);
        t.arm();
        t
    }

    #[test]
    fn rising_edge_fires_on_the_crossing() {
        let mut t = trigger_on_current(Edge::Rising, 1.0);
        let outcome = t.feed(&[current(10.0), current(20.0), current(500.0)]);
        assert!(outcome.fired);
        assert!(t.is_capturing());
    }

    #[test]
    fn a_level_already_high_when_armed_does_not_fire() {
        // Arming while the signal sits above the level must wait for a real
        // transition, otherwise every capture triggers instantly.
        let mut t = trigger_on_current(Edge::Rising, 1.0);
        let outcome = t.feed(&[current(500.0), current(600.0), current(700.0)]);
        assert!(!outcome.fired);
        assert!(t.is_armed());
    }

    #[test]
    fn falling_edge_ignores_a_rise() {
        let mut t = trigger_on_current(Edge::Falling, 1.0);
        assert!(!t.feed(&[current(10.0), current(500.0)]).fired);

        // ...but fires when it comes back down.
        assert!(t.feed(&[current(5.0)]).fired);
    }

    #[test]
    fn a_trigger_that_was_never_armed_does_not_fire() {
        let mut t = Trigger::new(Source::Current { level_ua: 100.0 }, Edge::Rising, 1.0);
        assert!(!t.is_armed());
        assert!(!t.feed(&[current(10.0), current(900.0)]).fired);
    }

    #[test]
    fn digital_channel_fires_independently_of_current() {
        let mut t = Trigger::new(Source::Digital { channel: 3 }, Edge::Rising, 1.0);
        t.arm();
        assert!(!t.feed(&[digital(0b0000_0000)]).fired);
        assert!(!t.feed(&[digital(0b0000_0100)]).fired, "wrong channel");
        assert!(t.feed(&[digital(0b0000_1000)]).fired);
    }

    #[test]
    fn post_window_completes_after_the_right_number_of_samples() {
        // 1 ms post window = 100 samples.
        let mut t = trigger_on_current(Edge::Rising, 0.001);
        assert_eq!(t.post_samples, 100);

        let outcome = t.feed(&[current(10.0), current(500.0)]);
        assert!(outcome.fired && !outcome.complete);

        // 99 more leaves one outstanding.
        let batch: Vec<_> = (0..99).map(|_| current(500.0)).collect();
        assert!(!t.feed(&batch).complete);

        assert!(t.feed(&[current(500.0)]).complete);
        assert!(!t.is_capturing());
    }

    #[test]
    fn a_short_post_window_can_complete_in_the_firing_batch() {
        let mut t = trigger_on_current(Edge::Rising, 0.00002); // 2 samples
        let outcome = t.feed(&[
            current(10.0),
            current(500.0),
            current(500.0),
            current(500.0),
        ]);
        assert!(outcome.fired);
        assert!(outcome.complete, "post window fits inside the same batch");
    }
}
