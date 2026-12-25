//! turboedge-core — Haswell-EP (CPUID 0x306F2) FIVR / OC-mailbox protocol library.
//!
//! Clean-room reimplementation of the programming sequence performed by the
//! closed-source `ser8989_DXETurboHack` driver, per `docs/ser8989-re.md`.
//! Pure logic: no MSRs are touched here. Front-ends (turboedge-dxe,
//! turboedge-efi) execute the returned [`Program`] step list against real
//! hardware, which keeps the exact wrmsr sequence unit-testable.
//!
//! Semantics notes (divergences from ser8989 are deliberate and documented):
//! * a voltage offset of 0 mV skips that mailbox write entirely
//!   (S3TurboTool achieves the same by NOPing the wrmsr opcode);
//! * OC_LOCK is an independent option (ser8989 hardwires it on);
//! * `turbo_unlock = false` touches MSR 0x1AD/0x1AE/0x1AF not at all
//!   (ser8989's "off" patch still rewrites 0x1AD with the stock ratio).

#![cfg_attr(not(feature = "std"), no_std)]
#![deny(unsafe_op_in_unsafe_fn)]

pub mod arch;
pub mod ini;
pub mod mp;
pub mod params;

use core::fmt;

// ---------------------------------------------------------------------------
// MSR / protocol constants
// ---------------------------------------------------------------------------

pub const MSR_BIOS_SIGN_ID: u32 = 0x8B;
pub const MSR_FLEX_RATIO: u32 = 0x194;
pub const MSR_OC_MAILBOX: u32 = 0x150;
pub const MSR_TURBO_RATIO_LIMIT: u32 = 0x1AD;
pub const MSR_TURBO_RATIO_LIMIT_SECONDARY: u32 = 0x1AE;
pub const MSR_TURBO_RATIO_ACTIVATION: u32 = 0x1AF;
pub const MSR_UNCORE_RATIO_LIMIT: u32 = 0x620;

/// The CPUIDs this exploit supports: `0x306F2` is the Haswell-EP production
/// stepping; `0x306F3`/`0x306F4` are its ES/QS steppings — the same gate the
/// freecableguy/v3x4 unlock accepts. Anything else (Broadwell `406F1`
/// included) is refused.
pub const CPUID_HASWELL_EP: [u32; 3] = [0x306F2, 0x306F3, 0x306F4];
/// MSR_FLEX_RATIO bit 20: overclocking lock (sticky until reset).
pub const OC_LOCK_BIT: u32 = 1 << 20;

/// OC mailbox command encodings (high dword of the MSR 0x150 write).
pub mod mailbox_cmd {
    /// Read capability/max-ratio, IA Core domain. Response EAX[7:0] = max ratio.
    pub const READ_CORE_CAPS: u32 = 0x8000_0001;
    /// Read capability/max-ratio, Cache/Ring domain.
    pub const READ_CACHE_CAPS: u32 = 0x8000_0201;
    /// Set voltage offset, IA Core domain.
    pub const SET_CORE_OFFSET: u32 = 0x8000_0011;
    /// Set voltage offset, Cache/Ring domain.
    pub const SET_CACHE_OFFSET: u32 = 0x8000_0211;
    /// Set voltage offset, System Agent domain.
    pub const SET_SA_OFFSET: u32 = 0x8000_0311;
    /// Set VCCIN fixed voltage + SVID control (bit 31 of data).
    pub const SET_VCCIN: u32 = 0x8000_0013;
}

/// Beeper tone — PIT channel 2 divisor (smaller = higher pitch).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BeepTone {
    Low,
    Medium,
    High,
}

impl BeepTone {
    pub const fn divisor(self) -> u16 {
        match self {
            BeepTone::Low => 4000,
            BeepTone::Medium => 1000,
            BeepTone::High => 256,
        }
    }
}

// ---------------------------------------------------------------------------
// Configuration model
// ---------------------------------------------------------------------------

/// Per-socket tuning. `cpu1` applies to the BSP the driver starts on,
/// `cpu2` to the other package (skipped on single-socket systems).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CpuConfig {
    /// IA Core voltage offset in mV, validated to -1000..=999. 0 = leave alone.
    pub core_mv: i32,
    /// Cache/Ring voltage offset in mV, validated to -1000..=999. 0 = leave alone.
    pub cache_mv: i32,
    /// System Agent voltage offset in mV, validated to -1000..=999. 0 = leave alone.
    pub sa_mv: i32,
    /// Fixed VCCIN in mV (1000..=2500). `None` = leave alone (skips cmd 0x13).
    pub vccin_mv: Option<u16>,
    /// SVID telemetry / FIVR "bug" disable (bit 31 of the cmd 0x13 payload).
    /// Only meaningful together with `vccin_mv: Some(_)`.
    pub svid_disable: bool,
    /// Uncore ratio window `(min, max)` in 100 MHz units, 8..=63 (the
    /// hardware clamps what it does not like). `None` = do not touch MSR 0x620.
    pub uncore: Option<(u8, u8)>,
    /// All-core ratio to request instead of the fused maximum read from the
    /// mailbox (8..=120). `None` = the fused maximum, ser8989 behavior.
    pub core_ratio: Option<u8>,
    /// Ring / cache ratio for the cmd 0x211 request byte (8..=120).
    /// `None` = the fused maximum.
    pub ring_ratio: Option<u8>,
    /// Ratio per active-core-count bin (bin 0 = 1 core active, ..., bin 17 =
    /// 18 cores), written to MSRs 0x1AD/0x1AE/0x1AF. A 0 entry means "the
    /// default" (see [`CpuConfig::core_ratio`] / fused maximum); `None` means
    /// every bin takes the default — ser8989's flat replication.
    pub bins: Option<[u8; TURBO_BINS]>,
}

impl CpuConfig {
    /// Neutral configuration: changes nothing on the socket.
    pub const IDENTITY: CpuConfig = CpuConfig {
        core_mv: 0,
        cache_mv: 0,
        sa_mv: 0,
        vccin_mv: None,
        svid_disable: false,
        uncore: None,
        core_ratio: None,
        ring_ratio: None,
        bins: None,
    };
}

/// How many sockets the configuration (and a v7 parameter block) can carry.
/// The driver programs the packages it enumerates at boot; a 2-socket board
/// simply leaves slots 3.. absent.
pub const SOCKETS: usize = 8;

/// Full tuning request for one boot / one invocation: one [`CpuConfig`] and
/// turbo/lock switches per socket slot (slot 0 = the BSP's package).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    pub cpus: [CpuConfig; SOCKETS],
    /// Replicate the OC-mailbox max ratio into MSRs 0x1AD/0x1AE and set the
    /// activation semaphore bit on 0x1AF, per socket.
    pub turbo: [bool; SOCKETS],
    /// Set MSR_FLEX_RATIO.OC_LOCK after programming, per socket.
    pub lock: [bool; SOCKETS],
    /// Beep once on completion (PIT channel 2). DXE driver reports status
    /// exclusively this way — it must never touch ConOut (Dell lesson).
    pub beep: Option<BeepTone>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfigError {
    CoreOffsetOutOfRange(i32),
    CacheOffsetOutOfRange(i32),
    SaOffsetOutOfRange(i32),
    VccinOutOfRange(i32),
    UncoreOutOfRange(u8),
    UncoreMinAboveMax(u8, u8),
    RatioOutOfRange(u8),
    SvidWithoutVccin,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConfigError::CoreOffsetOutOfRange(v) => write!(f, "core offset {v} mV outside -1000..=999"),
            ConfigError::CacheOffsetOutOfRange(v) => write!(f, "cache offset {v} mV outside -1000..=999"),
            ConfigError::SaOffsetOutOfRange(v) => write!(f, "SA offset {v} mV outside -1000..=999"),
            ConfigError::VccinOutOfRange(v) => write!(f, "VCCIN {v} mV outside 1000..=2500"),
            ConfigError::UncoreOutOfRange(v) => write!(f, "uncore ratio {v} outside 8..=63"),
            ConfigError::RatioOutOfRange(v) => write!(f, "ratio {v} outside 8..=120"),
            ConfigError::UncoreMinAboveMax(a, b) => write!(f, "uncore min {a} above max {b}"),
            ConfigError::SvidWithoutVccin => {
                write!(f, "svid_disable requires an explicit vccin_mv (payload rides on cmd 0x13)")
            }
        }
    }
}

fn check_offset(v: i32, e: impl Fn(i32) -> ConfigError) -> Result<(), ConfigError> {
    // +1000 mV would set bit 31 of the quantized field and encode as
    // -1000 mV; +999 is the largest representable positive offset.
    if (-1000..=999).contains(&v) {
        Ok(())
    } else {
        Err(e(v))
    }
}

/// A [`ConfigError`] naming the socket slot it came from (1-based). A plain
/// wrapper — no allocation, so it works in the `no_std` front-ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SocketError(pub usize, pub ConfigError);

impl fmt::Display for SocketError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "CPU{}: {}", self.0, self.1)
    }
}

impl CpuConfig {
    /// Validate ranges (S3TurboTool parity with the representable offset
    /// bound: offsets -1000..=999 mV, VCCIN 1000–2500 mV, uncore 8–63 with
    /// min ≤ max, ratios 8–120).
    pub fn validate(&self) -> Result<(), ConfigError> {
        check_offset(self.core_mv, ConfigError::CoreOffsetOutOfRange)?;
        check_offset(self.cache_mv, ConfigError::CacheOffsetOutOfRange)?;
        check_offset(self.sa_mv, ConfigError::SaOffsetOutOfRange)?;
        if let Some(v) = self.vccin_mv {
            if !(1000..=2500).contains(&(v as i32)) {
                return Err(ConfigError::VccinOutOfRange(v as i32));
            }
        }
        if let Some((min, max)) = self.uncore {
            for r in [min, max] {
                if !(8..=63).contains(&r) {
                    return Err(ConfigError::UncoreOutOfRange(r));
                }
            }
            if min > max {
                return Err(ConfigError::UncoreMinAboveMax(min, max));
            }
        }
        for r in [self.core_ratio, self.ring_ratio].into_iter().flatten() {
            if !(8..=120).contains(&r) {
                return Err(ConfigError::RatioOutOfRange(r));
            }
        }
        if let Some(t) = self.bins {
            for r in t.iter().copied().filter(|&r| r != 0) {
                if !(8..=120).contains(&r) {
                    return Err(ConfigError::RatioOutOfRange(r));
                }
            }
        }
        if self.svid_disable && self.vccin_mv.is_none() {
            return Err(ConfigError::SvidWithoutVccin);
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Encodings
// ---------------------------------------------------------------------------

/// Signed voltage-offset quanta of the OC mailbox payload (bits 31:21),
/// matching ser8989 / S3TurboTool bit-for-bit:
/// `q = -((|mv| << 15) / 1000)` truncated toward zero, then masked to 32s.
///
/// Verified against hardware-validated builds and S3TurboTool presets:
/// −25→−832, −30→−992, −50→−1664, −60→−1984, −70→−2304, −90→−2976.
pub fn offset_quanta(mv: i32) -> i32 {
    let q = if mv >= 0 {
        (mv << 15) / 1000
    } else {
        -((-mv << 15) / 1000)
    };
    q & !0x1F
}

/// Full 32-bit mailbox payload for a pure offset (bits 31:21 filled,
/// ratio/static fields zero). The runtime ratio is OR'd in by the caller:
/// `voltage_payload(mv) | ratio as u32`.
///
/// −25 mV → 0xFCC0_0000, −30 mV → 0xFC20_0000.
pub fn voltage_payload(mv: i32) -> u32 {
    (offset_quanta(mv) as u32) << 16
}

/// SVID quanta for VCCIN: `trunc(mV / 0.97)` in exact integer form
/// `(mV * 100) / 97` (S3TurboTool `comboBoxVCCIN_TextChanged`).
/// 1800 mV → 1855 (0x73F), 1850 mV → 1907 (0x773).
pub fn svid_quanta(mv: u16) -> u16 {
    ((mv as u32 * 100) / 97) as u16
}

/// Cmd 0x13 payload: bit 31 = SVID/FIVR "bug" disable, low 16 bits = VCCIN.
/// 1800 mV + SVID disable → 0x8000_073F (the classic "FIVR bug" value).
pub fn vccin_payload(mv: u16, svid_disable: bool) -> u32 {
    (if svid_disable { 0x8000_0000 } else { 0 }) | svid_quanta(mv) as u32
}

/// MSR 0x620 low dword: `max | (min << 8)`. 12..33 → 0x0000_0C21.
pub fn uncore_dword(min: u8, max: u8) -> u32 {
    max as u32 | ((min as u32) << 8)
}

/// Turbo ratio bins per active-core count: 1C..8C live in MSR 0x1AD, 9C..16C
/// in 0x1AE, 17C/18C in the low dword of 0x1AF (whose bit 63 arms them).
pub const TURBO_BINS: usize = 18;

/// Broadcast a per-core ratio to all four byte lanes (ser8989 `imul 0x01010101`).
pub fn replicate_ratio(ratio: u8) -> u32 {
    ratio as u32 * 0x0101_0101
}

/// The bin values for all 18 core counts: the per-bin table where given,
/// otherwise `default` everywhere (the flat ser8989 replication).
pub fn bin_table(bins: Option<[u8; TURBO_BINS]>, default: u8) -> [u8; TURBO_BINS] {
    match bins {
        None => [default; TURBO_BINS],
        Some(t) => {
            let mut out = t;
            for b in out.iter_mut() {
                if *b == 0 {
                    *b = default;
                }
            }
            out
        }
    }
}

/// The three turbo MSR values for a full 18-channel bin table, per the
/// documented layout (architecture.md §6.3): 0x1AD carries channels 0..7
/// (1C..8C; low dword = 0..3, high = 4..7), 0x1AE carries channels 8..15
/// (9C..16C), and 0x1AF carries channels 16..17 (17C/18C) in its low dword
/// with bit63 as the activation semaphore. Every lane the layout does not
/// define (0x1AF bytes 2..7) replicates the last channel, so a flat table
/// (every lane equal) yields the exact ser8989 register content —
/// `replicated | BIT63` in 0x1AF's high dword included — bit for bit.
pub fn bins_msr_values(t: &[u8; TURBO_BINS]) -> (u64, u64, u64) {
    let pack = |b: [u8; 4]| u32::from_le_bytes(b);
    let ad = u64::from(pack([t[4], t[5], t[6], t[7]])) << 32
        | u64::from(pack([t[0], t[1], t[2], t[3]]));
    let ae = u64::from(pack([t[12], t[13], t[14], t[15]])) << 32
        | u64::from(pack([t[8], t[9], t[10], t[11]]));
    let af = u64::from(pack([t[17], t[17], t[17], t[17]]) | 0x8000_0000) << 32
        | u64::from(pack([t[16], t[17], t[17], t[17]]));
    (ad, ae, af)
}

// ---------------------------------------------------------------------------
// Program construction
// ---------------------------------------------------------------------------

/// One hardware action. Front-ends translate this into wrmsr/rdmsr pairs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// `wrmsr 0x150 = cmd:data`; when `check_status` the front-end must read
    /// 0x150 back and fail unless DL == 0. Reads return the payload in EAX.
    Mailbox { cmd: u32, data: u32, check_status: bool },
    /// Plain `wrmsr`.
    MsrWrite { msr: u32, value: u64 },
    /// Write only the low dword, preserving the high dword (MSR 0x620).
    MsrWriteLowPreserveHigh { msr: u32, low: u32 },
    /// Read-modify-write: OR the given bits into the low dword (MSR 0x194).
    MsrOrBits { msr: u32, bits: u32 },
}

/// Capabilities read from the mailbox at runtime (see [`mailbox_cmd`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Caps {
    pub core_max_ratio: u8,
    pub cache_max_ratio: u8,
}

/// The mailbox probing prefix: two checked reads whose responses fill [`Caps`].
pub fn probe_steps() -> [Step; 2] {
    [
        Step::Mailbox { cmd: mailbox_cmd::READ_CORE_CAPS, data: 0, check_status: true },
        Step::Mailbox { cmd: mailbox_cmd::READ_CACHE_CAPS, data: 0, check_status: true },
    ]
}

/// Worst case: 3 offsets + VCCIN + uncore + 3 turbo MSRs + OC lock.
pub const MAX_STEPS: usize = 9;

/// A dummy step for sizing caller-provided step buffers.
pub const STEP_PLACEHOLDER: Step = Step::MsrWrite { msr: 0, value: 0 };

/// The programming sequence for one socket, given the caps read by
/// [`probe_steps`]. Mirrors ser8989's `MailboxProgram` exactly, minus the
/// features disabled in the config. No allocation: the caller provides the
/// backing buffer (use [`MAX_STEPS`] to size it).
pub fn program_steps<'a>(
    cfg: &CpuConfig,
    caps: &Caps,
    turbo_unlock: bool,
    oc_lock: bool,
    out: &'a mut [Step],
) -> &'a [Step] {
    assert!(out.len() >= MAX_STEPS, "step buffer too small");
    let mut s = StepBuf::new(out);
    // The low byte of the offset commands is the ratio request for that
    // domain: the fused maximum by default, or a value of the user's choosing.
    let core_ratio = cfg.core_ratio.unwrap_or(caps.core_max_ratio);
    let ring_ratio = cfg.ring_ratio.unwrap_or(caps.cache_max_ratio);
    if cfg.core_mv != 0 || cfg.core_ratio.is_some() {
        s.push(Step::Mailbox {
            cmd: mailbox_cmd::SET_CORE_OFFSET,
            data: voltage_payload(cfg.core_mv) | u32::from(core_ratio),
            check_status: true,
        });
    }
    if cfg.cache_mv != 0 || cfg.ring_ratio.is_some() {
        s.push(Step::Mailbox {
            cmd: mailbox_cmd::SET_CACHE_OFFSET,
            data: voltage_payload(cfg.cache_mv) | u32::from(ring_ratio),
            check_status: true,
        });
    }
    if cfg.sa_mv != 0 {
        s.push(Step::Mailbox {
            cmd: mailbox_cmd::SET_SA_OFFSET,
            data: voltage_payload(cfg.sa_mv), // low byte is NOT ratio-substituted (ser8989 behavior)
            check_status: true,
        });
    }
    if let Some(mv) = cfg.vccin_mv {
        s.push(Step::Mailbox {
            cmd: mailbox_cmd::SET_VCCIN,
            data: vccin_payload(mv, cfg.svid_disable),
            check_status: false, // ser8989 never checks cmd 0x13
        });
    }
    if let Some((min, max)) = cfg.uncore {
        s.push(Step::MsrWriteLowPreserveHigh { msr: MSR_UNCORE_RATIO_LIMIT, low: uncore_dword(min, max) });
    }
    if turbo_unlock {
        // The chosen ratio (default: the fused maximum) into every bin —
        // that is the all-core unlock. A per-bin table replaces the flat
        // replication lane by lane.
        let t = bin_table(cfg.bins, cfg.core_ratio.unwrap_or(caps.core_max_ratio));
        let (ad, ae, af) = bins_msr_values(&t);
        s.push(Step::MsrWrite { msr: MSR_TURBO_RATIO_LIMIT, value: ad });
        s.push(Step::MsrWrite { msr: MSR_TURBO_RATIO_LIMIT_SECONDARY, value: ae });
        s.push(Step::MsrWrite { msr: MSR_TURBO_RATIO_ACTIVATION, value: af }); // bit 63 = OC semaphore
    }
    if oc_lock {
        s.push(Step::MsrOrBits { msr: MSR_FLEX_RATIO, bits: OC_LOCK_BIT });
    }
    s.finish()
}

/// Minimal push-only view over a caller-provided step buffer (no alloc).
struct StepBuf<'a> {
    buf: &'a mut [Step],
    len: usize,
}

impl<'a> StepBuf<'a> {
    fn new(buf: &'a mut [Step]) -> Self {
        StepBuf { buf, len: 0 }
    }

    fn push(&mut self, step: Step) {
        self.buf[self.len] = step;
        self.len += 1;
    }

    fn finish(self) -> &'a [Step] {
        &self.buf[..self.len]
    }
}

/// Precondition failures (all fatal, all match ser8989's checks).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreconditionError {
    WrongCpu { cpuid: u32 },
    MicrocodeLoaded { revision: u32 },
    OcLockSet,
}

impl fmt::Display for PreconditionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PreconditionError::WrongCpu { cpuid } => {
                write!(
                    f,
                    "not the correct processor model (CPUID {cpuid:#x}, want one of 306F2/306F3/306F4 — Haswell-EP production and ES/QS steppings)"
                )
            }
            PreconditionError::MicrocodeLoaded { revision } => write!(
                f,
                "microcode update detected (IA32_BIOS_SIGN_ID rev {revision:#x}, want 0 — remove the Haswell-EP patches from flash)"
            ),
            PreconditionError::OcLockSet => write!(
                f,
                "overclocking lock detected (MSR 0x194 bit 20 already set this boot)"
            ),
        }
    }
}

/// Evaluate the three ser8989 preconditions from observed register values.
pub fn check_preconditions(cpuid_eax1: u32, msr_8b_hi: u32, msr_194: u32) -> Result<(), PreconditionError> {
    if !CPUID_HASWELL_EP.contains(&cpuid_eax1) {
        return Err(PreconditionError::WrongCpu { cpuid: cpuid_eax1 });
    }
    if msr_8b_hi != 0 {
        return Err(PreconditionError::MicrocodeLoaded { revision: msr_8b_hi });
    }
    if msr_194 & OC_LOCK_BIT != 0 {
        return Err(PreconditionError::OcLockSet);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Tests — every value below is cross-validated against ser8989 / S3TurboTool
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offset_quanta_matches_presets() {
        // S3TurboTool preset decodes (agent-measured) + our hardware builds.
        assert_eq!(offset_quanta(-25), -832);
        assert_eq!(offset_quanta(-30), -992);
        assert_eq!(offset_quanta(-50), -1664);
        assert_eq!(offset_quanta(-60), -1984);
        assert_eq!(offset_quanta(-70), -2304);
        assert_eq!(offset_quanta(-90), -2976);
        assert_eq!(offset_quanta(0), 0);
        assert_eq!(offset_quanta(5), 160); // 5<<15/1000 = 163.84 → 163 & !31 = 160
    }

    #[test]
    fn voltage_payload_matches_working_builds() {
        // Values flashed and verified on the R630/R730 (ser8989 noprint builds).
        assert_eq!(voltage_payload(-25), 0xFCC0_0000);
        assert_eq!(voltage_payload(-30), 0xFC20_0000);
        assert_eq!(voltage_payload(0), 0);
    }

    #[test]
    fn svid_quanta_matches_tool() {
        assert_eq!(svid_quanta(1800), 1855); // 0x73F
        assert_eq!(svid_quanta(1850), 1907); // 0x773
        assert_eq!(svid_quanta(1500), 1546);
        assert_eq!(svid_quanta(2100), 2164);
        assert_eq!(svid_quanta(2500), 2577);
    }

    #[test]
    fn vccin_payload_matches_fivr_bug_value() {
        assert_eq!(vccin_payload(1800, true), 0x8000_073F);
        assert_eq!(vccin_payload(1800, false), 0x0000_073F);
        // R630 MODDED2 / R430 images store raw quanta 1855 = 0x73F (i.e. 1800 mV).
        // 1855 *mV* would be a different payload:
        assert_eq!(vccin_payload(1855, true), 0x8000_0778);
    }

    #[test]
    fn uncore_dword_matches_builds() {
        assert_eq!(uncore_dword(12, 33), 0x0000_0C21); // R430 preset
        assert_eq!(uncore_dword(33, 33), 0x2121); // ser8989 stock default 29→0x1D1D, user file 33/33
        assert_eq!(uncore_dword(29, 29), 0x1D1D);
    }

    #[test]
    fn replicate_ratio_matches() {
        assert_eq!(replicate_ratio(33), 0x2121_2121);
        assert_eq!(replicate_ratio(0x1D), 0x1D1D_1D1D);
    }

    #[test]
    fn bins_msr_values_split_the_18_channels_across_three_msrs() {
        // Lanes 1..=18; every channel must land in its own register per the
        // documented layout (1C–8C → 0x1AD, 9C–16C → 0x1AE, 17C/18C → 0x1AF).
        let mut t = [0u8; TURBO_BINS];
        for (i, b) in t.iter_mut().enumerate() {
            *b = (i + 1) as u8;
        }
        let (ad, ae, af) = bins_msr_values(&t);
        // Lane order inside each dword is little-endian: channel 0 = bits 7:0.
        assert_eq!(ad, u64::from(0x0807_0605u32) << 32 | u64::from(0x0403_0201u32));
        assert_eq!(ae, u64::from(0x100F_0E0Du32) << 32 | u64::from(0x0C0B_0A09u32));
        // 17C/18C in the low dword, undefined lanes replicate the last
        // channel, bit 63 arms the table.
        assert_eq!(af, u64::from(0x9212_1212u32) << 32 | u64::from(0x1212_1211u32));
    }

    #[test]
    fn flat_bins_reproduce_the_ser8989_replication_bit_for_bit() {
        // A flat table must produce exactly the register content ser8989 (and
        // the R730-validated builds) wrote: replicated ratio in every lane of
        // all three MSRs, 0x1AF with the activation bit set.
        let (ad, ae, af) = bins_msr_values(&[0x21; TURBO_BINS]);
        assert_eq!(ad, 0x2121_2121_2121_2121);
        assert_eq!(ae, 0x2121_2121_2121_2121);
        assert_eq!(af, 0xA121_2121_2121_2121);
    }

    #[test]
    fn per_bin_table_reaches_the_9c_18c_msrs() {
        // program_steps with an explicit table: 9C..18C lanes must go to
        // 0x1AE/0x1AF instead of re-sending the 1C..8C packing there.
        let mut bins = [0u8; TURBO_BINS];
        for (i, b) in bins.iter_mut().enumerate() {
            *b = (0x30 + i) as u8;
        }
        let cfg = CpuConfig {
            core_mv: 0,
            cache_mv: 0,
            sa_mv: 0,
            vccin_mv: None,
            svid_disable: false,
            uncore: None,
            core_ratio: None,
            ring_ratio: None,
            bins: Some(bins),
        };
        let caps = Caps { core_max_ratio: 33, cache_max_ratio: 33 };
        let mut buf = [STEP_PLACEHOLDER; MAX_STEPS];
        let steps = program_steps(&cfg, &caps, true, false, &mut buf);
        assert_eq!(steps.len(), 3);
        assert_eq!(steps[0], Step::MsrWrite { msr: 0x1AD, value: u64::from(0x37363534u32) << 32 | u64::from(0x33323130u32) });
        assert_eq!(steps[1], Step::MsrWrite { msr: 0x1AE, value: u64::from(0x3F3E3D3Cu32) << 32 | u64::from(0x3B3A3938u32) });
        assert_eq!(steps[2], Step::MsrWrite { msr: 0x1AF, value: u64::from(0xC1414141u32) << 32 | u64::from(0x41414140u32) });
    }

    #[test]
    fn r630_working_config_program_sequence() {
        // The exact configuration flashed on the user's R630:
        // Core -25 mV, Cache/SA 0, VCCIN 1800 + SVID disable, no uncore write,
        // turbo unlock + OC lock. Caps as read on a E5-2678v3: core 33, cache 33.
        let cfg = CpuConfig {
            core_mv: -25,
            cache_mv: 0,
            sa_mv: 0,
            vccin_mv: Some(1800),
            svid_disable: true,
            uncore: None,
            core_ratio: None,
            ring_ratio: None,
            bins: None,
        };
        let caps = Caps { core_max_ratio: 33, cache_max_ratio: 33 };
        let mut buf = [STEP_PLACEHOLDER; MAX_STEPS];
        let steps = program_steps(&cfg, &caps, true, true, &mut buf);
        assert_eq!(
            steps,
            &[
                Step::Mailbox { cmd: 0x8000_0011, data: 0xFCC0_0021, check_status: true },
                Step::Mailbox { cmd: 0x8000_0013, data: 0x8000_073F, check_status: false },
                Step::MsrWrite { msr: 0x1AD, value: 0x2121_2121_2121_2121 },
                Step::MsrWrite { msr: 0x1AE, value: 0x2121_2121_2121_2121 },
                Step::MsrWrite { msr: 0x1AF, value: 0xA121_2121_2121_2121 },
                Step::MsrOrBits { msr: 0x194, bits: 0x10_0000 },
            ]
        );
    }

    #[test]
    fn r430_working_config_program_sequence() {
        // R430 preset: Core -30, uncore 12..33, VCCIN 1800 mV + SVID disable
        // (the image stores quanta 0x73F), turbo + lock.
        let cfg = CpuConfig {
            core_mv: -30,
            cache_mv: 0,
            sa_mv: 0,
            vccin_mv: Some(1800),
            svid_disable: true,
            uncore: Some((12, 33)),
            core_ratio: None,
            ring_ratio: None,
            bins: None,
        };
        let caps = Caps { core_max_ratio: 33, cache_max_ratio: 33 };
        let mut buf = [STEP_PLACEHOLDER; MAX_STEPS];
        let steps = program_steps(&cfg, &caps, true, true, &mut buf);
        assert_eq!(
            steps,
            &[
                Step::Mailbox { cmd: 0x8000_0011, data: 0xFC20_0021, check_status: true },
                Step::Mailbox { cmd: 0x8000_0013, data: 0x8000_073F, check_status: false },
                Step::MsrWriteLowPreserveHigh { msr: 0x620, low: 0x0000_0C21 },
                Step::MsrWrite { msr: 0x1AD, value: 0x2121_2121_2121_2121 },
                Step::MsrWrite { msr: 0x1AE, value: 0x2121_2121_2121_2121 },
                Step::MsrWrite { msr: 0x1AF, value: 0xA121_2121_2121_2121 },
                Step::MsrOrBits { msr: 0x194, bits: 0x10_0000 },
            ]
        );
    }

    #[test]
    fn full_domain_config_sequence() {
        // All three offsets + all features, ser8989 stock-style (0x2121 uncore).
        let cfg = CpuConfig {
            core_mv: -100,
            cache_mv: -50,
            sa_mv: -30,
            vccin_mv: Some(1800),
            svid_disable: false,
            uncore: Some((33, 33)),
            core_ratio: None,
            ring_ratio: None,
            bins: None,
        };
        let caps = Caps { core_max_ratio: 29, cache_max_ratio: 27 };
        let mut buf = [STEP_PLACEHOLDER; MAX_STEPS];
        let steps = program_steps(&cfg, &caps, true, false, &mut buf);
        assert_eq!(
            steps,
            &[
                Step::Mailbox { cmd: 0x8000_0011, data: 0xF320_001D, check_status: true }, // -100 → 0xF320 | 29
                Step::Mailbox { cmd: 0x8000_0211, data: 0xF980_001B, check_status: true }, // -50 → 0xF980 | 27
                Step::Mailbox { cmd: 0x8000_0311, data: 0xFC20_0000, check_status: true }, // -30, no ratio substitution
                Step::Mailbox { cmd: 0x8000_0013, data: 0x0000_073F, check_status: false },
                Step::MsrWriteLowPreserveHigh { msr: 0x620, low: 0x2121 },
                Step::MsrWrite { msr: 0x1AD, value: 0x1D1D_1D1D_1D1D_1D1D }, // turbo uses CORE ratio only
                Step::MsrWrite { msr: 0x1AE, value: 0x1D1D_1D1D_1D1D_1D1D },
                Step::MsrWrite { msr: 0x1AF, value: 0x9D1D_1D1D_1D1D_1D1D },
            ]
        );
    }

    #[test]
    fn identity_config_is_empty() {
        let mut buf = [STEP_PLACEHOLDER; MAX_STEPS];
        let steps = program_steps(&CpuConfig::IDENTITY, &Caps::default(), false, false, &mut buf);
        assert!(steps.is_empty());
    }

    #[test]
    fn probe_steps_shape() {
        assert_eq!(
            probe_steps(),
            [
                Step::Mailbox { cmd: 0x8000_0001, data: 0, check_status: true },
                Step::Mailbox { cmd: 0x8000_0201, data: 0, check_status: true },
            ]
        );
    }

    #[test]
    fn preconditions_match_ser8989() {
        // the whole Haswell-EP family passes: production + ES/QS steppings
        assert_eq!(check_preconditions(0x306F2, 0, 0), Ok(()));
        assert_eq!(check_preconditions(0x306F3, 0, 0), Ok(()));
        assert_eq!(check_preconditions(0x306F4, 0, 0), Ok(()));
        assert_eq!(
            check_preconditions(0x406F1, 0, 0),
            Err(PreconditionError::WrongCpu { cpuid: 0x406F1 })
        );
        assert_eq!(
            check_preconditions(0x306F2, 0x24, 0),
            Err(PreconditionError::MicrocodeLoaded { revision: 0x24 })
        );
        assert_eq!(check_preconditions(0x306F4, 0, 1 << 20), Err(PreconditionError::OcLockSet));
    }

    #[test]
    fn validation_ranges() {
        assert!(CpuConfig::IDENTITY.validate().is_ok());
        assert!(CpuConfig { core_mv: 999, ..CpuConfig::IDENTITY }.validate().is_ok());
        assert!(CpuConfig { core_mv: -1000, ..CpuConfig::IDENTITY }.validate().is_ok());
        assert_eq!(
            CpuConfig { core_mv: 1000, ..CpuConfig::IDENTITY }.validate(),
            Err(ConfigError::CoreOffsetOutOfRange(1000))
        );
        assert_eq!(
            CpuConfig { core_mv: -1500, ..CpuConfig::IDENTITY }.validate(),
            Err(ConfigError::CoreOffsetOutOfRange(-1500))
        );
        assert_eq!(
            CpuConfig { vccin_mv: Some(999), ..CpuConfig::IDENTITY }.validate(),
            Err(ConfigError::VccinOutOfRange(999))
        );
        assert_eq!(
            CpuConfig { uncore: Some((64, 33)), ..CpuConfig::IDENTITY }.validate(),
            Err(ConfigError::UncoreOutOfRange(64))
        );
        assert_eq!(
            CpuConfig { uncore: Some((30, 20)), core_ratio: Some(7), ..CpuConfig::IDENTITY }.validate(),
            Err(ConfigError::UncoreMinAboveMax(30, 20))
        );
        assert_eq!(
            CpuConfig { svid_disable: true, ..CpuConfig::IDENTITY }.validate(),
            Err(ConfigError::SvidWithoutVccin)
        );
    }

    #[test]
    fn beep_tones_match_tool() {
        assert_eq!(BeepTone::Low.divisor(), 4000);
        assert_eq!(BeepTone::Medium.divisor(), 1000);
        assert_eq!(BeepTone::High.divisor(), 256);
    }
}
