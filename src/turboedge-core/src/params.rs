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
//! Version 6 blocks carried two sockets; version 7 generalises the block to
//! [`PARAM_SOCKETS`] slots — the driver enumerates packages at boot and
//! programs the ones that exist — and repacks the flags one nibble per
//! socket. v6 blocks still decode (as a two-slot view) so `dellimg params`
//! keeps reading drivers built before the extension, and `dellimg tune`
//! keeps rewriting them (their parameter section is physically 96 bytes, so
//! a v6 template is re-tuned as v6; `bake` a new driver for 8 slots).
//!
//! Layout (little-endian, 336 bytes, no padding):
//!
//! ```text
//! 0x00  magic    "TECF"
//! 0x04  version  u16 = 7
//! 0x06  size     u16 = 336
//! 0x08  flags    u32  one nibble per socket k (0-based): bit 4k+0 turbo
//!                    unlock, 4k+1 OC lock, 4k+2 SVID/FIVR-bug disable
//!                    (rides on that socket's VCCIN command), 4k+3 the
//!                    socket mirrors socket 1 ("same")
//! 0x0C  beep     u16  PIT divisor of the completion beep, 0 = silent
//! 0x0E  checksum u16  sum of every byte of the block with this field zero
//! 0x10  cpu[0]   CpuParams (40 bytes: offsets, VCCIN, uncore window,
//! 0x38  cpu[1]            requested core / ring ratio (0 = the fused
//! 0x60  cpu[2]            maximum), the 18 per-core-count turbo bins
//! ...                     (0 = the core / ring default), 4 reserved bytes)
//! 0x140 cpu[7]
//! ```

use core::fmt;

use crate::{BeepTone, Config, CpuConfig, SocketError, SOCKETS, TURBO_BINS};

pub const PARAM_MAGIC: [u8; 4] = *b"TECF";
pub const PARAM_VERSION: u16 = 7;
/// Slots in a version-7 block: the driver programs the packages it finds,
/// up to this many (a 2-socket machine simply has slots 3.. absent).
pub const PARAM_SOCKETS: usize = SOCKETS;
pub const PARAM_SIZE: usize = 16 + 40 * PARAM_SOCKETS;
/// The version-6 block: two sockets, a flat flag word, 96 bytes.
pub const PARAM_VERSION_V6: u16 = 6;
pub const PARAM_SIZE_V6: usize = 96;

/// One nibble per socket.
pub mod flags {
    pub const fn turbo(k: usize) -> u32 {
        1 << (4 * k)
    }
    pub const fn lock(k: usize) -> u32 {
        1 << (4 * k + 1)
    }
    pub const fn svid(k: usize) -> u32 {
        1 << (4 * k + 2)
    }
    /// The socket mirrors socket 1.
    pub const fn same(k: usize) -> u32 {
        1 << (4 * k + 3)
    }

    /// Version-6 flag word (kept for decoding old blocks).
    pub mod v6 {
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
    /// Four bytes so `repr(C)` needs no implicit padding (36 + 4 = 40, a
    /// multiple of the struct's alignment): padding bytes would otherwise be
    /// garbage on a runtime `encode` and zero in a const one, making a
    /// runtime-tuned block differ from a compiled one.
    pub reserved: [u8; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParamBlock {
    pub magic: [u8; 4],
    /// 7 for a real v7 block; 6 marks a view decoded from a v6 block (such a
    /// view cannot be serialised as v7 — use [`ParamBlock::encode_v6`]).
    pub version: u16,
    /// 336 (96 for a v6 view).
    pub size: u16,
    pub flags: u32,
    /// PIT divisor of the completion beep, 0 = silent.
    pub beep_divisor: u16,
    /// Sum of every other byte of the block, little-endian.
    pub checksum: u16,
    pub cpu: [CpuParams; PARAM_SOCKETS],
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
    let mut i = 0;
    while i < 4 {
        acc += c.reserved[i] as u32;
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

const fn bins_eq(a: &[u8; TURBO_BINS], b: &[u8; TURBO_BINS]) -> bool {
    let mut i = 0;
    while i < TURBO_BINS {
        if a[i] != b[i] {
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

const fn opt_u8_ratio_eq(a: Option<u8>, b: Option<u8>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => x == y,
        _ => false,
    }
}

const fn cpu_bins(c: &CpuConfig) -> [u8; TURBO_BINS] {
    match c.bins {
        Some(b) => b,
        None => [0; TURBO_BINS],
    }
}

const fn cpu_config_eq(a: &CpuConfig, b: &CpuConfig) -> bool {
    a.core_mv == b.core_mv
        && a.cache_mv == b.cache_mv
        && a.sa_mv == b.sa_mv
        && opt_u16_eq(a.vccin_mv, b.vccin_mv)
        && a.svid_disable == b.svid_disable
        && opt_uncore_eq(a.uncore, b.uncore)
        && opt_u8_ratio_eq(a.core_ratio, b.core_ratio)
        && opt_u8_ratio_eq(a.ring_ratio, b.ring_ratio)
        && bins_eq(&cpu_bins(a), &cpu_bins(b))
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
        // compress the 18 lanes into change points: "1c 36, 2c 35, 3..4c 34"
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

    /// The SVID flag is not part of the per-socket record: it is one knob per
    /// socket and travels in the block flags.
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
            reserved: [0; 4],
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

/// How many sockets a block describes: 2 for a v6 view, [`PARAM_SOCKETS`]
/// for a real v7 block. The driver itself just programs the packages it finds.
pub const fn socket_count(b: &ParamBlock) -> usize {
    if b.version == PARAM_VERSION_V6 {
        2
    } else {
        PARAM_SOCKETS
    }
}

impl ParamBlock {
    /// Serialise a configuration as a version-7 block. Sockets whose record
    /// equals socket 1's get the "same" bit (decode round-trips this).
    pub const fn encode(cfg: &Config) -> ParamBlock {
        let mut b = ParamBlock {
            magic: PARAM_MAGIC,
            version: PARAM_VERSION,
            size: PARAM_SIZE as u16,
            flags: 0,
            beep_divisor: 0,
            checksum: 0,
            cpu: [
                CpuParams::from_config(&cfg.cpus[0]),
                CpuParams::from_config(&cfg.cpus[1]),
                CpuParams::from_config(&cfg.cpus[2]),
                CpuParams::from_config(&cfg.cpus[3]),
                CpuParams::from_config(&cfg.cpus[4]),
                CpuParams::from_config(&cfg.cpus[5]),
                CpuParams::from_config(&cfg.cpus[6]),
                CpuParams::from_config(&cfg.cpus[7]),
            ],
        };
        let mut k = 0;
        loop {
            if k == PARAM_SOCKETS {
                break;
            }
            if cfg.turbo[k] {
                b.flags |= flags::turbo(k);
            }
            if cfg.lock[k] {
                b.flags |= flags::lock(k);
            }
            if cfg.cpus[k].svid_disable {
                b.flags |= flags::svid(k);
            }
            k += 1;
        }
        let mut k = 1;
        loop {
            if k == PARAM_SOCKETS {
                break;
            }
            if cpu_config_eq(&cfg.cpus[k], &cfg.cpus[0]) {
                b.flags |= flags::same(k);
            }
            k += 1;
        }
        if let Some(tone) = cfg.beep {
            b.beep_divisor = tone.divisor();
        }
        b.checksum = b.checksum_value();
        b
    }

    /// The 96 on-image bytes of a version-6 block carrying sockets 1 and 2 of
    /// this configuration (the other slots are a v7 concept). Only meant for
    /// `dellimg tune` rewriting a v6 template in place.
    pub fn encode_v6(cfg: &Config) -> [u8; PARAM_SIZE_V6] {
        let mut f: u32 = 0;
        if cfg.turbo[0] {
            f |= flags::v6::TURBO_UNLOCK;
        }
        if cfg.lock[0] {
            f |= flags::v6::OC_LOCK;
        }
        if cfg.cpus[0].svid_disable {
            f |= flags::v6::SVID_DISABLE;
        }
        if cfg.cpus[1].svid_disable {
            f |= flags::v6::SVID_DISABLE_CPU2;
        }
        if cfg.turbo[1] {
            f |= flags::v6::TURBO_UNLOCK_CPU2;
        }
        if cfg.lock[1] {
            f |= flags::v6::OC_LOCK_CPU2;
        }
        if cpu_config_eq(&cfg.cpus[1], &cfg.cpus[0]) {
            f |= flags::v6::CPU2_SAME;
        }
        let beep = match cfg.beep {
            Some(tone) => tone.divisor(),
            None => 0,
        };
        let c1 = CpuParams::from_config(&cfg.cpus[0]);
        let c2 = CpuParams::from_config(&cfg.cpus[1]);
        let mut sum = sum_magic(0, &PARAM_MAGIC);
        sum = sum16(sum, PARAM_VERSION_V6);
        sum = sum16(sum, PARAM_SIZE_V6 as u16);
        sum = sum32(sum, f);
        sum = sum16(sum, beep);
        sum = sum_cpu(sum, &c1);
        let checksum = (sum_cpu(sum, &c2) & 0xFFFF) as u16;
        let mut out = [0u8; PARAM_SIZE_V6];
        out[..4].copy_from_slice(&PARAM_MAGIC);
        out[4..6].copy_from_slice(&PARAM_VERSION_V6.to_le_bytes());
        out[6..8].copy_from_slice(&(PARAM_SIZE_V6 as u16).to_le_bytes());
        out[8..12].copy_from_slice(&f.to_le_bytes());
        out[12..14].copy_from_slice(&beep.to_le_bytes());
        out[14..16].copy_from_slice(&checksum.to_le_bytes());
        wr_cpu(&mut out, 16, &c1);
        wr_cpu(&mut out, 16 + 40, &c2);
        out
    }

    /// Sum of every byte of the v7 block with the checksum field itself zeroed.
    pub const fn checksum_value(self) -> u16 {
        let mut b = self;
        b.checksum = 0;
        let s = sum_magic(0, &b.magic);
        let s = sum16(s, b.version);
        let s = sum16(s, b.size);
        let s = sum32(s, b.flags);
        let s = sum16(s, b.beep_divisor);
        let mut acc = s;
        let mut k = 0;
        loop {
            if k == PARAM_SOCKETS {
                break;
            }
            acc = sum_cpu(acc, &b.cpu[k]);
            k += 1;
        }
        (acc & 0xFFFF) as u16
    }

    /// A version-7 block that the driver will run (a decoded v6 view is not).
    pub const fn is_valid(self) -> bool {
        magic_eq(&self.magic, &PARAM_MAGIC)
            && self.version == PARAM_VERSION
            && self.size == PARAM_SIZE as u16
            && self.checksum == self.checksum_value()
    }

    /// The socket's SVID/FIVR-bug bit.
    pub const fn svid(&self, k: usize) -> bool {
        self.flags & flags::svid(k) != 0
    }

    /// Parse the block from `bytes` (little-endian host). Accepts version 7
    /// (336 bytes) and version 6 (96 bytes, returned as a two-slot view with
    /// `version == 6`); anything else is an error.
    pub fn decode(bytes: &[u8]) -> Result<ParamBlock, ParamError> {
        if bytes.len() < 6 {
            return Err(ParamError::TooShort(bytes.len()));
        }
        let version = u16::from_le_bytes([bytes[4], bytes[5]]);
        match version {
            PARAM_VERSION => Self::decode_v7(bytes),
            PARAM_VERSION_V6 => Self::decode_v6(bytes),
            v => Err(ParamError::BadVersion(v)),
        }
    }

    fn cpu_at(bytes: &[u8], o: usize) -> CpuParams {
        let rd32 = |o: usize| i32::from_le_bytes(bytes[o..o + 4].try_into().unwrap());
        let rd16 = |o: usize| u16::from_le_bytes([bytes[o], bytes[o + 1]]);
        CpuParams {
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
            reserved: [bytes[o + 36], bytes[o + 37], bytes[o + 38], bytes[o + 39]],
        }
    }

    fn decode_v7(bytes: &[u8]) -> Result<ParamBlock, ParamError> {
        if bytes.len() < PARAM_SIZE {
            return Err(ParamError::TooShort(bytes.len()));
        }
        let magic = [bytes[0], bytes[1], bytes[2], bytes[3]];
        let size = u16::from_le_bytes([bytes[6], bytes[7]]);
        if !magic_eq(&magic, &PARAM_MAGIC) {
            return Err(ParamError::BadMagic(magic));
        }
        if size != PARAM_SIZE as u16 {
            return Err(ParamError::BadSize(size));
        }
        let mut b = ParamBlock {
            magic: PARAM_MAGIC,
            version: PARAM_VERSION,
            size,
            flags: u32::from_le_bytes(bytes[8..12].try_into().unwrap()),
            beep_divisor: u16::from_le_bytes([bytes[12], bytes[13]]),
            checksum: u16::from_le_bytes([bytes[14], bytes[15]]),
            cpu: [CpuParams::from_config(&CpuConfig::IDENTITY); PARAM_SOCKETS],
        };
        let mut k = 0;
        while k < PARAM_SOCKETS {
            b.cpu[k] = Self::cpu_at(bytes, 16 + 40 * k);
            k += 1;
        }
        if b.checksum != b.checksum_value() {
            return Err(ParamError::BadChecksum(b.checksum, b.checksum_value()));
        }
        Ok(b)
    }

    fn decode_v6(bytes: &[u8]) -> Result<ParamBlock, ParamError> {
        if bytes.len() < PARAM_SIZE_V6 {
            return Err(ParamError::TooShort(bytes.len()));
        }
        let magic = [bytes[0], bytes[1], bytes[2], bytes[3]];
        let size = u16::from_le_bytes([bytes[6], bytes[7]]);
        let f = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
        let checksum = u16::from_le_bytes([bytes[14], bytes[15]]);
        if !magic_eq(&magic, &PARAM_MAGIC) {
            return Err(ParamError::BadMagic(magic));
        }
        if size != PARAM_SIZE_V6 as u16 {
            return Err(ParamError::BadSize(size));
        }
        // checksum over the raw 96 bytes, field zeroed
        let mut sum = 0u32;
        let mut i = 0;
        while i < PARAM_SIZE_V6 {
            if i != 14 && i != 15 {
                sum += bytes[i] as u32;
            }
            i += 1;
        }
        let want = (sum & 0xFFFF) as u16;
        if checksum != want {
            return Err(ParamError::BadChecksum(checksum, want));
        }
        let mut b = ParamBlock {
            magic: PARAM_MAGIC,
            version: PARAM_VERSION_V6,
            size: PARAM_SIZE_V6 as u16,
            flags: 0,
            beep_divisor: u16::from_le_bytes([bytes[12], bytes[13]]),
            checksum,
            cpu: [CpuParams::from_config(&CpuConfig::IDENTITY); PARAM_SOCKETS],
        };
        b.cpu[0] = Self::cpu_at(bytes, 16);
        b.cpu[1] = Self::cpu_at(bytes, 56);
        if f & flags::v6::TURBO_UNLOCK != 0 {
            b.flags |= flags::turbo(0);
        }
        if f & flags::v6::OC_LOCK != 0 {
            b.flags |= flags::lock(0);
        }
        if f & flags::v6::SVID_DISABLE != 0 {
            b.flags |= flags::svid(0);
        }
        if f & flags::v6::TURBO_UNLOCK_CPU2 != 0 {
            b.flags |= flags::turbo(1);
        }
        if f & flags::v6::OC_LOCK_CPU2 != 0 {
            b.flags |= flags::lock(1);
        }
        if f & flags::v6::SVID_DISABLE_CPU2 != 0 {
            b.flags |= flags::svid(1);
        }
        if f & flags::v6::CPU2_SAME != 0 {
            b.flags |= flags::same(1);
        }
        Ok(b)
    }

    /// The configuration this block describes (values as encoded; run
    /// [`ParamBlock::validate`] on the result for range checking).
    pub const fn to_config(self) -> Config {
        // The SVID flag rides on the VCCIN command: a socket without a VCCIN
        // has nothing for it to ride on, whatever the flag says.
        let mut cfg = Config {
            cpus: [
                self.cpu[0].to_config(self.svid(0) && self.cpu[0].vccin_mv != 0),
                self.cpu[1].to_config(self.svid(1) && self.cpu[1].vccin_mv != 0),
                self.cpu[2].to_config(self.svid(2) && self.cpu[2].vccin_mv != 0),
                self.cpu[3].to_config(self.svid(3) && self.cpu[3].vccin_mv != 0),
                self.cpu[4].to_config(self.svid(4) && self.cpu[4].vccin_mv != 0),
                self.cpu[5].to_config(self.svid(5) && self.cpu[5].vccin_mv != 0),
                self.cpu[6].to_config(self.svid(6) && self.cpu[6].vccin_mv != 0),
                self.cpu[7].to_config(self.svid(7) && self.cpu[7].vccin_mv != 0),
            ],
            turbo: [
                self.flags & flags::turbo(0) != 0,
                self.flags & flags::turbo(1) != 0,
                self.flags & flags::turbo(2) != 0,
                self.flags & flags::turbo(3) != 0,
                self.flags & flags::turbo(4) != 0,
                self.flags & flags::turbo(5) != 0,
                self.flags & flags::turbo(6) != 0,
                self.flags & flags::turbo(7) != 0,
            ],
            lock: [
                self.flags & flags::lock(0) != 0,
                self.flags & flags::lock(1) != 0,
                self.flags & flags::lock(2) != 0,
                self.flags & flags::lock(3) != 0,
                self.flags & flags::lock(4) != 0,
                self.flags & flags::lock(5) != 0,
                self.flags & flags::lock(6) != 0,
                self.flags & flags::lock(7) != 0,
            ],
            beep: match self.beep_divisor {
                4000 => Some(BeepTone::Low),
                1000 => Some(BeepTone::Medium),
                256 => Some(BeepTone::High),
                _ => None,
            },
        };
        // sockets flagged "same" decode as socket 1's record
        let mut k = 1;
        loop {
            if k == PARAM_SOCKETS {
                break;
            }
            if self.flags & flags::same(k) != 0 {
                cfg.cpus[k] = cfg.cpus[0];
            }
            k += 1;
        }
        cfg
    }

    /// Range-check the described configuration (all slots, when not "same").
    pub fn validate(self) -> Result<(), SocketError> {
        self.to_config().validate()
    }

    /// View printing the `build.rs` environment knobs reproducing exactly
    /// this driver: `format!("{}", block.knobs())`.
    pub const fn knobs(&self) -> Knobs<'_> {
        Knobs(self)
    }
}

impl Config {
    /// Range-check every socket, naming the slot on error.
    pub fn validate(&self) -> Result<(), SocketError> {
        for (k, c) in self.cpus.iter().enumerate() {
            c.validate().map_err(|e| SocketError(k + 1, e))?;
        }
        Ok(())
    }
}

fn wr_cpu(out: &mut [u8], o: usize, c: &CpuParams) {
    out[o..o + 4].copy_from_slice(&c.core_mv.to_le_bytes());
    out[o + 4..o + 8].copy_from_slice(&c.cache_mv.to_le_bytes());
    out[o + 8..o + 12].copy_from_slice(&c.sa_mv.to_le_bytes());
    out[o + 12..o + 14].copy_from_slice(&c.vccin_mv.to_le_bytes());
    out[o + 14] = c.uncore_min;
    out[o + 15] = c.uncore_max;
    out[o + 16] = c.core_ratio;
    out[o + 17] = c.ring_ratio;
    out[o + 18..o + 18 + TURBO_BINS].copy_from_slice(&c.bins);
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
        let sockets = socket_count(self);
        writeln!(f, "CPU1: {}", CpuLine(self.cpu[0], self.svid(0)))?;
        // the trailing sockets, compressed when they all say the same thing
        let mut k = 1;
        while k < sockets {
            let kind = if self.flags & flags::same(k) != 0 {
                Some("same as CPU1")
            } else if self.cpu[k].is_identity() {
                Some("untouched (off)")
            } else {
                None
            };
            match kind {
                None => {
                    writeln!(f, "CPU{}: {}", k + 1, CpuLine(self.cpu[k], self.svid(k)))?;
                    k += 1;
                }
                Some(kind) => {
                    let start = k;
                    while k < sockets {
                        let this = if self.flags & flags::same(k) != 0 {
                            "same as CPU1"
                        } else if self.cpu[k].is_identity() {
                            "untouched (off)"
                        } else {
                            break;
                        };
                        if this != kind {
                            break;
                        }
                        k += 1;
                    }
                    if k == start + 1 {
                        writeln!(f, "CPU{}: {kind}", start + 1)?;
                    } else {
                        writeln!(f, "CPU{}..CPU{}: {kind}", start + 1, k)?;
                    }
                }
            }
        }
        // turbo / lock summary: socket 1 inline, suffixes where a socket
        // differs, compressed into runs ("CPU2..CPU5 turbo off")
        write!(
            f,
            "turbo unlock {}, OC lock {}, beep {}",
            onoff(self.flags & flags::turbo(0) != 0),
            onoff(self.flags & flags::lock(0) != 0),
            beep_name(self.beep_divisor)
        )?;
        let mut state = [false; PARAM_SOCKETS];
        let mut k = 0;
        while k < sockets {
            state[k] = self.flags & flags::turbo(k) != 0;
            k += 1;
        }
        write_switch_runs(f, &state, sockets, state[0], "turbo")?;
        let mut k = 0;
        while k < sockets {
            state[k] = self.flags & flags::lock(k) != 0;
            k += 1;
        }
        write_switch_runs(f, &state, sockets, state[0], "lock")
    }
}

/// The sockets whose switch state differs from the first socket's, as
/// compressed runs: `; CPU2..CPU5 turbo off` / `; CPU7 turbo on`.
fn write_switch_runs(
    f: &mut fmt::Formatter<'_>,
    state: &[bool; PARAM_SOCKETS],
    sockets: usize,
    base: bool,
    what: &str,
) -> fmt::Result {
    let mut k = 1;
    while k < sockets {
        if state[k] == base {
            k += 1;
            continue;
        }
        let run_state = state[k];
        let start = k;
        while k < sockets && state[k] == run_state && state[k] != base {
            k += 1;
        }
        if k == start + 1 {
            write!(f, "; CPU{} {what} {}", start + 1, onoff(run_state))?;
        } else {
            write!(f, "; CPU{}..CPU{} {what} {}", start + 1, k, onoff(run_state))?;
        }
    }
    Ok(())
}

struct CpuLine(CpuParams, bool);

impl fmt::Display for CpuLine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_cpu(f, &self.0, self.1)
    }
}

/// One `TURBOEDGE_*` field name: `TURBOEDGE_<name>` for socket 1,
/// `TURBOEDGE_CPU<n>_<name>` for the rest (no allocation: plain fmt).
fn env_field(f: &mut fmt::Formatter<'_>, socket1: bool, n: usize, name: &str) -> fmt::Result {
    if socket1 {
        write!(f, " TURBOEDGE_{name}")
    } else {
        write!(f, " TURBOEDGE_CPU{n}_{name}")
    }
}

fn write_env_cpu(f: &mut fmt::Formatter<'_>, socket1: bool, n: usize, c: &CpuParams) -> fmt::Result {
    env_field(f, socket1, n, "CORE_MV")?;
    write!(f, "={}", c.core_mv)?;
    env_field(f, socket1, n, "CACHE_MV")?;
    write!(f, "={}", c.cache_mv)?;
    env_field(f, socket1, n, "SA_MV")?;
    write!(f, "={}", c.sa_mv)?;
    env_field(f, socket1, n, "VCCIN_MV")?;
    write!(f, "=")?;
    if c.vccin_mv != 0 {
        write!(f, "{}", c.vccin_mv)?;
    } else {
        write!(f, "none")?;
    }
    env_field(f, socket1, n, "UNCORE_MIN")?;
    write!(f, "=")?;
    if c.uncore_min != 0 {
        write!(f, "{}", c.uncore_min)?;
    } else {
        write!(f, "none")?;
    }
    env_field(f, socket1, n, "UNCORE_MAX")?;
    write!(f, "=")?;
    if c.uncore_max != 0 {
        write!(f, "{}", c.uncore_max)?;
    } else {
        write!(f, "none")?;
    }
    env_field(f, socket1, n, "RATIO")?;
    write!(f, "=")?;
    if c.core_ratio != 0 {
        write!(f, "{}", c.core_ratio)?;
    } else {
        write!(f, "none")?;
    }
    env_field(f, socket1, n, "RING")?;
    write!(f, "=")?;
    if c.ring_ratio != 0 {
        write!(f, "{}", c.ring_ratio)?;
    } else {
        write!(f, "none")?;
    }
    env_field(f, socket1, n, "BINS")?;
    write!(f, "=")?;
    if bins_are_zero(&c.bins) {
        write!(f, "none")
    } else {
        let mut first = true;
        let mut i = 0;
        while i < TURBO_BINS {
            if !first {
                write!(f, ",")?;
            }
            first = false;
            write!(f, "{}", c.bins[i])?;
            i += 1;
        }
        Ok(())
    }
}

/// Environment-knob rendering of a [`ParamBlock`] (see [`ParamBlock::knobs`]).
pub struct Knobs<'a>(pub &'a ParamBlock);

impl fmt::Display for Knobs<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let b = self.0;
        let sockets = socket_count(b);
        write_env_cpu(f, true, 1, &b.cpu[0])?;
        write!(f, " TURBOEDGE_SVID={}", onoff(b.svid(0)))?;
        let mut k = 1;
        while k < sockets {
            write!(f, " TURBOEDGE_CPU{}=", k + 1)?;
            if b.flags & flags::same(k) != 0 {
                write!(f, "same")?;
            } else if b.cpu[k].is_identity() {
                write!(f, "off")?;
            } else {
                write!(f, "custom")?;
            }
            write!(f, " TURBOEDGE_SVID{}=", k + 1)?;
            if b.svid(k) == b.svid(0) {
                write!(f, "all")?;
            } else {
                write!(f, "{}", onoff(b.svid(k)))?;
            }
            write!(f, " TURBOEDGE_TURBO{}=", k + 1)?;
            if (b.flags & flags::turbo(k) != 0) == (b.flags & flags::turbo(0) != 0) {
                write!(f, "all")?;
            } else {
                write!(f, "{}", onoff(b.flags & flags::turbo(k) != 0))?;
            }
            write!(f, " TURBOEDGE_OC_LOCK{}=", k + 1)?;
            if (b.flags & flags::lock(k) != 0) == (b.flags & flags::lock(0) != 0) {
                write!(f, "all")?;
            } else {
                write!(f, "{}", onoff(b.flags & flags::lock(k) != 0))?;
            }
            // a custom socket also needs its values spelled out
            if b.flags & flags::same(k) == 0 && !b.cpu[k].is_identity() {
                write_env_cpu(f, false, k + 1, &b.cpu[k])?;
            }
            k += 1;
        }
        let beep = match b.beep_divisor {
            1000 => "med",
            other => beep_name(other),
        };
        write!(f, " TURBOEDGE_BEEP={}", beep)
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

    /// The validated R630 preset, generalised to every slot the machine has.
    const R630: Config = Config {
        cpus: [R630_CPU; SOCKETS],
        turbo: [true; SOCKETS],
        lock: [true; SOCKETS],
        beep: None,
    };

    /// The preset as a v6-era build carried it: two sockets.
    fn r630_two() -> Config {
        Config { cpus: [R630_CPU, R630_CPU, CpuConfig::IDENTITY, CpuConfig::IDENTITY, CpuConfig::IDENTITY, CpuConfig::IDENTITY, CpuConfig::IDENTITY, CpuConfig::IDENTITY], ..R630 }
    }

    #[test]
    fn validated_preset_round_trips() {
        let b = ParamBlock::encode(&R630);
        assert!(b.is_valid());
        assert_eq!(b.flags & flags::same(1), flags::same(1));
        assert_eq!(b.flags & flags::same(7), flags::same(7));
        assert_eq!(b.cpu[0].vccin_mv, 1800);
        assert!(b.svid(0) && b.svid(1));
        assert_eq!(ParamBlock::decode(&bytes_of(&b)), Ok(b));
        assert_eq!(ParamBlock::decode(&bytes_of(&b)).unwrap().to_config(), R630);
        // a preset whose trailing sockets are merely "same" decodes equal too
        let mut two = R630;
        two.cpus = [R630_CPU, R630_CPU, R630_CPU, R630_CPU, R630_CPU, R630_CPU, R630_CPU, R630_CPU];
        assert_eq!(ParamBlock::encode(&two).to_config(), R630);
        let _ = r630_two();
    }

    #[test]
    fn every_knob_round_trips() {
        let mut cfg = R630;
        cfg.cpus[0] = CpuConfig {
            core_mv: -150,
            cache_mv: -50,
            sa_mv: 30,
            vccin_mv: Some(1850),
            svid_disable: false,
            uncore: Some((12, 33)),
            core_ratio: None,
            ring_ratio: None,
            bins: None,
        };
        cfg.cpus[1] = CpuConfig::IDENTITY;
        cfg.turbo[0] = false;
        cfg.lock[1] = false;
        cfg.turbo[2] = false;
        cfg.lock[3] = false;
        cfg.beep = Some(BeepTone::High);
        let b = ParamBlock::encode(&cfg);
        assert_eq!(b.flags & flags::turbo(0), 0);
        assert_eq!(b.flags & flags::lock(0), flags::lock(0));
        assert_eq!(b.beep_divisor, 256);
        assert_eq!((b.cpu[0].uncore_min, b.cpu[0].uncore_max), (12, 33));
        assert!(!b.svid(0));
        assert_eq!(ParamBlock::decode(&bytes_of(&b)).unwrap().to_config(), cfg);
        assert!(ParamBlock::decode(&bytes_of(&b)).unwrap().validate().is_ok());
    }

    #[test]
    fn sockets_have_own_turbo_and_lock() {
        let mut cfg = R630;
        cfg.turbo[1] = false;
        cfg.lock[1] = false;
        let b = ParamBlock::encode(&cfg);
        assert!(b.is_valid());
        assert!(format!("{b}").contains("beep off; CPU2 turbo off; CPU2 lock off"));
        assert!(format!("{b}").contains("CPU2..CPU8: same as CPU1"));
        assert!(format!("{}", b.knobs()).contains(
            "TURBOEDGE_CPU2=same TURBOEDGE_SVID2=all TURBOEDGE_TURBO2=off TURBOEDGE_OC_LOCK2=off"
        ));
        assert_eq!(b.to_config(), cfg);
    }

    #[test]
    fn corrupted_block_is_rejected() {
        let good = ParamBlock::encode(&R630);
        let mut raw = bytes_of(&good);
        raw[16] ^= 0x01; // cpu[0].core_mv low byte
        assert!(matches!(ParamBlock::decode(&raw), Err(ParamError::BadChecksum(_, _))));
        // A block edited *and* re-checksummed is a different, valid configuration.
        let mut edited = good;
        edited.cpu[0].core_mv = -24;
        edited.checksum = edited.checksum_value();
        assert_eq!(ParamBlock::decode(&bytes_of(&edited)).unwrap().cpu[0].core_mv, -24);
        assert_ne!(edited.checksum_value(), good.checksum_value());
    }

    #[test]
    fn layout_is_the_documented_one() {
        let raw = bytes_of(&ParamBlock::encode(&R630));
        assert_eq!(&raw[..4], b"TECF");
        assert_eq!(&raw[4..8], &[7, 0, 80, 1]); // u16 336 little-endian
        assert_eq!(PARAM_SIZE, 336);
        // cpu[0].core_mv = -25 at 0x10, cpu[1].core_mv at 0x38, cpu[7] at 0x140
        assert_eq!(&raw[0x10..0x14], &(-25i32).to_le_bytes());
        assert_eq!(&raw[0x38..0x3C], &(-25i32).to_le_bytes());
        assert_eq!(&raw[0x128..0x12C], &(-25i32).to_le_bytes()); // cpu[7].core_mv = 16 + 40*7
        assert_eq!(&raw[0x20..0x22], &[0, 0]); // cpu[0] ratio bytes: fused maximum
        assert!(raw[0x22..0x34].iter().all(|&b| b == 0)); // cpu[0] bins: defaults only
        assert_eq!(raw[0x34..0x38], [0, 0, 0, 0]); // reserved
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
    fn reserved_bytes_are_covered_by_the_checksum() {
        let b = ParamBlock::encode(&R630);
        let mut raw = bytes_of(&b);
        raw[0x37] = 1; // cpu[0].reserved[3]
        assert!(matches!(ParamBlock::decode(&raw), Err(ParamError::BadChecksum(..))));
        let mut p = b;
        p.cpu[0].reserved[3] = 1;
        p.checksum = p.checksum_value();
        let decoded = ParamBlock::decode(&bytes_of(&p)).unwrap();
        assert_eq!(decoded.cpu[0].reserved[3], 1);
        assert!(format!("{decoded}").contains("core -25 mV"));
    }

    #[test]
    fn text_forms() {
        let b = ParamBlock::encode(&R630);
        assert_eq!(
            format!("{b}"),
            "CPU1: core -25 mV, cache 0 mV, SA 0 mV; VCCIN 1800 mV (SVID disable on); uncore untouched\n\
             CPU2..CPU8: same as CPU1\n\
             turbo unlock on, OC lock on, beep off"
        );
        assert_eq!(
            format!("{}", b.knobs()),
            " TURBOEDGE_CORE_MV=-25 TURBOEDGE_CACHE_MV=0 TURBOEDGE_SA_MV=0 TURBOEDGE_VCCIN_MV=1800 \
             TURBOEDGE_UNCORE_MIN=none TURBOEDGE_UNCORE_MAX=none TURBOEDGE_RATIO=none TURBOEDGE_RING=none TURBOEDGE_BINS=none \
             TURBOEDGE_SVID=on \
             TURBOEDGE_CPU2=same TURBOEDGE_SVID2=all TURBOEDGE_TURBO2=all TURBOEDGE_OC_LOCK2=all \
             TURBOEDGE_CPU3=same TURBOEDGE_SVID3=all TURBOEDGE_TURBO3=all TURBOEDGE_OC_LOCK3=all \
             TURBOEDGE_CPU4=same TURBOEDGE_SVID4=all TURBOEDGE_TURBO4=all TURBOEDGE_OC_LOCK4=all \
             TURBOEDGE_CPU5=same TURBOEDGE_SVID5=all TURBOEDGE_TURBO5=all TURBOEDGE_OC_LOCK5=all \
             TURBOEDGE_CPU6=same TURBOEDGE_SVID6=all TURBOEDGE_TURBO6=all TURBOEDGE_OC_LOCK6=all \
             TURBOEDGE_CPU7=same TURBOEDGE_SVID7=all TURBOEDGE_TURBO7=all TURBOEDGE_OC_LOCK7=all \
             TURBOEDGE_CPU8=same TURBOEDGE_SVID8=all TURBOEDGE_TURBO8=all TURBOEDGE_OC_LOCK8=all \
             TURBOEDGE_BEEP=off"
        );
        let mut other = b;
        other.cpu[1] = CpuParams::from_config(&CpuConfig::IDENTITY);
        // socket 2's bits clear and its "same" bit too; sockets 3..8 stay "same"
        other.flags = flags::lock(0) | flags::svid(0) | (flags::same(2) | flags::same(3) | flags::same(4) | flags::same(5) | flags::same(6) | flags::same(7));
        other.beep_divisor = 1000;
        other.checksum = other.checksum_value();
        assert_eq!(
            format!("{other}"),
            "CPU1: core -25 mV, cache 0 mV, SA 0 mV; VCCIN 1800 mV (SVID disable on); uncore untouched\n\
             CPU2: untouched (off)\n\
             CPU3..CPU8: same as CPU1\n\
             turbo unlock off, OC lock on, beep medium; CPU2..CPU8 lock off"
        );
        assert!(format!("{}", other.knobs()).contains("TURBOEDGE_SVID2=off "));
    }

    #[test]
    fn second_socket_on_its_own() {
        let mut cfg = R630;
        cfg.cpus[1] = CpuConfig { core_mv: -40, cache_mv: -10, sa_mv: 0, vccin_mv: None, svid_disable: false, uncore: Some((12, 30)), core_ratio: None, ring_ratio: None, bins: None };
        cfg.turbo[2] = false; // a third socket on its own switches too
        let b = ParamBlock::encode(&cfg);
        assert!(b.is_valid());
        assert_eq!(b.flags & flags::same(1), 0);
        assert!(format!("{b}").contains("CPU2: core -40 mV, cache -10 mV"));
        assert!(format!("{b}").contains("; CPU3 turbo off"));
        let k2 = format!("{}", b.knobs());
        if !k2.contains("TURBOEDGE_CPU2=custom TURBOEDGE_SVID2=off TURBOEDGE_TURBO2=all TURBOEDGE_OC_LOCK2=all") {
            panic!("knobs around the mode flags: {k2}");
        }
        assert!(
            k2.contains("TURBOEDGE_CPU2_CORE_MV=-40 TURBOEDGE_CPU2_CACHE_MV=-10 TURBOEDGE_CPU2_SA_MV=0 TURBOEDGE_CPU2_VCCIN_MV=none TURBOEDGE_CPU2_UNCORE_MIN=12 TURBOEDGE_CPU2_UNCORE_MAX=30"),
            "knobs around the custom values: {k2}"
        );
        assert_eq!(b.to_config(), cfg);
    }

    #[test]
    fn v6_blocks_still_decode_as_two_socket_views() {
        // a v6 preset (two sockets, the rest untouched) as the old builds wrote it
        let mut cfg = r630_two();
        cfg.turbo = [true, true, false, false, false, false, false, false];
        cfg.lock = [true, true, false, false, false, false, false, false];
        let raw = ParamBlock::encode_v6(&cfg);
        assert_eq!(raw.len(), 96);
        let b = ParamBlock::decode(&raw).unwrap();
        assert_eq!(b.version, 6);
        assert_eq!(socket_count(&b), 2);
        assert!(b.cpu[2].is_identity());
        assert_eq!(b.to_config(), cfg);
        assert!(format!("{b}").contains("CPU2: same as CPU1"));
        assert!(!format!("{b}").contains("CPU3"));
        // ... and the round trip through encode_v6 gives the same bytes
        assert_eq!(ParamBlock::encode_v6(&b.to_config()), raw);
        // a corrupted v6 block is rejected
        let mut bad = raw;
        bad[16] ^= 0x01;
        assert!(ParamBlock::decode(&bad).is_err());
    }

    #[test]
    fn each_socket_carries_its_own_svid_bit() {
        let mut cfg = R630;
        cfg.cpus[1].svid_disable = false;
        let b = ParamBlock::encode(&cfg);
        assert!(b.svid(0) && !b.svid(1));
        let cfg2 = ParamBlock::decode(&bytes_of(&b)).unwrap().to_config();
        assert!(cfg2.cpus[0].svid_disable && !cfg2.cpus[1].svid_disable);
        assert!(format!("{b}").contains("CPU2: core -25 mV, cache 0 mV, SA 0 mV; VCCIN 1800 mV (SVID disable off)"));
        let k = format!("{}", b.knobs());
        assert!(k.contains("TURBOEDGE_SVID=on ") && k.contains(" TURBOEDGE_SVID2=off"));
        // setting the bit as well decodes as all-on
        let mut same = b;
        same.flags |= flags::svid(1);
        same.checksum = same.checksum_value();
        assert!(ParamBlock::decode(&bytes_of(&same)).unwrap().to_config().cpus[1].svid_disable);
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
        // All slots mirror socket 1: the "same" flag must be set and every
        // socket must decode with the bins.
        for c in cfg.cpus.iter_mut() {
            c.bins = Some(t);
        }
        let b = ParamBlock::encode(&cfg);
        assert!(b.is_valid());
        let back = ParamBlock::decode(&bytes_of(&b)).unwrap().to_config();
        assert_eq!(back.cpus[0].bins, Some(t));
        assert_eq!(back.cpus[1].bins, Some(t));
        assert_ne!(b.flags & flags::same(1), 0);
        // untouched bins stay 0 = default
        assert_eq!(b.cpu[0].bins[3..7], [0, 0, 0, 0]);
        assert!(format!("{b}").contains("; per-bin turbo ratios"));
        assert!(format!("{}", b.knobs()).contains("TURBOEDGE_BINS=36,35,34,0,0,0,0,32"));
        // all-zero bins encode as None
        cfg.cpus[0].bins = Some([0; TURBO_BINS]);
        assert_eq!(ParamBlock::encode(&cfg).cpu[0].bins, [0; TURBO_BINS]);
        let back = ParamBlock::encode(&cfg).to_config();
        assert_eq!(back.cpus[0].bins, None);
    }

    #[test]
    fn per_socket_ratio_ring_bins_are_not_collapsed_into_same() {
        let mut cfg = R630;
        let mut bins = [0u8; TURBO_BINS];
        bins[0] = 33;
        bins[17] = 29;
        cfg.cpus[1].core_ratio = Some(31);
        cfg.cpus[1].ring_ratio = Some(30);
        cfg.cpus[1].bins = Some(bins);

        let b = ParamBlock::encode(&cfg);
        assert_eq!(b.flags & flags::same(1), 0);
        assert_eq!(ParamBlock::decode(&bytes_of(&b)).unwrap().to_config(), cfg);
        assert_eq!(b.to_config().cpus[1].core_ratio, Some(31));
        assert_eq!(b.to_config().cpus[1].ring_ratio, Some(30));
        assert_eq!(b.to_config().cpus[1].bins, Some(bins));
    }
}
