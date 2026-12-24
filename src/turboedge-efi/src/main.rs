//! TurboEdge UEFI Shell application — runtime Haswell-EP FIVR/turbo tuning
//! and diagnostics, no BIOS reflash required (beyond the one-time 306F2
//! microcode removal; see the repo README).
//!
//! Unlike the DXE driver, this runs from the UEFI Shell where the console is
//! fully initialized — printing here is safe and is the whole point.
//!
//! Command grammar (same vocabulary is planned for the future OS CLI):
//!
//!   turboedge                     with \turbo-unlock.ini on the same volume:
//!                                 apply the file, then chainload the OS;
//!                                 without the file: diagnostics dump
//!   turboedge info                diagnostics dump for every socket
//!   turboedge apply <params...>   program sockets, e.g.
//!       turboedge apply core -30 vccin 1800 svid on uncore 12 33 turbo on lock on
//!   turboedge apply               read \turbo-unlock.ini, apply it and hand off
//!   turboedge help
//!
//! Parameter keys (bare form applies to every socket, a `1`..`8` suffix
//! targets one socket): `core|cache|sa <mV>`, `vccin <mV|none>`,
//! `svid on|off`, `uncore <min> <max>|none` (8..63), `ratio|ring <n|none>`
//! (all-core / ring ratio instead of the fused maximum, 8..120),
//! `bins <n,n,...|none>` (per-active-core-count ratios, 1C..: 1..=18
//! comma-separated values, trailing bins inherit the last, 0 = default),
//! `turbo on|off` (per-socket unlock), `lock on|off` (per-socket OC lock),
//! `beep low|med|high|off`.
//!
//! `\turbo-unlock.ini` is read from the root of the volume this image was
//! started from (see `turboedge_core::ini` and docs/turbo-unlock.ini for the
//! grammar). After a successful INI apply the app scans SimpleFileSystem
//! volumes and chainloads the OS loader with LoadImage/StartImage — same
//! flow as nv-uefi-unlocker, including `chain_target` / `chain_target_disk`
//! pins, firmware BootOrder resolution, the built-in candidate list and the
//! generic \EFI\BOOT\BOOTX64.EFI fallback.

#![no_std]
#![no_main]

use core::ffi::c_void;
use core::fmt::Write as _;

use turboedge_core::arch::{cpuid_eax, pit_beep, rdmsr, wrmsr, wrmsr64};
use turboedge_core::ini::{self, ChainTargetDisk, IniConfig};
use turboedge_core::mp::{
    package_leaders as select_package_leaders, ProcessorInfo, ProcessorLocation,
};
use turboedge_core::{
    check_preconditions, program_steps, probe_steps, BeepTone, Caps, ConfigError, CPUID_HASWELL_EP,
    CpuConfig, MAX_STEPS, MSR_BIOS_SIGN_ID, MSR_FLEX_RATIO, MSR_OC_MAILBOX,
    MSR_TURBO_RATIO_ACTIVATION, MSR_TURBO_RATIO_LIMIT, MSR_TURBO_RATIO_LIMIT_SECONDARY,
    MSR_UNCORE_RATIO_LIMIT, OC_LOCK_BIT, PreconditionError, Step, STEP_PLACEHOLDER,
};

// ---------------------------------------------------------------------------
// Minimal UEFI ABI (verified offsets; see docs/ser8989-re.md)
// ---------------------------------------------------------------------------

type Handle = *mut c_void;
type Status = usize;
const EFI_SUCCESS: Status = 0;
const EFI_NOT_FOUND: Status = 0x8000_0000_0000_000E;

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
    runtime_services: *mut c_void,
    boot_services: *mut c_void, // +0x60
}

const BS_FREE_POOL: usize = 0x48;
const BS_HANDLE_PROTOCOL: usize = 0x98;
const BS_LOAD_IMAGE: usize = 0xC8;
const BS_START_IMAGE: usize = 0xD0;
const BS_LOCATE_HANDLE_BUFFER: usize = 0x138;
const BS_LOCATE_PROTOCOL: usize = 0x140;
const RT_GET_VARIABLE: usize = 0x48;
const MP_GET_NUMBER_OF_PROCESSORS: usize = 0x00;
const MP_GET_PROCESSOR_INFO: usize = 0x08;
const MP_SWITCH_BSP: usize = 0x20;
const MP_WHO_AM_I: usize = 0x30;
const CONOUT_OUTPUT_STRING: usize = 0x08;

// SimpleFileSystem / File / DevicePath protocol vtable offsets.
const SFS_OPEN_VOLUME: usize = 0x08;
const FILE_OPEN: usize = 0x08;
const FILE_CLOSE: usize = 0x10;
// EFI_FILE_PROTOCOL: Revision, Open, Close, Delete, Read, ...
const FILE_READ: usize = 0x20;
const FILE_MODE_READ: u64 = 0x1;

const DP_TYPE_END: u8 = 0x7F;
const DP_TYPE_MEDIA: u8 = 0x04;
const DP_SUBTYPE_FILE: u8 = 0x04;
const DP_SUBTYPE_HD: u8 = 0x01;
const DP_END_ENTIRE: [u8; 4] = [0x7F, 0xFF, 0x04, 0x00];

const MP_SERVICES_GUID: [u8; 16] = [
    0x05, 0xA6, 0xDD, 0x3F, 0x6E, 0xA7, 0x46, 0x4F, 0xAD, 0x29, 0x12, 0xF4, 0x53, 0x1B, 0x3D, 0x08,
];
/// 5B1B31A1-9562-11d2-8E3F-00A0C969723B
const LOADED_IMAGE_GUID: [u8; 16] = [
    0xA1, 0x31, 0x1B, 0x5B, 0x62, 0x95, 0xD2, 0x11, 0x8E, 0x3F, 0x00, 0xA0, 0xC9, 0x69, 0x72, 0x3B,
];
/// 964E5B22-6459-11D2-8E39-00A0C969723B — EFI_SIMPLE_FILE_SYSTEM_PROTOCOL
const SIMPLE_FILE_SYSTEM_GUID: [u8; 16] = [
    0x22, 0x5B, 0x4E, 0x96, 0x59, 0x64, 0xD2, 0x11, 0x8E, 0x39, 0x00, 0xA0, 0xC9, 0x69, 0x72, 0x3B,
];
/// 09576E91-6D3F-11D2-8E39-00A0C969723B — EFI_DEVICE_PATH_PROTOCOL
const DEVICE_PATH_GUID: [u8; 16] = [
    0x91, 0x6E, 0x57, 0x09, 0x3F, 0x6D, 0xD2, 0x11, 0x8E, 0x39, 0x00, 0xA0, 0xC9, 0x69, 0x72, 0x3B,
];
/// 8BE4DF61-93CA-11D2-AA0D-00E098032B8C — EFI_GLOBAL_VARIABLE
const GLOBAL_VARIABLE_GUID: [u8; 16] = [
    0x61, 0xDF, 0xE4, 0x8B, 0xCA, 0x93, 0xD2, 0x11, 0xAA, 0x0D, 0x00, 0xE0, 0x98, 0x03, 0x2B, 0x8C,
];

type HandleProtocolFn = unsafe extern "efiapi" fn(*mut c_void, *const u8, *mut *mut c_void) -> Status;
type LocateProtocolFn = unsafe extern "efiapi" fn(*const u8, *mut c_void, *mut *mut c_void) -> Status;
type GetNumberOfProcessorsFn = unsafe extern "efiapi" fn(*mut c_void, *mut usize, *mut usize) -> Status;
type GetProcessorInfoFn = unsafe extern "efiapi" fn(*mut c_void, usize, *mut ProcessorInfo) -> Status;
type SwitchBspFn = unsafe extern "efiapi" fn(*mut c_void, usize, u8) -> Status;
type WhoAmIFn = unsafe extern "efiapi" fn(*mut c_void, *mut usize) -> Status;
type OutputStringFn = unsafe extern "efiapi" fn(*mut c_void, *const u16) -> Status;
type OpenVolumeFn = unsafe extern "efiapi" fn(*mut c_void, *mut *mut c_void) -> Status;
type FileOpenFn = unsafe extern "efiapi" fn(*mut c_void, *mut *mut c_void, *const u16, u64, u64) -> Status;
type FileReadFn = unsafe extern "efiapi" fn(*mut c_void, *mut usize, *mut u8) -> Status;
type FileCloseFn = unsafe extern "efiapi" fn(*mut c_void) -> Status;
type LocateHandleBufferFn = unsafe extern "efiapi" fn(u32, *const u8, *mut c_void, *mut usize, *mut *mut Handle) -> Status;
type FreePoolFn = unsafe extern "efiapi" fn(*mut c_void) -> Status;
type LoadImageFn =
    unsafe extern "efiapi" fn(u8, Handle, *const u8, *const c_void, usize, *mut Handle) -> Status;
type StartImageFn = unsafe extern "efiapi" fn(Handle, *mut usize, *mut *mut u16) -> Status;
type GetVariableFn =
    unsafe extern "efiapi" fn(*const u16, *const u8, *mut u32, *mut usize, *mut c_void) -> Status;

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
        // tmp was filled low nibble first; print high nibble first.
        for &d in tmp[..digits].iter().rev() {
            self.push(d);
        }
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

impl core::fmt::Write for Out {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        self.str(s);
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Same-volume file access (INI) and OS chainload (nv-uefi-unlocker flow)
// ---------------------------------------------------------------------------

const MAX_VOLUMES: usize = 32;
const MAX_DP_BYTES: usize = 2048;

static mut INI_BUF: [u8; ini::MAX_RAW_BYTES] = [0; ini::MAX_RAW_BYTES];
static mut BOOT_ORDER_BUF: [u8; 1024] = [0; 1024];
static mut BOOT_OPT_BUF: [u8; 4096] = [0; 4096];

/// Candidate OS loaders tried on every SimpleFileSystem volume, in the same
/// priority order as nv-uefi-unlocker: Windows first, Linux distro loaders
/// next; the generic removable-media default is handled separately last.
const CANDIDATES: &[&str] = &[
    "\\EFI\\Microsoft\\Boot\\bootmgfw.efi",
    "\\EFI\\ubuntu\\shimx64.efi",
    "\\EFI\\ubuntu\\grubx64.efi",
    "\\EFI\\fedora\\shimx64.efi",
    "\\EFI\\debian\\shimx64.efi",
    "\\EFI\\arch\\grubx64.efi",
    "\\EFI\\Manjaro\\grubx64.efi",
    "\\EFI\\opensuse\\shimx64.efi",
    "\\EFI\\grub\\grubx64.efi",
    "\\EFI\\systemd\\systemd-bootx64.efi",
    "\\EFI\\limine\\limine_x64.efi",
    "\\EFI\\shim\\shimx64.efi",
];
const GENERIC_LAST: &str = "\\EFI\\BOOT\\BOOTX64.EFI";

fn utf16_from_ascii(s: &str, out: &mut [u16]) -> Option<usize> {
    let b = s.as_bytes();
    if b.len() + 1 > out.len() {
        return None;
    }
    for (i, &c) in b.iter().enumerate() {
        if c == 0 || c > 0x7F {
            return None;
        }
        out[i] = c as u16;
    }
    out[b.len()] = 0;
    Some(b.len())
}

fn utf16_path_to_ascii(payload: &[u8], out: &mut [u8; 256]) -> Option<usize> {
    let mut n = 0usize;
    let mut i = 0usize;
    while i + 1 < payload.len() {
        let c = u16::from_le_bytes([payload[i], payload[i + 1]]);
        if c == 0 {
            break;
        }
        if c < 0x20 || c >= 0x7F || n >= ini::MAX_CHAIN_TARGET {
            return None;
        }
        out[n] = c as u8;
        n += 1;
        i += 2;
    }
    if n == 0 || out[0] != b'\\' {
        return None;
    }
    Some(n)
}

unsafe fn loaded_image_ptr(image: Handle, st: *mut SystemTable) -> Option<*mut u8> {
    let bs = unsafe { (*st).boot_services };
    let handle_proto: HandleProtocolFn =
        unsafe { core::mem::transmute(vfn(bs, BS_HANDLE_PROTOCOL)) };
    let mut li: *mut c_void = core::ptr::null_mut();
    let r = unsafe { handle_proto(image, LOADED_IMAGE_GUID.as_ptr(), &mut li) };
    if r == EFI_SUCCESS && !li.is_null() {
        Some(li.cast::<u8>())
    } else {
        None
    }
}

unsafe fn image_device_handle(image: Handle, st: *mut SystemTable) -> Option<Handle> {
    let li = unsafe { loaded_image_ptr(image, st) }?;
    let dev = unsafe { *(li.add(0x18).cast::<Handle>()) };
    if dev.is_null() {
        None
    } else {
        Some(dev)
    }
}

unsafe fn open_volume_root(device: Handle, st: *mut SystemTable) -> Option<*mut c_void> {
    let bs = unsafe { (*st).boot_services };
    let handle_proto: HandleProtocolFn =
        unsafe { core::mem::transmute(vfn(bs, BS_HANDLE_PROTOCOL)) };
    let mut sfs: *mut c_void = core::ptr::null_mut();
    let r = unsafe { handle_proto(device, SIMPLE_FILE_SYSTEM_GUID.as_ptr(), &mut sfs) };
    if r != EFI_SUCCESS || sfs.is_null() {
        return None;
    }
    let open_volume: OpenVolumeFn = unsafe { core::mem::transmute(vfn(sfs, SFS_OPEN_VOLUME)) };
    let mut root: *mut c_void = core::ptr::null_mut();
    let r = unsafe { open_volume(sfs, &mut root) };
    if r == EFI_SUCCESS && !root.is_null() {
        Some(root)
    } else {
        None
    }
}

unsafe fn file_open(root: *mut c_void, path: *const u16) -> Result<*mut c_void, Status> {
    let open: FileOpenFn = unsafe { core::mem::transmute(vfn(root, FILE_OPEN)) };
    let mut f: *mut c_void = core::ptr::null_mut();
    let r = unsafe { open(root, &mut f, path, FILE_MODE_READ, 0) };
    if r == EFI_SUCCESS && !f.is_null() {
        Ok(f)
    } else {
        Err(r)
    }
}

unsafe fn file_close(f: *mut c_void) {
    let close: FileCloseFn = unsafe { core::mem::transmute(vfn(f, FILE_CLOSE)) };
    let _ = unsafe { close(f) };
}

unsafe fn volume_file_exists(handle: Handle, st: *mut SystemTable, path: &str) -> bool {
    let mut pbuf = [0u16; 128];
    if utf16_from_ascii(path, &mut pbuf).is_none() {
        return false;
    }
    let Some(root) = (unsafe { open_volume_root(handle, st) }) else {
        return false;
    };
    let found = match unsafe { file_open(root, pbuf.as_ptr()) } {
        Ok(f) => {
            unsafe { file_close(f) };
            true
        }
        Err(_) => false,
    };
    unsafe { file_close(root) };
    found
}

unsafe fn volume_dp(handle: Handle, st: *mut SystemTable) -> Option<*const u8> {
    let bs = unsafe { (*st).boot_services };
    let handle_proto: HandleProtocolFn =
        unsafe { core::mem::transmute(vfn(bs, BS_HANDLE_PROTOCOL)) };
    let mut dp: *mut c_void = core::ptr::null_mut();
    let r = unsafe { handle_proto(handle, DEVICE_PATH_GUID.as_ptr(), &mut dp) };
    if r == EFI_SUCCESS && !dp.is_null() {
        Some(dp.cast::<u8>())
    } else {
        None
    }
}

unsafe fn dp_total_len(ptr: *const u8) -> Option<usize> {
    if ptr.is_null() {
        return None;
    }
    let mut off = 0usize;
    while off + 4 <= MAX_DP_BYTES {
        let ty = unsafe { *ptr.add(off) };
        let len = u16::from_le_bytes(unsafe { [*ptr.add(off + 2), *ptr.add(off + 3)] }) as usize;
        if len < 4 || off + len > MAX_DP_BYTES {
            return None;
        }
        off += len;
        if ty == DP_TYPE_END {
            return Some(off);
        }
    }
    None
}

unsafe fn dp_slice<'a>(handle: Handle, st: *mut SystemTable) -> Option<&'a [u8]> {
    let ptr = unsafe { volume_dp(handle, st) }?;
    let len = unsafe { dp_total_len(ptr) }?;
    Some(unsafe { core::slice::from_raw_parts(ptr, len) })
}

/// `base` (with END_ENTIRE) + FilePath(path) + END_ENTIRE into `out`.
fn build_full_dp(base: &[u8], path: &str, out: &mut [u8]) -> Option<usize> {
    if base.len() < 4 {
        return None;
    }
    let end = base.len() - 4;
    if &base[end..] != DP_END_ENTIRE.as_slice() {
        return None;
    }
    let node_len = 4 + 2 * (path.len() + 1);
    if node_len > u16::MAX as usize || end + node_len + 4 > out.len() {
        return None;
    }
    out[..end].copy_from_slice(&base[..end]);
    let mut o = end;
    out[o] = DP_TYPE_MEDIA;
    out[o + 1] = DP_SUBTYPE_FILE;
    out[o + 2..o + 4].copy_from_slice(&(node_len as u16).to_le_bytes());
    o += 4;
    for b in path.bytes() {
        out[o] = b;
        out[o + 1] = 0;
        o += 2;
    }
    out[o] = 0;
    out[o + 1] = 0;
    o += 2;
    out[o..o + 4].copy_from_slice(&DP_END_ENTIRE);
    Some(o + 4)
}

unsafe fn is_own_volume(image: Handle, st: *mut SystemTable, handle: Handle) -> bool {
    let Some(li) = (unsafe { loaded_image_ptr(image, st) }) else {
        return false;
    };
    let dev = unsafe { *(li.add(0x18).cast::<Handle>()) };
    if dev == handle {
        return true;
    }
    let fp = unsafe { *(li.add(0x20).cast::<*const u8>()) };
    if fp.is_null() {
        return false;
    }
    let mut off = 0usize;
    let mut prefix = None;
    while off + 4 <= MAX_DP_BYTES {
        let ty = unsafe { *fp.add(off) };
        let len = u16::from_le_bytes(unsafe { [*fp.add(off + 2), *fp.add(off + 3)] }) as usize;
        if len < 4 || off + len > MAX_DP_BYTES {
            break;
        }
        if ty == DP_TYPE_END {
            break;
        }
        if ty == DP_TYPE_MEDIA && unsafe { *fp.add(off + 1) } == DP_SUBTYPE_FILE {
            prefix = Some(off);
            break;
        }
        off += len;
    }
    let Some(prefix_len) = prefix else {
        return false;
    };
    if prefix_len == 0 {
        return false;
    }
    let Some(vdp) = (unsafe { dp_slice(handle, st) }) else {
        return false;
    };
    if vdp.len() < 4 || vdp.len() - 4 != prefix_len {
        return false;
    }
    let mut i = 0usize;
    while i < prefix_len {
        if unsafe { *fp.add(i) } != vdp[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// LoadImage/StartImage the loader at `path` on `vol`. Returns true when
/// LoadImage + StartImage both returned success (control may also have
/// passed to an OS loader that never returned).
unsafe fn start_loader(
    out: &mut Out,
    st: *mut SystemTable,
    image: Handle,
    vol: Handle,
    path: &str,
) -> bool {
    let Some(base) = (unsafe { dp_slice(vol, st) }) else {
        out.str("CHAIN: volume has no device path\n");
        return false;
    };
    let mut full = [0u8; 1024];
    if build_full_dp(base, path, &mut full).is_none() {
        out.str("CHAIN: device-path splice failed\n");
        return false;
    }
    let bs = unsafe { (*st).boot_services };
    let load: LoadImageFn = unsafe { core::mem::transmute(vfn(bs, BS_LOAD_IMAGE)) };
    let mut child: Handle = core::ptr::null_mut();
    let r = unsafe {
        load(
            0,
            image,
            full.as_ptr(),
            core::ptr::null(),
            0,
            &mut child,
        )
    };
    if r != EFI_SUCCESS || child.is_null() {
        let _ = write!(out, "CHAIN: LoadImage failed (status 0x{:X})\n", r);
        return false;
    }
    let start: StartImageFn = unsafe { core::mem::transmute(vfn(bs, BS_START_IMAGE)) };
    let mut exit_size = 0usize;
    let mut exit_data: *mut u16 = core::ptr::null_mut();
    out.flush();
    let r = unsafe { start(child, &mut exit_size, &mut exit_data) };
    if r == EFI_SUCCESS {
        out.str("CHAIN: loader returned success\n");
        true
    } else {
        let _ = write!(out, "CHAIN: StartImage failed (status 0x{:X})\n", r);
        false
    }
}

unsafe fn enumerate_volumes(st: *mut SystemTable) -> ([Handle; MAX_VOLUMES], usize) {
    let mut arr: [Handle; MAX_VOLUMES] = [core::ptr::null_mut(); MAX_VOLUMES];
    let mut n = 0usize;
    let bs = unsafe { (*st).boot_services };
    let locate: LocateHandleBufferFn =
        unsafe { core::mem::transmute(vfn(bs, BS_LOCATE_HANDLE_BUFFER)) };
    let mut count = 0usize;
    let mut buf: *mut Handle = core::ptr::null_mut();
    let r = unsafe {
        locate(
            2, // ByProtocol
            SIMPLE_FILE_SYSTEM_GUID.as_ptr(),
            core::ptr::null_mut(),
            &mut count,
            &mut buf,
        )
    };
    if r == EFI_SUCCESS && !buf.is_null() {
        let slice = unsafe { core::slice::from_raw_parts(buf, count) };
        for &h in slice {
            if n < MAX_VOLUMES {
                arr[n] = h;
                n += 1;
            }
        }
        let free: FreePoolFn = unsafe { core::mem::transmute(vfn(bs, BS_FREE_POOL)) };
        let _ = unsafe { free(buf.cast()) };
    }
    (arr, n)
}

unsafe fn volume_matches_disk(handle: Handle, st: *mut SystemTable, sel: &ChainTargetDisk) -> bool {
    let Some(dp) = (unsafe { dp_slice(handle, st) }) else {
        return false;
    };
    ini::hd_node_matches(dp, sel)
}

fn hd_identity_matches(vol_dp: &[u8], opt_hd: &[u8]) -> bool {
    if opt_hd.len() < 42 {
        return false;
    }
    let mut off = 0usize;
    while off + 4 <= vol_dp.len() {
        let len = u16::from_le_bytes([vol_dp[off + 2], vol_dp[off + 3]]) as usize;
        if len < 4 || off + len > vol_dp.len() {
            break;
        }
        let ty = vol_dp[off];
        let sub = vol_dp[off + 1];
        if ty == DP_TYPE_END {
            break;
        }
        if ty == DP_TYPE_MEDIA && sub == DP_SUBTYPE_HD && len >= 42 {
            if &vol_dp[off + 4..off + 8] == &opt_hd[4..8]
                && &vol_dp[off + 24..off + 40] == &opt_hd[24..40]
                && vol_dp[off + 40] == opt_hd[40]
                && vol_dp[off + 41] == opt_hd[41]
            {
                return true;
            }
        }
        off += len;
    }
    false
}

fn boot_var_name(num: u16, out: &mut [u16; 12]) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    out[0] = b'B' as u16;
    out[1] = b'o' as u16;
    out[2] = b'o' as u16;
    out[3] = b't' as u16;
    out[4] = HEX[((num >> 12) & 0xF) as usize] as u16;
    out[5] = HEX[((num >> 8) & 0xF) as usize] as u16;
    out[6] = HEX[((num >> 4) & 0xF) as usize] as u16;
    out[7] = HEX[(num & 0xF) as usize] as u16;
    out[8] = 0;
}

unsafe fn runtime_get_variable(
    st: *mut SystemTable,
    name: *const u16,
    buf: &mut [u8],
) -> Option<usize> {
    let rt = unsafe { (*st).runtime_services };
    if rt.is_null() {
        return None;
    }
    let get: GetVariableFn = unsafe { core::mem::transmute(vfn(rt, RT_GET_VARIABLE)) };
    let mut attrs: u32 = 0;
    let mut size = buf.len();
    let r = unsafe {
        get(
            name,
            GLOBAL_VARIABLE_GUID.as_ptr(),
            &mut attrs,
            &mut size,
            buf.as_mut_ptr().cast(),
        )
    };
    if r == EFI_SUCCESS && size <= buf.len() {
        Some(size)
    } else {
        None
    }
}

/// Follow the firmware's BootOrder to its first resolvable OS loader on a
/// volume, skipping BootCurrent and our own volume (same precedence as
/// nv-uefi-unlocker's firmware-resolve pass).
unsafe fn try_firmware_chainload(
    out: &mut Out,
    st: *mut SystemTable,
    image: Handle,
    volumes: &[Handle],
    filter: &[bool],
    use_filter: bool,
) -> bool {
    let mut order_name = [0u16; 12];
    if utf16_from_ascii("BootOrder", &mut order_name).is_none() {
        return false;
    }
    let order_buf = unsafe { &mut *core::ptr::addr_of_mut!(BOOT_ORDER_BUF) };
    let Some(order_len) = (unsafe { runtime_get_variable(st, order_name.as_ptr(), order_buf) })
    else {
        return false;
    };
    let mut current_num: Option<u16> = None;
    let mut cur_name = [0u16; 12];
    if utf16_from_ascii("BootCurrent", &mut cur_name).is_some() {
        let mut cur_buf = [0u8; 4];
        if let Some(n) = unsafe { runtime_get_variable(st, cur_name.as_ptr(), &mut cur_buf) } {
            if n >= 2 {
                current_num = Some(u16::from_le_bytes([cur_buf[0], cur_buf[1]]));
            }
        }
    }
    let mut off = 0usize;
    while off + 2 <= order_len {
        let num = u16::from_le_bytes([order_buf[off], order_buf[off + 1]]);
        off += 2;
        if Some(num) == current_num {
            continue;
        }
        let mut bname = [0u16; 12];
        boot_var_name(num, &mut bname);
        let opt_buf = unsafe { &mut *core::ptr::addr_of_mut!(BOOT_OPT_BUF) };
        let Some(opt_len) = (unsafe { runtime_get_variable(st, bname.as_ptr(), opt_buf) }) else {
            continue;
        };
        if opt_len < 6 {
            continue;
        }
        let fplen = u16::from_le_bytes([opt_buf[4], opt_buf[5]]) as usize;
        let mut p = 6usize;
        let mut dp_start = None;
        while p + 1 < opt_len {
            let c = u16::from_le_bytes([opt_buf[p], opt_buf[p + 1]]);
            p += 2;
            if c == 0 {
                dp_start = Some(p);
                break;
            }
        }
        let Some(dp_start) = dp_start else {
            continue;
        };
        if fplen < 4 || dp_start + fplen > opt_len {
            continue;
        }
        let dp = &opt_buf[dp_start..dp_start + fplen];
        let mut file_range: Option<(usize, usize)> = None;
        let mut hd_range: Option<(usize, usize)> = None;
        let mut noff = 0usize;
        while noff + 4 <= dp.len() {
            let len = u16::from_le_bytes([dp[noff + 2], dp[noff + 3]]) as usize;
            if len < 4 || noff + len > dp.len() {
                break;
            }
            let ty = dp[noff];
            let sub = dp[noff + 1];
            if ty == DP_TYPE_END {
                break;
            }
            if ty == DP_TYPE_MEDIA && sub == DP_SUBTYPE_FILE && file_range.is_none() {
                file_range = Some((noff, noff + len));
            }
            if ty == DP_TYPE_MEDIA && sub == DP_SUBTYPE_HD && hd_range.is_none() {
                hd_range = Some((noff, noff + len));
            }
            noff += len;
        }
        let Some((fs, fe)) = file_range else {
            continue;
        };
        if fe < fs + 4 {
            continue;
        }
        let mut pbuf = [0u8; 256];
        let Some(plen) = utf16_path_to_ascii(&dp[fs + 4..fe], &mut pbuf) else {
            continue;
        };
        let Ok(path) = core::str::from_utf8(&pbuf[..plen]) else {
            continue;
        };
        for (i, &vol) in volumes.iter().enumerate() {
            if use_filter && !filter.get(i).copied().unwrap_or(true) {
                continue;
            }
            if unsafe { is_own_volume(image, st, vol) } {
                continue;
            }
            if let Some((hs, he)) = hd_range {
                let Some(vdp) = (unsafe { dp_slice(vol, st) }) else {
                    continue;
                };
                if !hd_identity_matches(vdp, &dp[hs..he]) {
                    continue;
                }
            }
            if unsafe { volume_file_exists(vol, st, path) } {
                let _ = write!(out, "CHAIN-BOOT: Boot{:04X} -> {} (volume {})\n", num, path, i);
                out.flush();
                if unsafe { start_loader(out, st, image, vol, path) } {
                    return true;
                }
            }
        }
    }
    false
}

/// Chainload the OS with the nv-uefi-unlocker precedence: pinned
/// `chain_target` -> firmware BootOrder -> built-in candidate scan ->
/// generic \EFI\BOOT\BOOTX64.EFI on another volume.
fn cmd_chainload(
    out: &mut Out,
    st: *mut SystemTable,
    image: Handle,
    chain_target: Option<&str>,
    chain_target_disk: Option<ChainTargetDisk>,
) -> bool {
    out.flush();
    let (vols_arr, n) = unsafe { enumerate_volumes(st) };
    if n == 0 {
        out.str("CHAIN: no SimpleFileSystem volumes — cannot chainload\n");
        return false;
    }
    let volumes = &vols_arr[..n];
    let mut filter = [true; MAX_VOLUMES];
    let mut use_filter = false;
    if let Some(sel) = chain_target_disk {
        let mut any = false;
        for i in 0..n {
            filter[i] = unsafe { volume_matches_disk(volumes[i], st, &sel) };
            any |= filter[i];
        }
        if any {
            use_filter = true;
        } else {
            out.str("CHAIN: chain_target_disk matched no volume — full scan\n");
        }
    }

    if let Some(path) = chain_target {
        out.str("CHAIN: trying pinned chain_target ");
        out.str(path);
        out.str("\n");
        for i in 0..n {
            if use_filter && !filter[i] {
                continue;
            }
            if unsafe { volume_file_exists(volumes[i], st, path) } {
                let _ = write!(out, "CHAIN: pinned loader found on volume {}\n", i);
                if unsafe { start_loader(out, st, image, volumes[i], path) } {
                    return true;
                }
            }
        }
        out.str("CHAIN: pinned target not found or failed — falling back\n");
    }

    if unsafe { try_firmware_chainload(out, st, image, volumes, &filter, use_filter) } {
        return true;
    }

    for path in CANDIDATES {
        for i in 0..n {
            if use_filter && !filter[i] {
                continue;
            }
            if unsafe { volume_file_exists(volumes[i], st, path) } {
                let _ = write!(out, "CHAIN: trying {} on volume {}\n", path, i);
                if unsafe { start_loader(out, st, image, volumes[i], path) } {
                    return true;
                }
            }
        }
    }

    for i in 0..n {
        if use_filter && !filter[i] {
            continue;
        }
        if unsafe { is_own_volume(image, st, volumes[i]) } {
            continue;
        }
        if unsafe { volume_file_exists(volumes[i], st, GENERIC_LAST) } {
            let _ = write!(out, "CHAIN: trying generic {} on volume {}\n", GENERIC_LAST, i);
            if unsafe { start_loader(out, st, image, volumes[i], GENERIC_LAST) } {
                return true;
            }
        }
    }

    out.str("CHAIN: no OS loader found — staying in shell\n");
    false
}

enum IniRead {
    Absent,
    Failed { stage: &'static str, status: Status },
    Content(usize),
}

unsafe fn read_same_volume_ini(image: Handle, st: *mut SystemTable) -> IniRead {
    let Some(dev) = (unsafe { image_device_handle(image, st) }) else {
        return IniRead::Absent;
    };
    let Some(root) = (unsafe { open_volume_root(dev, st) }) else {
        return IniRead::Absent;
    };
    let mut pbuf = [0u16; 64];
    if utf16_from_ascii(ini::INI_PATH, &mut pbuf).is_none() {
        unsafe { file_close(root) };
        return IniRead::Absent;
    }
    let f = match unsafe { file_open(root, pbuf.as_ptr()) } {
        Ok(f) => f,
        Err(e) => {
            unsafe { file_close(root) };
            if e == EFI_NOT_FOUND {
                return IniRead::Absent;
            }
            return IniRead::Failed { stage: "open", status: e };
        }
    };
    let read_fn: FileReadFn = unsafe { core::mem::transmute(vfn(f, FILE_READ)) };
    let dst = core::ptr::addr_of_mut!(INI_BUF) as *mut u8;
    let mut len = 0usize;
    loop {
        if len >= ini::MAX_RAW_BYTES {
            let mut extra = 0u8;
            let mut n = 1usize;
            let r = unsafe { read_fn(f, &mut n, &mut extra) };
            unsafe {
                file_close(f);
                file_close(root);
            }
            if r == EFI_SUCCESS && n > 0 {
                return IniRead::Failed { stage: "size limit", status: ini::MAX_RAW_BYTES as Status };
            }
            return IniRead::Content(len);
        }
        let space = ini::MAX_RAW_BYTES - len;
        let mut n = core::cmp::min(space, 512);
        let r = unsafe { read_fn(f, &mut n, dst.add(len)) };
        if r != EFI_SUCCESS {
            unsafe {
                file_close(f);
                file_close(root);
            }
            return IniRead::Failed { stage: "read", status: r };
        }
        if n == 0 {
            break;
        }
        len += n;
    }
    unsafe {
        file_close(f);
        file_close(root);
    }
    IniRead::Content(len)
}

// ---------------------------------------------------------------------------
// MP services
// ---------------------------------------------------------------------------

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

    fn who_am_i(&self) -> Option<usize> {
        let f: WhoAmIFn = unsafe { core::mem::transmute(vfn(self.proto, MP_WHO_AM_I)) };
        let mut me = 0usize;
        if unsafe { f(self.proto, &mut me) } == EFI_SUCCESS {
            Some(me)
        } else {
            None
        }
    }

    fn switch_bsp(&self, processor: usize) -> bool {
        let f: SwitchBspFn = unsafe { core::mem::transmute(vfn(self.proto, MP_SWITCH_BSP)) };
        let r = unsafe { f(self.proto, processor, 1) };
        r == EFI_SUCCESS
    }

    /// Package number and status flags of a processor index, or `None` when
    /// the firmware does not provide usable topology information.
    fn processor_location(&self, processor: usize) -> Option<ProcessorLocation> {
        let f: GetProcessorInfoFn = unsafe { core::mem::transmute(vfn(self.proto, MP_GET_PROCESSOR_INFO)) };
        let mut info = ProcessorInfo::UNKNOWN;
        if unsafe { f(self.proto, processor, &mut info) } == EFI_SUCCESS && info.package != u32::MAX {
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

    // Check the CPU model before touching any model-specific MSR. This keeps
    // diagnostics safe on non-Haswell-EP CPUs where 0x194/0x620/0x1AD..0x1AF
    // may be reserved.
    let cpuid = unsafe { cpuid_eax(1) };
    out.str("  CPUID(1).EAX : 0x");
    out.u32_hex(cpuid);
    if !CPUID_HASWELL_EP.contains(&cpuid) {
        out.str("  (NOT Haswell-EP 306F2/F3/F4 — skipping MSR diagnostics)\n");
        return;
    }
    out.str("\n");

    unsafe { wrmsr(MSR_BIOS_SIGN_ID, 0, 0) };
    let cpuid = unsafe { cpuid_eax(1) };
    let uc_rev = unsafe { rdmsr(MSR_BIOS_SIGN_ID).1 };
    let flex = unsafe { rdmsr(MSR_FLEX_RATIO).0 };
    let uncore = unsafe { rdmsr(MSR_UNCORE_RATIO_LIMIT) };
    let t1ad = unsafe { rdmsr(MSR_TURBO_RATIO_LIMIT) };
    let t1ae = unsafe { rdmsr(MSR_TURBO_RATIO_LIMIT_SECONDARY) };
    let t1af = unsafe { rdmsr(MSR_TURBO_RATIO_ACTIVATION) };

    out.str("  microcode rev : 0x");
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

    let Some(orig) = mp.who_am_i() else {
        out.str("WhoAmI failed — cannot safely enumerate sockets\n");
        return;
    };
    let mut switched = false;
    if orig != 0 {
        if !mp.switch_bsp(0) {
            out.str("SwitchBSP(0) failed — cannot safely enumerate sockets\n");
            return;
        }
        switched = true;
    }
    // one diagnostics block per package the board actually has (up to 8)
    let leaders = mp.package_leaders(n);
    for (k, l) in leaders.iter().enumerate() {
        let Some(p) = *l else { continue };
        if k > 0 {
            if !mp.switch_bsp(p) {
                out.str("CPU");
                out.u64_dec(k as u64 + 1);
                out.str(": SwitchBSP failed\n");
                continue;
            }
            switched = true;
        }
        socket_diagnostics(out, k + 1);
    }
    if switched && !mp.switch_bsp(orig) {
        out.str("warning: failed to restore original BSP\n");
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
    // Reject unsupported CPUs before locating MP Services or touching MSRs.
    let cpuid = unsafe { cpuid_eax(1) };
    if !CPUID_HASWELL_EP.contains(&cpuid) {
        print_precondition_error(out, PreconditionError::WrongCpu { cpuid });
        out.str("nothing programmed\n");
        return;
    }
    let Some(mp) = Mp::locate(st) else {
        out.str("MP Services protocol not found\n");
        return;
    };
    let n = mp.number_of_processors();
    let Some(orig) = mp.who_am_i() else {
        out.str("WhoAmI failed — nothing programmed\n");
        return;
    };
    let mut switched = false;
    if orig != 0 {
        if !mp.switch_bsp(0) {
            out.str("SwitchBSP(0) failed — nothing programmed\n");
            return;
        }
        switched = true;
    }

    unsafe { wrmsr(MSR_BIOS_SIGN_ID, 0, 0) };
    let cpuid = unsafe { cpuid_eax(1) };
    let uc_rev = unsafe { rdmsr(MSR_BIOS_SIGN_ID).1 };
    let flex = unsafe { rdmsr(MSR_FLEX_RATIO).0 };
    if let Err(e) = check_preconditions(cpuid, uc_rev, flex) {
        print_precondition_error(out, e);
        out.str("nothing programmed\n");
        if switched && !mp.switch_bsp(orig) {
            out.str("warning: failed to restore original BSP\n");
        }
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
            switched = true;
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

    if switched && !mp.switch_bsp(orig) {
        out.str("warning: failed to restore original BSP\n");
    }
    out.str(if any_fail { "done with failures\n" } else { "done\n" });
    out.str("note: FIVR offsets are volatile (cleared by reset); OC lock is sticky until reset\n");
    if let Some(tone) = req.beep {
        unsafe { pit_beep(tone.divisor()) };
    }
}

fn request_from_ini(cfg: &IniConfig<'_>) -> ApplyRequest {
    let mut req = ApplyRequest::new();
    for k in 0..8 {
        req.sockets[k] = SocketCfg { cpu: cfg.sockets[k].cpu, present: cfg.sockets[k].present };
        req.turbo[k] = cfg.sockets[k].turbo;
        req.lock[k] = cfg.sockets[k].lock;
    }
    req.beep = cfg.beep;
    req
}

/// Default boot-app flow: read `\turbo-unlock.ini` from our own volume,
/// apply every entry, then chainload the OS. Without the file, behave like
/// the historical diagnostics command.
fn cmd_ini(out: &mut Out, st: *mut SystemTable, image: Handle) {
    match unsafe { read_same_volume_ini(image, st) } {
        IniRead::Absent => {
            out.str("INI: ");
            out.str(ini::INI_PATH);
            out.str(" not found — showing diagnostics\n");
            cmd_info(out, st);
        }
        IniRead::Failed { stage, status } => {
            out.str("INI: read failed (");
            out.str(stage);
            out.str(") status 0x");
            out.u64_hex(status as u64);
            out.str("\n");
        }
        IniRead::Content(len) => {
            let raw = unsafe {
                core::slice::from_raw_parts(core::ptr::addr_of!(INI_BUF) as *const u8, len)
            };
            match ini::parse(raw) {
                Err(e) => {
                    out.str("INI: refused: ");
                    let _ = write!(out, "{}", e);
                    out.str("\n");
                }
                Ok(cfg) => {
                    out.str("INI: ");
                    out.str(ini::INI_PATH);
                    out.str(" loaded\n");
                    for w in cfg.warnings() {
                        out.str("INI-WARNING: line ");
                        out.u64_dec(w.line as u64);
                        out.str(": unknown key '");
                        out.str(w.key);
                        out.str("' ignored\n");
                    }
                    let req = request_from_ini(&cfg);
                    cmd_apply(out, st, &req);
                    if cfg.chainload {
                        out.str("CHAIN: handing off to the OS loader\n");
                        cmd_chainload(out, st, image, cfg.chain_target, cfg.chain_target_disk);
                    } else {
                        out.str("CHAIN: skipped (chainload = off)\n");
                    }
                }
            }
        }
    }
    out.flush();
}

fn cmd_help(out: &mut Out) {
    out.str(
        "commands:\n\
         \x20 turboedge                apply \\turbo-unlock.ini (same volume root)\n\
         \x20                          then chainload the OS; no INI: diagnostics\n\
         \x20 turboedge info           diagnostics for every socket\n\
         \x20 turboedge apply <params> program sockets from the command line\n\
         \x20 turboedge apply          same as no-arg: INI apply + chainload\n\
         \n\
         params (bare = every socket, a 1..8 suffix = one socket):\n\
         \x20 core|cache|sa <mV>      voltage offset, -1000..1000, 0 = skip\n\
         \x20 vccin <mV|none>        fixed VCCIN 1000..2500\n\
         \x20 svid on|off            SVID/FIVR 'bug' (needs explicit vccin)\n\
         \x20 uncore <min> <max>     ratio window 8..63 (or 'none')\n\
         \x20 ratio|ring <n|none>    core/ring ratio 8..120 (or 'none')\n\
         \x20 bins <list|none>       1C..18C ratios, comma-separated\n\
         \x20 turbo on|off           all-core ratio unlock from mailbox caps\n\
         \x20 lock on|off            OC_LOCK (MSR 0x194 bit 20)\n\
         \x20 beep low|med|high|off  completion beep\n\
         \n\
         INI keys: all params above (bare = all sockets, core2..core8 etc. per\n\
         socket, optional [cpu1]..[cpu8] sections), plus beep, chainload on|off,\n\
         chain_target = \\EFI\\...\\loader.efi, chain_target_disk = GUID|\n\
         hd(partN,sigGUID). See docs/turbo-unlock.ini for a template.\n\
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

    if args.count == 0 {
        cmd_ini(&mut out, st, image);
    } else if eq_ignore_case(args.tokens[0], "info") {
        cmd_info(&mut out, st);
    } else if eq_ignore_case(args.tokens[0], "help") || eq_ignore_case(args.tokens[0], "?") {
        cmd_help(&mut out);
    } else if eq_ignore_case(args.tokens[0], "apply") {
        if args.count == 1 {
            cmd_ini(&mut out, st, image);
        } else {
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
