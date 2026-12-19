//! Raw x86 primitives shared by the DXE driver, the PEI module and the Shell
//! application.
//!
//! `unsafe` by design: these map 1:1 to instructions. The pure-logic layer of
//! this crate never calls them; front-ends do, which keeps the wrmsr sequence
//! fully unit-testable on the host.

use core::arch::asm;

/// `rdmsr` → (EAX, EDX).
///
/// # Safety
/// `msr` must exist on the CPU; a reserved index raises #GP.
#[inline]
pub unsafe fn rdmsr(msr: u32) -> (u32, u32) {
    let (lo, hi): (u32, u32);
    unsafe {
        asm!("rdmsr", in("ecx") msr, out("eax") lo, out("edx") hi, options(nostack));
    }
    (lo, hi)
}

/// `wrmsr` with the value split per the register pair.
///
/// # Safety
/// `msr` must exist and accept the written value; reserved bits raise #GP.
#[inline]
pub unsafe fn wrmsr(msr: u32, lo: u32, hi: u32) {
    unsafe {
        asm!("wrmsr", in("ecx") msr, in("eax") lo, in("edx") hi, options(nostack));
    }
}

/// Full 64-bit write helper: value = EDX:EAX.
///
/// # Safety
/// Same contract as [`wrmsr`].
#[inline]
pub unsafe fn wrmsr64(msr: u32, value: u64) {
    unsafe { wrmsr(msr, value as u32, (value >> 32) as u32) }
}

/// `cpuid` leaf → EAX (all we need: CPUID(1).EAX stepping check).
/// EBX/ECX/EDX are clobbered (EBX is LLVM-reserved on the x86_64 target and
/// needs no declaration; the IA32 build — `turboedge-pei` — declares it,
/// because there `ebx` is an allocatable register that `cpuid` trashes).
///
/// # Safety
/// `cpuid` never faults; the caller decides whether the leaf is meaningful.
#[inline]
pub unsafe fn cpuid_eax(leaf: u32) -> u32 {
    #[cfg(target_arch = "x86_64")]
    unsafe {
        let a: u32;
        asm!("cpuid", inout("eax") leaf => a, out("ecx") _, out("edx") _, options(nostack));
        a
    }
    #[cfg(target_arch = "x86")]
    unsafe {
        let a: u32;
        asm!(
            "cpuid",
            inout("eax") leaf => a,
            out("ecx") _,
            out("edx") _,
            lateout("ebx") _,
            options(nostack),
        );
        a
    }
}

/// Byte out to an I/O port.
///
/// # Safety
/// `port` must belong to a device that tolerates writes.
#[inline]
pub unsafe fn outb(port: u16, val: u8) {
    unsafe { asm!("out dx, al", in("dx") port, in("al") val, options(nostack, preserves_flags)) }
}

/// Byte in from an I/O port.
///
/// # Safety
/// `port` must belong to a device that answers reads.
#[inline]
pub unsafe fn inb(port: u16) -> u8 {
    let v: u8;
    unsafe { asm!("in al, dx", in("dx") port, out("al") v, options(nostack, preserves_flags)) };
    v
}

/// ~3000×3000 `loop` iterations — the ser8989 beep duration.
#[inline]
unsafe fn beep_delay() {
    // The saved loop counter rides the pointer-width stack slot; x86_64 and
    // IA32 only differ in the `push`/`pop` register spelling.
    #[cfg(target_pointer_width = "64")]
    unsafe {
        asm!(
            "mov ecx, 3000",
            "2:",
            "push rcx",
            "mov ecx, 3000",
            "3:",
            "loop 3b",
            "pop rcx",
            "loop 2b",
            out("ecx") _,
        );
    }
    #[cfg(target_pointer_width = "32")]
    unsafe {
        asm!(
            "mov ecx, 3000",
            "2:",
            "push ecx",
            "mov ecx, 3000",
            "3:",
            "loop 3b",
            "pop ecx",
            "loop 2b",
            out("ecx") _,
        );
    }
}

/// One PIT channel-2 beep. `divisor` is the tone (smaller = higher);
/// 4000 = low, 1000 = medium, 256 = high (S3TurboTool "Тональность").
/// Beep via PIT channel 2 for the ser8989 duration.
///
/// # Safety
/// Fiddles with port 0x61 and PIT state; call before any other PIT user exists.
pub unsafe fn pit_beep(divisor: u16) {
    unsafe {
        let saved = inb(0x61);
        outb(0x61, saved | 0x03); // gate + data on
        outb(0x43, 0xB6); // ch2, mode 3 (square), lo/hi bytes
        outb(0x42, (divisor & 0xFF) as u8);
        outb(0x42, (divisor >> 8) as u8);
        beep_delay();
        outb(0x61, saved & 0xFC); // speaker off, restore other bits
    }
}
