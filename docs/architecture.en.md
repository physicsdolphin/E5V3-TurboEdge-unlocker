# Technical Architecture

[中文](architecture.md) | [English](architecture.en.md) | [README](../README.md) | [README (EN)](../README.en.md)

This document explains TurboEdge's hardware mechanisms, UEFI firmware implementation, and register-level details. It is organized in layers:

1. **What it does (Layer 1)**: explains the actual behavior in plain technical language.
2. **How it works (Layer 2)**: explains the firmware and hardware mechanisms.
3. **Exact implementation (Layer 3)**: gives register addresses, bit fields, payloads, firmware offsets, code locations, and experimental evidence.

For complete reverse-engineering evidence and assembly-level analysis, see [ser8989-re.md](ser8989-re.md) (English; the specification for the project's implementation); for validation data and evidence grading, see [validation.md](validation.en.md); for CLI reference, see [dellimg.md](dellimg.en.md); for step-by-step instructions, see [getting-started.md](getting-started.en.md).

## Glossary

Technical abbreviations on first use:

| Term | Meaning |
|---|---|
| **UEFI** | Unified Extensible Firmware Interface; the boot environment of modern x86 firmware |
| **PEI** | Pre-EFI Initialization, an early UEFI boot phase; memory is not yet fully initialized, and the PEI core dispatches PEIMs according to DEPEX |
| **PEIM** | PEI Module, a firmware module that runs in the PEI phase and communicates through PPIs |
| **DXE** | Driver Execution Environment, the second UEFI boot phase; the DXE core dispatches DXE drivers according to DEPEX, and they communicate through Protocols |
| **DEPEX** | Dependency Expression, dependency expression bytecode; DxeCore/PeiCore use it to decide when to dispatch a module |
| **PPI** | PEIM-to-PEIM Interface, the service interface in the PEI phase (analogous to DXE Protocols) |
| **FFS / FV** | Firmware File System / Firmware Volume, the firmware file system format / firmware volume (container for FFS files) |
| **FIT** | Firmware Interface Table; points to entries such as microcode patches and boot modules, repaired by `dellimg --fit-patch` |
| **MSR** | Model-Specific Register, an x86 model-specific register read/written with `rdmsr`/`wrmsr` |
| **CPUID** | Processor identification instruction/feature leaf; this project uses `CPUID(1).EAX` to determine processor family/stepping |
| **OC mailbox** | Overclocking mailbox, an overclocking/voltage command mailbox accessed through MSR 0x150 |
| **FIVR** | Fully Integrated Voltage Regulator, the CPU's on-die fully integrated voltage regulator, containing IA Core, Cache/Ring, and System Agent domains |
| **SVID** | Serial Voltage Identification, the voltage telemetry/control interface between CPU and VRM |
| **VCCIN** | CPU input voltage (the upstream supply for the FIVR) |
| **SA** | System Agent, the Haswell-EP on-die system agent domain (including the memory controller, etc.) |
| **Uncore / Ring / Cache domain** | The cache/ring-bus/non-core domain outside the cores; the ratio window is controlled by MSR 0x620 |
| **OC_LOCK** | Bit 20 of MSR 0x194 (MSR_FLEX_RATIO); an overclocking lock that stays set until reset |
| **BSP / AP** | Bootstrap Processor / Application Processor; MP Services switches the current BSP between packages |
| **MP Services** | UEFI multiprocessor protocol/PPI: enumerates processors and packages, switches the BSP, etc. (separate DXE and PEI forms) |
| **TECF** | TurboEdge Configuration Format, a 336-byte parameter block (magic `TECF`, v7, 8 socket slots) |
| **IA32** | 32-bit x86 architecture; the PE32 target of `turboedge-pei` is IA32 (`i686-unknown-uefi`) |
| **PCH** | Platform Controller Hub; the PCH S3 resume module is `PchS3Peim` |
| **SPI** | Serial Peripheral Interface, the offline programming interface for the BIOS chip |

## 1. Haswell-EP Turbo Unlock Background

### 1.1 What Is the Problem

Intel Xeon E5 v3 (Haswell-EP, production CPUID 306F2, ES/QS steppings 306F3/F4) on consumer/workstation platforms usually also retains single-core/multi-core Turbo ratio limits defined by the number of active cores. Server BIOSes (especially Dell PowerEdge 13G) by default strictly cap these limits at Intel fuse levels, and the microcode patch loaded by the BIOS closes off the overclocking mailbox.

The project's Layer 1 behavior is: on a compatible Dell PowerEdge 13G, erase the Haswell-EP microcode patch from the official BIOS image and inject the TurboEdge driver, so that after the system boots:

* **All-core ratio unlock**: raise the ratio request for every active-core-count bin to the fused single-core maximum ratio (or custom `ratio`/`ring`/`bins`);
* **FIVR/SVID undervolting**: set voltage offsets for the Core / Cache / SA domains; optionally fixed VCCIN and disabled SVID telemetry (the "FIVR bug");
* **uncore adjustment**: set the ratio window of the ring/cache domain;
* optional OC lock and confirmation beep.

These runtime settings are volatile and cleared on reboot. The only permanent microcode-prerequisite modification is erasing the Haswell-EP family microcode and repairing the FIT (Section 2); driver injection, the `TECF` parameter block, NVMe driver insertion and POST branding are also persistent contents of the modified BIOS image (Section 14.2).

### 1.2 Why Is It Called Turbo Unlock

"Turbo unlock" refers to lifting the BIOS/microcode restrictions on Turbo ratios: normally the CPU uses lower multi-core ratios for different active core counts according to the fuse table; once the microcode patch is erased and the OC mailbox is open, user space/firmware can request that the higher single-core ratio be applied to all cores (or specified per core-count bin).

### 1.3 Platform Scope and Delivery Paths

| Path | Target | Mechanism |
|---|---|---|
| Dell PowerEdge 13G + E5 v3 | The project's core target: Turbo Unlock, FIVR/SVID, uncore, and NVMe boot support | Official BIOS image → `dellimg` erases microcode/repairs FIT/injects driver, optionally `--nvme` inserts `NvmExpressDxe` as needed (stock BIOS does not support booting from arbitrary NVMe; can be done together with unlocking) → SPI flash; `turboedge-dxe` programs according to the `TECF` parameter block in the DXE phase; optional UEFI Shell `turboedge.efi` for runtime tuning |
| Dell PowerEdge 12G / 11G | NVMe boot only | `dellimg --nvme` inserts `NvmExpressDxe` into the `DXEMain` DXE volume of the EFIL UEFI compatibility layer; **does not participate in unlocking/undervolting** |
| Compatible non-Dell X99 platforms | DXE driver + optional PEI module | `turboedge-dxe.ffs` (the same driver as on 13G) is manually injected into a DXE volume and programs on normal boot; `turboedge-pei.ffs` (IA32 PEIM) is injected into a PEI volume, covering S3 resume / programming on every boot; both require manual UEFITool injection and removal of 306F2 microcode, and are not part of the Dell image pipeline |
| Xeon E5 v4 (Broadwell-EP, 406F1) | Turbo Unlock not supported | Driver's CPUID precondition rejects execution; its microcode 406F1 is retained, allowing it to serve as a 13G emergency-boot recovery CPU (see Section 14 and [getting-started.md](getting-started.en.md)) |

**Scope note on NVMe insertion:** 13G + E5 v3 stock BIOS does not support booting from an arbitrary NVMe drive; after `dellimg --nvme` inserts `NvmExpressDxe` into the 13G image, it can boot natively from a PCIe NVMe drive. This transformation can be used alone or combined with the `--ffs` unlock driver in the same image transformation. 12G/11G likewise support `--nvme` insertion, but only for their EFIL UEFI compatibility layer, and **do not participate in unlocking/undervolting**.

### 1.4 Relationship to ser8989 and Intentional Differences

TurboEdge is a clean-room Rust rewrite of the closed-source `ser8989` DXETurboHack driver: the hardware timing and every mailbox payload match the build verified on real hardware. Relative to ser8989, the project makes explicit extensions/differences in the following respects (documented in code comments and tests):

* When the voltage offset is 0 mV, **skip** that mailbox write (ser8989 achieves the same effect by using S3TurboTool to change the corresponding `wrmsr` to a NOP);
* OC_LOCK is an independent option (ser8989 hardcodes it on);
* `turbo off` does not touch MSR 0x1AD/0x1AE/0x1AF at all (ser8989's "off" patch still writes 0x1AD once with the stock ratio);
* The parameter block (`TECF` v7) supports up to 8 independent sockets of parameters (ser8989 has 2);
* Per-core-count ratio bins `bins` (1C–18C) replace plain flat replication;
* The non-Dell PEI module uses an independent GUID, `TECF` parameter block, full precondition checks, and a dual PI/AMI PPI path (see Section 11 and [ser8989-re.md](ser8989-re.md) §10.6).

## 2. Microcode and FIT

### 2.1 Concept

Haswell-EP processors contain a base microcode ROM; the BIOS also loads a patch microcode from flash at boot (for example, the patch for CPUID 306F2, and the 306F3/306F4 patches for ES/QS steppings). This patch—among other things—closes the overclocking mailbox.

If the 306F2 patch is not in flash/FIT, the CPU runs the base ROM microcode (`IA32_BIOS_SIGN_ID`, i.e. the revision read from MSR 0x8B, is 0), in which case:

* The OC mailbox (MSR 0x150) accepts voltage/ratio commands;
* MSR 0x194 bit 20 (OC lock) is not set by firmware;
* The driver can execute the programming sequences of Sections 3–8.

**Why microcode must be removed:** With the patch microcode retained, the OC mailbox rejects writes/is not open, and firmware may set the OC lock itself. Removing the Haswell-EP family microcode and repairing the FIT is a precondition for unlocking; this is the only permanent microcode-prerequisite modification required for Turbo Unlock (other persistent image modifications are listed in Section 14.2).

### 2.2 Implementation: `dellimg --fit-patch` and FIT Repair

* For 13G images, `--fit-patch` erases the microcode patches of the Haswell-EP **entire family**: CPUID 306F2 (production stepping) as well as 306F3/306F4 (ES/QS steppings), deletes their corresponding FIT table entries, and repairs the FIT table (`--ffs` implies this step on 13G).
* Erasing only 306F2 is not enough: if the 306F3/F4 patches remain in flash, ES/QS chips will load them and close the OC mailbox again, so 306F3/F4 must be erased as well (consistent with the CPUID set accepted by freecableguy/v3x4).
* **The 406F1 (Broadwell-EP, E5 v4) patch is left untouched**—this is the mechanism that lets an E5 v4 boot normally on modified 13G firmware and serve as an emergency recovery CPU (Section 14).
* This is the **only permanent microcode-prerequisite modification** required for Turbo Unlock; flashing back the official BIOS image restores it (driver, parameter block, NVMe driver insertion and POST branding are other persistent image modifications and are reverted as well).

### 2.3 Precondition Checks (Driver Side)

The driver (DXE and PEI) performs three precondition checks before programming (ser8989's check set, in the same order):

1. `CPUID(1).EAX ∈ {0x306F2, 0x306F3, 0x306F4}`—Haswell-EP production and ES/QS steppings; Broadwell 406F1 and other processors are rejected.
2. First write `IA32_BIOS_SIGN_ID` (MSR 0x8B) to 0, then read back its high 32 bits `== 0`—no microcode patch loaded (requires 306F2/F3/F4 patches removed from flash/FIT).
3. `rdmsr(0x194) & (1 << 20) == 0`—OC lock is not yet set (it stays set until reset).

If any precondition fails, the driver returns `EFI_SUCCESS` directly (safe no-op) and never blocks boot. The OC lock is also checked separately on each package (Section 12).

### 2.4 13G Firmware Static Preconditions (`dellimg info`)

Across the 167 BIOS versions of the Dell 13G product line, all of the following static conditions pass (167 / 167; see Sections 6 and 8 of [validation.md](validation.en.md) for the full table and data):

* The outer firmware volume at `0x310000` carries two compressed DXE volumes;
* `CpuMpDxe` is present and produces the MP Services protocol the driver waits on;
* `CpuMpDxe` uses MSR 0x1AD/0x1AE/0x1AF/0x8B, and `PpmInitialize` uses MSR 0x194/0x1AD/0x1AE/0x1AF (the same register set as the validated image);
* The 306F2 patch microcode is present with FIT table entries (15 revisions at 13 offsets);
* No second copy of 306F2 that would escape erasure exists in the DXE volume;
* There is room for the 4706-byte driver.

These are **static firmware analysis** results, not runtime traces, and do not imply that every version has been tested on real hardware.

## 3. OC Mailbox

### 3.1 Concept

The OC mailbox is a command/data interface provided by Haswell-EP and accessed through MSR 0x150: firmware writes the command word (EDX) and data word (EAX) to MSR 0x150, hardware performs the corresponding operation, and reading back MSR 0x150 yields status and response data. The driver uses it to:

1. Read each socket's Core/Cache maximum ratio (fuse level);
2. Set Core/Cache/SA voltage offsets;
3. Set fixed VCCIN and the SVID telemetry mask bit.

### 3.2 Implementation: Command Set and Status Checks

| Command (high 32 bits `cmd`) | Name | Data (low 32 bits `data`) | Response / check |
|---|---|---|---|
| `0x8000_0001` | Read Core domain capability/max ratio | 0 | `EAX[7:0]` = max ratio; check readback status DL |
| `0x8000_0201` | Read Cache/Ring domain capability/max ratio | 0 | `EAX[7:0]` = max ratio; check readback status DL |
| `0x8000_0011` | Set Core voltage offset + ratio request | `core_payload \| core_max_ratio` | check readback status DL |
| `0x8000_0211` | Set Cache/Ring voltage offset + ratio request | `cache_payload \| cache_max_ratio` | check readback status DL |
| `0x8000_0311` | Set SA voltage offset | `sa_payload` (low byte **not** replaced with ratio) | check readback status DL |
| `0x8000_0013` | Set fixed VCCIN + SVID control | `vccin_payload` (bit31 + low 16 bits) | **no status check** (fire-and-forget) |

**Status check details:**

* Each command that requires checking performs only **one** readback check after `wrmsr(0x150, data, cmd)`: DL, the low byte of the high 32 bits of the readback value, being 0 indicates success; there is no retry loop. ser8989 also does a single `cmp dl, 0` per command.
* `cmd 0x13` (VCCIN) never checks status.
* In `src/turboedge-core`, the command sequence is abstracted as `Step::Mailbox { cmd, data, check_status }`, translated into `rdmsr`/`wrmsr` by `turboedge-dxe` / `turboedge-pei` / `turboedge-efi`; 43 unit tests align with the payloads verified on real hardware, INI parser rules and PI MP/package specification semantics.
* Implementation order (per socket): first read Core/Cache max ratios (`probe_steps`), then generate `program_steps` according to configuration: Core offset, Cache offset, SA offset, VCCIN, uncore, Turbo ratio MSRs, OC lock.

**Example:** reading the Core max ratio writes `MSR 0x150` with EDX=`0x8000_0001`, EAX=0; the readback `EAX[7:0]` is the max ratio (for example 33). Setting −25 mV for Core afterward means writing EDX=`0x8000_0011`, EAX=`voltage_payload(-25) | 33` (i.e. `0xFCC0_0000 | 33`).

## 4. FIVR Voltage Control

### 4.1 Concept

Haswell-EP's FIVR (Fully Integrated Voltage Regulator) is divided into several voltage domains:

* **IA Core** (core voltage)
* **Cache/Ring** (cache/ring-bus domain)
* **System Agent (SA)** (system agent domain)

The `core` / `cache` / `sa` parameters represent voltage offsets relative to the default value (in mV), used for undervolting (negative offset) or raising voltage (positive offset). Offsets are volatile (Section 14).

### 4.2 Implementation Rules

* Value range: −1000…999 mV (+1000 mV would flip the sign bit of the quantized field and encode as −1000 mV, so 999 is the top positive value); 0 = do not change that domain's voltage (if that domain also has no `ratio`/`ring` request set, the implementation **skips that mailbox write entirely**—ser8989 achieves the same effect with S3TurboTool by changing the corresponding `wrmsr` to a NOP; this is a documented difference).
* The low 8 bits of the `core` and `cache` mailbox payload are also that domain's ratio request byte: by default the read fused max ratio is used, and it can be overridden by `ratio` / `ring` (Section 6).
* The low byte of `sa`'s payload is **not** replaced with a ratio (preserving ser8989's behavior).
* Out-of-range values are rejected (no clamping).
* Each domain write command performs one DL status check.

### 4.3 Register-Level Bit Fields and Encoding

The voltage payload is the 32-bit data field of command `0x11` / `0x211` / `0x311`:

| Bit | Field | Description |
|---|---|---|
| 7:0 | max ratio | replaced at runtime with the ratio read by command 0x01/0x201 (Core/Cache); not replaced for SA |
| 19:8 | static voltage | in offset mode S3TurboTool keeps this 0 |
| 20 | fixed-voltage mode | 0 = offset mode (do not set fixed-voltage mode) |
| 31:21 | offset (signed quanta) | quantized offset: `q = ((mv << 15) / 1000) & 0xFFE0` (low 5 bits cleared, aligned to 32 quanta; division truncates toward zero) |

The pure-offset 32-bit dword is `q << 16`. Verified presets:

| Offset (mV) | quanta q | Pure offset dword (`q << 16`) |
|---:|---:|---|
| −25 | −832 | `0xFCC0_0000` |
| −30 | −992 | `0xFC20_0000` |
| −40 | −1312 | `0xFAE0_0000` (RAWTurboHack example) |
| −50 | −1664 | `0xF980_0000` |
| −60 | −1984 | `0xF840_0000` |
| −70 | −2304 | `0xF700_0000` |
| −90 | −2976 | `0xF460_0000` |
| −100 | −3296 | `0xF320_0000` |
| +5 | 160 | test vector (`5<<15/1000 = 163.84 → 163 & !31 = 160`) |

(The quantized values in the table above correspond to the ser8989 reverse engineering in [ser8989-re.md](ser8989-re.md) §5.1 and the assertions of the core library unit tests; `voltage_payload(-25) == 0xFCC0_0000` and `voltage_payload(-30) == 0xFC20_0000` are hardware-verified build values; `0xFAE0_0000` corresponds to −40 mV and appears in the RAWTurboHack blob in §11; the `full_domain_config_sequence` test vector confirms −100 mV → `0xF320_0000`.)

## 5. VCCIN and SVID Telemetry

### 5.1 Concept

VCCIN is the CPU input voltage (the upstream supply for the FIVR). SVID (Serial Voltage Identification) is the serial voltage identification/telemetry interface between the CPU and the VRM. Haswell-EP has a behavior known in the community as the **"FIVR bug"**: bit 31 of the VCCIN command can mask SVID telemetry (similar to PowerCut), making a fixed VCCIN take effect more reliably.

These two are bound to the same command: **the SVID mask bit rides on the payload of that socket's VCCIN command (cmd 0x13)**; without a VCCIN command there is no payload to attach it to.

### 5.2 Implementation Rules

* `vccin <mV|none>`: 1000…2500 mV; `none` = do not write the VCCIN command (skip cmd 0x13).
* `svid [1..8] on|off`: SVID telemetry "FIVR bug" bit, one per socket, attached to that socket's VCCIN command.
* A socket with `svid on` but no explicit `vccin` automatically gets the verified **1800 mV** (unless its `vccin` is named); the validation layer requires the SVID mask to come with an explicit VCCIN (`svid_disable requires an explicit vccin_mv`).
* With `vccin none`, the SVID bit cannot take effect (the build settings set SVID to 0).
* Hardware limitation: **the FIVR "bug" only takes effect at VCCIN = 1800 mV**; other VCCIN values require a **full power cycle** to take effect—a warm reset will not do.

### 5.3 Register-Level Encoding

The data field of cmd `0x8000_0013`:

| Bit | Field |
|---|---|
| 31 | SVID telemetry / FIVR "bug" mask bit (1 = mask) |
| 30:16 | reserved/0 |
| 15:0 | Fixed VCCIN, expressed in SVID quanta |

Quantization formula: `quanta = trunc(mV / 0.97)`, exact integer form `(mV * 100) / 97` (consistent with S3TurboTool's `comboBoxVCCIN_TextChanged`).

* 1800 mV → 1855 = `0x73F`
* 1850 mV → 1907 = `0x773`
* 1800 mV + SVID mask → `0x8000_073F` (the classic "FIVR bug" payload)
* 1850 mV without mask → `0x0000_0773`
* Verified preset: default `vccin = 1800`, `svid = on`, i.e. payload `0x8000_073F`.

## 6. Turbo Ratio Programming

### 6.1 Concept

Turbo ratios can be defined per "number of active cores" bin (1C, 2C, …, 18C). The default unlock behavior (ser8989 style) replicates the single-core max ratio read from the mailbox into all bins, so all cores can run at the single-core maximum ratio. Finer-grained controls include:

* `ratio` / `ring`: fixed requested all-core / cache-domain ratio, replacing the fused maximum;
* `bins`: per-active-core-count ratio bins (1C to 18C, 18 lanes);
* `turbo`: per-socket all-core unlock switch (when off, the turbo ratio MSRs are not written at all).

### 6.2 Implementation Rules

| Parameter | Range | Behavior |
|---|---|---|
| `ratio [1..8] <n\|none>` | 8…120 | All-core ratio request, replacing the fused single-core maximum; `none` = use fused maximum (ser8989-style default) |
| `ring [1..8] <n\|none>` | 8…120 | Cache-domain (ring) ratio request, default as above |
| `bins [1..8] <list\|none>` | 1…18 comma-separated values | Per-bin ratio starting at 1C; e.g. `bins 36,35,34,32`; **trailing bins inherit the last value**; `0` = use default for that bin (`ratio` or fused maximum); `none` = flat replication |
| `turbo [1..8] <on\|off>` | — | All-core unlock switch (one per socket, default on) |

* `bins` writes the 18 lanes of MSR 0x1AD/0x1AE/0x1AF: 1C–8C in 0x1AD, 9C–16C in 0x1AE, 17C/18C in the low dword of 0x1AF (bit63 of 0x1AF is set to activate the whole table).
* On unlock, the default value of `core_ratio` is `caps.core_max_ratio` read by `probe_steps`; bins set to 0 in `bins` use that default.
* When `turbo on`: write MSR 0x1AD, 0x1AE, 0x1AF in order; when `turbo off`: **write none of the three** (a difference from ser8989, see §1.4).

### 6.3 Register-Level Format

* **Command low byte**: the low 8 bits of the data of the Core/Cache offset commands (0x11 / 0x211) are the ratio request. By default it is the read core/cache max ratio, or the value specified by `ratio` / `ring`.
* **Flat replication (ser8989-style default)**: `replicated = core_max_ratio * 0x01010101`, broadcasting the ratio to four byte lanes, written to:
  * MSR 0x1AD (`MSR_TURBO_RATIO_LIMIT`) = `replicated` (both dwords are `replicated`)
  * MSR 0x1AE (`MSR_TURBO_RATIO_LIMIT_SECONDARY`) = `replicated`
  * MSR 0x1AF (`MSR_TURBO_RATIO_ACTIVATION`) = `replicated | BIT63` (bit31 of the high dword set = activation semaphore)
* **Per-bin `bins`**: 18 lanes packed little-endian into 3 64-bit values:
  * `0x1AD`: lanes 0..7 (1C..8C), low dword = lanes 0..3, high = lanes 4..7
  * `0x1AE`: lanes 8..15 (9C..16C)
  * `0x1AF`: low dword = lanes 16..17 (17C/18C), bit31 of the high dword set (i.e. bit63 of the full 64 bits) as the activation semaphore; undefined-layout lanes (bytes 2..7 of 0x1AF) replicate the 18th bin (ensuring the high dword is bit-for-bit identical to ser8989's `replicated | BIT63` in flat mode)
* `MAX_STEPS = 9`: worst case 3 offsets + VCCIN + uncore + 3 turbo MSRs + OC lock = 9 steps.

> **Implementation note (2026-12 fix):** the 18-lane layout above is packed per lane by the core library's `bins_msr_values()`: 1C–8C → 0x1AD, 9C–16C → 0x1AE, 17C/18C → low dword of 0x1AF (earlier versions wrote the same 64-bit value into all three MSRs, so only 1C–8C took effect per bin; that discrepancy has been recorded and fixed). The register contents for flat unlock (no `bins` table) are bit-for-bit identical to before the fix and to ser8989's original behavior, so the R730 validated path is unaffected; writes to the 9C–18C lanes are a structural-level implementation still awaiting real-hardware verification on >8-core (10/12/14/16/18-core E5 v3) CPUs.

Real-hardware validation example (R730 dual E5-2643 v3): per-core-count bins for CPU1 `37/37/36/36/35/35` and CPU2 `34/34/33/33/32/32` were all confirmed taking effect inside the OS.

## 7. Uncore Control

### 7.1 Concept

The uncore (ring / cache domain) has its own ratio range, describable as a `[min, max]` window: the upper limit determines the uncore frequency under load, and the lower limit prevents it from dropping too low when idle (or fixes the window as needed). Tuning uncore on an unlocked system can balance performance against power/stability.

### 7.2 Implementation Rules

* `uncore <min> <max>|none`, independently settable per socket (`uncore2`..`uncore8`); range 8…63, with min ≤ max (out-of-range is rejected).
* Not set by default = do not write MSR 0x620.
* Hardware clamps values it does not like on its own (documented: "hardware clamps unsuitable values itself").
* Write method: read MSR 0x620, preserve the high 32 bits, replace only the low 32 bits with `max | (min << 8)`.

### 7.3 Register-Level Encoding

`MSR 0x620` (`MSR_UNCORE_RATIO_LIMIT`) low dword:

```text
bits  7:0  max ratio
bits 15:8  min ratio
bits 63:32 preserved (read-modify-write)
```

Examples:

| Parameter | Low dword |
|---|---:|
| `uncore 12 33` | `0x0000_0C21` |
| `uncore 29 29` | `0x0000_1D1D` |
| `uncore 33 33` | `0x0000_2121` |

Real-hardware validation: independent dual-socket uncore windows—one socket pinned at 30, the other 10..35—still allowed frequency to drop when idle.

## 8. OC_LOCK Behavior

### 8.1 Concept

OC_LOCK is bit 20 of `MSR 0x194` (`MSR_FLEX_RATIO`). Once set, it stays set until reset (sticky) and prevents further ratio/voltage reprogramming—including from the runtime tuner. A reset (reboot/reset) clears the lock.

### 8.2 Implementation Rules

* One `lock on|off` switch per socket (default on); `lock on` performs a read-modify-write on MSR 0x194 after all programming steps for that socket complete: `rdmsr(0x194) | (1 << 20)`.
* The precondition check requires bit 20 to be 0 before programming; with multiple sockets, after switching to the BSP of a subsequent package the driver also first checks that package's MSR 0x194 bit 20 and skips that socket if it is already set (for example, locked earlier in this session by the PEI module/an old driver).
* **Sticky until reset**: once OC_LOCK is set, the runtime tuner (`turboedge.efi apply` or driver re-entry) cannot reprogram ratios (voltage via mailbox is likewise blocked); the lock is cleared after reboot and you can retry.
* Relationship to volatile offsets: FIVR offsets are cleared on reset; OC_LOCK stays set until reset. That is: if you change offsets in the same boot session with the runtime tool and then set the lock, subsequent rewrites in the same session fail, but after reboot the offsets are cleared and the lock is clear too, and the driver re-applies from the parameter block. This also explains the common question: "Why do offsets reset while OC_LOCK stays until reset?"—offsets are volatile register state, OC_LOCK is a lock bit that stays set until reset; both clear on reset, the difference is that **before reset** OC_LOCK blocks rewriting.
* Relative to ser8989: the original driver hardcodes setting OC lock at the end; TurboEdge supports disabling it per socket through the independent `lock` switch (for debugging/runtime tuning).

## 9. UEFI Boot Flow

### 9.1 Concept

UEFI firmware boot is roughly divided into:

1. **SEC** (Security): early initialization after the reset vector.
2. **PEI** (Pre-EFI Initialization): early memory and chipset initialization; the PEI core dispatches PEIMs according to **PEI DEPEX** (FFS section type `0x1B`), and PEIMs communicate through **PPI** (PEIM-to-PEIM Interface).
3. **DXE** (Driver Execution Environment): the DXE core dispatches DXE drivers according to **DXE DEPEX** (section type `0x13`); drivers communicate through Protocols; provides Boot Services/Runtime Services.
4. **BDS / OS**: boot device selection, loading the operating system.

**Key S3 resume difference:** When waking from sleep (S3), firmware takes the PEI resume path (PEIMs are dispatched again), but **DXE drivers are not re-dispatched on that resume path**. Therefore a scheme that only injects a driver in the DXE phase loses the unlock after sleep/wake—this is the issue in [v3x4 #9](https://github.com/freecableguy/v3x4/issues/9), and the reason `turboedge-pei` exists (Section 11).

### 9.2 This Project's Deployment in the Two Phases

```text
Normal boot (Dell 13G / non-Dell motherboards):
  SEC → PEI (non-Dell optional turboedge-pei: runs on every boot) → DXE (turboedge-dxe, DEPEX only MP Services) → BDS/OS

S3 resume (non-Dell motherboards supporting S3):
  SEC → PEI (turboedge-pei re-applies parameters) → resume OS; DXE drivers are not dispatched
```

* **Dell PowerEdge has no S3**: On R730, Windows `powercfg /a` reports S1/S2/S3/hibernate/S0 low-power idle all as "system firmware does not support this standby state". Therefore the Dell image pipeline deliberately does not include ser8989's S3-resume DEPEX path and does not inject a PEI module; `dellimg --ffs` rejects PEIMs.
* **Non-Dell X99 platforms**: the DXE driver (`turboedge-dxe.ffs`) can be injected into a DXE volume for normal boot; S3 is a real scenario (AMI firmware with a 32-bit PEI core), and to cover the resume path, `turboedge-pei.ffs` can additionally/alternatively be injected (Section 11).

### 9.3 Dell-Specific Findings: Missing S3 Save State, Early Dispatch After Removal, and ConOut Hang

ser8989's DXE driver DEPEX depends on 5 protocols (including S3 Save State, etc.). **Dell PowerEdge 13G firmware lacks the S3 Save State DXE protocol, so the original driver's 5-dependency DEPEX cannot be satisfied and the driver cannot run**; removing the S3 Save State dependency (GUID) allows the driver to run, but it then dispatches **too early** (console stack not yet established). Its unconditional `ConOut->OutputString` call then hangs POST at "Loading BIOS Drivers".

Verified fixes (and this project's design constraints):

* To run on Dell 13G, the original driver first removes the S3 Save State GUID; after removal, because of the early dispatch, two print calls must also be NOPed out (both are required: removing the GUID alone is not enough);
* The TurboEdge rewrite **does not touch ConOut at all**: DEPEX depends only on MP Services; status is reported only via PC speaker beeps;
* All failure paths return `EFI_SUCCESS`: a tuning driver must never block boot of the machine it tunes;
* Dell 13G firmware does not provide the S3 Save State DXE protocol (and does not support S3), so ser8989's S3 Save State DEPEX path is not needed.

For the full reverse engineering, see [ser8989-re.md](ser8989-re.md) §2, §3, §9.

## 10. DXE Driver Architecture

### 10.1 Role and Build

* Source: `src/turboedge-dxe`, a `no_std` Rust UEFI boot-service driver (PE subsystem `EFI_BOOT_SERVICE_DRIVER`), artifact `turboedge-dxe.efi`, then packed by `dellimg pack` / the default FFS into `turboedge-dxe.ffs` (FFS type `0x07` DXE driver).
* DEPEX: only `PUSH {3FDDA605-A76E-4F46-AD29-12F4531B3D08 (MP Services Protocol)} END` (no S3 Save State, no PCD).
* Design constraints: do not touch ConOut; only MP Services dependency; return `EFI_SUCCESS` on failure.
* Configuration comes from the `TECF` parameter block in the PE section `.tepara` (Section 13), read back at boot; corrupted block → return `EFI_SUCCESS` directly (no-op).

### 10.2 Entry and Execution Flow

`efi_main(ImageHandle, SystemTable)`:

1. Read the `.tepara` `TECF` parameter block and validate the checksum; validity comes only from the block itself (do not compare against a compile-time constant, otherwise a block rewritten by `dellimg tune` would be rejected). Invalid → `EFI_SUCCESS`.
2. Check `CPUID(1).EAX` against 306F2/F3/F4 first; if it does not match, return `EFI_SUCCESS` immediately (a true no-op before touching MP Services or any model-specific MSR).
3. Locate the MP Services protocol via `BootServices->LocateProtocol(MP Services GUID)`; failure → `EFI_SUCCESS`.
4. `GetNumberOfProcessors`, `WhoAmI`; a `WhoAmI` failure returns `EFI_SUCCESS` (do not guess the current BSP). If not currently processor 0, call `SwitchBSP(0, EnableOldBSP = TRUE)`, record `switched`, and abort with `EFI_SUCCESS` on failure.
5. Precondition checks (current BSP): confirm the CPU model again, write `IA32_BIOS_SIGN_ID` (MSR 0x8B) = 0, execute `CPUID(1)`, then read `rdmsr(0x8B)` high 32 bits and `rdmsr(0x194) & BIT20`; on failure switch back to the original BSP when `switched` is set and return `EFI_SUCCESS` (polite refusal).
6. Enumerate packages: shared `turboedge_core::mp::package_leaders` uses processor 0 (the current BSP) as slot 0, scans processor indices 1..`min(n,1024)`, and uses `GetProcessorInfo`'s `StatusFlag` to skip disabled/unhealthy processors (`StatusFlag == 0` is treated as unspecified/usable). Other packages are mapped to slots 1..7 in ascending package-number order (package numbers need not start at 0 or be contiguous). If the firmware provides no package information at all, fall back to ser8989's first/last scheme (slot0=0, slot1=n-1); non-existent slots are `None` and skipped.
7. For each slot `k = 0..8`:
   * Skip non-existent packages;
   * If `cpus[k] == CpuConfig::IDENTITY` and `turbo[k] == false` and `lock[k] == false`, skip that slot (no-op);
   * For `k > 0`, switch to that package's leader BSP; if `SwitchBSP` fails, skip; on success set `switched` and check that package's MSR 0x194 bit 20 (skip if already locked);
   * `program_socket`: first `probe_steps` to read Core/Cache max ratios, then `program_steps` to generate steps and `run_steps` to execute (a mailbox status error aborts that socket, but the driver still continues with other sockets/returns success).
8. If `switched` is set, switch back to the original BSP (including the case `orig == 0` where the loop moved to another package); if `beep` is configured, sound one beep via PIT channel 2 (divisor: low 4000 / med 1000 / high 256); return `EFI_SUCCESS`.
9. `panic_handler` spins forever (no console output).

Standard EDK2 vtable layout of MP Services (DXE EFI_MP_SERVICES_PROTOCOL): +0x00 `GetNumberOfProcessors`, +0x08 `GetProcessorInfo`, +0x10 `StartupAllAPs`, +0x18 `StartupThisAP`, +0x20 `SwitchBSP`, +0x28 `EnableDisableAP`, +0x30 `WhoAmI` (ser8989 reverse engineering confirms no unconventional usage).

### 10.3 Shared Core Library and UEFI Shell Application

* `src/turboedge-core`: a `no_std` pure-logic protocol library containing OC mailbox command encoding, voltage/SVID quantization, MSR step planning, precondition checks, the `TECF` parameter block format and validation, the `\turbo-unlock.ini` parser (the `ini` module: UTF-8/comments/`key = value`/`[cpuN]` sections/all multi-socket knobs plus `chain_target` and `chain_target_disk`), and the generic PI MP Services structures and package-enumeration logic (the `mp` module); front ends translate them into actual `rdmsr`/`wrmsr` only inside `run_steps`, so the hardware sequence, INI grammar and package-selection policy can be unit-tested on the host (43 tests, aligned with hardware-verified payloads, parser rules and PI specification semantics).
* `src/turboedge-efi`: UEFI Shell application `turboedge.efi` (downloaded from the Release or built locally; `dist/` is only a local working/build directory and is not committed to the repository), running in a Shell environment where the console is already initialized, or renamed to `\EFI\BOOT\BOOTX64.EFI` and started directly by firmware:
  * `turboedge` (no arguments, or `turboedge apply` with no parameters): reads `\turbo-unlock.ini` from the **root of its own volume** (SimpleFileSystem opened via the LoadedImage DeviceHandle), applies every multi-socket setting in it (`core/cache/sa/vccin/svid/uncore/ratio/ring/bins/turbo/lock`, `beep`; bare keys cover all 8 socket slots, `core2`-style suffixes or `[cpu1]..[cpu8]` sections target one socket), then chainloads the OS loader exactly as nv-uefi-unlocker does: pinned `chain_target` → firmware BootOrder (skipping BootCurrent and our own volume; parses the three `OptionScope` shapes: full volume prefix / empty-path bulk volume scan, short-form HD by partition identity + tail nodes, short-form FILE searching every volume with our own volume last) → built-in candidates (`bootmgfw`, Linux shim/grub entries, …) → generic `\EFI\BOOT\BOOTX64.EFI` on another volume (5-second any-key abort to the shell); `LoadImage` receives the volume device path spliced with a FilePath node and `StartImage` hands off; once a target is selected, a failed LoadImage does not fall back to later candidates. An absent INI continues to chainload with no settings; an INI read/parse/value/duplicate-key error refuses the whole file, writes no hardware and does not chainload, handing control back to the firmware boot manager; `chainload = off` applies the file and stays in the shell. Per-socket diagnostics are available via `turboedge info`.
  * `turboedge info`: per-socket diagnostic dump only (no INI, no chainload);
  * `turboedge apply <params...>`: program directly from the command line without chainload (the parameter-word vocabulary is the same as `bake/tune`, e.g. `turboedge apply core -30 vccin 1800 svid on uncore 12 33 turbo on lock on`);
  * `turboedge help`: help.
  * INI rules follow nv-uefi-unlocker's `tx.ini` style: UTF-8 (UTF-8 BOM accepted, UTF-16 BOM refused), CRLF/LF/CR, `#`/`;` comment lines, `key = value`; syntax/value/duplicate-key errors refuse the whole file (no hardware write), unknown keys warn and are ignored; `svid = on` without an explicit `vccin` auto-selects 1800 mV (the immediate-effect FIVR-bug point), while an explicit `vccin = none` does not auto-select and masks that socket's SVID bit off because there is no VCCIN command to carry it; template in `docs/turbo-unlock.ini`.
  * It reuses the same `turboedge-core` sequence and preconditions; after OC_LOCK is set, ratios/voltage can no longer be changed (Section 8).

## 11. PEI Module Architecture

### 11.1 Why PEI Is Needed

As in Section 9, S3 resume does not re-dispatch DXE drivers. For non-Dell motherboards that support S3 (X99 workstations, etc.), injecting only in DXE loses the unlock after every sleep/wake. The solution is to also run a module in the **PEI phase**: the PEI core dispatches PEIMs according to DEPEX on every boot (including S3 resume). A PEI module is not strictly required on non-Dell X99: the DXE driver can likewise be injected into a DXE volume for normal boot; the PEI module covers S3 resume and re-applying parameters on every boot.

`turboedge-pei` is a clean-room rewrite of ser8989's `S3TurboHack` PEI module (reverse engineering in [ser8989-re.md](ser8989-re.md) §10), fixing several limitations of the original module.

### 11.2 Implementation: IA32 PEIM and Dual PPI Path

* Source: `src/turboedge-pei`; target `i686-unknown-uefi` (**IA32**, PE32 machine `0x014C`, subsystem `0x0B`). This is mandatory: X99-era AMI firmware is almost always "32-bit PEI core + 64-bit DXE"; a 64-bit PEIM is silently skipped by the 32-bit PEI core. Conversely, a 64-bit PEI core also silently skips an IA32 PEIM (note).
* FFS container: PEIM, FFS type `0x06`; generated by `dellimg pack-pei` / `bake --pei`; uses **its own GUID** (does not replace `PchS3Peim`'s `271DD6F2-54CB-45E6-8585-8C923C1AC706`), so it can be inserted into a PEI FV as an ordinary PEIM while the platform's real PCH S3 resume module remains intact.
* PEI DEPEX (section type `0x1B`):

  ```text
  PUSH {EE16160A-E8BE-47A6-820A-C6900DB0250A}   ; PI-spec MP-services PPI
  OR
  PUSH {01F34D25-4DE2-23AD-3FF3-36353FF323F1}   ; AMI-family anchor PPI
  END
  ```

  Either PPI present is enough for dispatch.
  * `{EE16160A-…}` is the PI-spec `gEfiPeiMpServicesPpiGuid`, whose vtable layout is fixed by the spec and is the **only** MP PPI this module calls.
  * `{01F34D25-…}` is not an MP-services PPI: per inspection of Dell 13G images, it installs a 23-function get/set config/access interface from the Intel reference code lineage; ser8989's PEI module uses it only as a dispatch-timing anchor and never calls it. This module keeps that role (existence probe only) and degrades to BSP single-socket programming on boards that only have this PPI.
* **Runs on every boot**: does not distinguish normal boot from S3 resume, does not call `GetBootMode`; does not need ser8989's `PchS3Peim` impersonation tail (the original module calls `CreateHob`/builds a PPI descriptor to masquerade as the replaced `PchS3Peim`). This module uses its own GUID and needs none of that bookkeeping.
* No console (PEI has no console); status is reported only via PC speaker beep; any failure path returns `EFI_SUCCESS` and does not block boot.

### 11.3 Entry Flow and IA32 Calling Convention

Entry `pei_main(_file, pei_services)` (`efiapi` on IA32 is the 32-bit calling convention; PEI services table entries are 4-byte pointers on IA32, and offsets are half those on x64):

1. Read the `.tepara` `TECF` parameter block; invalid checksum → `EFI_SUCCESS`.
2. Check `CPUID(1).EAX` against 306F2/F3/F4 first; if it does not match, return `EFI_SUCCESS` immediately (a true no-op before touching PPIs, MP Services or any model-specific MSR).
3. Locate the PI-spec MP-services PPI via `PeiServices->LocatePpi` (IA32 offset 32; also confirmed by ser8989 analysis: GetBootMode is 40, GetHobList is 48):
   * **PI MP PPI found**:
     * `GetNumberOfProcessors`, `WhoAmI`; a `WhoAmI` failure returns safely; if not processor 0, `SwitchBSP(0, TRUE)` and record `switched`;
     * Run precondition checks on the current BSP (the same three as DXE: CPUID ∈ 306F2/F3/F4, `IA32_BIOS_SIGN_ID` high 32 bits = 0, MSR 0x194 bit20 = 0, with the CPU model checked before any MSR read/write); on failure switch back to the original BSP when `switched` is set and return `EFI_SUCCESS`;
     * `package_leaders(n)` uses the same shared core-library enumeration as DXE (slot 0 is the BSP's package, remaining packages ordered by package number, disabled/unhealthy filtered, first/last fallback when no topology is reported);
     * Program per slot: slot 0 is the BSP's package; for `k > 0` switch to the corresponding leader and check that package's OC_LOCK; skip identity slots; `program_socket` reuses the same `probe_steps`/`program_steps`/`run_steps` as DXE; finally switch back to the original BSP only when `switched` is set;
     * Beep if configured; return `EFI_SUCCESS`.
   * **PI MP PPI not found** (dispatched via the `{01F34D25-…}` anchor):
     * Confirm the anchor PPI is present (probe only, do not call its interface);
     * Run precondition checks on the current BSP;
     * Program only socket 0 (`cpus[0]`, `turbo[0]`, `lock[0]`) if the configuration is non-empty/the switch is on; this is exactly the single-socket capability limit of ser8989's PEI module;
     * Beep if configured; return `EFI_SUCCESS`.
4. The PPI vtable is laid out with IA32 pointers (4 bytes each), so its offsets are half the DXE x64 protocol offsets: `+0x00` GetNumberOfProcessors, `+0x04` GetProcessorInfo, `+0x08` StartupAllAPs, `+0x0C` StartupThisAP, `+0x10` SwitchBSP, `+0x14` EnableDisableAP, `+0x18` WhoAmI; PPI functions take an extra first parameter: `(PeiServices, This, …)`. (The DXE x64 offsets are `+0x00/+0x08/+0x20/+0x30`; a 32-bit PEI core must never use those.)

### 11.4 Differences from ser8989's PEI Module

| Original `S3TurboHack` (ser8989) | `turboedge-pei` |
|---|---|
| FFS GUID = `PchS3Peim` (replace-only) | Own GUID—insert into PEI FV, `PchS3Peim` stays intact |
| Knobs changed by rewriting opcode bytes per machine (NOP/`wrmsr`, immediates) | `TECF` parameter block (`.tepara`), rewritten by `bake --pei` / `tune` |
| No CPUID / microcode / OC lock checks, blind programming | Full three precondition checks (safe no-op if unsatisfied) |
| Socket 0 only (because boards then had no MP-services interface available in PEI) | Dual path: with the PI-spec MP-services PPI, program per package (same capability as DXE); with only the `{01F34D25-…}` anchor, degrade to BSP single socket (ser8989 limit) |
| DEPEX depends only on `{01F34D25-…}` | `PUSH {EE16160A-…} OR PUSH {01F34D25-…} END`, dispatched if either is present |
| Every boot + `PchS3Peim` impersonation tail | Every boot, no impersonation (own GUID) |

### 11.5 Build, Packaging, and Where to Use It

* Build: `rustup target add i686-unknown-uefi` then `cargo pei` (alias `build --release -p turboedge-pei --target i686-unknown-uefi`).
* With parameters: `dellimg bake --pei <out.ffs> [--] <params...>` (isolated `target/bake`); `dellimg tune` also supports PEIM templates; `dellimg params` recognizes both DXE and PEIM.
* Injection: open the BIOS in UEFITool and insert `turboedge-pei.ffs` into a PEI volume (Insert after any PEIM); if the PEI volume has no free space, you can also do Replace as is on the existing `PchS3Peim` (prefer insertion, to avoid losing the real PCH S3 resume module). Precondition: remove 306F2 microcode with a microcode tool (mmtool), otherwise the precondition rejects (safe no-op).
* **Where to use it**: On non-Dell X99, use UEFITool to inject `turboedge-dxe.ffs` into a DXE volume (unlock on normal boot), and as needed inject `turboedge-pei.ffs` into a PEI volume to cover S3 resume (or use PEI alone); both paths require removing 306F2 microcode with a microcode tool first. Dell does not need the PEI module: Dell has no S3; `dellimg --ffs` explicitly rejects PEIMs, and the Dell image pipeline does not manage the motherboard PEI volume.
* **Installing alongside DXE**: PEI runs first and sets OC lock; DXE then sees OC lock already set and its precondition check makes it skip (on normal boot). With both installed, setting the PEI version to `beep off` is recommended to avoid two beeps. On boards with only the AMI anchor PPI, PEI only programs the first socket (the capability limit of ser8989's PEI module).
  * If you want DXE to fill in the remaining sockets on normal boot (checked against the current implementation): DXE's precondition check runs on the current BSP (the package containing socket 0); if PEI's default `lock on` has already set socket 0's OC_LOCK, DXE will return entirely due to precondition failure and will not fill in the remaining sockets. When relying on DXE to fill in the remaining sockets, the PEI version should set `lock off` (or be separately configured in the dual-install scenario), so that DXE passes the precondition and programs each socket according to the full v7 parameters.
* **Validation status**: build, FFS container, and parameter pipeline have been structurally verified; real-hardware S3-resume validation still awaits reports from X99/non-Dell board users.

## 12. Multi-Socket Programming

### 12.1 Concept

Haswell-EP servers can have multiple sockets (2 / 4 / 8 socket). Each socket has its own package, its own FIVR/mailbox state and OC_LOCK. The driver does not hardcode socket counts per model; instead it enumerates present packages via MP Services at boot and programs each socket; the `TECF` v7 parameter block provides 8 socket slots.

### 12.2 Enumeration and Per-Socket Flow

* **Current BSP alignment**: the DXE driver, PEI module and UEFI Shell application all call `WhoAmI` first; a `WhoAmI` failure exits/errors safely instead of guessing the current BSP. If not on processor 0, they call `SwitchBSP(0, TRUE)` and track `switched`; every exit path (precondition failure, normal completion, early return in the Shell app) restores the original BSP only if a switch actually happened — including `orig == 0` where the loop moved to another package.
* **CPU model gate**: all three front ends check `CPUID(1).EAX ∈ 306F2/F3/F4` before touching MP Services, PEI PPIs or any model-specific MSR; on a mismatch they are true no-ops (PEI and the Shell app also skip 0x8B/0x194 and other MSR accesses).
* **Package enumeration**: shared `turboedge_core::mp::package_leaders` uses `Location.Package` and `StatusFlag` from `GetProcessorInfo(processor)`. The scan limit is 1024; disabled/unhealthy processors are not chosen as leaders (`StatusFlag == 0` is treated as unspecified/usable). Slot 0 is always processor 0's (the current BSP's) package; remaining packages are mapped to slots 1..7 in ascending package-number order, without assuming package numbers start at 0 or are contiguous. If the firmware supplies no package information at all, fall back to ser8989's first/last scheme (slot0=0, slot1=n-1).
* **per-socket configuration**:
  * `cpus[k]`: per-socket `CpuConfig` (offsets, VCCIN, SVID, uncore, ratio/ring, bins);
  * `turbo[k]` / `lock[k]`: per-socket unlock/OC lock switches;
  * `svid[k]` takes effect as `CpuConfig.svid_disable` with that socket's VCCIN command.
* **Per-socket execution**: slot 0 uses the current BSP; for `k > 0` switch to that package's leader (`SwitchBSP(leader, EnableOldBSP = TRUE)`), skip if the switch fails; on success set `switched` and then check that package's `MSR 0x194 bit20`—if already locked in this session, skip the entire socket (for example, PEI already programmed it).
* **2-socket machines**: slots 3..8 are naturally `None` and skipped directly.
* **PEI path**: with the PI-spec MP PPI it has the same capability as DXE (per package); with only the `{01F34D25-…}` anchor it programs only the first socket where the BSP resides.
* **Validation boundary**: the R730 dual-socket parameter-effective record comes from the older v6 path (`SwitchBSP(n-1)`) and predates the v7 `GetProcessorInfo` package-enumeration path; the December 2026 R730XD experiments were additionally confounded by the R620 12G non-EPP PSU / iDRAC mismatch. The current v7 path therefore needs a fresh stock-vs-fixed A/B hardware validation after restoring the correct 13G EPP PSU and a healthy iDRAC. **Multi-socket enumeration on 4-socket/8-socket machines has not been verified on real hardware** (structurally tested only). The R930 (4-socket)/8-socket EX board parameters in public examples illustrate parameter syntax.
* **Platform applicability (Dell-specific vs generic x86)**:
  * The 48-byte `EFI_PROCESSOR_INFORMATION` layout, `StatusFlag` semantics, non-contiguous/nonzero package numbering, BSP save/restore and `WhoAmI` failure handling are **generic UEFI/PI specification and generic x86 firmware issues**, not Dell-specific. Dell 13G's `CpuMpDxe` only fills the classic 24-byte prefix (so the old 24-byte DXE buffer did not overflow, but it read the APIC ID as the package number; the old 16-byte PEI buffer overflowed even on Dell). The 48-byte structure is safe for both old and new firmware.
  * The x86_64 `cpuid` EBX/RBX clobber is a **generic x86_64 ABI/compiler issue**, independent of platform (the old IA32 code already declared the clobber).
  * "Check the CPUID model before accessing model-specific MSRs" is a **generic x86 safety pattern**; the supported-CPUID list (306F2/F3/F4) and the specific 0x8B/0x194/0x150 MSRs are Haswell-EP-specific.
  * What is genuinely Dell/AMI-specific is peripheral: the Dell 13G image pipeline, the PEI AMI anchor PPI `{01F34D25-…}`, and this project's Dell injection/ServiceTag tooling. The MP/BSP robustness fixes themselves should be treated as generic x86 fixes.

### 12.3 Parameter Addressing Rules

* Knobs without a socket number apply to socket 1.
* Sockets not addressed individually default to **mirroring socket 1** (`cpu2..cpu8` default `same`); `off` means do not touch that socket at all; `custom` uses the socket's own value (`core2`, `cache2`, `sa2`, `vccin2`, `uncore2`, `ratio2`, `ring2`, `bins2`, etc.; specifying any numbered parameter for a socket implicitly makes it `custom`).
* Knobs with a socket number (e.g. `core3`, `turbo5`) apply only to that socket.
* Unmentioned knobs keep the template's original value (`tune`) or default value (`bake`); out-of-range values are always rejected.

## 13. Parameter Block Design (`TECF`)

### 13.1 Concept

The driver itself has no command line: configuration is stored directly in a dedicated PE section `.tepara`, a 336-byte record with a checksum (`TECF` v7, 8 socket slots). The driver reads this block back at boot and treats it as authoritative (not compile-time constants), so:

* `dellimg tune` can rewrite only the parameter block and checksum without changing the compiled code, and the result is **byte-for-byte identical** to an FFS compiled by `dellimg bake` with the same parameters;
* When the block is corrupted (bad checksum), the driver/module becomes a no-op and never programs with wrong parameters;
* `dellimg params` can read out the parameters currently carried by any driver/image;
* The same parameter set corresponds to `TURBOEDGE_*` environment variables (used by `cargo dxe` / `cargo pei` / `dellimg bake`).

### 13.2 v7 Layout (336 Bytes, Little-Endian, No Padding)

```text
Offset  Size  Field
0x00    4     magic = "TECF"
0x04    2     version = 7
0x06    2     size = 336
0x08    4     flags: one 4-bit nibble per socket (k starting from 0)
              bit 4k+0 = turbo unlock
              bit 4k+1 = OC lock
              bit 4k+2 = SVID / FIVR bug disable (attached to that socket's VCCIN command)
              bit 4k+3 = that socket mirrors socket 1 ("same")
0x0C    2     beep: PIT divisor (0 = silent; low 4000 / med 1000 / high 256)
0x0E    2     checksum: sum of all bytes in the block except this field (this field counted as 0), little-endian u16
0x10    40 × 8  cpu[0..7], each CpuParams is 40 bytes:
               +0x00 i32 core_mv
               +0x04 i32 cache_mv
               +0x08 i32 sa_mv
               +0x0C u16 vccin_mv        (0 = do not write VCCIN)
               +0x0E u8  uncore_min      (0/0 = do not touch MSR 0x620)
               +0x0F u8  uncore_max
               +0x10 u8  core_ratio      (0 = fused maximum)
               +0x11 u8  ring_ratio      (0 = fused maximum)
               +0x12 [u8;18] bins        (1C..18C; 0 = default for that bin)
               +0x24 [u8;4] reserved (zero-filled to guarantee 40 bytes with no implicit padding)
Total size = 16 + 40 × 8 = 336 bytes (const assert checks the layout)
```

Untouched knobs are zero: `core/cache/sa = 0`, `vccin = 0`, `uncore = 0/0`, `ratio/ring = 0/0`, `bins = 0`.

### 13.3 v6 Layout (96 Bytes, Old Dual-Socket Driver)

* The old v6 dual-socket driver uses a 96-byte block, 2 sockets, flat flags: `TURBO_UNLOCK (bit0)`, `OC_LOCK (bit1)`, `CPU2_SAME (bit2)`, `SVID_DISABLE (bit3)`, `SVID_DISABLE_CPU2 (bit4)`, `TURBO_UNLOCK_CPU2 (bit5)`, `OC_LOCK_CPU2 (bit6)`.
* `dellimg params` / `info` recognize and display v6 blocks as usual; `tune` **writes back v6** for a v6 template (its PE section is physically only 96 bytes) and rejects `cpu3`..`cpu8`; `bake` always produces v7.
* The new driver's default parameters behave exactly like the old v6 driver on ≤2-socket machines (slots 3..8 are not present and are skipped automatically).

### 13.4 Defaults and Semantic Rules

Defaults = the hardware-verified **R630 baseline preset**:

| Knob | Default |
|---|---|
| `core` | −25 mV |
| `cache` / `sa` | 0 (unchanged) |
| `vccin` | 1800 mV |
| `svid` | on |
| `uncore` / `ratio` / `ring` / `bins` | unset |
| `cpu2`..`cpu8` | same (all mirror socket 1) |
| `turbo` / `lock` | on / on (per socket) |
| `beep` | off |

Semantic rules:

* Knobs without a socket number apply to socket 1; knobs with a socket number (socket numbers 2..8) apply only to that socket and imply `custom`.
* Sockets not addressed individually mirror socket 1 (`cpu2..cpu8` default `same`); which sockets are actually present on the board is determined by the driver's boot-time enumeration.
* Unmentioned knobs keep the template's original value (`tune`) or default value (`bake`); out-of-range values are always rejected, never clamped.
* Parameter block and PEI/DXE artifacts: both use the same syntax/format, but DXE and PEI are two independent artifacts, each baked/tuned separately (do not use one artifact's parameter block as the other artifact's FFS).
* Environment variables: `TURBOEDGE_*` correspond one-to-one with parameters (recognized by `cargo dxe` / `cargo pei` / `dellimg bake`); see [dellimg.md](dellimg.en.md) for the complete variable table. The build knobs printed by `dellimg params <file>` are the current values of this variable set.

## 14. Runtime Behavior and Reset Semantics

### 14.1 Per-Socket Execution Order

```text
(Preconditions: CPUID ∈ 306F2/F3/F4; IA32_BIOS_SIGN_ID high 32 bits = 0; MSR 0x194 bit20 = 0)
        │
        ▼
probe_steps: read Core max ratio (0x80000001), read Cache/Ring max ratio (0x80000201)
        │
        ▼
program_steps (omitted as configured):
  Core offset + ratio request    cmd 0x11
  Cache offset + ratio request   cmd 0x211
  SA offset                      cmd 0x311
  VCCIN + SVID mask              cmd 0x13 (no status check)
  uncore window                  MSR 0x620 (preserve high 32 bits)
  Turbo ratio MSRs               0x1AD / 0x1AE / 0x1AF (bit63 activation)
  OC lock                        MSR 0x194 |= bit20 (if lock on)
        │
        ▼
beep (if configured) → return EFI_SUCCESS
```

In multi-socket configurations, repeat the above flow for each enumerated package (each checking OC_LOCK separately); each step does only one status check by design; errors do not block boot.

### 14.2 Persistent Image Modifications vs. Volatile Runtime State vs. Sticky Until Reset

| State | Persistence | Description |
|---|---|---|
| Haswell-EP family microcode erasure + FIT repair | **Permanent microcode-prerequisite modification (the only one)** | The only permanent microcode-prerequisite modification required for Turbo Unlock; flashing back the official image restores it. 406F1 (Broadwell) is retained |
| TurboEdge driver / `TECF` parameter block / NVMe insertion / POST branding | **Persistent image modification** | Also part of the modified BIOS image; flashing back the official image reverts it |
| FIVR offsets (Core/Cache/SA), VCCIN, SVID mask, uncore window, Turbo ratio MSRs | **Volatile runtime hardware state** | Written to mailbox/MSR, cleared on reset; re-applied by the driver/PEIM from the parameter block on each boot |
| OC_LOCK (MSR 0x194 bit 20) | **Sticky until reset** | Blocks subsequent ratio/voltage reprogramming within the same boot session; cleared on reset, re-applied per parameters on next boot |
| FIVR "bug" activation condition | Takes effect immediately at VCCIN = 1800 mV; other VCCIN values require a **full power cycle**, not a warm reset | Hardware limitation |
| Confirmation beep | One beep after each successful driver/module execution (if configured) | PIT ch2; low/med/high correspond to the S3TurboTool pitch table |

**Persistence summary:** the only permanent microcode-prerequisite modification is erasing the Haswell-EP microcode family and repairing the FIT; driver injection, the parameter block, NVMe driver insertion and POST branding are also persistent image contents, all reverted by restoring the official BIOS. FIVR, VCCIN, SVID, Uncore and Turbo Ratio settings are volatile runtime hardware state re-applied by the driver/PEIM on each boot; OC_LOCK remains set until reset.

### 14.3 Reset Semantics and Runtime Tuning

* Reboot/reset clears FIVR offsets, uncore/ratio MSRs, and OC_LOCK; the driver/PEIM re-applies according to the `TECF` block on the next boot. To temporarily lower offsets/ratios, change the parameter block and reflash (`tune` + `dellimg` + verify + SPI), or use the UEFI Shell `turboedge.efi apply` to adjust before reset.
* If OC_LOCK is already set (default `lock on`), the runtime tuner cannot reprogram ratios/voltage in the same session; reboot and retry (both the lock and volatile offsets are cleared, and the driver re-applies).
* FIVR offsets are volatile; OC lock is sticky until reset. This explains "why offsets clear on reboot while OC_LOCK waits until reset": both clear on reset, but OC_LOCK keeps blocking rewrites until then.
* Flashing back the official image reverts all persistent image modifications (microcode erasure, driver/parameter block, NVMe driver, POST branding). A modified image fails Dell's normal firmware validation in an **iDRAC Normal Firmware Update** and is not accepted by the vendor's online update process; offline flashing of the raw image with an external SPI programmer is required to install it (the `.hdr` signature is invalidated—do not flash `.hdr`).

### 14.4 Recovery Paths and E5 v4 Emergency Boot

Three mutually independent recovery paths (details in Chapter 5 of [getting-started.md](getting-started.en.md) and [faq.md](faq.en.md)):

1. **E5 v4 emergency boot recovery**: the modified 13G BIOS removes the Haswell-EP microcode family (306F2/F3/F4) and retains the Broadwell microcode family (including 406F1); the TurboEdge driver checks CPUID before the unlock sequence, so an E5 v4 does not execute the Haswell-EP unlock path; installing a supported E5 v4 boots normally, after which you can flash back the official BIOS or adjust parameters and reflash. This mechanism applies to the 13G implementation described in this document, not as a general solution for arbitrary motherboard/firmware failures.
2. **Dell 13G iDRAC BIOS Recovery**: iDRAC's **iDRAC BIOS Recovery** official recovery path works and accepts only official BIOS images; **iDRAC Normal Firmware Update** rejects modified images, but that does not mean iDRAC BIOS Recovery is unavailable. Modified images are installed via an external SPI programmer, and the official BIOS can be restored via iDRAC BIOS Recovery.
3. **External SPI programmer (independent route)**: used both to install the modified raw image and to restore the original image backup offline (disassembly, SOP-16 chip, CH341A + clip), independent of the two above.

### 14.5 Validation Boundary

* Real-hardware validation is limited to R730 (dual E5-2643 v3, BIOS 2.19.0; ser8989-lineage driver and Rust `turboedge-dxe` validated in turn) and R720 (12G NVMe insertion image); confirmed in OS: per-core-count bins, single-socket SVID mask + single-socket fixed VCCIN, independent dual-socket uncore windows, core voltage offset.
* The 167 BIOS versions on 13G / 200 packages on 12G·11G (123 unique images) are **firmware pipeline and structural validation**, not physical-machine testing; 4-socket/8-socket multi-socket enumeration is structurally validated only; `turboedge-pei`'s build/FFS/parameter pipeline has been structurally validated, real-hardware S3 resume is unverified.
* For detailed data, golden hashes, static differences, and unvalidated items, see [validation.md](validation.en.md).
