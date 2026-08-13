//! Independent look at the raw sample stream.
//!
//! Deliberately does *not* go through `Decoder`: the point is to check the bit
//! layout and the stream alignment that `Decoder` assumes, and a check written
//! against the same assumption proves nothing.
//!
//! Non-invasive by default — it only asks for metadata and starts the average
//! stream. Mode, supply voltage and DUT power are left exactly as the device
//! already has them, so this can be pointed at a running setup.
//!
//! Run with: `cargo run -p ppk2 --example rawdump`

// Diagnostic tool, not part of the shipped binary: an `unwrap` here fails the
// investigation it is run for, which is the intended outcome. The workspace ban
// exists to keep panics out of a running capture, and nothing here runs one.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::{Read, Write};
use std::time::{Duration, Instant};

use ppk2::protocol::Command;
use ppk2::Ppk2;
use serialport::SerialPort;

const ADC_MULT: f64 = 1.8 / 163840.0;

/// Range field of a sample word, clamped the way the decoder clamps it.
fn range_of_word(word: &u32) -> usize {
    (((word >> 14) & 0x7) as usize).min(4)
}

fn read_metadata(port: &mut Box<dyn SerialPort>) -> Option<String> {
    // A device left streaming by an earlier run is still pushing 400 kB/s of
    // sample words, and this read would splice them into the blob and then
    // "find" END somewhere inside binary data. Stop the stream and discard
    // whatever is still in flight before asking anything.
    let _ = port.write_all(&[Command::AverageStop.byte()]);
    let _ = port.flush();
    std::thread::sleep(Duration::from_millis(120));
    let _ = port.clear(serialport::ClearBuffer::All);

    port.write_all(&[Command::GetMetaData.byte()]).ok()?;
    port.flush().ok()?;

    let deadline = Instant::now() + Duration::from_secs(2);
    let mut blob = String::new();
    let mut buf = [0u8; 512];

    while Instant::now() < deadline {
        match port.read(&mut buf) {
            Ok(0) => continue,
            Ok(n) => {
                blob.push_str(&String::from_utf8_lossy(&buf[..n]));
                if blob.contains("END") {
                    return Some(blob);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::TimedOut => continue,
            Err(_) => return None,
        }
    }
    None
}

/// Pull an indexed coefficient family (`R0..R4`, `GS0..GS4`, ...) out of the
/// metadata blob, keeping `fallback` for entries the device does not supply.
///
/// Parsed here rather than through `Calibration` for the same reason the rest
/// of this file avoids `Decoder`: a cross-check that shares the other side's
/// parser cannot catch a fault in it.
fn coeffs(blob: &str, name: &str, fallback: [f64; 5]) -> [f64; 5] {
    let mut out = fallback;
    for line in blob.lines() {
        let Some((key, value)) = line.trim().split_once(": ") else {
            continue;
        };
        let Some(index) = key
            .strip_prefix(name)
            .and_then(|d| d.parse::<usize>().ok())
            .filter(|i| *i < 5)
        else {
            continue;
        };
        let Ok(parsed) = value.trim().parse::<f64>() else {
            continue;
        };
        // A zeroed shunt would divide by zero; the references keep the nominal
        // value in that case.
        if name == "R" && parsed == 0.0 {
            continue;
        }
        out[index] = parsed;
    }
    out
}

/// Every coefficient the calibration polynomial needs.
struct Cal {
    r: [f64; 5],
    gs: [f64; 5],
    gi: [f64; 5],
    o: [f64; 5],
    s: [f64; 5],
    i: [f64; 5],
    ug: [f64; 5],
    vdd_mv: f64,
}

impl Cal {
    fn read(blob: &str) -> Self {
        let vdd_mv = blob
            .lines()
            .find_map(|l| l.trim().strip_prefix("VDD: ")?.trim().parse::<f64>().ok())
            .unwrap_or(3300.0);
        Self {
            r: coeffs(blob, "R", [1031.64, 101.65, 10.15, 0.94, 0.043]),
            gs: coeffs(blob, "GS", [1.0; 5]),
            gi: coeffs(blob, "GI", [1.0; 5]),
            o: coeffs(blob, "O", [0.0; 5]),
            s: coeffs(blob, "S", [0.0; 5]),
            i: coeffs(blob, "I", [0.0; 5]),
            ug: coeffs(blob, "UG", [1.0; 5]),
            vdd_mv,
        }
    }

    /// The full calibration polynomial, in amps — what the GUI actually shows,
    /// as opposed to the bare `adc * ADC_MULT / R` used elsewhere in this file.
    fn current(&self, adc: f64, idx: usize) -> f64 {
        let wg = (adc - self.o[idx]) * (ADC_MULT / self.r[idx]);
        self.ug[idx]
            * (wg * (self.gs[idx] * wg + self.gi[idx])
                + (self.s[idx] * (self.vdd_mv / 1000.0) + self.i[idx]))
    }
}

/// Parse the `R0..R4` shunt values out of the metadata blob.
fn shunts(blob: &str) -> [f64; 5] {
    let mut r = [1031.64, 101.65, 10.15, 0.94, 0.043];
    for line in blob.lines() {
        let Some((key, value)) = line.trim().split_once(": ") else {
            continue;
        };
        let Some(index) = key.strip_prefix('R').and_then(|d| d.parse::<usize>().ok()) else {
            continue;
        };
        let Ok(parsed) = value.trim().parse::<f64>() else {
            continue;
        };
        if index < 5 && parsed != 0.0 {
            r[index] = parsed;
        }
    }
    r
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let candidates = Ppk2::candidates()?;
    println!("candidates: {candidates:?}");

    let (mut port, blob) = candidates
        .iter()
        .find_map(|path| {
            let mut port = serialport::new(path, 9600)
                .timeout(Duration::from_millis(200))
                .open()
                .ok()?;
            let blob = read_metadata(&mut port)?;
            println!("command interface: {path}");
            Some((port, blob))
        })
        .ok_or("no PPK2 answered GetMetaData")?;

    println!("\n--- metadata ---\n{}", blob.trim());

    let r = shunts(&blob);
    println!("\nshunts R0..R4 = {r:?}");

    // Mode, supply and DUT power are left alone unless asked for. Reproducing a
    // suspect measurement means matching its conditions, and silently forcing
    // Ampere mode would cut the supply to a DUT the PPK2 is sourcing — turning
    // "the reading is wrong" into "the reading is zero" and proving nothing.
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flag = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };

    if let Some(mode) = flag("--mode") {
        let selector = match mode.as_str() {
            "ampere" => 1,
            "source" => 2,
            other => return Err(format!("--mode must be ampere or source, got {other}").into()),
        };
        println!("\nsetting mode to {mode}");
        port.write_all(&[Command::SetPowerMode.byte(), selector])?;
    }
    if let Some(mv) = flag("--vdd") {
        let mv: u16 = mv.parse()?;
        let (b1, b2) = ppk2::protocol::encode_source_voltage(mv);
        println!("setting supply to {mv} mV");
        port.write_all(&[Command::RegulatorSet.byte(), b1, b2])?;
    }
    if let Some(power) = flag("--dut-power") {
        let on = matches!(power.as_str(), "on" | "1" | "true");
        println!("setting DUT power {}", if on { "on" } else { "off" });
        port.write_all(&[Command::DeviceRunningSet.byte(), u8::from(on)])?;
    }
    port.flush()?;

    // A DUT that was just switched on is still starting up, and a capture taken
    // immediately measures the inrush rather than the steady state it is being
    // compared against.
    let settle = flag("--settle")
        .map(|ms| ms.parse::<u64>())
        .transpose()?
        .unwrap_or(0);
    if settle > 0 {
        println!("settling for {settle} ms");
        std::thread::sleep(Duration::from_millis(settle));
    }

    let duration = flag("--duration")
        .map(|ms| ms.parse::<u64>())
        .transpose()?
        .unwrap_or(300);

    // Supply sweep: use the range-switching boundary itself as the reference
    // instrument.
    //
    // With no meter available, nothing external says how much the load draws.
    // But the hardware changes range at a fixed current, so walking the rail
    // down until a range stops appearing locates that current on the rail's
    // scale — and the two candidate mappings put the boundary an order of
    // magnitude apart, so the rail voltage at which the higher range vanishes
    // tells them apart.
    //
    // Only ever steps downward. Raising a rail under a load that may not
    // tolerate it is not something a diagnostic should do on its own.
    if flag("--sweep").is_some() {
        let from: u16 = flag("--from")
            .map(|v| v.parse())
            .transpose()?
            .unwrap_or(5000);
        let to: u16 = flag("--to").map(|v| v.parse()).transpose()?.unwrap_or(1800);
        let step: u16 = flag("--step")
            .map(|v| v.parse())
            .transpose()?
            .unwrap_or(200);
        let dwell = flag("--dwell")
            .map(|v| v.parse::<u64>())
            .transpose()?
            .unwrap_or(400);

        if to > from {
            return Err("--to must not be above --from; this sweep only steps down".into());
        }

        let cal = Cal::read(&blob);
        println!("\nsweeping {from} mV down to {to} mV in {step} mV steps, {dwell} ms each");
        println!("\n   vdd   samples   range distribution        direct     shifted");
        println!("  ----   -------   ------------------      --------    --------");

        let mut mv = from;
        loop {
            let (b1, b2) = ppk2::protocol::encode_source_voltage(mv);
            port.write_all(&[Command::RegulatorSet.byte(), b1, b2])?;
            port.flush()?;
            std::thread::sleep(Duration::from_millis(dwell));

            port.clear(serialport::ClearBuffer::All)?;
            port.write_all(&[Command::AverageStart.byte()])?;
            port.flush()?;

            let mut raw: Vec<u8> = Vec::new();
            let mut buf = [0u8; 16 * 1024];
            let start = Instant::now();
            while start.elapsed() < Duration::from_millis(dwell) {
                match port.read(&mut buf) {
                    Ok(n) => raw.extend_from_slice(&buf[..n]),
                    Err(e) if e.kind() == std::io::ErrorKind::TimedOut => continue,
                    Err(e) => return Err(e.into()),
                }
            }
            port.write_all(&[Command::AverageStop.byte()])?;
            port.flush()?;

            let words: Vec<u32> = raw
                .chunks_exact(4)
                .map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]]))
                .collect();

            if words.is_empty() {
                println!("  {mv:4}         0   (no samples)");
            } else {
                let mut hist = [0usize; 5];
                for w in &words {
                    hist[range_of_word(w)] += 1;
                }
                let shares: Vec<String> = (0..5)
                    .filter(|r| hist[*r] > 0)
                    .map(|r| format!("{r}:{:.0}%", hist[r] as f64 / words.len() as f64 * 100.0))
                    .collect();
                // The calibrated mean is only meaningful under one of the two
                // hypotheses, so print both and let the boundary decide.
                let mean = |shift: usize| {
                    words
                        .iter()
                        .map(|w| {
                            cal.current(
                                ((w & 0x3FFF) * 4) as f64,
                                (range_of_word(w) + shift).min(4),
                            )
                        })
                        .sum::<f64>()
                        / words.len() as f64
                        * 1000.0
                };
                println!(
                    "  {mv:4}   {:7}   {:<18}   {:8.3}    {:8.3}",
                    words.len(),
                    shares.join(" "),
                    mean(0),
                    mean(1),
                );
            }

            if mv <= to || mv < step || mv - step < to {
                break;
            }
            mv -= step;
        }

        println!("\nThe rail voltage at which the higher range stops appearing is the");
        println!("answer: near 4.5 V favours range N -> index N, near 3.1 V the shift.");
        return Ok(());
    }

    // Everything the device buffered before now is not part of the sample
    // stream. Leaving it in is exactly how a stream ends up misaligned.
    port.clear(serialport::ClearBuffer::All)?;

    port.write_all(&[Command::AverageStart.byte()])?;
    port.flush()?;

    let mut raw: Vec<u8> = Vec::new();
    let mut buf = [0u8; 16 * 1024];
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(duration) {
        match port.read(&mut buf) {
            Ok(n) => raw.extend_from_slice(&buf[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::TimedOut => continue,
            Err(e) => return Err(e.into()),
        }
    }
    port.write_all(&[Command::AverageStop.byte()])?;
    port.flush()?;

    println!("\ncaptured {} bytes ({} words)", raw.len(), raw.len() / 4);

    // The summaries below collapse the capture to medians and means, which is
    // exactly what hides a fault that moves over time. Writing the words out
    // lets the same capture be looked at as a time series instead of guessing
    // from aggregates.
    if let Some(path) = flag("--raw-out") {
        std::fs::write(&path, &raw)?;
        println!("raw words written to {path}");
    }

    if raw.len() < 400 {
        println!("not enough data — is the GUI still holding the port?");
        return Ok(());
    }

    let words: Vec<u32> = raw
        .chunks_exact(4)
        .map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]]))
        .collect();

    println!("\nfirst 16 words:");
    for word in words.iter().take(16) {
        println!(
            "  {word:#010x}  adc={:5}  range={}  bits17_23={:#04x}  logic={:#04x}",
            word & 0x3FFF,
            (word >> 14) & 0x7,
            (word >> 17) & 0x7F,
            (word >> 24) & 0xFF,
        );
    }

    // The layout is ADC(0..14) | RANGE(14..17) | unused(17) | COUNTER(18..24)
    // | LOGIC(24..32), so bit 17 — and only bit 17 — is always zero. A nonzero
    // count here means either the layout is different or the stream is not
    // 4-byte aligned, and both would scale every reading by whatever the range
    // bits then decode to.
    //
    // Checking bits 17..23 as a block, as this did before `Decoder` learned to
    // read the sequence counter, reports ~98 % dirty on a perfectly healthy
    // capture: it is seeing the counter advance.
    let dirty = words.iter().filter(|w| (*w >> 17) & 1 != 0).count();
    println!(
        "\nwords with bit 17 set (should be 0): {dirty} / {} ({:.2} %)",
        words.len(),
        dirty as f64 / words.len() as f64 * 100.0
    );

    // Bits 18..23 are a 6-bit per-sample counter. Aligned, it advances by
    // exactly one per word; at any other byte offset it is noise. That makes it
    // a direct test of which offset the sample stream really starts at.
    println!("\ncounter continuity by byte offset (correct alignment ~100 %):");
    for offset in 0..4usize {
        let shifted: Vec<u32> = raw[offset..]
            .chunks_exact(4)
            .map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]]))
            .collect();
        let steps = shifted
            .windows(2)
            .filter(|pair| {
                let (a, b) = ((pair[0] >> 18) & 0x3F, (pair[1] >> 18) & 0x3F);
                (b + 64 - a) % 64 == 1
            })
            .count();
        println!(
            "  offset {offset}: {:6.2} %",
            steps as f64 / (shifted.len() - 1) as f64 * 100.0
        );
    }

    let mut histogram = [0usize; 8];
    for word in &words {
        histogram[((word >> 14) & 0x7) as usize] += 1;
    }
    println!("\nrange distribution (bits 14..17):");
    for (range, count) in histogram.iter().enumerate() {
        if *count > 0 {
            println!(
                "  range {range}: {count:7} ({:5.1} %)",
                *count as f64 / words.len() as f64 * 100.0
            );
        }
    }

    // Where the ADC actually sits, per range.
    //
    // Auto-ranging hardware keeps the converter in a sensible window: it steps
    // to a coarser shunt as the reading approaches the top of the scale, and
    // back down when it falls near the bottom. So the largest value the ADC is
    // ever seen to reach is a direct measurement of where the top of the scale
    // is — and if that is a few percent of the 65532 assumed here, then the
    // scale factor is wrong, not the range mapping, and every reading is low by
    // whatever the ratio turns out to be.
    println!("\nADC distribution per range (full scale is assumed to be 65532):");
    for range in 0..5usize {
        let mut adcs: Vec<f64> = words
            .iter()
            .filter(|w| range_of_word(w) == range)
            .map(|w| ((w & 0x3FFF) * 4) as f64)
            .collect();
        if adcs.is_empty() {
            continue;
        }
        adcs.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let at = |q: f64| adcs[((adcs.len() - 1) as f64 * q) as usize];
        let max = *adcs.last().unwrap();
        println!(
            "  range {range}: n={:7}  min={:7.0}  median={:7.0}  p99={:7.0}  max={:7.0}  ({:5.2} % of assumed full scale)",
            adcs.len(),
            adcs[0],
            at(0.5),
            at(0.99),
            max,
            max / 65532.0 * 100.0
        );
    }

    // The switching thresholds themselves. The sample right before the hardware
    // steps up to a coarser range is, by definition, at the top of the range it
    // is leaving; the sample right after a step down is near the top of the
    // range it is entering. Both estimate the same quantity from opposite
    // directions, and agreement between them is what makes the number
    // trustworthy.
    let mut up_at: Vec<f64> = Vec::new();
    let mut down_to: Vec<f64> = Vec::new();
    for pair in words.windows(2) {
        let (a, b) = (range_of_word(&pair[0]), range_of_word(&pair[1]));
        let adc_a = ((pair[0] & 0x3FFF) * 4) as f64;
        let adc_b = ((pair[1] & 0x3FFF) * 4) as f64;
        if b == a + 1 {
            up_at.push(adc_a);
        } else if a == b + 1 {
            down_to.push(adc_b);
        }
    }
    let median = |v: &mut Vec<f64>| {
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        v.get(v.len() / 2).copied().unwrap_or(f64::NAN)
    };
    if !up_at.is_empty() || !down_to.is_empty() {
        println!("\nswitching thresholds in raw ADC counts:");
        println!(
            "  stepping UP   (last sample of the finer range):   median {:7.0}  n={}",
            median(&mut up_at),
            up_at.len()
        );
        println!(
            "  stepping DOWN (first sample back in the finer range): median {:7.0}  n={}",
            median(&mut down_to),
            down_to.len()
        );
        println!("  If these sit near 65532 the scale is right; a few thousand means");
        println!("  the usable span — and therefore ADC_MULT — is not what is assumed.");
    }

    // Uncalibrated current per range hypothesis: what the mean would read if
    // every sample were treated as belonging to that range. The one matching
    // the bench supply names the range the hardware is really in.
    println!("\nmean current if ALL samples were range N (uncalibrated):");
    let adc_sum: f64 = words.iter().map(|w| ((w & 0x3FFF) * 4) as f64).sum();
    let adc_mean = adc_sum / words.len() as f64;
    for (range, shunt) in r.iter().enumerate() {
        println!(
            "  range {range} (R={shunt:>9.4} ohm): {:10.3} mA",
            adc_mean * ADC_MULT / shunt * 1000.0
        );
    }

    // What the decoder actually produces, using each sample's own range bits.
    let sum: f64 = words
        .iter()
        .map(|w| {
            let range = (((w >> 14) & 0x7) as usize).min(4);
            ((w & 0x3FFF) * 4) as f64 * ADC_MULT / r[range]
        })
        .sum();
    println!(
        "\nmean using each sample's own range bits: {:.3} mA",
        sum / words.len() as f64 * 1000.0
    );

    // The same capture decoded under the competing hypothesis. Printing both
    // turns the disputed mapping into a prediction a reference instrument can
    // simply check: the two differ by more than a decade, so any meter settles
    // it without needing to be accurate.
    let shifted: f64 = words
        .iter()
        .map(|w| {
            let range = (range_of_word(w) + 1).min(4);
            ((w & 0x3FFF) * 4) as f64 * ADC_MULT / r[range]
        })
        .sum();
    println!(
        "mean under the shifted mapping (range N -> R[N+1]): {:.3} mA",
        shifted / words.len() as f64 * 1000.0
    );

    // The same two hypotheses through the full calibration polynomial. Only
    // these are comparable against the GUI or a reference instrument — the bare
    // ADC_MULT/R figures above omit the offset, the gain and the supply term,
    // and land roughly 10 % high.
    let cal = Cal::read(&blob);
    println!(
        "\ncalibrated (comparable to the GUI and to a meter), vdd={} mV:",
        cal.vdd_mv
    );
    for (label, shift) in [
        ("range N -> index N  ", 0usize),
        ("range N -> index N+1", 1),
    ] {
        let mean: f64 = words
            .iter()
            .map(|w| cal.current(((w & 0x3FFF) * 4) as f64, (range_of_word(w) + shift).min(4)))
            .sum::<f64>()
            / words.len() as f64;
        println!("  {label}: {:9.3} mA", mean * 1000.0);
    }
    println!("mean raw ADC value: {adc_mean:.1} (full scale 65532)");

    // Range-transition continuity.
    //
    // The hardware changes range; the current does not. So at each switch the
    // reading either side must agree — and that is a test of the range-to-shunt
    // mapping that needs no reference meter, no known load and no trust in the
    // bit layout. Get the mapping wrong and every transition jumps by the ratio
    // of the two shunts involved, in the same direction, every time.
    //
    // Samples adjacent to a switch are the ones the spike filter exists to
    // suppress, so a guard band is skipped either side.
    const GUARD: usize = 4;
    const WINDOW: usize = 16;
    const MIN_RUN: usize = GUARD + 4;

    let range_of = |w: &u32| (((w >> 14) & 0x7) as usize).min(4);
    let mean_adc = |slice: &[u32]| {
        slice.iter().map(|w| ((w & 0x3FFF) * 4) as f64).sum::<f64>() / slice.len() as f64
    };

    // Segment into runs of constant range rather than looking at a fixed window
    // around each switch. The hardware can dither between two ranges for a
    // while before committing, and a fixed window straddling that dither is
    // never uniform — which rejected every candidate and reported no
    // transitions at all on a capture that plainly had them.
    let mut runs: Vec<(usize, usize, usize)> = Vec::new();
    for (index, word) in words.iter().enumerate() {
        let range = range_of(word);
        match runs.last_mut() {
            Some((r, _, end)) if *r == range => *end = index + 1,
            _ => runs.push((range, index, index + 1)),
        }
    }
    let usable = runs.iter().filter(|(_, s, e)| e - s >= MIN_RUN).count();
    println!(
        "\nruns of constant range: {} ({usable} long enough to use)",
        runs.len()
    );

    let mut transitions = Vec::new();
    for pair in runs.windows(2) {
        let ((ra, _, a_end), (rb, b_start, _)) = (pair[0], pair[1]);
        let (a_len, b_len) = (a_end - pair[0].1, pair[1].2 - b_start);
        if a_len < MIN_RUN || b_len < MIN_RUN {
            continue;
        }
        let a_take = WINDOW.min(a_len - GUARD);
        let b_take = WINDOW.min(b_len - GUARD);
        transitions.push((
            (ra, mean_adc(&words[a_end - GUARD - a_take..a_end - GUARD])),
            (
                rb,
                mean_adc(&words[b_start + GUARD..b_start + GUARD + b_take]),
            ),
        ));
    }

    println!("\nrange transitions found: {}", transitions.len());
    if transitions.is_empty() {
        println!("  none — capture during a current sweep (e.g. --settle 0 right");
        println!("  after --dut-power on) so the hardware is forced to switch.");
    } else {
        // Two candidate mappings: the range index as the shunt index, and the
        // index shifted by one. Only the correct one makes the current continuous.
        for (label, shift) in [("range N -> R[N]", 0usize), ("range N -> R[N+1]", 1)] {
            let current = |(range, adc): (usize, f64)| adc * ADC_MULT / r[(range + shift).min(4)];

            let mut worst: f64 = 1.0;
            let mut total = 0.0;
            for (before, after) in &transitions {
                let (a, b) = (current(*before), current(*after));
                let ratio = if a > b { a / b } else { b / a };
                worst = worst.max(ratio);
                total += ratio;
            }
            println!(
                "\n  {label}:  mean jump {:.2}x, worst {:.2}x",
                total / transitions.len() as f64,
                worst
            );
            for (before, after) in transitions.iter().take(8) {
                println!(
                    "    range {} -> {}:  {:9.3} mA -> {:9.3} mA",
                    before.0,
                    after.0,
                    current(*before) * 1000.0,
                    current(*after) * 1000.0
                );
            }
        }
        println!("\n  The mapping with jumps near 1.00x is the correct one.");
    }

    // A single mean cannot tell a settled reading apart from one still on its
    // way down. Split the capture so a trend is visible: ten slices that agree
    // are a steady state, ten that fall are a startup still in progress and the
    // capture needs to start later or run longer.
    println!("\nmean per slice (is it settled?):");
    let slice = words.len() / 10;
    for (index, chunk) in words.chunks(slice.max(1)).take(10).enumerate() {
        let slice_sum: f64 = chunk
            .iter()
            .map(|w| {
                let range = (((w >> 14) & 0x7) as usize).min(4);
                ((w & 0x3FFF) * 4) as f64 * ADC_MULT / r[range]
            })
            .sum();
        let ranges: Vec<usize> = {
            let mut seen = [false; 5];
            for w in chunk {
                seen[(((w >> 14) & 0x7) as usize).min(4)] = true;
            }
            (0..5).filter(|i| seen[*i]).collect()
        };
        println!(
            "  {:>5} ms: {:9.3} mA   range(s) {ranges:?}",
            index as u64 * duration / 10,
            slice_sum / chunk.len() as f64 * 1000.0
        );
    }

    Ok(())
}
