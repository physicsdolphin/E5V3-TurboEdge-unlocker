//! TurboEdge PEI module — Haswell-EP FIVR/turbo unlock that re-applies on
//! every boot, S3 resume included. Clean-room successor of ser8989's
//! `S3TurboHack` (analysis in docs/ser8989-re.md §10), the module that closed
//! freecableguy/v3x4#9: DXE drivers are not dispatched on the S3 resume path,
//! so a DXE-only injection loses the unlock after every sleep.
//!
//! Architecture rules (learned from ser8989's PEI module):
//! * **IA32 only.** X99-era AMI firmwares run a 32-bit PEI core (32-bit PEI +
//!   64-bit DXE is the classic Aptio layout); a 64-bit PEIM is silently
//!   skipped there. Build with `--target i686-unknown-uefi`.
//! * **Never touch console.** PEI has none; status is the PC speaker only.
//! * Every failure path returns `EFI_SUCCESS`: a tuning module must never
//!   block the boot of the machine it tunes.
//! * The DEPEX (added by the `dellimg` packer) is
//!   `PUSH {EE16160A-…} OR PUSH {01F34D25-…} END` — whichever of the two PPIs
//!   the board installs triggers dispatch. Only the PI-spec GUID is MP
//!   services and only it is called through. The other GUID is a config/
//!   access PPI of the Intel-reference-code lineage (23 getter/setter-style
//!   functions on the flashed R730 image — docs/ser8989-re.md §10.1): ser8989
//!   used it purely as a timing anchor and never invoked it, and neither does
//!   this module; on boards where it is the only PPI present the module
//!   programs the current package BSP-only — his module's entire capability.
//! * Runs on every dispatch. ser8989's module programs unconditionally too
//!   (§10.3); the boot-mode check in his services tail only switches
//!   PchS3Peim-impersonation bookkeeping, which a module shipping under its
//!   own GUID does not need.
//!
//! Configuration is baked at compile time (see `build.rs` env knobs) into a
//! `TECF` parameter block in its own PE section (`.tepara`) — and read back
//! from that block at boot: the block is the only place the values live, so a
//! block rewritten after the build (`dellimg tune <template.ffs>`) is as good
//! as a build. The entry point refuses to run if the block is damaged.

#![no_std]
#![no_main]

#[cfg(not(target_pointer_width = "32"))]
compile_error!("turboedge-pei is an IA32 PEIM; build with --target i686-unknown-uefi");

use core::ffi::c_void;

use turboedge_core::arch::{cpuid_eax, pit_beep, rdmsr, wrmsr, wrmsr64};
use turboedge_core::mp::{
    package_leaders as select_package_leaders, ProcessorInfo, ProcessorLocation,
};
use turboedge_core::params::ParamBlock;
use turboedge_core::{
    check_preconditions, program_steps, probe_steps, BeepTone, Caps, Config, CPUID_HASWELL_EP,
    CpuConfig, MAX_STEPS, MSR_BIOS_SIGN_ID, MSR_FLEX_RATIO, MSR_OC_MAILBOX, OC_LOCK_BIT,
    Step, STEP_PLACEHOLDER,
};

// ---------------------------------------------------------------------------
// Baked configuration (validated by build.rs; env!-parsed in const context)
// ---------------------------------------------------------------------------

const fn str_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

const fn parse_i32(s: &str) -> i32 {
    let b = s.as_bytes();
    let (neg, mut i) = if b[0] == b'-' { (true, 1) } else { (false, 0) };
    let mut n: i32 = 0;
    while i < b.len() {
        n = n * 10 + (b[i] - b'0') as i32;
        i += 1;
    }
    if neg { -n } else { n }
}

const fn parse_opt_i32(s: &str) -> Option<i32> {
    if s.as_bytes()[0] == b'n' {
        None // "none"
    } else {
        Some(parse_i32(s))
    }
}

const fn parse_opt_u8(s: &str) -> Option<u8> {
    match parse_opt_i32(s) {
        Some(v) => Some(v as u8),
        None => None,
    }
}

const fn cpu1_config() -> CpuConfig {
    let vccin = match parse_opt_i32(env!("TURBOEDGE_VCCIN_MV")) {
        Some(v) => Some(v as u16),
        None => None,
    };
    CpuConfig {
        core_mv: parse_i32(env!("TURBOEDGE_CORE_MV")),
        cache_mv: parse_i32(env!("TURBOEDGE_CACHE_MV")),
        sa_mv: parse_i32(env!("TURBOEDGE_SA_MV")),
        vccin_mv: vccin,
        svid_disable: str_eq(env!("TURBOEDGE_SVID"), "1")
            && match vccin {
                Some(_) => true,
                None => false,
            },
        uncore: match (parse_opt_u8(env!("TURBOEDGE_UNCORE_MIN")), parse_opt_u8(env!("TURBOEDGE_UNCORE_MAX"))) {
            (Some(min), Some(max)) => Some((min, max)),
            _ => None,
        },
        core_ratio: parse_opt_u8(env!("TURBOEDGE_RATIO")),
        ring_ratio: parse_opt_u8(env!("TURBOEDGE_RING")),
        bins: bins_config(env!("TURBOEDGE_BINS")),
    }
}

/// A socket slot: `same` as the first socket, `off` (untouched), or `custom`
/// with its own `TURBOEDGE_CPUk_*` knobs. Slots 3.. stay absent on a
/// 2-socket machine, where `same` is a harmless no-op.
const fn socket_config(
    mode: &str,
    core_mv: &str,
    cache_mv: &str,
    sa_mv: &str,
    vccin: &str,
    svid: &str,
    umin: &str,
    umax: &str,
    ratio: &str,
    ring: &str,
    bins: &str,
    cpu1: CpuConfig,
    svid1: bool,
) -> CpuConfig {
    let mut c = if str_eq(mode, "off") {
        CpuConfig::IDENTITY
    } else if str_eq(mode, "same") {
        cpu1
    } else {
        CpuConfig {
            core_mv: parse_i32(core_mv),
            cache_mv: parse_i32(cache_mv),
            sa_mv: parse_i32(sa_mv),
            vccin_mv: match parse_opt_i32(vccin) {
                Some(v) => Some(v as u16),
                None => None,
            },
            svid_disable: false,
            uncore: match (parse_opt_u8(umin), parse_opt_u8(umax)) {
                (Some(min), Some(max)) => Some((min, max)),
                _ => None,
            },
            core_ratio: parse_opt_u8(ratio),
            ring_ratio: parse_opt_u8(ring),
            bins: bins_config(bins),
        }
    };
    // SVID is per socket even when the CPU record mirrors socket 1, and it
    // only rides on a VCCIN command (no VCCIN = nothing to attach it to).
    let want_svid = if str_eq(svid, "1") {
        true
    } else if str_eq(svid, "0") {
        false
    } else {
        svid1 // "all"
    };
    c.svid_disable = want_svid
        && match c.vccin_mv {
            Some(_) => true,
            None => false,
        };
    c
}

const fn follows_socket1(v: &str, base: bool) -> bool {
    if str_eq(v, "all") {
        base
    } else {
        str_eq(v, "1")
    }
}

/// Parse the comma-separated bin list (trailing bins inherit the last value).
const fn bins_config(spec: &str) -> Option<[u8; turboedge_core::TURBO_BINS]> {
    if str_eq(spec, "none") {
        return None;
    }
    let mut t = [0u8; turboedge_core::TURBO_BINS];
    let b = spec.as_bytes();
    let mut i = 0; // byte cursor
    let mut bin = 0; // bin index
    let mut last = 0u8;
    while i < b.len() && bin < turboedge_core::TURBO_BINS {
        let mut n = 0u32;
        while i < b.len() && b[i] >= b'0' && b[i] <= b'9' {
            n = n * 10 + (b[i] - b'0') as u32;
            i += 1;
        }
        last = n as u8;
        t[bin] = last;
        bin += 1;
        if i < b.len() && b[i] == b',' {
            i += 1;
        }
    }
    while bin < turboedge_core::TURBO_BINS {
        t[bin] = last;
        bin += 1;
    }
    Some(t)
}

const fn beep_config() -> Option<BeepTone> {
    match parse_i32(env!("TURBOEDGE_BEEP")) {
        4000 => Some(BeepTone::Low),
        1000 => Some(BeepTone::Medium),
        256 => Some(BeepTone::High),
        _ => None,
    }
}

/// One socket slot's baked configuration; `N` is the decimal socket number
/// and the env names exist because `build.rs` always prints them (defaults
/// included).
macro_rules! baked_socket {
    ($n:literal, $cpu1:expr, $svid1:expr) => {
        socket_config(
            env!(concat!("TURBOEDGE_CPU", $n)),
            env!(concat!("TURBOEDGE_CPU", $n, "_CORE_MV")),
            env!(concat!("TURBOEDGE_CPU", $n, "_CACHE_MV")),
            env!(concat!("TURBOEDGE_CPU", $n, "_SA_MV")),
            env!(concat!("TURBOEDGE_CPU", $n, "_VCCIN_MV")),
            env!(concat!("TURBOEDGE_SVID", $n)),
            env!(concat!("TURBOEDGE_CPU", $n, "_UNCORE_MIN")),
            env!(concat!("TURBOEDGE_CPU", $n, "_UNCORE_MAX")),
            env!(concat!("TURBOEDGE_CPU", $n, "_RATIO")),
            env!(concat!("TURBOEDGE_CPU", $n, "_RING")),
            env!(concat!("TURBOEDGE_CPU", $n, "_BINS")),
            $cpu1,
            $svid1,
        )
    };
}

/// What `build.rs` baked; used for nothing but filling [`PARAMS`].
pub const CONFIG: Config = {
    const SVID1: bool = str_eq(env!("TURBOEDGE_SVID"), "1");
    const TURBO1: bool = str_eq(env!("TURBOEDGE_TURBO"), "1");
    const LOCK1: bool = str_eq(env!("TURBOEDGE_OC_LOCK"), "1");
    const CPU1: CpuConfig = cpu1_config();
    const CPU2: CpuConfig = baked_socket!("2", CPU1, SVID1);
    const CPU3: CpuConfig = baked_socket!("3", CPU1, SVID1);
    const CPU4: CpuConfig = baked_socket!("4", CPU1, SVID1);
    const CPU5: CpuConfig = baked_socket!("5", CPU1, SVID1);
    const CPU6: CpuConfig = baked_socket!("6", CPU1, SVID1);
    const CPU7: CpuConfig = baked_socket!("7", CPU1, SVID1);
    const CPU8: CpuConfig = baked_socket!("8", CPU1, SVID1);
    Config {
        cpus: [CPU1, CPU2, CPU3, CPU4, CPU5, CPU6, CPU7, CPU8],
        turbo: [
            TURBO1,
            follows_socket1(env!("TURBOEDGE_TURBO2"), TURBO1),
            follows_socket1(env!("TURBOEDGE_TURBO3"), TURBO1),
            follows_socket1(env!("TURBOEDGE_TURBO4"), TURBO1),
            follows_socket1(env!("TURBOEDGE_TURBO5"), TURBO1),
            follows_socket1(env!("TURBOEDGE_TURBO6"), TURBO1),
            follows_socket1(env!("TURBOEDGE_TURBO7"), TURBO1),
            follows_socket1(env!("TURBOEDGE_TURBO8"), TURBO1),
        ],
        lock: [
            LOCK1,
            follows_socket1(env!("TURBOEDGE_OC_LOCK2"), LOCK1),
            follows_socket1(env!("TURBOEDGE_OC_LOCK3"), LOCK1),
            follows_socket1(env!("TURBOEDGE_OC_LOCK4"), LOCK1),
            follows_socket1(env!("TURBOEDGE_OC_LOCK5"), LOCK1),
            follows_socket1(env!("TURBOEDGE_OC_LOCK6"), LOCK1),
            follows_socket1(env!("TURBOEDGE_OC_LOCK7"), LOCK1),
            follows_socket1(env!("TURBOEDGE_OC_LOCK8"), LOCK1),
        ],
        beep: beep_config(),
    }
};

/// The configuration the module runs with, as stored in the image.
/// `#[used]` alone does not survive linker section GC, so the entry point
/// also reads the block back (see `params`).
#[used]
#[link_section = ".tepara"]
static PARAMS: ParamBlock = ParamBlock::encode(&CONFIG);

/// The on-image block, self-consistent or `None`. Only the block's own
/// checksum is checked — never the compiled value: comparing with `PARAMS`
/// would let the compiler fold the baked parameters into immediates, and a
/// block rewritten after the build (`dellimg tune`) would then be refused
/// while the code still depended on it. Volatile, so the read is not folded
/// either; `None` means the block is damaged and the module does nothing.
fn params() -> Option<ParamBlock> {
    let p: ParamBlock = unsafe { core::ptr::read_volatile(core::ptr::addr_of!(PARAMS)) };
    // A valid checksum only proves the bytes are intact; also refuse a block
    // whose values are outside the hardware-safe ranges (e.g. a hand-edited
    // or old out-of-range block).
    (p.is_valid() && p.validate().is_ok()).then_some(p)
}

// ---------------------------------------------------------------------------
// Minimal PEI ABI surface (IA32: the services table holds 4-byte pointers,
// so the offsets are halved versus x64; numbers verified against ser8989's
// module, which calls GetBootMode at +40 and GetHobList at +48).
// ---------------------------------------------------------------------------

type Handle = *mut c_void;
type Status = usize;

const EFI_SUCCESS: Status = 0;

const PS_LOCATE_PPI: usize = 32;

/// gEfiPeiMpServicesPpiGuid EE16160A-E8BE-47A6-820A-C6900DB0250A (mixed-endian
/// EFI GUID layout) — the PI-spec PPI; its struct layout is spec-pinned and
/// the only one this module calls through.
const MP_SERVICES_PPI_GUID: [u8; 16] = [
    0x0A, 0x16, 0x16, 0xEE, 0xBE, 0xE8, 0xA6, 0x47, 0x82, 0x0A, 0xC6, 0x90, 0x0D, 0xB0, 0x25, 0x0A,
];

/// The AMI-family MP-services PPI ser8989's module DEPEXes on
/// ({01F34D25-4DE2-23AD-3FF3-36353FF323F1}, byte-for-byte from his FFS
/// DEPEX section). Used as a dispatch anchor only — never invoked.
const MP_SERVICES_PPI_GUID_AMI: [u8; 16] = [
    0x25, 0x4D, 0xF3, 0x01, 0xE2, 0x4D, 0xAD, 0x23, 0x3F, 0xF3, 0x36, 0x35, 0x3F, 0xF3, 0x23, 0xF1,
];

// EFI_PEI_MP_SERVICES_PPI has the same function order as the DXE protocol
// but is a struct of IA32 function pointers (4 bytes each), so the byte
// offsets are index * sizeof(usize), not the x64 protocol offsets. Every
// function takes (PeiServices, This, …) — the PPI carries the extra first
// argument the protocol functions do not.
const MP_PTR: usize = core::mem::size_of::<usize>();
const MP_GET_NUMBER_OF_PROCESSORS: usize = 0 * MP_PTR;
const MP_GET_PROCESSOR_INFO: usize = 1 * MP_PTR;
const MP_SWITCH_BSP: usize = 4 * MP_PTR;
const MP_WHO_AM_I: usize = 6 * MP_PTR;

type LocatePpiFn = unsafe extern "efiapi" fn(*mut *mut c_void, *const u8, usize, *mut *mut c_void, *mut *mut c_void) -> Status;
type GetNumberOfProcessorsFn = unsafe extern "efiapi" fn(*mut *mut c_void, *mut c_void, *mut usize, *mut usize) -> Status;
type GetProcessorInfoFn = unsafe extern "efiapi" fn(*mut *mut c_void, *mut c_void, usize, *mut ProcessorInfo) -> Status;
type SwitchBspFn = unsafe extern "efiapi" fn(*mut *mut c_void, *mut c_void, usize, u8) -> Status;
type WhoAmIFn = unsafe extern "efiapi" fn(*mut *mut c_void, *mut c_void, *mut usize) -> Status;

unsafe fn vt(interface: *mut c_void, offset: usize) -> *mut c_void {
    unsafe { *(interface as *mut u8).add(offset).cast::<*mut c_void>() }
}

unsafe fn services_vt(pei: *mut *mut c_void, offset: usize) -> *mut c_void {
    let table = unsafe { *pei };
    unsafe { vt(table.cast(), offset) }
}

/// `LocatePpi` for one GUID → the installed PPI interface, if any.
unsafe fn locate_ppi(pei: *mut *mut c_void, guid: &[u8; 16]) -> Option<*mut c_void> {
    let f: LocatePpiFn =
        unsafe { core::mem::transmute(services_vt(pei, PS_LOCATE_PPI)) };
    let mut descriptor: *mut c_void = core::ptr::null_mut();
    let mut ppi: *mut c_void = core::ptr::null_mut();
    let r = unsafe { f(pei, guid.as_ptr(), 0, &mut descriptor, &mut ppi) };
    if r == EFI_SUCCESS && !ppi.is_null() {
        Some(ppi)
    } else {
        None
    }
}

struct Mp {
    pei: *mut *mut c_void,
    proto: *mut c_void,
}

impl Mp {
    /// Locate the PI-spec MP-services PPI — the only one whose struct layout
    /// the PI specification pins down, and therefore the only one this module
    /// calls through.
    fn locate(pei: *mut *mut c_void) -> Option<Mp> {
        let proto = unsafe { locate_ppi(pei, &MP_SERVICES_PPI_GUID)? };
        Some(Mp { pei, proto })
    }

    /// Is the `{01F34D25-…}` anchor PPI present? (Dispatch reason when the
    /// PI-spec MP-services one is not; answered without ever calling into
    /// the interface — it is a config/access PPI, not MP services.)
    fn ami_ppi_present(pei: *mut *mut c_void) -> bool {
        unsafe { locate_ppi(pei, &MP_SERVICES_PPI_GUID_AMI).is_some() }
    }

    fn number_of_processors(&self) -> usize {
        let f: GetNumberOfProcessorsFn =
            unsafe { core::mem::transmute(vt(self.proto, MP_GET_NUMBER_OF_PROCESSORS)) };
        let (mut n, mut enabled) = (0usize, 0usize);
        if unsafe { f(self.pei, self.proto, &mut n, &mut enabled) } == EFI_SUCCESS {
            n
        } else {
            1
        }
    }

    fn who_am_i(&self) -> Option<usize> {
        let f: WhoAmIFn = unsafe { core::mem::transmute(vt(self.proto, MP_WHO_AM_I)) };
        let mut me = 0usize;
        if unsafe { f(self.pei, self.proto, &mut me) } == EFI_SUCCESS {
            Some(me)
        } else {
            None
        }
    }

    fn switch_bsp(&self, processor: usize) -> bool {
        let f: SwitchBspFn = unsafe { core::mem::transmute(vt(self.proto, MP_SWITCH_BSP)) };
        let r = unsafe { f(self.pei, self.proto, processor, 1) }; // EnableOldBSP = TRUE
        r == EFI_SUCCESS
    }

    /// Package number and status flags of a processor index, or `None` when
    /// the firmware does not provide usable topology information.
    fn processor_location(&self, processor: usize) -> Option<ProcessorLocation> {
        let f: GetProcessorInfoFn =
            unsafe { core::mem::transmute(vt(self.proto, MP_GET_PROCESSOR_INFO)) };
        let mut info = ProcessorInfo::UNKNOWN;
        if unsafe { f(self.pei, self.proto, processor, &mut info) } == EFI_SUCCESS && info.package != u32::MAX {
            Some(ProcessorLocation { package: info.package, status: info.status })
        } else {
            None
        }
    }

    /// Lowest usable processor index per package, up to 8 config slots.
    fn package_leaders(&self, n: usize) -> [Option<usize>; 8] {
        select_package_leaders(n, |processor| self.processor_location(processor))
    }
}

// ---------------------------------------------------------------------------
// Step executor
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RunError {
    MailboxStatus(u32), // DL completion byte of the read-back
}

fn run_steps(steps: &[Step]) -> Result<(), RunError> {
    for step in steps {
        match *step {
            Step::Mailbox { cmd, data, check_status } => {
                unsafe { wrmsr(MSR_OC_MAILBOX, data, cmd) };
                if check_status {
                    let (_, hi) = unsafe { rdmsr(MSR_OC_MAILBOX) };
                    let status = hi & 0xFF;
                    if status != 0 {
                        return Err(RunError::MailboxStatus(status));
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

/// Probe caps + program one socket. Returns the caps read (useful for the
/// caller's ratio reporting) or the mailbox error.
fn program_socket(cfg: &CpuConfig, turbo_unlock: bool, oc_lock: bool) -> Result<Caps, RunError> {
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
    let mut buf = [STEP_PLACEHOLDER; MAX_STEPS];
    let steps = program_steps(cfg, &caps, turbo_unlock, oc_lock, &mut buf);
    run_steps(steps)?;
    Ok(caps)
}

/// Precondition checks on the current BSP (ser8989 order), with the CPU
/// model checked before any model-specific MSR is touched.
fn preconditions_ok() -> bool {
    let cpuid = unsafe { cpuid_eax(1) };
    if !CPUID_HASWELL_EP.contains(&cpuid) {
        return false;
    }
    unsafe { wrmsr(MSR_BIOS_SIGN_ID, 0, 0) };
    let cpuid = unsafe { cpuid_eax(1) };
    let uc_rev = unsafe { rdmsr(MSR_BIOS_SIGN_ID).1 };
    let flex = unsafe { rdmsr(MSR_FLEX_RATIO).0 };
    check_preconditions(cpuid, uc_rev, flex).is_ok()
}

// ---------------------------------------------------------------------------
// Entry
// ---------------------------------------------------------------------------

#[no_mangle]
pub extern "efiapi" fn pei_main(_file: Handle, pei: *mut *mut c_void) -> Status {
    // A tuning module must never block boot: every exit is EFI_SUCCESS.
    // The configuration comes from the on-image block, which may have been
    // rewritten after the build (tools/dellimg `tune`).
    let Some(cfg) = params().map(ParamBlock::to_config) else { return EFI_SUCCESS };

    // Reject unsupported CPUs before touching PPIs, MP services or MSRs.
    if !CPUID_HASWELL_EP.contains(&unsafe { cpuid_eax(1) }) {
        return EFI_SUCCESS;
    }

    let Some(mp) = Mp::locate(pei) else {
        // Dispatched via the {01F34D25-…} anchor (or no PPI at all, which the
        // DEPEX rules out). That PPI is not MP services — a 23-function
        // config/access interface on the flashed R730 image (§10.1) — so it
        // is never called through; program the package this BSP is on.
        // ser8989's PEI module does exactly that much (single socket), and
        // the DXE driver re-covers the rest on the next normal boot.
        if Mp::ami_ppi_present(pei) {
            if preconditions_ok() {
                let (cpu, turbo, lock) = (&cfg.cpus[0], cfg.turbo[0], cfg.lock[0]);
                if *cpu != CpuConfig::IDENTITY || turbo || lock {
                    let _ = program_socket(cpu, turbo, lock);
                }
            }
            if let Some(tone) = cfg.beep {
                unsafe { pit_beep(tone.divisor()) };
            }
        }
        return EFI_SUCCESS;
    };

    let n = mp.number_of_processors();
    let Some(orig) = mp.who_am_i() else { return EFI_SUCCESS };
    let mut switched = false;
    if orig != 0 {
        if !mp.switch_bsp(0) {
            return EFI_SUCCESS;
        }
        switched = true;
    }

    // Precondition checks run on the current BSP (ser8989 order). Unlike his
    // PEI module, which programs blindly, the precondition set matches the
    // DXE driver: on a board whose 306F2 microcode was not removed the
    // module no-ops instead of misprogramming.
    if !preconditions_ok() {
        if switched {
            mp.switch_bsp(orig);
        }
        return EFI_SUCCESS;
    }

    // Walk the slots; each slot programs the package found there. Slot 0 is
    // the BSP's own package (already the current BSP); slots with no package
    // behind them are simply absent on this board. A socket whose OC lock
    // survived from an earlier boot this session (MSR 0x194 bit 20 set on
    // its own BSP) is left alone — ser8989 checked the same way for CPU B.
    let leaders = mp.package_leaders(n);
    for k in 0..8 {
        let Some(p) = leaders[k] else { continue };
        let (cpu_k, turbo_k, lock_k) = (&cfg.cpus[k], cfg.turbo[k], cfg.lock[k]);
        if *cpu_k == CpuConfig::IDENTITY && !turbo_k && !lock_k {
            continue; // this slot would do nothing
        }
        if k > 0 {
            if !mp.switch_bsp(p) {
                continue;
            }
            switched = true;
            if unsafe { rdmsr(MSR_FLEX_RATIO).0 } & OC_LOCK_BIT != 0 {
                continue;
            }
        }
        let _ = program_socket(cpu_k, turbo_k, lock_k);
    }
    if switched {
        mp.switch_bsp(orig);
    }

    if let Some(tone) = cfg.beep {
        unsafe { pit_beep(tone.divisor()) };
    }
    EFI_SUCCESS
}

#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    // No diagnostics available (no console in PEI). Halt this core; the
    // machine will be watchdogged/rebooted rather than silently corrupted.
    loop {
        x86_wait();
    }
}

#[inline]
fn x86_wait() {
    core::hint::spin_loop();
}
