//! TurboEdge UEFI Shell application — runtime Haswell-EP FIVR/turbo tuning
//! and diagnostics, no BIOS reflash required (beyond the one-time 306F2
//! microcode removal; see the repo README).
//!
//! Unlike the DXE driver, this runs from the UEFI Shell where the console is
//! fully initialized — printing here is safe and is the whole point.
//!
//! Command grammar (same vocabulary is planned for the future OS CLI):
//!
//!   turboedge                     diagnostics dump for every socket
//!   turboedge info                same as above
//!   turboedge apply <params...>   program sockets, e.g.
//!       turboedge apply core -30 vccin 1800 svid on uncore 12 33 turbo on lock on
//!   turboedge help
//!
//! Parameter keys (bare form applies to both sockets, `1`/`2` suffixes target
//! one): `core|cache|sa <mV>`, `vccin <mV|none>`, `svid on|off`,
//! `uncore <min> <max>|none` (8..63), `ratio|ring <n|none>` (all-core / ring
//! ratio instead of the fused maximum, 8..120), `bins <n,n,...|none>` (per-
//! active-core-count ratios, 1C..: 1..=18 comma-separated values in one
//! token, trailing bins inherit the last, 0 = default; the `svid`/`ratio`/
//! `ring`/`bins`/`turbo`/`lock` keys also take `1`/`2` suffixes), `turbo
//! on|off` (per-socket unlock), `lock on|off` (per-socket OC lock),
//! `beep low|med|high|off`.

#![no_std]
#![no_main]

use core::ffi::c_void;

use turboedge_core::arch::{cpuid_eax, pit_beep, rdmsr, wrmsr, wrmsr64};
use turboedge_core::{
    check_preconditions, program_steps, probe_steps, BeepTone, Caps, ConfigError, CpuConfig,
    MAX_STEPS, MSR_BIOS_SIGN_ID, MSR_FLEX_RATIO, MSR_OC_MAILBOX, MSR_TURBO_RATIO_ACTIVATION,
    MSR_TURBO_RATIO_LIMIT, MSR_TURBO_RATIO_LIMIT_SECONDARY, MSR_UNCORE_RATIO_LIMIT, OC_LOCK_BIT,
    PreconditionError, Step, STEP_PLACEHOLDER,
};

// ---------------------------------------------------------------------------
// Minimal UEFI ABI (verified offsets; see docs/ser8989-re.md)
// ---------------------------------------------------------------------------

type Handle = *mut c_void;
type Status = usize;
const EFI_SUCCESS: Status = 0;

#[repr(C)]
pub struct SystemTable {
    _hdr: [u8; 24],
    _firmware_vendor: *const u16,
    _firmware_revision: u32,
    _pad: u32,
    _console_in_handle: Handle,
    _con_in: *mut c_void,
    _console_out_handle: Handle,
    con_out: *mut c_void, // +0x40 — used here (Shell console exists)
    _standard_error_handle: Handle,
    _std_err: *mut c_void,
    _runtime_services: *mut c_void,
    boot_services: *mut c_void, // +0x60
}

const BS_HANDLE_PROTOCOL: usize = 0x98;
const BS_LOCATE_PROTOCOL: usize = 0x140;
const MP_GET_NUMBER_OF_PROCESSORS: usize = 0x00;
const MP_GET_PROCESSOR_INFO: usize = 0x08;
const MP_SWITCH_BSP: usize = 0x20;
const MP_WHO_AM_I: usize = 0x30;
const CONOUT_OUTPUT_STRING: usize = 0x08;

const MP_SERVICES_GUID: [u8; 16] = [
    0x05, 0xA6, 0xDD, 0x3F, 0x6E, 0xA7, 0x46, 0x4F, 0xAD, 0x29, 0x12, 0xF4, 0x53, 0x1B, 0x3D, 0x08,
];
/// 5B1B31A1-9562-11d2-8E3F-00A0C969723B
const LOADED_IMAGE_GUID: [u8; 16] = [
    0xA1, 0x31, 0x1B, 0x5B, 0x62, 0x95, 0xD2, 0x11, 0x8E, 0x3F, 0x00, 0xA0, 0xC9, 0x69, 0x72, 0x3B,
];

type HandleProtocolFn = unsafe extern "efiapi" fn(*mut c_void, *const u8, *mut *mut c_void) -> Status;
type LocateProtocolFn = unsafe extern "efiapi" fn(*const u8, *mut c_void, *mut *mut c_void) -> Status;
type GetNumberOfProcessorsFn = unsafe extern "efiapi" fn(*mut c_void, *mut usize, *mut usize) -> Status;
type GetProcessorInfoFn = unsafe extern "efiapi" fn(*mut c_void, usize, *mut ProcessorInfo) -> Status;
type SwitchBspFn = unsafe extern "efiapi" fn(*mut c_void, usize, u8) -> Status;
type WhoAmIFn = unsafe extern "efiapi" fn(*mut c_void, *mut usize) -> Status;
type OutputStringFn = unsafe extern "efiapi" fn(*mut c_void, *const u16) -> Status;

unsafe fn vfn(ptr: *mut c_void, offset: usize) -> *mut c_void {
    unsafe { *(ptr as *mut u8).add(offset).cast::<*mut c_void>() }
}

// ---------------------------------------------------------------------------
// Console output (ASCII-only writer into a fixed UTF-16 chunk)
// ---------------------------------------------------------------------------

struct Out {
    con_out: *mut c_void,
    buf: [u16; 128],
    len: usize,
}

impl Out {
    fn new(st: *mut SystemTable) -> Out {
        Out { con_out: unsafe { (*st).con_out }, buf: [0; 128], len: 0 }
    }

    fn push(&mut self, c: u8) {
        if self.len == self.buf.len() - 1 {
            self.flush();
        }
        self.buf[self.len] = c as u16;
        self.len += 1;
    }

    fn str(&mut self, s: &str) {
        for &b in s.as_bytes() {
            if b == b'\n' {
                self.push(b'\r');
            }
            self.push(b);
        }
    }

    fn u64_dec(&mut self, mut v: u64) {
        let mut tmp = [0u8; 20];
        let mut n = 0;
        loop {
            tmp[n] = b'0' + (v % 10) as u8;
            v /= 10;
            n += 1;
            if v == 0 {
                break;
            }
        }
        while n > 0 {
            n -= 1;
            self.push(tmp[n]);
        }
    }

    fn i32_dec(&mut self, v: i32) {
        if v < 0 {
            self.push(b'-');
            self.u64_dec((-v) as u64);
        } else {
            self.u64_dec(v as u64);
        }
    }

    fn hex(&mut self, digits: usize, mut v: u64) {
        const HEX: &[u8; 16] = b"0123456789ABCDEF";
        let mut tmp = [0u8; 16];
        for slot in tmp.iter_mut().take(digits) {
            *slot = HEX[(v & 0xF) as usize];
            v >>= 4;
        }
        for &d in &tmp[..digits] {
            self.push(d);
        }
        // the digits were produced low-first, tmp[..digits] now reads high-first
    }

    fn u32_hex(&mut self, v: u32) {
        self.hex(8, v as u64);
    }

    fn u64_hex(&mut self, v: u64) {
        self.hex(16, v);
    }

    fn flush(&mut self) {
        if self.len == 0 {
            return;
        }
        let f: OutputStringFn = unsafe { core::mem::transmute(vfn(self.con_out, CONOUT_OUTPUT_STRING)) };
        self.buf[self.len] = 0;
        unsafe { f(self.con_out, self.buf.as_ptr()) };
        self.len = 0;
    }
}

// ---------------------------------------------------------------------------
// MP services
// ---------------------------------------------------------------------------

/// `EFI_PROCESSOR_INFORMATION` — only the package number is of interest.
#[repr(C)]
struct ProcessorInfo {
    package: u32,
    _core: u32,
    _thread: u32,
    _pad: u32,
    _status: u64,
}

struct Mp {
    proto: *mut c_void,
}

impl Mp {
    fn locate(st: *mut SystemTable) -> Option<Mp> {
        let bs = unsafe { (*st).boot_services };
        let locate: LocateProtocolFn = unsafe { core::mem::transmute(vfn(bs, BS_LOCATE_PROTOCOL)) };
        let mut proto: *mut c_void = core::ptr::null_mut();
        let r = unsafe { locate(MP_SERVICES_GUID.as_ptr(), core::ptr::null_mut(), &mut proto) };
        if r == EFI_SUCCESS && !proto.is_null() { Some(Mp { proto }) } else { None }
    }

    fn number_of_processors(&self) -> usize {
        let f: GetNumberOfProcessorsFn =
            unsafe { core::mem::transmute(vfn(self.proto, MP_GET_NUMBER_OF_PROCESSORS)) };
        let (mut n, mut enabled) = (0usize, 0usize);
        if unsafe { f(self.proto, &mut n, &mut enabled) } == EFI_SUCCESS { n } else { 1 }
    }

    fn who_am_i(&self) -> usize {
        let f: WhoAmIFn = unsafe { core::mem::transmute(vfn(self.proto, MP_WHO_AM_I)) };
        let mut me = 0usize;
        if unsafe { f(self.proto, &mut me) } == EFI_SUCCESS { me } else { 0 }
    }

    fn switch_bsp(&self, processor: usize) -> bool {
        let f: SwitchBspFn = unsafe { core::mem::transmute(vfn(self.proto, MP_SWITCH_BSP)) };
        let r = unsafe { f(self.proto, processor, 1) };
        r == EFI_SUCCESS
    }

    /// The package of a processor index, or `None` when the firmware does
    /// not tell.
    fn package_of(&self, processor: usize) -> Option<usize> {
        let f: GetProcessorInfoFn = unsafe { core::mem::transmute(vfn(self.proto, MP_GET_PROCESSOR_INFO)) };
        let mut info = ProcessorInfo { package: u32::MAX, _core: 0, _thread: 0, _pad: 0, _status: 0 };
        if unsafe { f(self.proto, processor, &mut info) } == EFI_SUCCESS && info.package != u32::MAX {
            Some(info.package as usize)
        } else {
            None
        }
    }

    /// The lowest processor index of every package, up to 8 slots; slot 0 is
    /// the BSP itself, `None` slots are packages that do not exist.
    fn package_leaders(&self, n: usize) -> [Option<usize>; 8] {
        let mut leaders: [Option<usize>; 8] = [None; 8];
        leaders[0] = Some(0);
        let mut i = 1;
        while i < n && i < 512 {
            if let Some(pkg) = self.package_of(i) {
                if pkg < 8 && leaders[pkg].is_none() {
                    leaders[pkg] = Some(i);
                }
            }
            i += 1;
        }
        leaders
    }
}

// ---------------------------------------------------------------------------
// Step execution + probing
// ---------------------------------------------------------------------------

fn run_steps(steps: &[Step]) -> Result<(), u32> {
    for step in steps {
        match *step {
            Step::Mailbox { cmd, data, check_status } => {
                unsafe { wrmsr(MSR_OC_MAILBOX, data, cmd) };
                if check_status {
                    let status = unsafe { rdmsr(MSR_OC_MAILBOX).1 } & 0xFF;
                    if status != 0 {
                        return Err(status);
                    }
                }
            }
            Step::MsrWrite { msr, value } => unsafe { wrmsr64(msr, value) },
            Step::MsrWriteLowPreserveHigh { msr, low } => {
                let (_, hi) = unsafe { rdmsr(msr) };
                unsafe { wrmsr(msr, low, hi) };
            }
            Step::MsrOrBits { msr, bits } => {
                let (lo, hi) = unsafe { rdmsr(msr) };
                unsafe { wrmsr(msr, lo | bits, hi) };
            }
        }
    }
    Ok(())
}

/// Probe mailbox caps on the current package (status-checked).
fn probe_caps() -> Result<Caps, u32> {
    let mut caps = Caps::default();
    for step in probe_steps().iter() {
        let Step::Mailbox { cmd, .. } = *step else { unreachable!() };
        run_steps(core::slice::from_ref(step))?;
        let (lo, _) = unsafe { rdmsr(MSR_OC_MAILBOX) };
        match cmd {
            turboedge_core::mailbox_cmd::READ_CORE_CAPS => caps.core_max_ratio = lo as u8,
            turboedge_core::mailbox_cmd::READ_CACHE_CAPS => caps.cache_max_ratio = lo as u8,
            _ => {}
        }
    }
    Ok(caps)
}

fn program_socket(cfg: &CpuConfig, turbo_unlock: bool, oc_lock: bool) -> Result<Caps, u32> {
    let caps = probe_caps()?;
    let mut buf = [STEP_PLACEHOLDER; MAX_STEPS];
    let steps = program_steps(cfg, &caps, turbo_unlock, oc_lock, &mut buf);
    run_steps(steps)?;
    Ok(caps)
}

// ---------------------------------------------------------------------------
// Argument parsing (UTF-16 LoadOptions, ASCII grammar, no allocation)
// ---------------------------------------------------------------------------

const MAX_TOKS: usize = 48;

struct Args {
    tokens: [&'static [u16]; MAX_TOKS],
    count: usize,
}

impl Args {
    fn empty() -> Args {
        Args { tokens: [&[]; MAX_TOKS], count: 0 }
    }

    /// Pull the command line from LoadedImage.LoadOptions, split on spaces.
    unsafe fn from_image(image: Handle, st: *mut SystemTable) -> Args {
        let bs = unsafe { (*st).boot_services };
        let handle_proto: HandleProtocolFn = unsafe { core::mem::transmute(vfn(bs, BS_HANDLE_PROTOCOL)) };
        let mut li: *mut c_void = core::ptr::null_mut();
        if unsafe { handle_proto(image, LOADED_IMAGE_GUID.as_ptr(), &mut li) } != EFI_SUCCESS || li.is_null() {
            return Args::empty();
        }
        let li = li as *mut u8;
        let size = unsafe { *(li.add(0x30) as *const u32) } as usize;
        let opts = unsafe { *(li.add(0x38) as *const *const u16) };
        if opts.is_null() || size == 0 {
            return Args::empty();
        }
        let words: &'static [u16] = unsafe { core::slice::from_raw_parts(opts, size / 2) };

        let mut args = Args::empty();
        let mut start: Option<usize> = None;
        for (i, &w) in words.iter().enumerate() {
            let sep = w == b' ' as u16 || w == b'\t' as u16 || w == 0;
            if !sep && start.is_none() {
                start = Some(i);
            } else if sep {
                if let Some(s) = start {
                    args.push(&words[s..i]);
                }
                start = None;
            }
        }
        if let Some(s) = start {
            args.push(&words[s..]);
        }
        // Drop a leading program-name token if present ("turboedge", "*.efi").
        if args.count > 0 {
            let first = args.tokens[0];
            if ends_with_ascii(first, ".efi") || eq_ignore_case(first, "turboedge") {
                args.remove_first();
            }
        }
        args
    }

    fn push(&mut self, tok: &'static [u16]) {
        if self.count < MAX_TOKS {
            self.tokens[self.count] = tok;
            self.count += 1;
        }
    }

    fn remove_first(&mut self) {
        for i in 1..self.count {
            self.tokens[i - 1] = self.tokens[i];
        }
        if self.count > 0 {
            self.count -= 1;
        }
    }
}

fn eq_ignore_case(w: &[u16], s: &str) -> bool {
    let b = s.as_bytes();
    if w.len() != b.len() {
        return false;
    }
    for (i, &c) in w.iter().enumerate() {
        let mut lc = c as u8;
        if lc.is_ascii_uppercase() {
            lc += 32;
        }
        if lc != b[i] {
            return false;
        }
    }
    true
}

fn ends_with_ascii(w: &[u16], s: &str) -> bool {
    if w.len() < s.len() {
        return false;
    }
    eq_ignore_case(&w[w.len() - s.len()..], s)
}

fn parse_i32_tok(w: &[u16]) -> Option<i32> {
    let neg = w.first() == Some(&(b'-' as u16));
    let digits = if neg { &w[1..] } else { w };
    let mut n: i32 = 0;
    let mut any = false;
    for &c in digits.iter() {
        if !(b'0' as u16..=b'9' as u16).contains(&c) {
            return None;
        }
        n = n.checked_mul(10)?.checked_add((c as u8 - b'0') as i32)?;
        any = true;
    }
    if !any { None } else if neg { Some(-n) } else { Some(n) }
}

#[derive(Clone, Copy)]
struct SocketCfg {
    cpu: CpuConfig,
    present: bool,
}

#[derive(Clone, Copy)]
struct ApplyRequest {
    sockets: [SocketCfg; 8],
    turbo: [bool; 8],
    lock: [bool; 8],
    beep: Option<BeepTone>,
}

impl ApplyRequest {
    fn new() -> ApplyRequest {
        ApplyRequest {
            sockets: [SocketCfg { cpu: CpuConfig::IDENTITY, present: false }; 8],
            turbo: [false; 8],
            lock: [false; 8],
            beep: None,
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum ParseError {
    UnknownToken,
    MissingValue,
    BadValue(&'static str),
    Validation(ConfigError),
}

fn parse_apply(toks: &[&[u16]]) -> Result<ApplyRequest, ParseError> {
    let mut req = ApplyRequest::new();
    let mut i = 0;
    while i < toks.len() {
        let t = toks[i];
        // a trailing socket number 1..=8 addresses one socket; bare names hit
        // every socket present on the board
        let (base, socket): (&str, Option<usize>) = {
            let mut buf = [0u8; 12];
            let mut len = 0;
            for &c in t.iter() {
                if len >= buf.len() || c > 0x7F {
                    len = 0; // non-ASCII can never be a knob name
                    break;
                }
                buf[len] = (c as u8).to_ascii_lowercase();
                len += 1;
            }
            let name = core::str::from_utf8(&buf[..len]).unwrap_or("");
            const BASES: [&str; 11] =
                ["core", "cache", "sa", "vccin", "svid", "bins", "ratio", "ring", "uncore", "turbo", "lock"];
            let mut hit: Option<(&str, Option<usize>)> = None;
            for &b in BASES.iter() {
                if name == b {
                    hit = Some((b, None));
                    break;
                }
                if let Some(rest) = name.strip_prefix(b) {
                    if let Ok(n) = rest.parse::<usize>() {
                        if (1..=8).contains(&n) {
                            hit = Some((b, Some(n - 1)));
                            break;
                        }
                    }
                }
            }
            hit.ok_or(ParseError::UnknownToken)?
        };

        let targets: &[usize] = match socket {
            Some(s) => &[s],
            None => &[0, 1, 2, 3, 4, 5, 6, 7],
        };

        match base {
            "core" | "cache" | "sa" => {
                let mv = parse_i32_tok(next_tok(toks, &mut i)?).ok_or(ParseError::BadValue(base))?;
                for &s in targets.iter() {
                    let c = &mut req.sockets[s].cpu;
                    match base {
                        "core" => c.core_mv = mv,
                        "cache" => c.cache_mv = mv,
                        _ => c.sa_mv = mv,
                    }
                    req.sockets[s].present = true;
                }
            }
            "vccin" => {
                let w = next_tok(toks, &mut i)?;
                let mv = if eq_ignore_case(w, "none") {
                    None
                } else {
                    let v = parse_i32_tok(w).ok_or(ParseError::BadValue("vccin"))?;
                    if !(1000..=2500).contains(&v) {
                        return Err(ParseError::BadValue("vccin"));
                    }
                    Some(v as u16)
                };
                for &s in targets.iter() {
                    req.sockets[s].cpu.vccin_mv = mv;
                    req.sockets[s].present = true;
                }
            }
            "svid" => {
                let on = read_on_off(next_tok(toks, &mut i)?)?;
                for &s in targets.iter() {
                    req.sockets[s].cpu.svid_disable = on;
                    req.sockets[s].present = true;
                }
            }
            "bins" => {
                // one token: 1..=18 comma-separated ratios, trailing bins inherit the last
                let w = next_tok(toks, &mut i)?;
                let mut t = [0u8; 18];
                if !eq_ignore_case(w, "none") {
                    let mut last = 0u8;
                    for (n, p) in w.split(|c: &u16| *c == u16::from(b',') || *c == u16::from(b';')).enumerate() {
                        if n >= 18 {
                            return Err(ParseError::BadValue("bins"));
                        }
                        let v = parse_i32_tok(p).ok_or(ParseError::BadValue("bins"))?;
                        if !(v == 0 || (8..=120).contains(&v)) {
                            return Err(ParseError::BadValue("bins"));
                        }
                        last = v as u8;
                        t[n] = last;
                    }
                    for b in t.iter_mut().skip(w.split(|c: &u16| *c == u16::from(b',') || *c == u16::from(b';')).count()) {
                        *b = last;
                    }
                }
                for &s in targets.iter() {
                    req.sockets[s].cpu.bins = Some(t);
                    req.sockets[s].present = true;
                }
            }
            "ratio" | "ring" => {
                let w = next_tok(toks, &mut i)?;
                let r = if eq_ignore_case(w, "none") {
                    None
                } else {
                    let v = parse_i32_tok(w).ok_or(ParseError::BadValue(base))?;
                    if !(8..=120).contains(&v) {
                        return Err(ParseError::BadValue(base));
                    }
                    Some(v as u8)
                };
                for &s in targets.iter() {
                    if base == "ratio" {
                        req.sockets[s].cpu.core_ratio = r;
                    } else {
                        req.sockets[s].cpu.ring_ratio = r;
                    }
                    req.sockets[s].present = true;
                }
            }
            "uncore" => {
                let w = next_tok(toks, &mut i)?;
                if eq_ignore_case(w, "none") {
                    for &s in targets.iter() {
                        req.sockets[s].cpu.uncore = None;
                        req.sockets[s].present = true;
                    }
                } else {
                    let min = parse_i32_tok(w).ok_or(ParseError::BadValue("uncore min"))?;
                    let max = parse_i32_tok(next_tok(toks, &mut i)?).ok_or(ParseError::BadValue("uncore max"))?;
                    if !(8..=63).contains(&min) || !(8..=63).contains(&max) || min > max {
                        return Err(ParseError::BadValue("uncore"));
                    }
                    for &s in targets.iter() {
                        req.sockets[s].cpu.uncore = Some((min as u8, max as u8));
                        req.sockets[s].present = true;
                    }
                }
            }
            "turbo" => {
                let on = read_on_off(next_tok(toks, &mut i)?)?;
                match socket {
                    Some(s) => req.turbo[s] = on,
                    None => req.turbo = [on; 8],
                }
            }
            "lock" => {
                let on = read_on_off(next_tok(toks, &mut i)?)?;
                match socket {
                    Some(s) => req.lock[s] = on,
                    None => req.lock = [on; 8],
                }
            }
            "beep" => {
                let w = next_tok(toks, &mut i)?;
                req.beep = if eq_ignore_case(w, "low") {
                    Some(BeepTone::Low)
                } else if eq_ignore_case(w, "med") || eq_ignore_case(w, "medium") {
                    Some(BeepTone::Medium)
                } else if eq_ignore_case(w, "high") {
                    Some(BeepTone::High)
                } else if eq_ignore_case(w, "off") {
                    None
                } else {
                    return Err(ParseError::BadValue("beep"));
                };
            }
            _ => unreachable!(),
        }
        i += 1;
    }
    for s in req.sockets.iter() {
        s.cpu.validate().map_err(ParseError::Validation)?;
    }
    Ok(req)
}

fn next_tok<'a>(toks: &[&'a [u16]], i: &mut usize) -> Result<&'a [u16], ParseError> {
    *i += 1;
    toks.get(*i).copied().ok_or(ParseError::MissingValue)
}

fn read_on_off(w: &[u16]) -> Result<bool, ParseError> {
    if eq_ignore_case(w, "on") {
        Ok(true)
    } else if eq_ignore_case(w, "off") {
        Ok(false)
    } else {
        Err(ParseError::BadValue("on/off"))
    }
}

// ---------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------

fn print_precondition_error(out: &mut Out, e: PreconditionError) {
    match e {
        PreconditionError::WrongCpu { cpuid } => {
            out.str("FAIL: not the correct processor model (CPUID 0x");
            out.u32_hex(cpuid);
            out.str(")\n");
        }
        PreconditionError::MicrocodeLoaded { revision } => {
            out.str("FAIL: microcode update loaded (rev 0x");
            out.u32_hex(revision);
            out.str(") — the 306F2 patch must be removed from flash first\n");
        }
        PreconditionError::OcLockSet => {
            out.str("FAIL: overclocking lock already set (MSR 0x194 bit 20) — reboot to clear\n");
        }
    }
}

fn socket_diagnostics(out: &mut Out, idx: usize) {
    out.str("CPU");
    out.u64_dec(idx as u64);
    out.str(":\n");

    unsafe { wrmsr(MSR_BIOS_SIGN_ID, 0, 0) };
    let cpuid = unsafe { cpuid_eax(1) };
    let uc_rev = unsafe { rdmsr(MSR_BIOS_SIGN_ID).1 };
    let flex = unsafe { rdmsr(MSR_FLEX_RATIO).0 };
    let uncore = unsafe { rdmsr(MSR_UNCORE_RATIO_LIMIT) };
    let t1ad = unsafe { rdmsr(MSR_TURBO_RATIO_LIMIT) };
    let t1ae = unsafe { rdmsr(MSR_TURBO_RATIO_LIMIT_SECONDARY) };
    let t1af = unsafe { rdmsr(MSR_TURBO_RATIO_ACTIVATION) };

    out.str("  CPUID(1).EAX : 0x");
    out.u32_hex(cpuid);
    out.str(if turboedge_core::CPUID_HASWELL_EP.contains(&cpuid) { "" } else { "  (NOT Haswell-EP 306F2/F3/F4!)" });
    out.str("\n  microcode rev : 0x");
    out.u32_hex(uc_rev);
    out.str(if uc_rev == 0 { " (base ROM — exploit-ready)" } else { " (patch loaded — REMOVE 306F2 from flash)" });
    out.str("\n  OC lock 0x194 : 0x");
    out.u32_hex(flex);
    out.str(if flex & OC_LOCK_BIT != 0 { " (LOCKED this boot)" } else { " (clear)" });
    out.str("\n  uncore 0x620  : 0x");
    out.u32_hex(uncore.0);
    out.str(" (min ");
    out.u64_dec(((uncore.0 >> 8) & 0xFF) as u64);
    out.str(", max ");
    out.u64_dec((uncore.0 & 0xFF) as u64);
    out.str(")\n  turbo 0x1AD   : 0x");
    out.u64_hex((t1ad.1 as u64) << 32 | t1ad.0 as u64);
    out.str("\n  turbo 0x1AE   : 0x");
    out.u64_hex((t1ae.1 as u64) << 32 | t1ae.0 as u64);
    out.str("\n  turbo 0x1AF   : 0x");
    out.u64_hex((t1af.1 as u64) << 32 | t1af.0 as u64);
    out.str(if ((t1af.1 as u64) << 32) & 0x8000_0000_0000_0000 != 0 { " (semaphore SET)" } else { " (semaphore clear)" });
    out.str("\n");

    match check_preconditions(cpuid, uc_rev, flex) {
        Ok(()) => match probe_caps() {
            Ok(caps) => {
                out.str("  mailbox       : OK (core ratio ");
                out.u64_dec(caps.core_max_ratio as u64);
                out.str(", cache ratio ");
                out.u64_dec(caps.cache_max_ratio as u64);
                out.str(")\n");
            }
            Err(status) => {
                out.str("  mailbox       : FAIL (status 0x");
                out.u32_hex(status);
                out.str(")\n");
            }
        },
        Err(e) => print_precondition_error(out, e),
    }
}

fn cmd_info(out: &mut Out, st: *mut SystemTable) {
    let Some(mp) = Mp::locate(st) else {
        out.str("MP Services protocol not found — cannot enumerate sockets\n");
        return;
    };
    let n = mp.number_of_processors();
    out.str("diagnostics — ");
    out.u64_dec(n as u64);
    out.str(" processor(s)\n\n");

    let orig = mp.who_am_i();
    if orig != 0 {
        mp.switch_bsp(0);
    }
    // one diagnostics block per package the board actually has (up to 8)
    let leaders = mp.package_leaders(n);
    for (k, l) in leaders.iter().enumerate() {
        let Some(p) = *l else { continue };
        if k > 0 && !mp.switch_bsp(p) {
            out.str("CPU");
            out.u64_dec(k as u64 + 1);
            out.str(": SwitchBSP failed\n");
            continue;
        }
        socket_diagnostics(out, k + 1);
    }
    if orig != 0 {
        mp.switch_bsp(orig);
    }
}

fn describe_socket(out: &mut Out, cfg: &CpuConfig) {
    out.str(" — core ");
    out.i32_dec(cfg.core_mv);
    out.str(" mV, cache ");
    out.i32_dec(cfg.cache_mv);
    out.str(" mV, sa ");
    out.i32_dec(cfg.sa_mv);
    out.str(" mV");
    if let Some(v) = cfg.vccin_mv {
        out.str(", vccin ");
        out.u64_dec(v as u64);
        out.str(" mV");
        if cfg.svid_disable {
            out.str("+svid_off");
        }
    }
    if let Some((min, max)) = cfg.uncore {
        out.str(", uncore ");
        out.u64_dec(min as u64);
        out.str("-");
        out.u64_dec(max as u64);
    }
    out.str("\n");
}

fn cmd_apply(out: &mut Out, st: *mut SystemTable, req: &ApplyRequest) {
    let Some(mp) = Mp::locate(st) else {
        out.str("MP Services protocol not found\n");
        return;
    };
    let n = mp.number_of_processors();
    let orig = mp.who_am_i();
    if orig != 0 {
        mp.switch_bsp(0);
    }

    unsafe { wrmsr(MSR_BIOS_SIGN_ID, 0, 0) };
    if let Err(e) = check_preconditions(
        unsafe { cpuid_eax(1) },
        unsafe { rdmsr(MSR_BIOS_SIGN_ID).1 },
        unsafe { rdmsr(MSR_FLEX_RATIO).0 },
    ) {
        print_precondition_error(out, e);
        out.str("nothing programmed\n");
        return;
    }

    let mut any_fail = false;

    // Walk the slots; each slot programs the package found there. Slot 0 is
    // the BSP's own package. For the others: SwitchBSP first, then the
    // per-socket OC-lock check, then program (ser8989 order).
    let leaders = mp.package_leaders(n);
    for (k, l) in leaders.iter().enumerate() {
        let Some(p) = *l else { continue };
        if !req.sockets[k].present && !req.turbo[k] && !req.lock[k] {
            continue; // nothing requested for this slot
        }
        let label = k + 1;
        if k > 0 {
            if !mp.switch_bsp(p) {
                out.str("CPU");
                out.u64_dec(label as u64);
                out.str(": SwitchBSP failed\n");
                any_fail = true;
                continue;
            }
            if unsafe { rdmsr(MSR_FLEX_RATIO).0 } & OC_LOCK_BIT != 0 {
                out.str("CPU");
                out.u64_dec(label as u64);
                out.str(": overclocking lock already set — skipped (reboot to retry)\n");
                any_fail = true;
                continue;
            }
        }
        match program_socket(&req.sockets[k].cpu, req.turbo[k], req.lock[k]) {
            Ok(caps) => {
                out.str("CPU");
                out.u64_dec(label as u64);
                out.str(": OK (core ratio ");
                out.u64_dec(caps.core_max_ratio as u64);
                out.str(")");
                describe_socket(out, &req.sockets[k].cpu);
            }
            Err(status) => {
                out.str("CPU");
                out.u64_dec(label as u64);
                out.str(": MAILBOX ERROR (status 0x");
                out.u32_hex(status);
                out.str(") — steps before the failure were applied\n");
                any_fail = true;
            }
        }
    }

    if orig != 0 {
        mp.switch_bsp(orig);
    }
    out.str(if any_fail { "done with failures\n" } else { "done\n" });
    out.str("note: FIVR offsets are volatile (cleared by reset); OC lock is sticky until reset\n");
    if let Some(tone) = req.beep {
        unsafe { pit_beep(tone.divisor()) };
    }
}

fn cmd_help(out: &mut Out) {
    out.str(
        "commands:\n\
         \x20 turboedge                diagnostics for every socket\n\
         \x20 turboedge apply <params> program sockets\n\
         \n\
         params (bare = every socket, a 1..8 suffix = one socket):\n\
         \x20 core|cache|sa <mV>      voltage offset, -1000..1000, 0 = skip\n\
         \x20 vccin <mV|none>        fixed VCCIN 1000..2500\n\
         \x20 svid on|off            SVID/FIVR 'bug' (needs explicit vccin)\n\
         \x20 uncore <min> <max>     ratio window 10..33 (or 'none')\n\
         \x20 turbo on|off           all-core ratio unlock from mailbox caps\n\
         \x20 lock on|off            OC_LOCK (MSR 0x194 bit 20)\n\
         \x20 beep low|med|high|off  completion beep\n\
         \n\
         example: turboedge apply core -30 vccin 1800 svid on uncore 12 33 turbo on lock on\n",
    );
}

fn config_error_str(e: ConfigError) -> &'static str {
    match e {
        ConfigError::CoreOffsetOutOfRange(_) => "core offset outside ±1000 mV",
        ConfigError::CacheOffsetOutOfRange(_) => "cache offset outside ±1000 mV",
        ConfigError::SaOffsetOutOfRange(_) => "sa offset outside ±1000 mV",
        ConfigError::VccinOutOfRange(_) => "vccin outside 1000..2500 mV",
        ConfigError::UncoreOutOfRange(_) => "uncore ratio outside 8..63",
        ConfigError::RatioOutOfRange(_) => "ratio outside 8..120",
        ConfigError::UncoreMinAboveMax(_, _) => "uncore min above max",
        ConfigError::SvidWithoutVccin => "svid requires an explicit vccin",
    }
}

// ---------------------------------------------------------------------------
// Entry
// ---------------------------------------------------------------------------

/// UEFI image entry point. The firmware hands us a valid handle and system
/// table (and this binary is only ever run by a firmware/Shell that did so),
/// which is why dereferencing them here does not need an `unsafe` wrapper.
#[no_mangle]
#[allow(clippy::not_unsafe_ptr_arg_deref)]
pub extern "efiapi" fn efi_main(image: Handle, st: *mut SystemTable) -> Status {
    let mut out = Out::new(st);
    out.str("\nTurboEdge v");
    out.str(env!("CARGO_PKG_VERSION"));
    out.str(" — Haswell-EP FIVR/turbo tuner (Dell PowerEdge first)\n");

    let args = unsafe { Args::from_image(image, st) };

    if args.count == 0 || eq_ignore_case(args.tokens[0], "info") {
        cmd_info(&mut out, st);
    } else if eq_ignore_case(args.tokens[0], "help") || eq_ignore_case(args.tokens[0], "?") {
        cmd_help(&mut out);
    } else if eq_ignore_case(args.tokens[0], "apply") {
        match parse_apply(&args.tokens[1..args.count]) {
            Ok(req) => cmd_apply(&mut out, st, &req),
            Err(e) => {
                out.str("apply: ");
                match e {
                    ParseError::UnknownToken => out.str("unknown token\n"),
                    ParseError::MissingValue => out.str("missing value\n"),
                    ParseError::BadValue(w) => {
                        out.str("bad value for '");
                        out.str(w);
                        out.str("'\n");
                    }
                    ParseError::Validation(ce) => {
                        out.str("validation: ");
                        out.str(config_error_str(ce));
                        out.str("\n");
                    }
                }
                out.str("try 'turboedge help'\n");
            }
        }
    } else {
        out.str("unknown command — try 'turboedge help'\n");
    }

    out.flush();
    EFI_SUCCESS
}

#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    loop {
        core::hint::spin_loop();
    }
}
