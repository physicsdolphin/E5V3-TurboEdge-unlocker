//! Generic `EFI_MP_SERVICES_PROTOCOL` / PI MP-services PPI data structures and
//! package-leader selection.
//!
//! This module is deliberately platform-agnostic: the layout and the
//! enumeration rules come from the UEFI PI specification, not from any Dell
//! firmware. Front-ends supply the firmware-specific `GetProcessorInfo` call
//! through a closure; the selection policy lives here so the DXE driver, PEI
//! module and Shell application cannot drift apart again.

/// `EFI_PROCESSOR_INFORMATION` (PI spec), 48 bytes on both IA32 and x64.
///
/// `ProcessorId` is the 8-byte processor identifier (APIC/x2APIC ID on
/// x86); `StatusFlag` is at offset 8; `Location.Package/Core/Thread` start at
/// offset 12; the 24-byte extended topology occupies offsets 24..47.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProcessorInfo {
    pub processor_id: u64,
    /// `PROCESSOR_AS_BSP_BIT` | `PROCESSOR_ENABLED_BIT` |
    /// `PROCESSOR_HEALTH_STATUS_BIT`.
    pub status: u32,
    pub package: u32,
    pub core: u32,
    pub thread: u32,
    pub extended: [u32; 6],
}

impl ProcessorInfo {
    /// Initializer with an impossible sentinel package (`u32::MAX`) so a
    /// firmware implementation that does not fill the structure is detected.
    pub const UNKNOWN: ProcessorInfo = ProcessorInfo {
        processor_id: 0,
        status: 0,
        package: u32::MAX,
        core: 0,
        thread: 0,
        extended: [0; 6],
    };
}

impl Default for ProcessorInfo {
    fn default() -> Self {
        Self::UNKNOWN
    }
}

const _: () = assert!(core::mem::size_of::<ProcessorInfo>() == 48);
const _: () = assert!(core::mem::offset_of!(ProcessorInfo, status) == 8);
const _: () = assert!(core::mem::offset_of!(ProcessorInfo, package) == 12);
const _: () = assert!(core::mem::offset_of!(ProcessorInfo, core) == 16);
const _: () = assert!(core::mem::offset_of!(ProcessorInfo, thread) == 20);
const _: () = assert!(core::mem::offset_of!(ProcessorInfo, extended) == 24);

/// `EFI_PROCESSOR_INFORMATION.StatusFlag` bits (PI spec).
pub const PROCESSOR_AS_BSP_BIT: u32 = 0x1;
pub const PROCESSOR_ENABLED_BIT: u32 = 0x2;
pub const PROCESSOR_HEALTH_STATUS_BIT: u32 = 0x4;

/// Maximum number of configurable sockets in the v7 parameter block.
pub const MAX_PACKAGES: usize = 8;

/// Upper bound for the processor-index scan. Far above any current x86
/// socket count, while still bounding a broken firmware that reports a huge
/// processor count.
const MAX_PROCESSOR_SCAN: usize = 1024;

/// The parts of `EFI_PROCESSOR_INFORMATION` needed to pick a package leader.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProcessorLocation {
    pub package: u32,
    pub status: u32,
}

impl ProcessorLocation {
    /// Whether this processor can be selected as a package leader.
    ///
    /// Conforming firmware sets BOTH `PROCESSOR_ENABLED_BIT` and
    /// `PROCESSOR_HEALTH_STATUS_BIT` for a usable processor. A few minimal MP
    /// implementations leave `StatusFlag` at zero; treat zero as "unknown"
    /// instead of rejecting every candidate on such firmware. Any nonzero
    /// status must explicitly report both bits.
    pub fn usable(self) -> bool {
        if self.status == 0 {
            return true;
        }
        self.status & (PROCESSOR_ENABLED_BIT | PROCESSOR_HEALTH_STATUS_BIT)
            == (PROCESSOR_ENABLED_BIT | PROCESSOR_HEALTH_STATUS_BIT)
    }
}

/// Select up to eight package leaders.
///
/// * `n` is the processor count from `GetNumberOfProcessors`; `0` is clamped
///   to `1` because the currently executing BSP always exists.
/// * `locate(i)` returns `GetProcessorInfo(i)`'s package/status or `None`.
///   The caller must invoke this after normalizing the current BSP to
///   processor index 0 (or accept that slot 0 refers to processor 0).
/// * Slot 0 is always processor 0 (the current BSP); other packages are
///   ordered by ascending package number and mapped to slots 1..7. This
///   handles package numbers that start at nonzero or are non-contiguous
///   without assuming processor 0's package is numbered 0.
/// * Disabled or unhealthy processors are skipped as candidates. A package
///   with no usable processor is reported as absent.
/// * If `GetProcessorInfo` supplies no package information at all, fall back
///   to ser8989's first/last scheme: slot 0 = processor 0, slot 1 =
///   processor `n - 1` (when the system has more than one processor).
pub fn package_leaders<F>(n: usize, mut locate: F) -> [Option<usize>; MAX_PACKAGES]
where
    F: FnMut(usize) -> Option<ProcessorLocation>,
{
    let n = n.max(1);
    let mut leaders: [Option<usize>; MAX_PACKAGES] = [None; MAX_PACKAGES];
    leaders[0] = Some(0);

    let bsp = locate(0);
    let bsp_package = bsp.map(|loc| loc.package);
    let mut any_info = bsp.is_some();

    // Insertion-sorted (by package number) list of the non-BSP packages,
    // retaining at most MAX_PACKAGES - 1 entries (slots 1..7).
    let mut package_ids = [0u32; MAX_PACKAGES];
    let mut package_leader = [0usize; MAX_PACKAGES];
    let mut count = 0usize;
    let cap = MAX_PACKAGES - 1;

    let scan_end = n.min(MAX_PROCESSOR_SCAN);
    let mut i = 1;
    while i < scan_end {
        if let Some(loc) = locate(i) {
            any_info = true;
            if Some(loc.package) != bsp_package && loc.usable() {
                let mut seen = false;
                for id in &package_ids[..count] {
                    if *id == loc.package {
                        seen = true;
                        break;
                    }
                }
                if !seen {
                    if count < cap {
                        let mut pos = count;
                        while pos > 0 && package_ids[pos - 1] > loc.package {
                            package_ids[pos] = package_ids[pos - 1];
                            package_leader[pos] = package_leader[pos - 1];
                            pos -= 1;
                        }
                        package_ids[pos] = loc.package;
                        package_leader[pos] = i;
                        count += 1;
                    } else if loc.package < package_ids[cap - 1] {
                        // Keep the smallest package numbers when a machine
                        // reports more packages than the parameter block has.
                        let mut pos = cap - 1;
                        while pos > 0 && package_ids[pos - 1] > loc.package {
                            package_ids[pos] = package_ids[pos - 1];
                            package_leader[pos] = package_leader[pos - 1];
                            pos -= 1;
                        }
                        package_ids[pos] = loc.package;
                        package_leader[pos] = i;
                    }
                }
            }
        }
        i += 1;
    }

    if !any_info {
        if n > 1 {
            leaders[1] = Some(n - 1);
        }
        return leaders;
    }

    for j in 0..count {
        leaders[j + 1] = Some(package_leader[j]);
    }
    leaders
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loc(package: u32, status: u32) -> Option<ProcessorLocation> {
        Some(ProcessorLocation { package, status })
    }

    #[test]
    fn typical_two_socket_layout() {
        // 6 cores per socket, all enabled+healthy; socket 1 starts at index 6.
        let leaders = package_leaders(12, |i| {
            if i < 6 { loc(0, 6) } else { loc(1, 6) }
        });
        assert_eq!(leaders[0], Some(0));
        assert_eq!(leaders[1], Some(6));
        assert_eq!(&leaders[2..], &[None; 6]);
    }

    #[test]
    fn skips_disabled_or_unhealthy_candidates() {
        let leaders = package_leaders(8, |i| match i {
            0 => loc(0, 7),
            1..=3 => loc(1, 2), // enabled but unhealthy
            4 => loc(1, 0),     // unknown status -> usable fallback
            5..=7 => loc(1, 6),
            _ => None,
        });
        assert_eq!(leaders[0], Some(0));
        assert_eq!(leaders[1], Some(4));
    }

    #[test]
    fn package_ids_need_not_start_at_zero_or_be_contiguous() {
        let leaders = package_leaders(6, |i| match i {
            0 | 1 => loc(3, 7),
            2 | 3 => loc(5, 6),
            4 | 5 => loc(9, 6),
            _ => None,
        });
        // slot 0 is the BSP's package (3); remaining packages sorted: 5, 9.
        assert_eq!(leaders[0], Some(0));
        assert_eq!(leaders[1], Some(2));
        assert_eq!(leaders[2], Some(4));
    }

    #[test]
    fn falls_back_to_first_and_last_without_package_info() {
        let leaders = package_leaders(8, |_| None);
        assert_eq!(leaders[0], Some(0));
        assert_eq!(leaders[1], Some(7));
        assert_eq!(&leaders[2..], &[None; 6]);

        let single = package_leaders(1, |_| None);
        assert_eq!(single[0], Some(0));
        assert_eq!(&single[1..], &[None; 7]);
    }

    #[test]
    fn caps_at_eight_slots() {
        let leaders = package_leaders(24, |i| loc((i / 2) as u32, 6));
        for (slot, leader) in leaders.iter().enumerate() {
            assert_eq!(*leader, Some(slot * 2));
        }
    }

    #[test]
    fn ignores_bsp_package_duplicates() {
        let leaders = package_leaders(6, |i| match i {
            0..=2 => loc(0, 6),
            3..=5 => loc(1, 6),
            _ => None,
        });
        assert_eq!(leaders[0], Some(0));
        assert_eq!(leaders[1], Some(3));
    }
}
