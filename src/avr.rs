//! The AVR receives only the four signed model inputs. The PC owns the game clock and state.
use std::{
    io::ErrorKind,
    path::Path,
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde_json::json;
use serialport::{
    ClearBuffer, DataBits, FlowControl, Parity, SerialPort, SerialPortInfo, SerialPortType,
    StopBits,
};

use crate::{
    features::{FeatureRow, History, NAMES},
    forge_play::{action_from_bits, verified_manifest},
    game::{Action, Observation, TICKS_PER_SECOND},
};

const BAUD: u32 = 115_200;
const VERSION: u8 = 1;
const INFO: u8 = 1;
const STEP: u8 = 2;
const SYNC: [u8; 2] = [0xA7, 0x5A];
const INPUTS: [&str; 4] = ["score_pulse", "score_rate_abs", "spin_abs", "score_rate"];
const MAX_PAYLOAD: usize = 38;
const HEADER: usize = 9;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(5);
const USB_POLL: Duration = Duration::from_millis(250);
const INFO_ATTEMPTS: u32 = 4;
const STEP_TIMEOUT: Duration = Duration::from_millis(120);

// Curiosity Nano debugger CDC bridge. The model and firmware are identified
// separately by the INFO handshake after the selected port is opened.
const CURIOSITY_USB_ID: (u16, u16) = (0x03eb, 0x2175);

pub fn discover_port(preferred: Option<&str>) -> Result<String, String> {
    if let Some(port) = preferred {
        let port = port.trim();
        return if port.is_empty() {
            Err("Give a serial port name after --port.".into())
        } else {
            Ok(port.to_owned())
        };
    }
    // serialport's Linux backend without libudev reads the tty class from
    // sysfs. Containers without it can still use an explicitly mounted port.
    #[cfg(target_os = "linux")]
    drop(std::fs::read_dir("/sys/class/tty").map_err(|e| {
        format!("Cannot enumerate serial ports in /sys/class/tty: {e}. Use --port PATH.")
    })?);
    wait_for_port(DISCOVERY_TIMEOUT, USB_POLL, || {
        serialport::available_ports()
            .map_err(|e| format!("Cannot enumerate serial ports: {e}. Use --port PORT."))
    })
}

fn wait_for_port(
    timeout: Duration,
    interval: Duration,
    mut enumerate: impl FnMut() -> Result<Vec<SerialPortInfo>, String>,
) -> Result<String, String> {
    let deadline = Instant::now() + timeout;
    loop {
        let mut matches: Vec<_> = enumerate()?
            .into_iter()
            .filter_map(|port| match port.port_type {
                SerialPortType::UsbPort(usb) if (usb.vid, usb.pid) == CURIOSITY_USB_ID => {
                    Some(port.port_name)
                }
                _ => None,
            })
            .collect();
        matches.sort_unstable();
        matches.dedup();
        match matches.len() {
            0 => {
                // Windows can report no CDC port while it brings a replugged
                // board online. Enumerate again without opening any candidates.
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return Err("No Curiosity Nano USB serial port found. Reconnect its USB data cable and retry, or use --port PORT.".into());
                }
                thread::sleep(interval.min(left));
            }
            1 => return Ok(matches.remove(0)),
            _ => {
                return Err(format!(
                    "Multiple Curiosity Nano ports found ({}). Select the board with --port PORT.",
                    matches.join(", ")
                ));
            }
        }
    }
}

fn crc16(bytes: &[u8]) -> u16 {
    let mut crc = 0xffff;
    for &byte in bytes {
        crc ^= u16::from(byte) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 {
                (crc << 1) ^ 0x1021
            } else {
                crc << 1
            };
        }
    }
    crc
}

fn frame(kind: u8, seq: u32, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER + payload.len() + 2);
    out.extend_from_slice(&SYNC);
    out.extend_from_slice(&[VERSION, kind]);
    out.extend_from_slice(&seq.to_le_bytes());
    out.push(payload.len() as u8);
    out.extend_from_slice(payload);
    let crc = crc16(&out[2..]);
    out.extend_from_slice(&crc.to_le_bytes());
    out
}

fn reply(raw: &[u8], request: u8, sequence: u32) -> Result<&[u8], String> {
    if raw.len() < HEADER + 2 || raw[..2] != SYNC {
        return Err("invalid AVR frame sync or truncated header".into());
    }
    let n = usize::from(raw[8]);
    if n > MAX_PAYLOAD || raw.len() != HEADER + n + 2 {
        return Err("invalid AVR payload length".into());
    }
    if crc16(&raw[2..HEADER + n]).to_le_bytes() != raw[HEADER + n..] {
        return Err("AVR checksum mismatch".into());
    }
    if raw[2] != VERSION {
        return Err(format!("unsupported AVR protocol version {}", raw[2]));
    }
    let received = u32::from_le_bytes(raw[4..8].try_into().expect("header length checked"));
    if received != sequence {
        return Err(format!(
            "stale AVR sequence {received}, expected {sequence}"
        ));
    }
    let payload = &raw[HEADER..HEADER + n];
    if raw[3] == 0xFF {
        return Err(match payload {
            [code] => {
                let detail = match code {
                    1 => "unsupported protocol version",
                    2 => "invalid request type or length",
                    3 => "frozen evaluator refused inputs",
                    _ => "unknown firmware error",
                };
                format!("firmware refused request with status {code}: {detail}")
            }
            _ => "malformed firmware error frame".into(),
        });
    }
    if raw[3] != (request | 0x80) {
        return Err(format!("unexpected AVR reply type 0x{:02x}", raw[3]));
    }
    Ok(payload)
}

// Refresh the OS timeout on partial reads and writes so a trickling response
// cannot extend one transaction indefinitely. The board has one in-flight request.
fn remaining(deadline: Instant) -> Result<Duration, String> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|t| !t.is_zero())
        // Windows expresses COM timeouts in whole milliseconds; zero can
        // disable the write deadline instead of enforcing the final fraction.
        .map(|time| time.max(Duration::from_millis(1)))
        .ok_or_else(|| "AVR serial exchange timed out".into())
}

fn receive(port: &mut dyn SerialPort, mut dst: &mut [u8], deadline: Instant) -> Result<(), String> {
    while !dst.is_empty() {
        port.set_timeout(remaining(deadline)?)
            .map_err(|e| e.to_string())?;
        match port.read(dst) {
            Ok(0) => return Err("AVR port closed during read".into()),
            Ok(n) => dst = &mut dst[n..],
            Err(e) if matches!(e.kind(), ErrorKind::Interrupted | ErrorKind::TimedOut) => continue,
            Err(e) => return Err(format!("read AVR port: {e}")),
        }
    }
    Ok(())
}

fn exchange(
    port: &mut dyn SerialPort,
    kind: u8,
    seq: u32,
    data: &[u8],
    timeout: Duration,
) -> Result<Vec<u8>, String> {
    let deadline = Instant::now() + timeout;
    let out = frame(kind, seq, data);
    let mut pending = out.as_slice();
    while !pending.is_empty() {
        port.set_timeout(remaining(deadline)?)
            .map_err(|e| e.to_string())?;
        match port.write(pending) {
            Ok(0) => return Err("AVR port closed during write".into()),
            Ok(n) => pending = &pending[n..],
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(format!("write AVR port: {e}")),
        }
    }
    let mut raw = [0u8; HEADER + MAX_PAYLOAD + 2];
    receive(port, &mut raw[..HEADER], deadline)?;
    let n = usize::from(raw[8]);
    if raw[..2] != SYNC || n > MAX_PAYLOAD {
        return Err("invalid AVR frame header".into());
    }
    receive(port, &mut raw[HEADER..HEADER + n + 2], deadline)?;
    Ok(reply(&raw[..HEADER + n + 2], kind, seq)?.to_vec())
}

fn check_identity(payload: &[u8], expected: &str) -> Result<u32, String> {
    if payload.len() != 38 || payload[..2] != [1, 1] {
        return Err("Expected AVR128DA48 Lunar Lander firmware revision 1.".into());
    }
    let timer_hz = u32::from_le_bytes(payload[2..6].try_into().expect("INFO length checked"));
    if timer_hz == 0 {
        return Err("Firmware advertised a zero timer frequency.".into());
    }
    let installed: String = payload[6..].iter().map(|b| format!("{b:02x}")).collect();
    if installed != expected {
        return Err(format!(
            "AVR model fingerprint {installed} differs from selected policy {expected}. Select its matching frozen bundle or board."
        ));
    }
    Ok(timer_hz)
}

fn handshake(
    mut sequence: u32,
    mut request_info: impl FnMut(u32) -> Result<Vec<u8>, String>,
) -> Result<(u32, Vec<u8>), String> {
    for _ in 1..INFO_ATTEMPTS {
        match request_info(sequence) {
            Ok(info) => return Ok((sequence, info)),
            Err(_) => {
                // Firmware abandons a partial frame after 50 ms of silence.
                // A first INFO lost during CDC startup is safe to resend.
                thread::sleep(Duration::from_millis(75));
                sequence = sequence.wrapping_add(1);
            }
        }
    }
    request_info(sequence).map(|info| (sequence, info))
}

#[derive(Clone, Copy, Debug)]
pub struct AvrDecision {
    pub bits: u8,
    pub action: Action,
    pub device_time: Duration,
    pub round_trip: Duration,
}

fn decision(payload: &[u8], timer_hz: u32, round_trip: Duration) -> Result<AvrDecision, String> {
    if payload.len() != 5 || payload[0] & !7 != 0 {
        return Err("invalid AVR decision bits or length".into());
    }
    let bits = payload[0];
    let ticks = u32::from_le_bytes(payload[1..].try_into().expect("STEP length checked"));
    if ticks == 0 {
        return Err("Firmware reported zero elapsed inference ticks.".into());
    }
    let device_time = Duration::from_nanos(u64::from(ticks) * 1_000_000_000 / u64::from(timer_hz));
    if device_time > round_trip + Duration::from_millis(1) {
        return Err(
            "Board inference time exceeds host round trip. Check firmware timer frequency.".into(),
        );
    }
    Ok(AvrDecision {
        bits,
        action: action_from_bits(bits),
        device_time,
        round_trip,
    })
}

pub struct AvrPolicy {
    serial: Box<dyn SerialPort>,
    name: String,
    fingerprint: String,
    timer_hz: u32,
    next_seq: u32,
    indices: [usize; 4],
    failed: bool,
}

fn packed_inputs(row: &FeatureRow, indices: &[usize; 4]) -> [u8; 16] {
    let mut payload = [0u8; 16];
    for (dst, &index) in payload.chunks_exact_mut(4).zip(indices) {
        dst.copy_from_slice(&row[index].to_le_bytes());
    }
    payload
}

impl AvrPolicy {
    pub fn connect(model: &Path, port: &str) -> Result<Self, String> {
        let (manifest, fingerprint, columns, _) = verified_manifest(model)?;
        if manifest["freeze"]["schema_version"] != "bittrace.lander.policy_freeze.v1" {
            return Err("AVR requires a verified frozen policy bundle.".into());
        }
        let models = &manifest["models"];
        if models["main"]["features"] != json!([["score_pulse"]])
            || models["rotate"]["features"] != json!([["score_rate_abs", "spin_abs"]])
            || models["right"]["features"] != json!([["score_rate"]])
        {
            return Err("This model has a different input layout from AVR protocol v1. Select the compatible frozen policy.".into());
        }
        let mut indices = [0usize; 4];
        for (i, name) in INPUTS.iter().enumerate() {
            indices[i] = NAMES[..columns]
                .iter()
                .position(|n| n == name)
                .ok_or("AVR inputs missing from the frozen feature contract.")?;
        }
        if port.trim().is_empty() {
            return Err("Specify an AVR serial port with --port.".into());
        }
        let builder = serialport::new(port, BAUD)
            .data_bits(DataBits::Eight)
            .stop_bits(StopBits::One)
            .parity(Parity::None)
            .flow_control(FlowControl::None)
            .timeout(CONNECT_TIMEOUT);
        let open_deadline = Instant::now() + CONNECT_TIMEOUT;
        let mut serial = loop {
            match builder.clone().open() {
                Ok(serial) => break serial,
                Err(e) => {
                    let left = open_deadline.saturating_duration_since(Instant::now());
                    if e.kind() != serialport::ErrorKind::NoDevice || left.is_zero() {
                        return Err(format!(
                            "Open AVR port {port}: {e}. Check --port and close other serial clients."
                        ));
                    }
                    thread::sleep(USB_POLL.min(left));
                }
            }
        };
        serial
            .write_data_terminal_ready(true)
            .map_err(|e| format!("Assert DTR on {port}: {e}"))?;
        let seq = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .subsec_nanos()
            ^ std::process::id();
        let (seq, info) = handshake(seq, |fresh_seq| {
            serial
                .clear(ClearBuffer::All)
                .map_err(|e| format!("Clear stale data from {port}: {e}"))?;
            exchange(
                &mut *serial,
                INFO,
                fresh_seq,
                &[],
                CONNECT_TIMEOUT / INFO_ATTEMPTS,
            )
        })
        .map_err(|e| {
            format!(
                "Handshake failed on {port}: {e}. Check board, baud rate, and installed firmware."
            )
        })?;
        let timer_hz = check_identity(&info, &fingerprint)?;
        println!(
            "Forge (AVR) {port}, AVR128DA48 firmware v1, timer {timer_hz} Hz, policy SHA-256 {fingerprint}"
        );
        Ok(Self {
            serial,
            name: port.to_owned(),
            fingerprint,
            timer_hz,
            next_seq: seq.wrapping_add(1),
            indices,
            failed: false,
        })
    }

    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }
    pub fn timer_hz(&self) -> u32 {
        self.timer_hz
    }

    pub fn step_row(&mut self, row: &FeatureRow) -> Result<AvrDecision, String> {
        if self.failed {
            return Err(format!(
                "AVR link {} is stopped. Reconnect before starting a new round.",
                self.name
            ));
        }
        let payload = packed_inputs(row, &self.indices);
        let seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1);
        let start = Instant::now();
        exchange(&mut *self.serial,STEP,seq,&payload,STEP_TIMEOUT)
            .and_then(|raw| decision(&raw,self.timer_hz,start.elapsed()))
            .map_err(|e|{self.failed=true;format!("Forge (AVR) stopped on {}, sequence {seq}: {e}. Reconnect the board and retry.",self.name)})
    }

    pub fn decide(&mut self, history: &mut History, obs: &Observation) -> Result<Action, String> {
        Ok(self.step_row(&history.encode(obs))?.action)
    }

    pub fn verify_live_budget(&mut self, obs: &Observation) -> Result<(), String> {
        let mut history = History::default();
        self.decide(&mut history, obs)?;
        let mut rtts = Vec::with_capacity(32);
        let mut device = Vec::with_capacity(32);
        for _ in 0..32 {
            let start = Instant::now();
            let sample = self.step_row(&history.encode(obs))?;
            rtts.push(start.elapsed());
            device.push(sample.device_time);
        }
        rtts.sort_unstable();
        device.sort_unstable();
        let budget = Duration::from_secs_f64(1.0 / f64::from(TICKS_PER_SECOND));
        let misses = rtts.iter().filter(|&&t| t > budget).count();
        println!(
            "AVR live probe: 32 requests; host p95 {:.3} ms, max {:.3} ms; board p95 {:.3} ms; {misses} over {:.3} ms.",
            rtts[30].as_secs_f64() * 1000.,
            rtts[31].as_secs_f64() * 1000.,
            device[30].as_secs_f64() * 1000.,
            budget.as_secs_f64() * 1000.
        );
        if rtts[30] > budget {
            return Err(format!(
                "Forge (AVR) p95 exceeds the {TICKS_PER_SECOND} Hz live tick. Use a headless bench to measure the board and link."
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usb_port(name: &str, vid: u16, pid: u16) -> SerialPortInfo {
        SerialPortInfo {
            port_name: name.into(),
            port_type: SerialPortType::UsbPort(serialport::UsbPortInfo {
                vid,
                pid,
                serial_number: None,
                manufacturer: None,
                product: None,
            }),
        }
    }

    #[test]
    fn discovery_matches_only_the_nano_usb_pair_and_requires_a_unique_port() {
        let lookup = |ports: Vec<SerialPortInfo>| {
            wait_for_port(Duration::ZERO, Duration::ZERO, || Ok(ports.clone()))
        };
        let (vid, pid) = CURIOSITY_USB_ID;
        let unrelated = vec![
            usb_port("COM1", vid, 0x1111),
            usb_port("COM2", 0x1111, pid),
            SerialPortInfo {
                port_name: "COM9".into(),
                port_type: SerialPortType::Unknown,
            },
        ];
        assert!(
            lookup(unrelated.clone())
                .unwrap_err()
                .contains("No Curiosity Nano")
        );
        let mut ports = unrelated;
        ports.push(usb_port("COM4", vid, pid));
        ports.push(usb_port("COM4", vid, pid));
        assert_eq!(lookup(ports.clone()).unwrap(), "COM4");
        ports.push(usb_port("COM3", vid, pid));
        assert!(lookup(ports).unwrap_err().contains("COM3, COM4"));
        assert_eq!(
            lookup(vec![usb_port("/dev/ttyACM0", vid, pid)]).unwrap(),
            "/dev/ttyACM0"
        );
    }

    #[test]
    fn replug_waits_for_the_present_device_even_if_windows_reassigns_its_port() {
        let (vid, pid) = CURIOSITY_USB_ID;
        let stale = SerialPortInfo {
            port_name: "COM3".into(),
            port_type: SerialPortType::Unknown,
        };
        let mut snapshots = [
            vec![],
            vec![stale.clone()],
            vec![stale, usb_port("COM17", vid, pid)],
        ]
        .into_iter();
        let found = wait_for_port(Duration::from_secs(5), Duration::ZERO, || {
            Ok(snapshots
                .next()
                .expect("stop immediately on a unique USB match"))
        });
        assert_eq!(found.unwrap(), "COM17");
    }

    #[test]
    fn reconnect_can_lose_the_first_info_and_reject_a_delayed_reply_to_it() {
        let mut sequences = vec![];
        let mut info = [0xabu8; 38];
        info[..2].copy_from_slice(&[1, 1]);
        info[2..6].copy_from_slice(&375_000u32.to_le_bytes());
        let (accepted, received) = handshake(u32::MAX, |seq| {
            sequences.push(seq);
            match sequences.len() {
                1 => Err("AVR serial exchange timed out".into()),
                2 => reply(&frame(0x81, u32::MAX, &info), INFO, seq).map(|p| p.to_vec()),
                _ => reply(&frame(0x81, seq, &info), INFO, seq).map(|p| p.to_vec()),
            }
        })
        .unwrap();
        assert_eq!(sequences, [u32::MAX, 0, 1]);
        assert_eq!(accepted, 1);
        assert_eq!(received, info);
        assert_eq!(
            check_identity(&received, &"ab".repeat(32)).unwrap(),
            375_000
        );
    }

    #[test]
    fn a_persistently_broken_handshake_stops_with_the_last_link_error() {
        let mut attempts = 0;
        let result = handshake(7, |sequence| {
            attempts += 1;
            Err(format!("port closed at sequence {sequence}"))
        });
        assert_eq!(attempts, INFO_ATTEMPTS);
        assert_eq!(result.unwrap_err(), "port closed at sequence 10");
    }

    #[test]
    fn explicit_port_takes_precedence_without_enumeration() {
        assert_eq!(discover_port(Some(" COM17 ")).unwrap(), "COM17");
        assert!(discover_port(Some(" ")).is_err());
    }
    #[test]
    fn ccitt_reference_frame_and_corruption_detection() {
        assert_eq!(crc16(b"123456789"), 0x29b1);
        let payload = [7, 42, 0, 0, 0];
        let good = frame(0x82, 0x12345678, &payload);
        assert_eq!(reply(&good, STEP, 0x12345678).unwrap(), payload);
        assert!(
            reply(&good, STEP, 0x12345679)
                .unwrap_err()
                .contains("stale")
        );
        for i in 0..good.len() {
            let mut corrupt = good.clone();
            corrupt[i] ^= 1;
            assert!(reply(&corrupt, STEP, 0x12345678).is_err());
        }
        assert!(
            reply(&frame(0xff, 31, &[3]), STEP, 31)
                .unwrap_err()
                .contains("status 3")
        );
    }
    #[test]
    fn identity_requires_revision_hash_and_a_nonzero_timer() {
        let mut identity = [0xabu8; 38];
        identity[..2].copy_from_slice(&[1, 1]);
        identity[2..6].copy_from_slice(&2_000_000u32.to_le_bytes());
        assert_eq!(
            check_identity(&identity, &"ab".repeat(32)).unwrap(),
            2_000_000
        );
        assert!(check_identity(&identity, &"ac".repeat(32)).is_err());
        identity[2..6].fill(0);
        assert!(check_identity(&identity, &"ab".repeat(32)).is_err());
    }
    #[test]
    fn all_three_raw_bits_and_timer_counts_are_preserved() {
        let sample = decision(&[5, 0x20, 0x03, 0, 0], 1_000_000, Duration::from_millis(6)).unwrap();
        assert_eq!(sample.bits, 5);
        assert_eq!(sample.action, Action::Thrust);
        assert_eq!(sample.device_time, Duration::from_micros(800));
        assert_eq!(sample.round_trip, Duration::from_millis(6));
        assert!(decision(&[8, 1, 0, 0, 0], 1_000_000, Duration::from_millis(2)).is_err());
        assert!(remaining(Instant::now() - Duration::from_secs(1)).is_err());
    }

    #[test]
    fn wire_features_preserve_order_and_full_signed_precision() {
        let mut row = [0; NAMES.len()];
        row[6] = i32::MIN;
        row[2] = -515;
        row[5] = i32::MAX;
        row[0] = 257;
        let p = packed_inputs(&row, &[6, 2, 5, 0]);
        assert_eq!(
            p,
            [
                0, 0, 0, 128, 0xfd, 0xfd, 0xff, 0xff, 255, 255, 255, 127, 1, 1, 0, 0
            ]
        );
    }
}
