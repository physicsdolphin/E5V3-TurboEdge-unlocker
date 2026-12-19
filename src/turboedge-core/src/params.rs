//! Baked-parameter block — the configuration a `turboedge-dxe` runs with.
//!
//! The driver carries its whole configuration as one small `repr(C)` record
//! in its own PE section and reads it back at boot: the block is the single
//! source of truth, nothing else in the image depends on the tuning values.
//! That is what makes a build a template — `tools/dellimg tune` rewrites the
//! block (and its checksum) to derive any other parameter set from it.
//!
//! Version 1 blocks belonged to drivers that compiled the values into code
//! and carried the block for information only; the driver refuses them.
//!
//! Layout (little-endian, 96 bytes, no padding):
//!
//! ```text
//! 0x00  magic    "TECF"
//! 0x04  version  u16 = 6
//! 0x06  size     u16 = 96
//! 0x08  flags    u32  bit0 turbo unlock, bit1 OC lock, bit2 CPU2 = CPU1,
//!                    bit3 SVID/FIVR-bug disable for CPU1, bit4 for CPU2
//!                    (each rides on that socket's VCCIN command);
//!                    bit5 turbo unlock for CPU2, bit6 OC lock for CPU2
//!                    (bits 0/1 are CPU1's)
//! 0x0C  beep     u16  PIT divisor of the completion beep, 0 = silent
//! 0x0E  checksum u16  sum of every byte of the block with this field zero
//! 0x10  cpu1     CpuParams (40 bytes: offsets, VCCIN, uncore window,
//! 0x38  cpu2              requested core / ring ratio (0 = the fused
//! ```                   maximum), the 18 per-core-count turbo bins
//!                        (0 = the core / ring default), 2 reserved bytes)

use core::fmt;

use crate::{BeepTone, Config, ConfigError, CpuConfig, TURBO_BINS};

pub const PARAM_MAGIC: [u8; 4] = *b"TECF";
pub const PARAM_VERSION: u16 = 6;
pub const PARAM_SIZE: usize = 96;

pub mod flags {
    pub const TURBO_UNLOCK: u32 = 1 << 0;
    pub const OC_LOCK: u32 = 1 << 1;
    pub const CPU2_SAME: u32 = 1 << 2;
    pub const SVID_DISABLE: u32 = 1 << 3;
    /// The second socket's own SVID bit (version 3; before it, CPU2 shared
    /// CPU1's). Still "rides on a VCCIN": no VCCIN command, no effect.
    pub const SVID_DISABLE_CPU2: u32 = 1 << 4;
    /// Turbo unlock / OC lock for the second socket (version 6; bits 0/1
    /// remain the first socket's).
    pub const TURBO_UNLOCK_CPU2: u32 = 1 << 5;
    pub const OC_LOCK_CPU2: u32 = 1 << 6;
}

/// Per-socket values. Untouched knobs are zero: VCCIN 0, uncore 0/0,
/// ratios 0/0 (the fused maximum the mailbox reports).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CpuParams {
    pub core_mv: i32,
    pub cache_mv: i32,
    pub sa_mv: i32,
    /// mV, 0 = leave alone.
    pub vccin_mv: u16,
    /// 0/0 = leave MSR 0x620 alone.
    pub uncore_min: u8,
    pub uncore_max: u8,
    /// All-core ratio request byte of cmd 0x11, 0 = fused maximum.
    pub core_ratio: u8,
    /// Ring ratio request byte of cmd 0x211, 0 = fused maximum.
    pub ring_ratio: u8,
    /// Per-active-core-count turbo ratio bins (bin 0 = 1C ... bin 17 = 18C);
    /// 0 = the socket's core / ring default. See `CpuConfig::bins`.
    pub bins: [u8; TURBO_BINS],
    /// Keeps `repr(C)` free of implicit padding (the struct aligns at 4).
    pub reserved: [u8; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParamBlock {
    pub magic: [u8; 4],
    pub version: u16,
    pub size: u16,
    pub flags: u32,
    /// PIT divisor of the completion beep, 0 = silent.
    pub beep_divisor: u16,
    /// Sum of every other byte of the block, little-endian.
    pub checksum: u16,
    pub cpu1: CpuParams,
    pub cpu2: CpuParams,
}

// The byte layout above is part of the on-image format: no padding allowed.
const _: () = assert!(core::mem::size_of::<CpuParams>() == 40);
const _: () = assert!(core::mem::size_of::<ParamBlock>() == PARAM_SIZE);

const fn sum32(s: u32, v: u32) -> u32 {
    s + (v & 0xFF) + ((v >> 8) & 0xFF) + ((v >> 16) & 0xFF) + ((v >> 24) & 0xFF)
}

const fn sum16(s: u32, v: u16) -> u32 {
    s + (v & 0xFF) as u32 + ((v >> 8) & 0xFF) as u32
}

const fn sum_cpu(s: u32, c: &CpuParams) -> u32 {
    let s = sum32(s, c.core_mv as u32);
    let s = sum32(s, c.cache_mv as u32);
    let s = sum32(s, c.sa_mv as u32);
    let s = sum16(s, c.vccin_mv);
    let s = s + c.uncore_min as u32 + c.uncore_max as u32 + c.core_ratio as u32 + c.ring_ratio as u32;
    let mut acc = s;
    let mut i = 0;
    loop {
        if i == TURBO_BINS {
            break;
        }
        acc += c.bins[i] as u32;
        i += 1;
    }
    acc
}

const fn bins_are_zero(b: &[u8; TURBO_BINS]) -> bool {
    let mut i = 0;
    while i < TURBO_BINS {
        if b[i] != 0 {
            return false;
        }
        i += 1;
    }
    true
}

const fn sum_magic(s: u32, m: &[u8; 4]) -> u32 {
    s + m[0] as u32 + m[1] as u32 + m[2] as u32 + m[3] as u32
}

// `==` on arrays, Option and the config structs is not usable in const
// contexts yet; these are the field-wise equivalents.

pub const fn magic_eq(a: &[u8; 4], b: &[u8; 4]) -> bool {
    a[0] == b[0] && a[1] == b[1] && a[2] == b[2] && a[3] == b[3]
}

const fn opt_u16_eq(a: Option<u16>, b: Option<u16>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => x == y,
        _ => false,
    }
}

const fn opt_uncore_eq(a: Option<(u8, u8)>, b: Option<(u8, u8)>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some((x1, y1)), Some((x2, y2))) => x1 == x2 && y1 == y2,
        _ => false,
    }
}

const fn cpu_config_eq(a: &CpuConfig, b: &CpuConfig) -> bool {
    a.core_mv == b.core_mv
        && a.cache_mv == b.cache_mv
        && a.sa_mv == b.sa_mv
        && opt_u16_eq(a.vccin_mv, b.vccin_mv)
        && a.svid_disable == b.svid_disable
        && opt_uncore_eq(a.uncore, b.uncore)
}

fn onoff(v: bool) -> &'static str {
    if v { "on" } else { "off" }
}

fn beep_name(divisor: u16) -> &'static str {
    match divisor {
        4000 => "low",
        1000 => "medium",
        256 => "high",
        _ => "off",
    }
}

fn write_cpu(f: &mut fmt::Formatter<'_>, p: &CpuParams, svid: bool) -> fmt::Result {
    write!(f, "core {} mV, cache {} mV, SA {} mV", p.core_mv, p.cache_mv, p.sa_mv)?;
    if p.vccin_mv != 0 {
        write!(f, "; VCCIN {} mV (SVID disable {})", p.vccin_mv, onoff(svid))?;
    } else {
        write!(f, "; VCCIN untouched")?;
    }
    if p.uncore_min != 0 || p.uncore_max != 0 {
        write!(f, "; uncore {}..{}", p.uncore_min, p.uncore_max)?;
    } else {
        write!(f, "; uncore untouched")?;
    }
    if p.core_ratio != 0 {
        write!(f, "; ratio {} fixed", p.core_ratio)?;
    }
    if p.ring_ratio != 0 {
        write!(f, "; ring {} fixed", p.ring_ratio)?;
    }
    if bins_are_zero(&p.bins) {
        Ok(())
    } else {
        // compress the 18 lanes into change points: "36 x1, 35 x1, 34 x2, 32 x14"
        write!(f, "; per-bin turbo ratios ")?;
        let mut first = true;
        let mut i = 0;
        while i < TURBO_BINS {
            let mut j = i;
            while j < TURBO_BINS && p.bins[j] == p.bins[i] {
                j += 1;
            }
            if !first {
                write!(f, ", ")?;
            }
            first = false;
            if j - i == 1 {
                write!(f, "{}c {}", i + 1, p.bins[i])?;
            } else {
                write!(f, "{}..{}c {}", i + 1, j, p.bins[i])?;
            }
            i = j;
        }
        Ok(())
    }
}

impl CpuParams {
    pub const fn is_identity(self) -> bool {
        self.core_mv == 0
            && self.cache_mv == 0
            && self.sa_mv == 0
            && self.vccin_mv == 0
            && self.uncore_min == 0
            && self.uncore_max == 0
            && self.core_ratio == 0
            && self.ring_ratio == 0
            && bins_are_zero(&self.bins)
    }

    /// The SVID flag is not part of the per-socket record: it is one knob for
    /// both sockets and travels in the block flags.
    pub const fn from_config(c: &CpuConfig) -> CpuParams {
        CpuParams {
            core_mv: c.core_mv,
            cache_mv: c.cache_mv,
            sa_mv: c.sa_mv,
            vccin_mv: match c.vccin_mv {
                Some(mv) => mv,
                None => 0,
            },
            uncore_min: match c.uncore {
                Some((min, _)) => min,
                None => 0,
            },
            uncore_max: match c.uncore {
                Some((_, max)) => max,
                None => 0,
            },
            core_ratio: match c.core_ratio {
                Some(r) => r,
                None => 0,
            },
            ring_ratio: match c.ring_ratio {
                Some(r) => r,
                None => 0,
            },
            bins: match c.bins {
                Some(t) => t,
                None => [0; TURBO_BINS],
            },
            reserved: [0; 2],
        }
    }

    pub const fn to_config(self, svid_disable: bool) -> CpuConfig {
        CpuConfig {
            core_mv: self.core_mv,
            cache_mv: self.cache_mv,
            sa_mv: self.sa_mv,
            vccin_mv: match self.vccin_mv {
                0 => None,
                mv => Some(mv),
            },
            svid_disable,
            core_ratio: match self.core_ratio {
                0 => None,
                r => Some(r),
            },
            ring_ratio: match self.ring_ratio {
                0 => None,
                r => Some(r),
            },
            bins: if bins_are_zero(&self.bins) { None } else { Some(self.bins) },
            uncore: match (self.uncore_min, self.uncore_max) {
                (0, 0) => None,
                (min, max) => Some((min, max)),
            },
        }
    }
}

impl ParamBlock {
    /// Serialise a configuration.
    pub const fn encode(cfg: &Config) -> ParamBlock {
        let mut b = ParamBlock {
            magic: PARAM_MAGIC,
            version: PARAM_VERSION,
            size: PARAM_SIZE as u16,
            flags: 0,
            beep_divisor: 0,
            checksum: 0,
            cpu1: CpuParams::from_config(&cfg.cpu1),
            cpu2: CpuParams::from_config(&cfg.cpu2),
        };
        if cfg.turbo_unlock {
            b.flags |= flags::TURBO_UNLOCK;
        }
        if cfg.oc_lock {
            b.flags |= flags::OC_LOCK;
        }
        if cfg.turbo_unlock2 {
            b.flags |= flags::TURBO_UNLOCK_CPU2;
        }
        if cfg.oc_lock2 {
            b.flags |= flags::OC_LOCK_CPU2;
        }
        if cpu_config_eq(&cfg.cpu2, &cfg.cpu1) {
            b.flags |= flags::CPU2_SAME;
        }
        if cfg.cpu1.svid_disable {
            b.flags |= flags::SVID_DISABLE;
        }
        if cfg.cpu2.svid_disable {
            b.flags |= flags::SVID_DISABLE_CPU2;
        }
        if let Some(tone) = cfg.beep {
            b.beep_divisor = tone.divisor();
        }
        b.checksum = b.checksum_value();
        b
    }

    /// Sum of every byte of the block with the checksum field itself zeroed.
    pub const fn checksum_value(self) -> u16 {
        let mut b = self;
        b.checksum = 0;
        let s = sum_magic(0, &b.magic);
        let s = sum16(s, b.version);
        let s = sum16(s, b.size);
        let s = sum32(s, b.flags);
        let s = sum16(s, b.beep_divisor);
        let s = sum_cpu(s, &b.cpu1);
        (sum_cpu(s, &b.cpu2) & 0xFFFF) as u16
    }

    pub const fn is_valid(self) -> bool {
        magic_eq(&self.magic, &PARAM_MAGIC)
            && self.version == PARAM_VERSION
            && self.size == PARAM_SIZE as u16
            && self.checksum == self.checksum_value()
    }

    pub const fn svid(&self) -> bool {
        self.flags & flags::SVID_DISABLE != 0
    }

    /// The second socket's SVID bit; version 2 blocks shared CPU1's.
    pub const fn svid2(&self) -> bool {
        self.flags & flags::SVID_DISABLE_CPU2 != 0
    }

    /// Parse the first [`PARAM_SIZE`] bytes of `bytes` (little-endian host).
    pub fn decode(bytes: &[u8]) -> Result<ParamBlock, ParamError> {
        if bytes.len() < PARAM_SIZE {
            return Err(ParamError::TooShort(bytes.len()));
        }
        let rd32 = |o: usize| i32::from_le_bytes(bytes[o..o + 4].try_into().unwrap());
        let rd16 = |o: usize| u16::from_le_bytes([bytes[o], bytes[o + 1]]);
        let cpu = |o: usize| CpuParams {
            core_mv: rd32(o),
            cache_mv: rd32(o + 4),
            sa_mv: rd32(o + 8),
            vccin_mv: rd16(o + 12),
            uncore_min: bytes[o + 14],
            uncore_max: bytes[o + 15],
            core_ratio: bytes[o + 16],
            ring_ratio: bytes[o + 17],
            bins: {
                let mut bins = [0u8; TURBO_BINS];
                bins.copy_from_slice(&bytes[o + 18..o + 18 + TURBO_BINS]);
                bins
            },
            reserved: [0; 2],
        };
        let b = ParamBlock {
            magic: [bytes[0], bytes[1], bytes[2], bytes[3]],
            version: rd16(4),
            size: rd16(6),
            flags: rd32(8) as u32,
            beep_divisor: rd16(12),
            checksum: rd16(14),
            cpu1: cpu(16),
            cpu2: cpu(56),
        };
        if !magic_eq(&b.magic, &PARAM_MAGIC) {
            return Err(ParamError::BadMagic(b.magic));
        }
        if b.version != PARAM_VERSION {
            return Err(ParamError::BadVersion(b.version));
        }
        if b.size != PARAM_SIZE as u16 {
            return Err(ParamError::BadSize(b.size));
        }
        if b.checksum != b.checksum_value() {
            return Err(ParamError::BadChecksum(b.checksum, b.checksum_value()));
        }
        Ok(b)
    }

    /// The configuration this block describes (values as encoded; run
    /// [`ParamBlock::validate`] on the result for range checking).
    pub const fn to_config(self) -> Config {
        // The flag rides on the VCCIN command: a socket without a VCCIN has
        // nothing for it to ride on, whatever the global flag says.
        Config {
            cpu1: self.cpu1.to_config(self.svid() && self.cpu1.vccin_mv != 0),
            cpu2: self.cpu2.to_config(self.svid2() && self.cpu2.vccin_mv != 0),
            turbo_unlock: self.flags & flags::TURBO_UNLOCK != 0,
            oc_lock: self.flags & flags::OC_LOCK != 0,
            turbo_unlock2: self.flags & flags::TURBO_UNLOCK_CPU2 != 0,
            oc_lock2: self.flags & flags::OC_LOCK_CPU2 != 0,
            beep: match self.beep_divisor {
                4000 => Some(BeepTone::Low),
                1000 => Some(BeepTone::Medium),
                256 => Some(BeepTone::High),
                _ => None,
            },
        }
    }

    /// Range-check the described configuration.
    pub fn validate(self) -> Result<(), ConfigError> {
        let cfg = self.to_config();
        cfg.cpu1.validate()?;
        cfg.cpu2.validate()
    }

    /// View printing the `build.rs` environment knobs reproducing exactly
    /// this driver: `format!("{}", block.knobs())`.
    pub const fn knobs(&self) -> Knobs<'_> {
        Knobs(self)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParamError {
    TooShort(usize),
    BadMagic([u8; 4]),
    BadVersion(u16),
    BadSize(u16),
    BadChecksum(u16, u16),
}

impl fmt::Display for ParamError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ParamError::TooShort(n) => write!(f, "parameter block truncated ({n} bytes)"),
            ParamError::BadMagic(m) => write!(f, "bad parameter-block magic {m:02x?}"),
            ParamError::BadVersion(v) => write!(f, "unsupported parameter-block version {v}"),
            ParamError::BadSize(s) => write!(f, "unexpected parameter-block size {s}"),
            ParamError::BadChecksum(a, b) => write!(f, "parameter-block checksum {a:#06x} != {b:#06x}"),
        }
    }
}

impl fmt::Display for ParamBlock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "CPU1: {}", CpuLine(self.cpu1, self.svid()))?;
        if self.flags & flags::CPU2_SAME != 0 {
            writeln!(f, "CPU2: same as CPU1")?;
        } else if self.cpu2.is_identity() {
            writeln!(f, "CPU2: untouched (off)")?;
        } else {
            writeln!(f, "CPU2: {}", CpuLine(self.cpu2, self.svid2()))?;
        }
        // suffixes only when the second socket runs its own switches
        let (turbo1, turbo2) = (
            self.flags & flags::TURBO_UNLOCK != 0,
            self.flags & flags::TURBO_UNLOCK_CPU2 != 0,
        );
        let (lock1, lock2) = (
            self.flags & flags::OC_LOCK != 0,
            self.flags & flags::OC_LOCK_CPU2 != 0,
        );
        write!(
            f,
            "turbo unlock {}, OC lock {}, beep {}",
            onoff(turbo1),
            onoff(lock1),
            beep_name(self.beep_divisor)
        )?;
        if turbo2 != turbo1 {
            write!(f, "; CPU2 turbo {}", onoff(turbo2))?;
        }
        if lock2 != lock1 {
            write!(f, "; CPU2 lock {}", onoff(lock2))
        } else {
            Ok(())
        }
    }
}

struct CpuLine(CpuParams, bool);

impl fmt::Display for CpuLine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_cpu(f, &self.0, self.1)
    }
}

/// Environment-knob rendering of a [`ParamBlock`] (see [`ParamBlock::knobs`]).
pub struct Knobs<'a>(pub &'a ParamBlock);

impl fmt::Display for Knobs<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (b, c1) = (self.0, self.0.cpu1);
        let uncore = c1.uncore_min != 0 || c1.uncore_max != 0;
        write!(
            f,
            "TURBOEDGE_CORE_MV={} TURBOEDGE_CACHE_MV={} TURBOEDGE_SA_MV={} TURBOEDGE_VCCIN_MV=",
            c1.core_mv, c1.cache_mv, c1.sa_mv
        )?;
        if c1.vccin_mv != 0 {
            write!(f, "{}", c1.vccin_mv)?;
        } else {
            write!(f, "none")?;
        }
        write!(f, " TURBOEDGE_SVID={} TURBOEDGE_SVID2=", onoff(b.svid()))?;
        if b.svid2() == b.svid() {
            write!(f, "all")?;
        } else {
            write!(f, "{}", onoff(b.svid2()))?;
        }
        write!(f, " TURBOEDGE_UNCORE_MIN=")?;
        if uncore {
            write!(f, "{}", c1.uncore_min)?;
        } else {
            write!(f, "none")?;
        }
        write!(f, " TURBOEDGE_UNCORE_MAX=")?;
        if uncore {
            write!(f, "{}", c1.uncore_max)?;
        } else {
            write!(f, "none")?;
        }
        write!(f, " TURBOEDGE_RATIO=")?;
        if c1.core_ratio != 0 {
            write!(f, "{}", c1.core_ratio)?;
        } else {
            write!(f, "none")?;
        }
        write!(f, " TURBOEDGE_RING=")?;
        if c1.ring_ratio != 0 {
            write!(f, "{}", c1.ring_ratio)?;
        } else {
            write!(f, "none")?;
        }
        write!(f, " TURBOEDGE_BINS=")?;
        if bins_are_zero(&c1.bins) {
            write!(f, "none")?;
        } else {
            let mut first = true;
            let mut i = 0;
            while i < TURBO_BINS {
                if !first {
                    write!(f, ",")?;
                }
                first = false;
                write!(f, "{}", c1.bins[i])?;
                i += 1;
            }
        }
        let beep = match b.beep_divisor {
            1000 => "med",
            other => beep_name(other),
        };
        let cpu2 = b.cpu2;
        let custom = b.flags & flags::CPU2_SAME == 0 && !cpu2.is_identity();
        write!(f, " TURBOEDGE_CPU2=")?;
        if b.flags & flags::CPU2_SAME != 0 {
            write!(f, "same")?;
        } else if cpu2.is_identity() {
            write!(f, "off")?;
        } else {
            write!(f, "custom")?;
        }
        if custom {
            write!(f, " TURBOEDGE_CPU2_CORE_MV={} TURBOEDGE_CPU2_CACHE_MV={} TURBOEDGE_CPU2_SA_MV={} TURBOEDGE_CPU2_VCCIN_MV=", cpu2.core_mv, cpu2.cache_mv, cpu2.sa_mv)?;
            if cpu2.vccin_mv != 0 {
                write!(f, "{}", cpu2.vccin_mv)?;
            } else {
                write!(f, "none")?;
            }
            write!(f, " TURBOEDGE_CPU2_UNCORE_MIN=")?;
            if cpu2.uncore_min != 0 {
                write!(f, "{}", cpu2.uncore_min)?;
            } else {
                write!(f, "none")?;
            }
            write!(f, " TURBOEDGE_CPU2_UNCORE_MAX=")?;
            if cpu2.uncore_max != 0 {
                write!(f, "{}", cpu2.uncore_max)?;
            } else {
                write!(f, "none")?;
            }
            write!(f, " TURBOEDGE_CPU2_RATIO=")?;
            if cpu2.core_ratio != 0 {
                write!(f, "{}", cpu2.core_ratio)?;
            } else {
                write!(f, "none")?;
            }
            write!(f, " TURBOEDGE_CPU2_RING=")?;
            if cpu2.ring_ratio != 0 {
                write!(f, "{}", cpu2.ring_ratio)?;
            } else {
                write!(f, "none")?;
            }
            write!(f, " TURBOEDGE_CPU2_BINS=")?;
            if bins_are_zero(&cpu2.bins) {
                write!(f, "none")?;
            } else {
                let mut first = true;
                let mut i = 0;
                while i < TURBO_BINS {
                    if !first {
                        write!(f, ",")?;
                    }
                    first = false;
                    write!(f, "{}", cpu2.bins[i])?;
                    i += 1;
                }
            }
        }
        write!(
            f,
            " TURBOEDGE_TURBO={} TURBOEDGE_TURBO2={} TURBOEDGE_OC_LOCK={} TURBOEDGE_OC_LOCK2={} TURBOEDGE_BEEP={}",
            onoff(b.flags & flags::TURBO_UNLOCK != 0),
            onoff(b.flags & flags::TURBO_UNLOCK_CPU2 != 0),
            onoff(b.flags & flags::OC_LOCK != 0),
            onoff(b.flags & flags::OC_LOCK_CPU2 != 0),
            beep
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes_of(b: &ParamBlock) -> [u8; PARAM_SIZE] {
        // repr(C) without padding: a plain byte read is the on-image layout.
        unsafe { core::ptr::read(b as *const ParamBlock as *const [u8; PARAM_SIZE]) }
    }

    const R630_CPU: CpuConfig = CpuConfig {
        core_ratio: None,
        ring_ratio: None,
        bins: None,
        core_mv: -25,
        cache_mv: 0,
        sa_mv: 0,
        vccin_mv: Some(1800),
        svid_disable: true,
        uncore: None,
    };
    const R630: Config = Config {
        cpu1: R630_CPU,
        cpu2: R630_CPU,
        turbo_unlock: true,
        oc_lock: true,
        turbo_unlock2: true,
        oc_lock2: true,
        beep: None,
    };

    #[test]
    fn validated_preset_round_trips() {
        let b = ParamBlock::encode(&R630);
        assert!(b.is_valid());
        assert_eq!(
            b.flags,
            flags::TURBO_UNLOCK
                | flags::OC_LOCK
                | flags::CPU2_SAME
                | flags::SVID_DISABLE
                | flags::SVID_DISABLE_CPU2
                | flags::TURBO_UNLOCK_CPU2
                | flags::OC_LOCK_CPU2
        );
        assert_eq!(b.cpu1.vccin_mv, 1800);
        assert!(b.svid() && b.svid2());
        assert_eq!(ParamBlock::decode(&bytes_of(&b)), Ok(b));
        assert_eq!(ParamBlock::decode(&bytes_of(&b)).unwrap().to_config(), R630);
    }

    #[test]
    fn every_knob_round_trips() {
        let cfg = Config {
            cpu1: CpuConfig {
                core_mv: -150,
                cache_mv: -50,
                sa_mv: 30,
                vccin_mv: Some(1850),
                svid_disable: false,
                uncore: Some((12, 33)),
                core_ratio: None,
                ring_ratio: None,
                bins: None,
            },
            cpu2: CpuConfig::IDENTITY,
            turbo_unlock: false,
            oc_lock: true,
            turbo_unlock2: true,
            oc_lock2: false,
            beep: Some(BeepTone::High),
        };
        let b = ParamBlock::encode(&cfg);
        assert_eq!(b.flags, flags::OC_LOCK | flags::TURBO_UNLOCK_CPU2);
        assert_eq!(b.beep_divisor, 256);
        assert_eq!((b.cpu1.uncore_min, b.cpu1.uncore_max), (12, 33));
        assert!(!b.svid());
        assert_eq!(ParamBlock::decode(&bytes_of(&b)).unwrap().to_config(), cfg);
        assert!(ParamBlock::decode(&bytes_of(&b)).unwrap().validate().is_ok());
    }

    #[test]
    fn second_sockets_own_turbo_and_lock() {
        let mut cfg = R630;
        cfg.turbo_unlock2 = false;
        cfg.oc_lock2 = false;
        let b = ParamBlock::encode(&cfg);
        assert!(b.is_valid());
        // CPU1's bits keep the values CPU2 dropped
        assert_eq!(
            b.flags,
            flags::TURBO_UNLOCK | flags::OC_LOCK | flags::CPU2_SAME | flags::SVID_DISABLE | flags::SVID_DISABLE_CPU2
        );
        assert!(format!("{b}").contains("beep off; CPU2 turbo off; CPU2 lock off"));
        assert!(format!("{}", b.knobs()).contains(
            "TURBOEDGE_TURBO=on TURBOEDGE_TURBO2=off TURBOEDGE_OC_LOCK=on TURBOEDGE_OC_LOCK2=off"
        ));
        assert_eq!(b.to_config(), cfg);
    }

    #[test]
    fn corrupted_block_is_rejected() {
        let good = ParamBlock::encode(&R630);
        let mut raw = bytes_of(&good);
        raw[16] ^= 0x01; // cpu1.core_mv low byte
        assert!(matches!(ParamBlock::decode(&raw), Err(ParamError::BadChecksum(_, _))));
        // A block edited *and* re-checksummed is a different, valid configuration.
        let mut edited = good;
        edited.cpu1.core_mv = -24;
        edited.checksum = edited.checksum_value();
        assert_eq!(ParamBlock::decode(&bytes_of(&edited)).unwrap().cpu1.core_mv, -24);
        assert_ne!(edited.checksum_value(), good.checksum_value());
    }

    #[test]
    fn layout_is_the_documented_one() {
        let raw = bytes_of(&ParamBlock::encode(&R630));
        assert_eq!(&raw[..4], b"TECF");
        assert_eq!(&raw[4..8], &[6, 0, 96, 0]);
        assert_eq!(u32::from_le_bytes(raw[8..12].try_into().unwrap()), 0b111_1111);
        // cpu1.core_mv = -25 at 0x10, cpu2.core_mv at 0x24 (two's complement)
        assert_eq!(&raw[0x10..0x14], &(-25i32).to_le_bytes());
        assert_eq!(&raw[0x38..0x3C], &(-25i32).to_le_bytes()); // cpu2.core_mv
        assert_eq!(&raw[0x20..0x22], &[0, 0]); // cpu1 ratio bytes: fused maximum
        assert!(raw[0x22..0x34].iter().all(|&b| b == 0)); // cpu1 bins: defaults only
        assert_eq!(raw[0x34..0x36], [0, 0]); // reserved
        // VCCIN 1800 = 0x0708 at 0x1C
        assert_eq!(&raw[0x1C..0x1E], &1800u16.to_le_bytes());
        // the checksum equals the plain byte sum with the field itself zeroed
        let sum: u32 = raw
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != 14 && *i != 15)
            .map(|(_, x)| *x as u32)
            .sum::<u32>()
            & 0xFFFF;
        assert_eq!(sum as u16, u16::from_le_bytes([raw[14], raw[15]]));
    }

    #[test]
    fn text_forms() {
        let b = ParamBlock::encode(&R630);
        assert_eq!(
            format!("{b}"),
            "CPU1: core -25 mV, cache 0 mV, SA 0 mV; VCCIN 1800 mV (SVID disable on); uncore untouched\n\
             CPU2: same as CPU1\n\
             turbo unlock on, OC lock on, beep off"
        );
        assert_eq!(
            format!("{}", b.knobs()),
            "TURBOEDGE_CORE_MV=-25 TURBOEDGE_CACHE_MV=0 TURBOEDGE_SA_MV=0 TURBOEDGE_VCCIN_MV=1800 \
             TURBOEDGE_SVID=on TURBOEDGE_SVID2=all TURBOEDGE_UNCORE_MIN=none TURBOEDGE_UNCORE_MAX=none TURBOEDGE_RATIO=none TURBOEDGE_RING=none TURBOEDGE_BINS=none TURBOEDGE_CPU2=same \
             TURBOEDGE_TURBO=on TURBOEDGE_TURBO2=on TURBOEDGE_OC_LOCK=on TURBOEDGE_OC_LOCK2=on TURBOEDGE_BEEP=off"
        );
        let mut other = b;
        other.cpu2 = CpuParams::from_config(&CpuConfig::IDENTITY);
        other.flags = flags::OC_LOCK | flags::SVID_DISABLE; // CPU2's SVID / turbo / lock bits clear
        other.beep_divisor = 1000;
        other.checksum = other.checksum_value();
        assert_eq!(
            format!("{other}"),
            "CPU1: core -25 mV, cache 0 mV, SA 0 mV; VCCIN 1800 mV (SVID disable on); uncore untouched\n\
             CPU2: untouched (off)\n\
             turbo unlock off, OC lock on, beep medium; CPU2 lock off"
        );
        assert!(format!("{}", other.knobs())
            .contains("TURBOEDGE_SVID2=off ")
            && format!("{}", other.knobs())
                .ends_with(
                    "TURBOEDGE_CPU2=off TURBOEDGE_TURBO=off TURBOEDGE_TURBO2=off TURBOEDGE_OC_LOCK=on TURBOEDGE_OC_LOCK2=off TURBOEDGE_BEEP=med",
                ));
    }

    #[test]
    fn second_socket_on_its_own() {
        let mut cfg = R630;
        cfg.cpu2 = CpuConfig { core_mv: -40, cache_mv: -10, sa_mv: 0, vccin_mv: None, svid_disable: false, uncore: Some((12, 30)), core_ratio: None, ring_ratio: None, bins: None };
        let b = ParamBlock::encode(&cfg);
        assert!(b.is_valid());
        assert_eq!(b.flags & flags::CPU2_SAME, 0);
        assert!(format!("{b}").contains("CPU2: core -40 mV, cache -10 mV"));
        assert!(format!("{}", b.knobs()).contains(
            "TURBOEDGE_CPU2=custom TURBOEDGE_CPU2_CORE_MV=-40 TURBOEDGE_CPU2_CACHE_MV=-10 TURBOEDGE_CPU2_SA_MV=0 TURBOEDGE_CPU2_VCCIN_MV=none TURBOEDGE_CPU2_UNCORE_MIN=12 TURBOEDGE_CPU2_UNCORE_MAX=30"
        ));
        assert_eq!(b.to_config(), cfg);
        // the layout did not change: only the version moved on
        let mut v1 = bytes_of(&b);
        assert_eq!(&v1[..4], b"TECF");
        v1[4] = 1;
        v1[14] = 0;
        v1[15] = 0;
        let sum: u16 = v1.iter().map(|&x| x as u16).sum();
        let sum = sum.to_le_bytes();
        v1[14] = (0u16.wrapping_sub(u16::from_le_bytes(sum))) as u8;
        let c = 0u16.wrapping_sub(u16::from_le_bytes(sum));
        v1[14..16].copy_from_slice(&c.to_le_bytes());
        assert_eq!(ParamBlock::decode(&v1).unwrap_err(), ParamError::BadVersion(1));
    }
    #[test]
    fn each_socket_carries_its_own_svid_bit() {
        let mut cfg = R630;
        cfg.cpu2.svid_disable = false;
        let b = ParamBlock::encode(&cfg);
        assert!(b.svid() && !b.svid2());
        let cfg2 = ParamBlock::decode(&bytes_of(&b)).unwrap().to_config();
        assert!(cfg2.cpu1.svid_disable && !cfg2.cpu2.svid_disable);
        assert!(format!("{b}").contains("CPU2: core -25 mV, cache 0 mV, SA 0 mV; VCCIN 1800 mV (SVID disable off)"));
        assert!(format!("{}", b.knobs()).contains("TURBOEDGE_SVID=on TURBOEDGE_SVID2=off"));
        // setting CPU2's bit as well decodes as all-on
        let mut same = b;
        same.flags |= flags::SVID_DISABLE_CPU2;
        same.checksum = same.checksum_value();
        assert!(ParamBlock::decode(&bytes_of(&same)).unwrap().to_config().cpu2.svid_disable);
    }

    #[test]
    fn per_bin_ratios_round_trip() {
        let mut cfg = R630;
        let mut t = [0u8; TURBO_BINS];
        t[0] = 36; // 1C
        t[1] = 35; // 2C
        t[2] = 34;
        t[7] = 32; // 8C
        t[17] = 30; // 18C
        cfg.cpu1.bins = Some(t);
        cfg.cpu2.bins = Some(t);
        let b = ParamBlock::encode(&cfg);
        assert!(b.is_valid());
        let back = ParamBlock::decode(&bytes_of(&b)).unwrap().to_config();
        assert_eq!((back.cpu1.bins, back.cpu2.bins), (Some(t), Some(t)));
        // untouched bins stay 0 = default
        assert_eq!(b.cpu1.bins[3..7], [0, 0, 0, 0]);
        assert!(format!("{b}").contains("; per-bin turbo ratios"));
        assert!(format!("{}", b.knobs()).contains("TURBOEDGE_BINS=36,35,34,0,0,0,0,32"));
        // all-zero bins encode as None
        cfg.cpu1.bins = Some([0; TURBO_BINS]);
        cfg.cpu2.bins = Some([0; TURBO_BINS]);
        assert_eq!(ParamBlock::encode(&cfg).cpu1.bins, [0; TURBO_BINS]);
        let back = ParamBlock::encode(&cfg).to_config();
        assert_eq!((back.cpu1.bins, back.cpu2.bins), (None, None));
    }

}
