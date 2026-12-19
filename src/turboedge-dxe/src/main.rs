//! TurboEdge DXE boot-service driver — dual-socket Haswell-EP FIVR/turbo
//! unlock, clean-room successor of ser8989's `DXETurboHack`.
//!
//! Architecture rules learned on Dell PowerEdge 13G (see docs/ser8989-re.md):
//! * **Never touch ConOut.** The driver may dispatch before the console stack
//!   exists; the original's unconditional `OutputString` hangs POST at
//!   "Loading BIOS Drivers". Status is reported via the PC speaker only.
//! * DEPEX (added by `tools/pack_ffs.py`) depends on MP Services alone —
//!   no S3 Save State, no PCD.
//! * Every failure path returns `EFI_SUCCESS`: a tuning driver must never
//!   block the boot of the machine it tunes.
//!
//! Configuration is baked at compile time (see `build.rs` env knobs) into a
//! `TECF` parameter block in its own PE section (`.tepara`) — and read back
//! from that block at boot: the block is the only place the values live, so a
//! block rewritten after the build (`dellimg tune <template.ffs>`) is as good
//! as a build. The entry point refuses to run if the block is damaged.

#![no_std]
#![no_main]

use core::ffi::c_void;

use turboedge_core::arch::{cpuid_eax, pit_beep, rdmsr, wrmsr, wrmsr64};
use turboedge_core::params::ParamBlock;
use turboedge_core::{
    check_preconditions, program_steps, probe_steps, BeepTone, Caps, Config, CpuConfig,
    MAX_STEPS, MSR_BIOS_SIGN_ID, MSR_FLEX_RATIO, MSR_OC_MAILBOX, OC_LOCK_BIT,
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
    let vccin = parse_opt_i32(env!("TURBOEDGE_VCCIN_MV"));
    CpuConfig {
        core_mv: parse_i32(env!("TURBOEDGE_CORE_MV")),
        cache_mv: parse_i32(env!("TURBOEDGE_CACHE_MV")),
        sa_mv: parse_i32(env!("TURBOEDGE_SA_MV")),
        vccin_mv: match vccin {
            Some(v) => Some(v as u16),
            None => None,
        },
        svid_disable: str_eq(env!("TURBOEDGE_SVID"), "1"),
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
    if str_eq(mode, "off") {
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
            svid_disable: if str_eq(svid, "1") {
                true
            } else if str_eq(svid, "0") {
                false
            } else {
                svid1 // "all"
            },
            uncore: match (parse_opt_u8(umin), parse_opt_u8(umax)) {
                (Some(min), Some(max)) => Some((min, max)),
                _ => None,
            },
            core_ratio: parse_opt_u8(ratio),
            ring_ratio: parse_opt_u8(ring),
            bins: bins_config(bins),
        }
    }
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

/// The configuration the driver runs with, as stored in the image.
/// `#[used]` alone does not survive linker section GC, so the entry point
/// also reads the block back (see `params_intact`).
#[used]
#[link_section = ".tepara"]
static PARAMS: ParamBlock = ParamBlock::encode(&CONFIG);

/// The on-image block, self-consistent or `None`. Only the block's own
/// checksum is checked — never the compiled value: comparing with `PARAMS`
/// would let the compiler fold the baked parameters into immediates, and a
/// block rewritten after the build (`dellimg tune`) would then be refused
/// while the code still depended on it. Volatile, so the read is not folded
/// either; `None` means the block is damaged and the driver does nothing.
fn params() -> Option<ParamBlock> {
    let p: ParamBlock = unsafe { core::ptr::read_volatile(core::ptr::addr_of!(PARAMS)) };
    p.is_valid().then_some(p)
}

// ---------------------------------------------------------------------------
// Minimal UEFI ABI surface (offsets verified against ser8989's disassembly)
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
    _con_out: *mut c_void, // NEVER CALLED. Kept to pin the layout.
    _standard_error_handle: Handle,
    _std_err: *mut c_void,
    _runtime_services: *mut c_void,
    boot_services: *mut c_void, // +0x60
}

/// gEfiMpServiceProtocolGuid 3FDDA605-A76E-4F46-AD29-12F4531B3D08
/// (mixed-endian EFI GUID layout, byte-for-byte as in the ser8989 image).
const MP_SERVICES_GUID: [u8; 16] = [
    0x05, 0xA6, 0xDD, 0x3F, 0x6E, 0xA7, 0x46, 0x4F, 0xAD, 0x29, 0x12, 0xF4, 0x53, 0x1B, 0x3D, 0x08,
];

const BS_LOCATE_PROTOCOL: usize = 0x140;
const MP_GET_NUMBER_OF_PROCESSORS: usize = 0x00;
const MP_GET_PROCESSOR_INFO: usize = 0x08;
const MP_SWITCH_BSP: usize = 0x20;
const MP_WHO_AM_I: usize = 0x30;

type LocateProtocolFn = unsafe extern "efiapi" fn(*const u8, *mut c_void, *mut *mut c_void) -> Status;
type GetNumberOfProcessorsFn = unsafe extern "efiapi" fn(*mut c_void, *mut usize, *mut usize) -> Status;
type GetProcessorInfoFn = unsafe extern "efiapi" fn(*mut c_void, usize, *mut ProcessorInfo) -> Status;
type SwitchBspFn = unsafe extern "efiapi" fn(*mut c_void, usize, u8) -> Status;
type WhoAmIFn = unsafe extern "efiapi" fn(*mut c_void, *mut usize) -> Status;

/// `EFI_PROCESSOR_INFORMATION` — only the package number is of interest
/// (12 bytes of location, 4 alignment bytes, the 8-byte health status).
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
        let bs = unsafe { (*st).boot_services as *mut u8 };
        let locate: LocateProtocolFn =
            unsafe { core::mem::transmute(*bs.add(BS_LOCATE_PROTOCOL).cast::<*mut c_void>()) };
        let mut proto: *mut c_void = core::ptr::null_mut();
        let r = unsafe { locate(MP_SERVICES_GUID.as_ptr(), core::ptr::null_mut(), &mut proto) };
        if r == EFI_SUCCESS && !proto.is_null() { Some(Mp { proto }) } else { None }
    }

    fn number_of_processors(&self) -> usize {
        let f: GetNumberOfProcessorsFn = unsafe { core::mem::transmute(vt(self.proto, MP_GET_NUMBER_OF_PROCESSORS)) };
        let (mut n, mut enabled) = (0usize, 0usize);
        if unsafe { f(self.proto, &mut n, &mut enabled) } == EFI_SUCCESS { n } else { 1 }
    }

    fn who_am_i(&self) -> usize {
        let f: WhoAmIFn = unsafe { core::mem::transmute(vt(self.proto, MP_WHO_AM_I)) };
        let mut me = 0usize;
        if unsafe { f(self.proto, &mut me) } == EFI_SUCCESS { me } else { 0 }
    }

    fn switch_bsp(&self, processor: usize) -> bool {
        let f: SwitchBspFn = unsafe { core::mem::transmute(vt(self.proto, MP_SWITCH_BSP)) };
        let r = unsafe { f(self.proto, processor, 1) }; // EnableFlag = TRUE
        r == EFI_SUCCESS
    }

    /// The package of a processor index, or `None` when the firmware does
    /// not tell (then the slot-by-slot walk below falls back to ser8989's
    /// first-and-last behavior via the caller).
    fn package_of(&self, processor: usize) -> Option<usize> {
        let f: GetProcessorInfoFn = unsafe { core::mem::transmute(vt(self.proto, MP_GET_PROCESSOR_INFO)) };
        let mut info = ProcessorInfo { package: u32::MAX, _core: 0, _thread: 0, _pad: 0, _status: 0 };
        if unsafe { f(self.proto, processor, &mut info) } == EFI_SUCCESS && info.package != u32::MAX {
            Some(info.package as usize)
        } else {
            None
        }
    }

    /// The lowest processor index of every package, up to 8 slots. Slot 0 is
    /// the BSP itself. A slot with `None` has no package (absent on this
    /// board) and is skipped.
    fn package_leaders(&self, n: usize) -> [Option<usize>; 8] {
        let mut leaders: [Option<usize>; 8] = [None; 8];
        // the BSP is processor 0 by the time this runs; keep it for slot 0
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

unsafe fn vt(proto: *mut c_void, offset: usize) -> *mut c_void {
    unsafe { *(proto as *mut u8).add(offset).cast::<*mut c_void>() }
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

// ---------------------------------------------------------------------------
// Entry
// ---------------------------------------------------------------------------

#[no_mangle]
pub extern "efiapi" fn efi_main(_image: Handle, st: *mut SystemTable) -> Status {
    // A tuning driver must never block boot: every exit is EFI_SUCCESS.
    // The configuration comes from the on-image block, which may have been
    // rewritten after the build (tools/dellimg `tune`).
    let Some(cfg) = params().map(ParamBlock::to_config) else { return EFI_SUCCESS };
    let Some(mp) = Mp::locate(st) else { return EFI_SUCCESS };

    let n = mp.number_of_processors();
    let orig = mp.who_am_i();
    if orig != 0 && !mp.switch_bsp(0) {
        return EFI_SUCCESS;
    }

    // Precondition checks run on the current BSP (ser8989 order).
    unsafe { wrmsr(MSR_BIOS_SIGN_ID, 0, 0) };
    let pre = check_preconditions(
        unsafe { cpuid_eax(1) },
        unsafe { rdmsr(MSR_BIOS_SIGN_ID).1 },
        unsafe { rdmsr(MSR_FLEX_RATIO).0 },
    );
    if pre.is_err() {
        if orig != 0 {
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
            if unsafe { rdmsr(MSR_FLEX_RATIO).0 } & OC_LOCK_BIT != 0 {
                continue;
            }
        }
        let _ = program_socket(cpu_k, turbo_k, lock_k);
    }
    if orig != 0 {
        mp.switch_bsp(orig);
    }

    if let Some(tone) = cfg.beep {
        unsafe { pit_beep(tone.divisor()) };
    }
    EFI_SUCCESS
}

#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    // No diagnostics available (no ConOut by design). Halt this core; the
    // machine will be watchdogged/rebooted rather than silently corrupted.
    loop {
        x86_wait();
    }
}

#[inline]
fn x86_wait() {
    core::hint::spin_loop();
}
