# shunt

A power profiler for Nordic Semiconductor's **Power Profiler Kit II**, on Linux.

Nordic's own Power Profiler runs on Linux via the nRF Connect for Desktop
AppImage. This is a native alternative: a Rust driver for the PPK2 plus an
[iced](https://iced.rs) UI.

```
crates/ppk2     driver — protocol, calibration, sample decoding, streaming
crates/shunt    the application
```

The `shunt` crate is a library with two thin binaries over it — `shunt` itself
and `roundtrip` — rather than one binary with a second copy of its modules. The
round-trip check has to exercise the code the UI actually runs, and `#[path]`
inclusion gave it a separate compilation of the same source: same text, distinct
types, and a proof about one of them says nothing about the other.

The driver keeps the device's name because that is what it is: `ppk2` speaks the
Power Profiler Kit II's protocol and nothing else. The application does not, so
it does not borrow a name it has no claim to.

## Status

Working: device discovery and connection, ampere/source meter modes, supply
voltage, DUT power, lossless continuous capture, live plot, running statistics.

Not implemented: firmware update.

Triggering is host-side, as it is in Nordic's own application: the PPK2 streams
continuously and the condition is evaluated here, which avoids depending on
undocumented firmware opcodes. Rising/falling edge on either the current level
or any digital channel, with a configurable post-trigger window. Pre-trigger
history is whatever accumulated between Start and the trigger firing.

**Sessions** (`.ppk2`) round-trip the capture losslessly — verified against
hardware: bit-identical statistics, identical sample counts, and re-serializing
a reloaded session reproduces the file byte for byte. Run
`cargo run --release -p shunt --bin roundtrip` with a device attached to
reproduce that check.

**CSV export** writes the same 1 ms aggregates in a readable form, and says so
in its own header — neither format stores raw 100 kHz samples, because the
application does not retain the raw stream.

## Ampere meter mode: wiring

In source meter mode the PPK2 supplies the DUT and there is one way to connect
it. In ampere meter mode an external supply does, and there are two ways to get
it wrong — both of which produce a *reading* rather than an error:

```
supply +  →  VIN
VOUT      →  load  →  GND
supply −  →  GND
```

**All three wires are required**, GND included. Without it the return path runs
through the USB ground and the trace swings slowly between two levels over
seconds, looking like a load that switches or a supply that hiccups.

**The load goes behind VOUT, never ahead of VIN.** Put it in the VIN leg and the
measurement front-end sits at the wrong potential; the reading comes out roughly
a decade low and the range the device reports stops matching the shunt it is
actually using. Nordic diagnoses that exact symptom as wiring in
[DevZone 69981](https://devzone.nordicsemi.com/f/nordic-q-a/69981/ppk2-ampere-meter-measure-error-not-correct)
and [issue #137](https://github.com/NordicSemiconductor/pc-nrfconnect-ppk/issues/137).

Source meter mode is immune to both faults, so "source works, ampere does not"
is a wiring symptom rather than an instrument one. To confirm the instrument
independently, measure a known resistor in source meter mode, where the PPK2
sets the rail itself and Ohm's law gives the expected answer:

```sh
cargo run -p ppk2 --example rawdump -- --mode source --vdd 3300 --dut-power on
```

3300 mV across 330 Ω is 10.0 mA. Anything near that is a working instrument.

Nordic quotes **±10 % typical accuracy**, worst in range 3 (~500 µA–5 mA) and
around range transitions. A discrepancy of that order is the instrument; a
factor of ten is never calibration.

## Running

```sh
cargo run --release -p shunt
```

That is enough if your user is already in the `dialout` group, which on most
distributions owns `/dev/ttyACM*`. Otherwise install the udev rule below.

The PPK2 exposes **two** CDC ACM interfaces and only one answers commands, so
`Ppk2::open_first()` probes each candidate by asking for metadata and keeps the
one that replies. The silent interface only gives up after a two-second
deadline, so the probe runs on a worker thread rather than on the UI's.

A candidate that exists but cannot be opened is reported as such rather than
folded into "no PPK2 found". The two are indistinguishable from outside the
process, and one of them is fixed by the udev rule below while the other sends
you to check the cable.

## Installing

```sh
make
sudo make install
```

That places four files: the binary in `/usr/local/bin`, a desktop entry and its
icon under `/usr/local/share`, and the udev rule in `/etc/udev/rules.d`, then
reloads udev so an already-plugged PPK2 works without replugging it. `PREFIX`,
`DESTDIR`, `UDEVDIR`, `APPDIR` and `ICONDIR` override the destinations in the
usual way, and `sudo make uninstall` removes all four again.

The pieces are separately available as `install-bin`, `install-desktop` and
`install-udev` — the last one being the only part that genuinely needs root:

```sh
sudo make install-udev
```

`cargo install --path crates/shunt` also works, but installs **only** the
binary. The udev rule is not part of a cargo install and has to be placed
separately, or the app will find no device unless you are in `dialout`.

It grants access two ways, because they cover different situations.
`TAG+="uaccess"` gives the user at the active local seat an ACL on the device —
no group membership, no re-login, works out of the box. The `GROUP`/`MODE` pair
covers what uaccess deliberately does not: an SSH session, a system service, a
user who is not at the seat.

The `60-` prefix on the rule is load-bearing. systemd's `73-seat-late.rules` is
what turns `TAG=="uaccess"` into an ACL, so the rule has to be read before it —
a `99-` prefix parses without complaint and then silently grants nothing.

## Accuracy

Measurement accuracy lives in per-range calibration constants stored in the
device, not in this code — so a faithful port measures exactly as well as the
official application. That equivalence was verified rather than assumed:

- 2000 sample words were decoded by both this crate and `ppk2-api-python`, using
  the calibration read from a real device. Maximum divergence was **1.2e-9 µA**
  (2e-14 relative, accumulated rounding in the spike filter's IIR), against a
  device resolution of 200 nA. Digital channels matched bit for bit.
- `cargo run -p ppk2 --example xcheck` regenerates the Rust side of that
  comparison.

## Throughput

The PPK2 streams 100 kHz × 4 bytes = **400 kB/s**, continuously. A reader thread
drains the port and decodes as it goes, so the UI's frame rate cannot cost
samples. Measured: **99.9 %** of the nominal rate over 5 s, the shortfall being
start-up latency. The `Captured` figure in the UI reports this live rather than
assuming it.

The channel between that thread and the UI holds **10 s** of backlog and no
more. Unbounded, a consumer that stops draining — a minimised window whose
subscription the toolkit has paused — has the reader decoding into a queue
nobody empties at ~2.4 MB/s with no ceiling. The reader never blocks on that
queue either: blocking it stalls the serial drain, and the loss then happens
inside the device link where nothing can count it. Past the limit it discards
whole chunks and counts them, and the sidebar says so — that is the one kind of
loss the device's own sample numbering cannot reveal, because those samples did
arrive.

For comparison, a naive `time.sleep()` polling loop against the Python library
drops roughly 90 % of samples — fine for a spot current reading, wrong for
anything integrating charge over time.

## Plotting

A 30 s window is three million samples; a plot is perhaps 1500 pixels wide.
Samples are folded into 1 ms buckets on arrival, each keeping min, max and a
sample-weighted mean, then folded again to one entry per pixel column at draw
time. Cost per frame follows window size, not measurement length.

Min/max is kept — not just the mean — because averaging erases exactly the short
current spikes a power profiler exists to find. A 20 µs radio burst inside a 1 ms
bucket survives as that bucket's maximum.

The bucket still being filled counts everywhere the completed ones do — plot,
CSV, session file and readout. It is one millisecond, so on a plot it is
invisible; it is not invisible in a capture stopped mid-bucket, and it was the
whole of a capture younger than a millisecond, which used to draw and export as
nothing at all.

## Development

```sh
cargo test --workspace          # 85 tests, no hardware needed
cargo clippy --workspace --all-targets
cargo fmt --all -- --check
```

The lint set is declared in `[workspace.lints]` and was clean when it was
switched on, so a warning is a regression rather than a backlog item. CI runs
the three commands above with `-D warnings`, plus a `cargo build -p ppk2` to
keep the driver crate usable without the GUI.

`unwrap` and `expect` are warned on in library code and allowed in tests, where
an unwrap *is* the assertion. Two lints are deliberately **off** —
`cast_lossless` and `cast_possible_truncation` — because they fire around
seventy times on conversions that are the substance of the code rather than an
oversight, and a lint allowed at every site is worse than an absent one.

## Credit

Ported from [ppk2-api-python](https://github.com/IRNAS/ppk2-api-python), which
derives from Nordic's [pc-nrfconnect-ppk](https://github.com/NordicSemiconductor/pc-nrfconnect-ppk).
[hdoordt/ppk2-rs](https://github.com/hdoordt/ppk2-rs) is a separate Rust take on
the same device.

## Licensing

The code is MIT (see `LICENSE`). The fonts bundled into the GUI are not: Inter
and JetBrains Mono are third-party works under the [SIL Open Font License
1.1](https://scripts.sil.org/OFL) and stay under it, because the OFL requires
the Font Software be distributed under that license and no other. The workspace
therefore declares `MIT AND OFL-1.1` for `shunt`; the `ppk2` driver crate
bundles nothing and is plain MIT.

This is a split, not a restriction on the code — the OFL covers the fonts alone
and does not reach the program embedding them. Neither font declares a Reserved
Font Name, so modified versions such as subsets need no renaming.

`shunt --licenses` prints the full text of everything bundled in the binary.

## Notes for later

- **Firmware update (DFU)** is out of scope; use the AppImage. If it is ever
  added, what is already known:
  - The upstream app ships a single image and offers an update when the attached
    device does not match it — `firmware/pca63100_ppk2_1.2.4_db16a94.hex`,
    referenced from `src/components/DeviceSelector.tsx`. Images live at
    <https://github.com/nordicsemi/pc-nrfconnect-ppk/tree/main/firmware>.
  - The image would have to be shipped as Nordic's, not rebuilt: it is theirs and
    cannot be re-signed here. That is a licensing question before it is a
    technical one.
  - `GetMetaData` does not report a firmware version — the blob carries `HW` and
    `IA` and nothing else identifying, so "is this device current?" cannot be
    answered over the protocol this crate speaks.
