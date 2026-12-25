//! `\turbo-unlock.ini` — optional same-volume configuration for the UEFI
//! runtime application.
//!
//! The application reads this file from the root of the volume it was
//! started from, applies every setting in it to the matching socket, and
//! (unless `chainload = off`) hands off to the OS loader.  The grammar
//! follows the `tx.ini` conventions used by nv-uefi-unlocker:
//!
//! * UTF-8, optional UTF-8 BOM, CRLF/LF/CR line endings;
//! * `#` and `;` comment lines; `key = value` entries;
//! * parse/value errors refuse the whole file (nothing is written);
//! * unknown keys are warnings (they do not abort the run);
//! * a bare boolean key means true; `true/false/on/off/yes/no/1/0` work.
//!
//! Per-socket knobs use the same vocabulary as `turboedge apply`:
//! `core`, `cache`, `sa`, `vccin`, `svid`, `uncore`, `ratio`, `ring`,
//! `bins`, `turbo`, `lock`.  A trailing `1`..`8` addresses one socket;
//! a bare key addresses every socket slot.  An optional `[cpuN]` section
//! makes all un-suffixed per-socket keys in it target socket N.  Later
//! entries override earlier ones; setting the same knob for the same
//! socket twice is a refusal.
//!
//! `beep`, `chainload`, `chain_target` and `chain_target_disk` are global
//! (chainload/OS handoff) keys.

use core::fmt;

use crate::{BeepTone, ConfigError, CpuConfig, SOCKETS, TURBO_BINS};

pub const INI_PATH: &str = "\\turbo-unlock.ini";
/// Upper bound the front-end enforces before parsing (a real config is < 4 KiB).
pub const MAX_RAW_BYTES: usize = 16 * 1024;
pub const MAX_WARNINGS: usize = 16;
pub const MAX_CHAIN_TARGET: usize = 240;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IniSocket {
    pub cpu: CpuConfig,
    pub present: bool,
    pub turbo: bool,
    pub lock: bool,
}

impl IniSocket {
    pub const fn identity() -> Self {
        IniSocket { cpu: CpuConfig::IDENTITY, present: false, turbo: false, lock: false }
    }
}

/// Parsed `chain_target_disk` selector (GPT partition GUID in UEFI HD-node
/// byte order, optionally with a partition number from `hd(partN,sigGUID)`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChainTargetDisk {
    pub part: Option<u32>,
    pub sig: [u8; 16],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IniWarning<'a> {
    pub line: u32,
    pub key: &'a str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IniConfig<'a> {
    pub sockets: [IniSocket; SOCKETS],
    pub beep: Option<BeepTone>,
    pub chainload: bool,
    pub chain_target: Option<&'a str>,
    pub chain_target_disk: Option<ChainTargetDisk>,
    warnings: [IniWarning<'a>; MAX_WARNINGS],
    warning_count: usize,
}

impl<'a> IniConfig<'a> {
    pub fn warnings(&self) -> &[IniWarning<'a>] {
        &self.warnings[..self.warning_count]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IniErrorKind<'a> {
    Utf16Bom,
    InvalidUtf8,
    BadSection(&'a str),
    BadKey(&'a str),
    DuplicateKey(&'a str),
    MissingValue(&'a str),
    BadValue { key: &'a str, value: &'a str, want: &'static str },
    Validation { socket: usize, err: ConfigError },
    BadChainTarget(&'a str),
    BadChainTargetDisk(&'a str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IniError<'a> {
    pub line: u32,
    pub kind: IniErrorKind<'a>,
}

impl fmt::Display for IniError<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.line > 0 {
            write!(f, "{INI_PATH} line {}: ", self.line)?;
        } else {
            write!(f, "{INI_PATH}: ")?;
        }
        match self.kind {
            IniErrorKind::Utf16Bom => {
                write!(f, "starts with a UTF-16 BOM - re-save it as UTF-8 (BOM is fine)")
            }
            IniErrorKind::InvalidUtf8 => write!(f, "not valid UTF-8"),
            IniErrorKind::BadSection(s) => {
                write!(f, "unknown section '[{s}]' (want [cpu1]..[cpu8] or [all])")
            }
            IniErrorKind::BadKey(k) => {
                write!(f, "bad key syntax '{k}' (allowed: A-Z a-z 0-9 _ -)")
            }
            IniErrorKind::DuplicateKey(k) => write!(f, "key '{k}' set twice"),
            IniErrorKind::MissingValue(k) => write!(f, "key '{k}' needs a value"),
            IniErrorKind::BadValue { key, value, want } => {
                write!(f, "key '{key}' value '{value}' is invalid (want {want})")
            }
            IniErrorKind::Validation { socket, err } => write!(f, "CPU{}: {err}", socket + 1),
            IniErrorKind::BadChainTarget(v) => write!(
                f,
                "chain_target '{v}' must be an absolute ASCII EFI path starting with '\\' (at most {MAX_CHAIN_TARGET} chars)"
            ),
            IniErrorKind::BadChainTargetDisk(v) => write!(
                f,
                "chain_target_disk '{v}' is neither a GPT partition GUID nor hd(partN,sigGUID)"
            ),
        }
    }
}

// ---------------------------------------------------------------------------
// Parsing helpers (no_std, no allocation)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum Knob {
    Core,
    Cache,
    Sa,
    Vccin,
    Svid,
    Uncore,
    Ratio,
    Ring,
    Bins,
    Turbo,
    Lock,
}

impl Knob {
    const COUNT: usize = 11;

    fn index(self) -> usize {
        match self {
            Knob::Core => 0,
            Knob::Cache => 1,
            Knob::Sa => 2,
            Knob::Vccin => 3,
            Knob::Svid => 4,
            Knob::Uncore => 5,
            Knob::Ratio => 6,
            Knob::Ring => 7,
            Knob::Bins => 8,
            Knob::Turbo => 9,
            Knob::Lock => 10,
        }
    }

    fn from_name(name: &str) -> Option<Knob> {
        match name {
            "core" => Some(Knob::Core),
            "cache" => Some(Knob::Cache),
            "sa" => Some(Knob::Sa),
            "vccin" => Some(Knob::Vccin),
            "svid" => Some(Knob::Svid),
            "uncore" => Some(Knob::Uncore),
            "ratio" => Some(Knob::Ratio),
            "ring" => Some(Knob::Ring),
            "bins" => Some(Knob::Bins),
            "turbo" => Some(Knob::Turbo),
            "lock" => Some(Knob::Lock),
            _ => None,
        }
    }
}

fn trim_ascii_ws(s: &str) -> &str {
    s.trim_matches(|c| c == ' ' || c == '\t')
}

fn eq_ignore_case(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).all(|(x, y)| x.eq_ignore_ascii_case(&y))
}

fn parse_bool(value: Option<&str>) -> Option<bool> {
    match value {
        None => Some(true),
        Some(v) => {
            if eq_ignore_case(v, "on") || eq_ignore_case(v, "true") || eq_ignore_case(v, "yes") || v == "1" {
                Some(true)
            } else if eq_ignore_case(v, "off")
                || eq_ignore_case(v, "false")
                || eq_ignore_case(v, "no")
                || v == "0"
            {
                Some(false)
            } else {
                None
            }
        }
    }
}

fn parse_i32(s: &str) -> Option<i32> {
    let (neg, digits) = match s.strip_prefix('-') {
        Some(d) => (true, d),
        None => (false, s),
    };
    if digits.is_empty() {
        return None;
    }
    let mut n: i32 = 0;
    for b in digits.bytes() {
        if !b.is_ascii_digit() {
            return None;
        }
        n = n.checked_mul(10)?.checked_add((b - b'0') as i32)?;
    }
    Some(if neg { -n } else { n })
}

fn parse_two_ints(s: &str) -> Option<(i32, i32)> {
    let mut first: Option<i32> = None;
    let mut second: Option<i32> = None;
    for part in s.split(|c: char| c == ' ' || c == '\t' || c == ',' || c == ';') {
        if part.is_empty() {
            continue;
        }
        let v = parse_i32(part)?;
        if first.is_none() {
            first = Some(v);
        } else if second.is_none() {
            second = Some(v);
        } else {
            return None;
        }
    }
    Some((first?, second?))
}

fn parse_bins(s: &str) -> Option<[u8; TURBO_BINS]> {
    let mut t = [0u8; TURBO_BINS];
    let mut n = 0usize;
    let mut last = 0u8;
    for part in s.split(|c: char| c == ',' || c == ';') {
        if n >= TURBO_BINS {
            return None;
        }
        let v = parse_i32(part)?;
        if !(v == 0 || (8..=120).contains(&v)) {
            return None;
        }
        last = v as u8;
        t[n] = last;
        n += 1;
    }
    if n == 0 {
        return None;
    }
    for b in t.iter_mut().skip(n) {
        *b = last;
    }
    Some(t)
}

fn lower_key(raw: &str, out: &mut [u8; 32]) -> Option<usize> {
    let b = raw.as_bytes();
    if b.is_empty() || b.len() > out.len() {
        return None;
    }
    for (i, &c) in b.iter().enumerate() {
        if !(c.is_ascii_alphanumeric() || c == b'_' || c == b'-') {
            return None;
        }
        out[i] = c.to_ascii_lowercase();
    }
    Some(b.len())
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Parse `xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx` (braces optional) into the
/// 16-byte UEFI HD-node signature layout (groups 1..3 little-endian).
fn parse_guid_text(s: &str) -> Option<[u8; 16]> {
    let s = s.strip_prefix('{').and_then(|r| r.strip_suffix('}')).unwrap_or(s);
    let b = s.as_bytes();
    if b.len() != 36 || b[8] != b'-' || b[13] != b'-' || b[18] != b'-' || b[23] != b'-' {
        return None;
    }
    let pair = |o: usize| -> Option<u8> {
        Some((hex_nibble(b[o])? << 4) | hex_nibble(b[o + 1])?)
    };
    Some([
        pair(6)?,
        pair(4)?,
        pair(2)?,
        pair(0)?,
        pair(11)?,
        pair(9)?,
        pair(16)?,
        pair(14)?,
        pair(19)?,
        pair(21)?,
        pair(24)?,
        pair(26)?,
        pair(28)?,
        pair(30)?,
        pair(32)?,
        pair(34)?,
    ])
}

/// Parse `chain_target_disk`: a GPT partition GUID (optional braces) or
/// `hd(partN,sigGUID)` (case-insensitive keywords).
pub fn parse_chain_target_disk(raw: &str) -> Option<ChainTargetDisk> {
    let s = trim_ascii_ws(raw);
    if s.is_empty() {
        return None;
    }
    if s.as_bytes().get(..3).is_some_and(|b| b.eq_ignore_ascii_case(b"hd(")) {
        if !s.ends_with(')') {
            return None;
        }
        let inner = &s[3..s.len() - 1];
        let (part_s, sig_s) = inner.split_once(',')?;
        let part_s = trim_ascii_ws(part_s);
        let sig_s = trim_ascii_ws(sig_s);
        if !part_s.as_bytes().get(..4).is_some_and(|b| b.eq_ignore_ascii_case(b"part")) {
            return None;
        }
        let digits = &part_s[4..];
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let mut part: u32 = 0;
        for b in digits.bytes() {
            part = part.checked_mul(10)?.checked_add((b - b'0') as u32)?;
        }
        if !sig_s.as_bytes().get(..3).is_some_and(|b| b.eq_ignore_ascii_case(b"sig")) {
            return None;
        }
        let sig = parse_guid_text(&sig_s[3..])?;
        return Some(ChainTargetDisk { part: Some(part), sig });
    }
    parse_guid_text(s).map(|sig| ChainTargetDisk { part: None, sig })
}

/// Does a device-path byte sequence contain an HD node matching `sel`?
/// Only GPT partitions (format/type bytes both 0x02) are considered.
pub fn hd_node_matches(dp: &[u8], sel: &ChainTargetDisk) -> bool {
    let mut off = 0usize;
    while off + 4 <= dp.len() {
        let len = u16::from_le_bytes([dp[off + 2], dp[off + 3]]) as usize;
        if len < 4 || off + len > dp.len() {
            break;
        }
        let (ty, sub) = (dp[off], dp[off + 1]);
        if ty == 0x7f {
            break;
        }
        if ty == 0x04 && sub == 0x01 && len >= 42 {
            let part = u32::from_le_bytes([dp[off + 4], dp[off + 5], dp[off + 6], dp[off + 7]]);
            let sig = &dp[off + 24..off + 40];
            if sel.part.map_or(true, |p| p == part)
                && sig == &sel.sig[..]
                && dp[off + 40] == 0x02
                && dp[off + 41] == 0x02
            {
                return true;
            }
        }
        off += len;
    }
    false
}

// ---------------------------------------------------------------------------
// Parser
// ---------------------------------------------------------------------------

fn err<'a>(line: u32, kind: IniErrorKind<'a>) -> IniError<'a> {
    IniError { line, kind }
}

struct Parser<'a> {
    cfg: IniConfig<'a>,
    seen: [[bool; 9]; Knob::COUNT],
    seen_beep: bool,
    seen_chainload: bool,
    seen_chain_target: bool,
    seen_chain_target_disk: bool,
    vccin_explicit: [bool; SOCKETS],
    section: Option<usize>,
}

impl<'a> Parser<'a> {
    fn new() -> Self {
        Parser {
            cfg: IniConfig {
                sockets: [IniSocket::identity(); SOCKETS],
                beep: None,
                chainload: true,
                chain_target: None,
                chain_target_disk: None,
                warnings: [IniWarning { line: 0, key: "" }; MAX_WARNINGS],
                warning_count: 0,
            },
            seen: [[false; 9]; Knob::COUNT],
            seen_beep: false,
            seen_chainload: false,
            seen_chain_target: false,
            seen_chain_target_disk: false,
            vccin_explicit: [false; SOCKETS],
            section: None,
        }
    }

    fn warn(&mut self, line: u32, key: &'a str) {
        if self.cfg.warning_count < MAX_WARNINGS {
            self.cfg.warnings[self.cfg.warning_count] = IniWarning { line, key };
            self.cfg.warning_count += 1;
        }
    }

    fn parse_line(&mut self, raw_line: &'a str, line: u32) -> Result<(), IniError<'a>> {
        let text = trim_ascii_ws(raw_line);
        if text.is_empty() || text.starts_with('#') || text.starts_with(';') {
            return Ok(());
        }
        if text.starts_with('[') {
            let inner = text
                .strip_prefix('[')
                .and_then(|s| s.strip_suffix(']'))
                .map(trim_ascii_ws)
                .ok_or_else(|| err(line, IniErrorKind::BadSection(text)))?;
            if eq_ignore_case(inner, "all") || eq_ignore_case(inner, "global") {
                self.section = None;
                return Ok(());
            }
            let b = inner.as_bytes();
            if b.len() == 4 && b[..3].eq_ignore_ascii_case(b"cpu") && (b'1'..=b'8').contains(&b[3]) {
                self.section = Some((b[3] - b'1') as usize);
                return Ok(());
            }
            return Err(err(line, IniErrorKind::BadSection(inner)));
        }

        let (raw_key, value) = match text.split_once('=') {
            Some((k, v)) => (trim_ascii_ws(k), Some(trim_ascii_ws(v))),
            None => (text, None),
        };
        let mut kbuf = [0u8; 32];
        let klen = lower_key(raw_key, &mut kbuf)
            .ok_or_else(|| err(line, IniErrorKind::BadKey(raw_key)))?;
        let key = core::str::from_utf8(&kbuf[..klen]).unwrap_or("");

        match key {
            "beep" => {
                if self.seen_beep {
                    return Err(err(line, IniErrorKind::DuplicateKey(raw_key)));
                }
                self.seen_beep = true;
                let v = value.ok_or_else(|| err(line, IniErrorKind::MissingValue(raw_key)))?;
                self.cfg.beep = if eq_ignore_case(v, "off") || eq_ignore_case(v, "none") {
                    None
                } else if eq_ignore_case(v, "low") {
                    Some(BeepTone::Low)
                } else if eq_ignore_case(v, "med") || eq_ignore_case(v, "medium") {
                    Some(BeepTone::Medium)
                } else if eq_ignore_case(v, "high") {
                    Some(BeepTone::High)
                } else {
                    return Err(err(
                        line,
                        IniErrorKind::BadValue { key: raw_key, value: v, want: "low|med|high|off" },
                    ));
                };
                return Ok(());
            }
            "chainload" => {
                if self.seen_chainload {
                    return Err(err(line, IniErrorKind::DuplicateKey(raw_key)));
                }
                self.seen_chainload = true;
                let b = parse_bool(value).ok_or_else(|| {
                    err(
                        line,
                        IniErrorKind::BadValue {
                            key: raw_key,
                            value: value.unwrap_or(""),
                            want: "on|off",
                        },
                    )
                })?;
                self.cfg.chainload = b;
                return Ok(());
            }
            "chain_target" => {
                if self.seen_chain_target {
                    return Err(err(line, IniErrorKind::DuplicateKey(raw_key)));
                }
                self.seen_chain_target = true;
                let v = value.ok_or_else(|| err(line, IniErrorKind::MissingValue(raw_key)))?;
                if !v.starts_with('\\')
                    || v.len() > MAX_CHAIN_TARGET
                    || !v.bytes().all(|b| b >= 0x20 && b < 0x7f)
                {
                    return Err(err(line, IniErrorKind::BadChainTarget(v)));
                }
                self.cfg.chain_target = Some(v);
                return Ok(());
            }
            "chain_target_disk" => {
                if self.seen_chain_target_disk {
                    return Err(err(line, IniErrorKind::DuplicateKey(raw_key)));
                }
                self.seen_chain_target_disk = true;
                let v = value.ok_or_else(|| err(line, IniErrorKind::MissingValue(raw_key)))?;
                let sel = parse_chain_target_disk(v)
                    .ok_or_else(|| err(line, IniErrorKind::BadChainTargetDisk(v)))?;
                self.cfg.chain_target_disk = Some(sel);
                return Ok(());
            }
            _ => {}
        }

        // Per-socket knob with optional trailing 1..8 suffix.
        let (knob, suffix) = match Knob::from_name(key) {
            Some(k) => (k, None),
            None => {
                let b = key.as_bytes();
                if b.len() >= 2 && (b'1'..=b'8').contains(&b[b.len() - 1]) {
                    match Knob::from_name(&key[..key.len() - 1]) {
                        Some(k) => (k, Some((b[b.len() - 1] - b'1') as usize)),
                        None => {
                            self.warn(line, raw_key);
                            return Ok(());
                        }
                    }
                } else {
                    self.warn(line, raw_key);
                    return Ok(());
                }
            }
        };

        let target = suffix.or(self.section);
        let slot = target.map_or(0, |s| s + 1);
        let ki = knob.index();
        if self.seen[ki][slot] {
            return Err(err(line, IniErrorKind::DuplicateKey(raw_key)));
        }
        self.seen[ki][slot] = true;

        // Parse the value once (before mutating any socket).
        enum Parsed {
            Offset(i32),
            Vccin(Option<u16>),
            Bool(bool),
            Uncore(Option<(u8, u8)>),
            Ratio(Option<u8>),
            Bins(Option<[u8; TURBO_BINS]>),
        }
        let parsed = match knob {
            Knob::Core | Knob::Cache | Knob::Sa => {
                let v = value.ok_or_else(|| err(line, IniErrorKind::MissingValue(raw_key)))?;
                let n = parse_i32(v).ok_or_else(|| {
                    err(line, IniErrorKind::BadValue { key: raw_key, value: v, want: "-1000..999" })
                })?;
                if !(-1000..=999).contains(&n) {
                    return Err(err(
                        line,
                        IniErrorKind::BadValue { key: raw_key, value: v, want: "-1000..999" },
                    ));
                }
                Parsed::Offset(n)
            }
            Knob::Vccin => {
                let v = value.ok_or_else(|| err(line, IniErrorKind::MissingValue(raw_key)))?;
                if eq_ignore_case(v, "none") {
                    Parsed::Vccin(None)
                } else {
                    let n = parse_i32(v).ok_or_else(|| {
                        err(line, IniErrorKind::BadValue { key: raw_key, value: v, want: "1000..2500 mV or none" })
                    })?;
                    if !(1000..=2500).contains(&n) {
                        return Err(err(
                            line,
                            IniErrorKind::BadValue { key: raw_key, value: v, want: "1000..2500 mV or none" },
                        ));
                    }
                    Parsed::Vccin(Some(n as u16))
                }
            }
            Knob::Svid | Knob::Turbo | Knob::Lock => {
                let b = parse_bool(value).ok_or_else(|| {
                    err(
                        line,
                        IniErrorKind::BadValue {
                            key: raw_key,
                            value: value.unwrap_or(""),
                            want: "on|off",
                        },
                    )
                })?;
                Parsed::Bool(b)
            }
            Knob::Uncore => {
                let v = value.ok_or_else(|| err(line, IniErrorKind::MissingValue(raw_key)))?;
                if eq_ignore_case(v, "none") {
                    Parsed::Uncore(None)
                } else {
                    let (min, max) = parse_two_ints(v).ok_or_else(|| {
                        err(line, IniErrorKind::BadValue { key: raw_key, value: v, want: "<min> <max> or none" })
                    })?;
                    if !(8..=63).contains(&min) || !(8..=63).contains(&max) || min > max {
                        return Err(err(
                            line,
                            IniErrorKind::BadValue { key: raw_key, value: v, want: "8..63 with min <= max, or none" },
                        ));
                    }
                    Parsed::Uncore(Some((min as u8, max as u8)))
                }
            }
            Knob::Ratio | Knob::Ring => {
                let v = value.ok_or_else(|| err(line, IniErrorKind::MissingValue(raw_key)))?;
                if eq_ignore_case(v, "none") {
                    Parsed::Ratio(None)
                } else {
                    let n = parse_i32(v).ok_or_else(|| {
                        err(line, IniErrorKind::BadValue { key: raw_key, value: v, want: "8..120 or none" })
                    })?;
                    if !(8..=120).contains(&n) {
                        return Err(err(
                            line,
                            IniErrorKind::BadValue { key: raw_key, value: v, want: "8..120 or none" },
                        ));
                    }
                    Parsed::Ratio(Some(n as u8))
                }
            }
            Knob::Bins => {
                let v = value.ok_or_else(|| err(line, IniErrorKind::MissingValue(raw_key)))?;
                if eq_ignore_case(v, "none") {
                    Parsed::Bins(None)
                } else {
                    let t = parse_bins(v).ok_or_else(|| {
                        err(
                            line,
                            IniErrorKind::BadValue {
                                key: raw_key,
                                value: v,
                                want: "1..18 comma-separated ratios 0 or 8..120, or none",
                            },
                        )
                    })?;
                    Parsed::Bins(Some(t))
                }
            }
        };

        for s in 0..SOCKETS {
            if let Some(t) = target {
                if s != t {
                    continue;
                }
            }
            let sock = &mut self.cfg.sockets[s];
            match (&parsed, knob) {
                (Parsed::Offset(v), Knob::Core) => {
                    sock.cpu.core_mv = *v;
                    sock.present = true;
                }
                (Parsed::Offset(v), Knob::Cache) => {
                    sock.cpu.cache_mv = *v;
                    sock.present = true;
                }
                (Parsed::Offset(v), Knob::Sa) => {
                    sock.cpu.sa_mv = *v;
                    sock.present = true;
                }
                (Parsed::Vccin(v), Knob::Vccin) => {
                    sock.cpu.vccin_mv = *v;
                    self.vccin_explicit[s] = true;
                    sock.present = true;
                }
                (Parsed::Bool(v), Knob::Svid) => {
                    sock.cpu.svid_disable = *v;
                    sock.present = true;
                }
                (Parsed::Uncore(v), Knob::Uncore) => {
                    sock.cpu.uncore = *v;
                    sock.present = true;
                }
                (Parsed::Ratio(v), Knob::Ratio) => {
                    sock.cpu.core_ratio = *v;
                    sock.present = true;
                }
                (Parsed::Ratio(v), Knob::Ring) => {
                    sock.cpu.ring_ratio = *v;
                    sock.present = true;
                }
                (Parsed::Bins(v), Knob::Bins) => {
                    sock.cpu.bins = *v;
                    sock.present = true;
                }
                (Parsed::Bool(v), Knob::Turbo) => sock.turbo = *v,
                (Parsed::Bool(v), Knob::Lock) => sock.lock = *v,
                _ => unreachable!(),
            }
        }
        Ok(())
    }
}

/// Parse `raw` into an [`IniConfig`]. Returns the first parse/value error.
pub fn parse(raw: &[u8]) -> Result<IniConfig<'_>, IniError<'_>> {
    if raw.starts_with(&[0xff, 0xfe]) || raw.starts_with(&[0xfe, 0xff]) {
        return Err(err(0, IniErrorKind::Utf16Bom));
    }
    let body = raw.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(raw);
    let mut p = Parser::new();

    let mut i = 0usize;
    let mut line_no = 1u32;
    while i <= body.len() {
        let mut j = i;
        while j < body.len() && body[j] != b'\n' && body[j] != b'\r' {
            j += 1;
        }
        let line_text = core::str::from_utf8(&body[i..j])
            .map_err(|_| err(line_no, IniErrorKind::InvalidUtf8))?;
        p.parse_line(line_text, line_no)?;
        if j >= body.len() {
            break;
        }
        if body[j] == b'\r' && body.get(j + 1) == Some(&b'\n') {
            j += 1;
        }
        i = j + 1;
        line_no += 1;
    }

    // `svid on` without an explicit VCCIN rides on the validated 1800 mV
    // point (the immediate-effect FIVR-bug setting). An explicit
    // `vccin = none` is the user's choice: no VCCIN command, so the SVID bit
    // has no payload to ride on and is masked off. Then validate ranges.
    for k in 0..SOCKETS {
        let sock = &mut p.cfg.sockets[k];
        if sock.cpu.svid_disable && sock.cpu.vccin_mv.is_none() {
            if p.vccin_explicit[k] {
                sock.cpu.svid_disable = false;
            } else {
                sock.cpu.vccin_mv = Some(1800);
            }
        }
        if let Err(e) = sock.cpu.validate() {
            return Err(err(0, IniErrorKind::Validation { socket: k, err: e }));
        }
    }
    Ok(p.cfg)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_flat_multisocket_config() {
        let raw = b"\xef\xbb\xbf# comment\r\n; second comment\r\n\
                    core = -25\r\n\
                    cache2 = -10\r\n\
                    sa1 = 5\r\n\
                    vccin = 1800\r\n\
                    svid = on\r\n\
                    uncore = 12,33\r\n\
                    uncore2 = none\r\n\
                    ratio2 = 34\r\n\
                    ring = none\r\n\
                    bins2 = 36,35,34\r\n\
                    turbo = on\r\n\
                    lock = off\r\n\
                    lock2 = on\r\n\
                    beep = med\r\n\
                    chainload = on\r\n\
                    chain_target = \\EFI\\Microsoft\\Boot\\bootmgfw.efi\r\n\
                    chain_target_disk = hd(part2,sig12345678-1234-5678-9ABC-DEF012345678)\r\n";
        let c = parse(raw).unwrap();
        assert_eq!(c.sockets[0].cpu.core_mv, -25);
        assert_eq!(c.sockets[1].cpu.core_mv, -25);
        assert_eq!(c.sockets[1].cpu.cache_mv, -10);
        assert_eq!(c.sockets[0].cpu.sa_mv, 5);
        assert_eq!(c.sockets[0].cpu.vccin_mv, Some(1800));
        assert!(c.sockets[0].cpu.svid_disable);
        assert_eq!(c.sockets[0].cpu.uncore, Some((12, 33)));
        assert_eq!(c.sockets[1].cpu.uncore, None);
        assert_eq!(c.sockets[1].cpu.core_ratio, Some(34));
        assert_eq!(c.sockets[0].cpu.ring_ratio, None);
        assert_eq!(c.sockets[1].cpu.bins, Some([36, 35, 34, 34, 34, 34, 34, 34, 34, 34, 34, 34, 34, 34, 34, 34, 34, 34]));
        assert!(c.sockets[0].turbo && c.sockets[1].turbo && c.sockets[7].turbo);
        assert!(!c.sockets[0].lock && c.sockets[1].lock);
        assert_eq!(c.beep, Some(BeepTone::Medium));
        assert!(c.chainload);
        assert_eq!(c.chain_target, Some("\\EFI\\Microsoft\\Boot\\bootmgfw.efi"));
        let sel = c.chain_target_disk.unwrap();
        assert_eq!(sel.part, Some(2));
        assert_eq!(sel.sig[0], 0x78); // 12345678 -> LE bytes 78 56 34 12
        assert_eq!(sel.sig[15], 0x78);
        assert_eq!(c.warnings().len(), 0);
        assert_eq!(c.sockets[0].cpu.cache_mv, 0);
        assert!(c.sockets[2].present);
        assert!(c.sockets[2].turbo);
    }

    #[test]
    fn accepts_sections_and_auto_vccin() {
        let raw = b"[cpu1]\ncore = -30\nsvid = on\nturbo = on\nlock = on\n\
                    [cpu2]\ncore = -20\nvccin = 1850\nsvid = on\n\
                    [all]\nbeep = off\n";
        let c = parse(raw).unwrap();
        assert_eq!(c.sockets[0].cpu.core_mv, -30);
        assert_eq!(c.sockets[0].cpu.vccin_mv, Some(1800)); // svid on auto-1800
        assert_eq!(c.sockets[1].cpu.core_mv, -20);
        assert_eq!(c.sockets[1].cpu.vccin_mv, Some(1850));
        assert!(c.sockets[0].turbo && c.sockets[0].lock);
        assert!(!c.sockets[1].turbo && !c.sockets[1].lock);
        assert_eq!(c.sockets[2].cpu.core_mv, 0);
    }

    #[test]
    fn bare_bool_keys_and_unknown_key_warning() {
        let raw = b"turbo\nlock = true\nsvid = false\nfrobnicate = 1\n";
        let c = parse(raw).unwrap();
        assert!(c.sockets[0].turbo && c.sockets[7].turbo);
        assert!(c.sockets[0].lock);
        assert_eq!(c.warnings().len(), 1);
        assert_eq!(c.warnings()[0].line, 4);
        assert_eq!(c.warnings()[0].key, "frobnicate");
    }

    #[test]
    fn refuses_utf16_and_bad_values_and_duplicates() {
        assert!(matches!(parse(b"\xff\xfec\x00").unwrap_err().kind, IniErrorKind::Utf16Bom));
        assert!(matches!(
            parse(b"core = 1000\n").unwrap_err().kind,
            IniErrorKind::BadValue { .. }
        ));
        assert!(parse(b"core = 999\ncore2 = -1000\n").is_ok());
        assert!(matches!(
            parse(b"uncore = 30 20\n").unwrap_err().kind,
            IniErrorKind::BadValue { .. }
        ));
        assert!(matches!(
            parse(b"core = -25\ncore = -30\n").unwrap_err().kind,
            IniErrorKind::DuplicateKey(_)
        ));
        assert!(matches!(
            parse(b"core2 = -25\n[cpu2]\ncore = -30\n").unwrap_err().kind,
            IniErrorKind::DuplicateKey(_)
        ));
        assert!(parse(b"core = -25\n").is_ok());
        assert!(matches!(parse(b"vccin = 999\n").unwrap_err().kind, IniErrorKind::BadValue { .. }));
        assert!(matches!(parse(b"svid = maybe\n").unwrap_err().kind, IniErrorKind::BadValue { .. }));
        assert!(matches!(parse(b"chain_target = EFI\\x.efi\n").unwrap_err().kind, IniErrorKind::BadChainTarget(_)));
        assert!(matches!(parse(b"chain_target_disk = nope\n").unwrap_err().kind, IniErrorKind::BadChainTargetDisk(_)));
        assert!(matches!(parse(b"[cpu9]\n").unwrap_err().kind, IniErrorKind::BadSection(_)));
        assert!(matches!(parse(b"core\n").unwrap_err().kind, IniErrorKind::MissingValue(_)));
    }

    #[test]
    fn specific_socket_overrides_bare_default() {
        let c = parse(b"core = -25\ncore2 = -30\n").unwrap();
        assert_eq!(c.sockets[0].cpu.core_mv, -25);
        assert_eq!(c.sockets[1].cpu.core_mv, -30);
        assert_eq!(c.sockets[2].cpu.core_mv, -25);
    }

    #[test]
    fn non_ascii_slices_do_not_panic() {
        for raw in [
            "chain_target_disk = \u{00e9}\u{00e9}\n",
            "chain_target_disk = hd(\u{00e9}\u{00e9})\n",
            "chain_target_disk = hd(part\u{00e9},sig)\n",
            "chain_target_disk = hd(part2,sig\u{00e9}\u{00e9})\n",
            "chain_target_disk = [\u{00e9}\u{00e9}]\n",
            "[\u{00e9}]\n",
        ] {
            assert!(parse(raw.as_bytes()).is_err(), "{raw}");
        }
    }

    #[test]
    fn explicit_vccin_none_masks_svid_but_unset_auto_selects_1800() {
        let c = parse(b"vccin = none\nsvid = on\n").unwrap();
        assert_eq!(c.sockets[0].cpu.vccin_mv, None);
        assert!(!c.sockets[0].cpu.svid_disable);
        let c = parse(b"svid = on\n").unwrap();
        assert_eq!(c.sockets[0].cpu.vccin_mv, Some(1800));
        assert!(c.sockets[0].cpu.svid_disable);
        let c = parse(b"svid = on\nvccin2 = none\n").unwrap();
        assert_eq!(c.sockets[0].cpu.vccin_mv, Some(1800));
        assert!(c.sockets[0].cpu.svid_disable);
        assert_eq!(c.sockets[1].cpu.vccin_mv, None);
        assert!(!c.sockets[1].cpu.svid_disable);
    }

    #[test]
    fn chain_target_disk_parses_and_matches_hd_nodes() {
        let sel = parse_chain_target_disk("12345678-1234-5678-9ABC-DEF012345678").unwrap();
        assert_eq!(sel.part, None);
        assert_eq!(sel.sig, [0x78, 0x56, 0x34, 0x12, 0x34, 0x12, 0x78, 0x56, 0x9a, 0xbc, 0xde, 0xf0, 0x12, 0x34, 0x56, 0x78]);
        let sel2 = parse_chain_target_disk(" HD(PART7, SIG{12345678-1234-5678-9ABC-DEF012345678}) ").unwrap();
        assert_eq!(sel2.part, Some(7));
        assert_eq!(sel2.sig, sel.sig);

        let mut dp = [0u8; 50];
        dp[0] = 0x04;
        dp[1] = 0x01; // HD
        dp[2..4].copy_from_slice(&42u16.to_le_bytes());
        dp[4..8].copy_from_slice(&7u32.to_le_bytes());
        dp[24..40].copy_from_slice(&sel.sig);
        dp[40] = 0x02;
        dp[41] = 0x02;
        dp[42] = 0x7f;
        dp[43] = 0xff;
        dp[44..46].copy_from_slice(&4u16.to_le_bytes());
        assert!(hd_node_matches(&dp, &sel));
        assert!(hd_node_matches(&dp, &sel2));
        assert!(!hd_node_matches(&dp, &parse_chain_target_disk("12345678-1234-5678-9ABC-DEF012345679").unwrap()));
        dp[40] = 0x01; // MBR type must not match a GPT selector
        assert!(!hd_node_matches(&dp, &sel));
    }
}
