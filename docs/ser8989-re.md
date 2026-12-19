# ser8989 DXETurboHack — Complete Reverse-Engineering Report

Full static analysis of the closed-source `ser8989_DXETurboHack.ffs` driver (FFS GUID `E7DF4CFA-9E2E-4232-B86C-C44467A4AB20`, UI name "Xeon v3 2CPU_EFI/DXE Driver by ser8989 v1.0"), cross-validated against three independent sources:

1. IDA Pro decompilation of the PE32 module (this document).
2. The `S3TurboTool` v1.53 GUI (byte-offset patch writer for this driver).
3. Runtime behavior on Dell PowerEdge R630/R730/R730xd/R430 2.19.0 (our hardware validation).

This document is the specification the `turboedge` Rust rewrite implements.

---

## 1. Container and image layout

FFS file, type `0x07` (DXE driver), attributes `0x00`, size 0xAAA (2730) stock (2726 after S3TurboTool rebuild). Sections, in order:

| # | Type | Value |
|---|------|-------|
| 1 | `0x13` DEPEX | 5 protocols, see §2 |
| 2 | `0x10` PE32 | the driver, 2560 bytes |
| 3 | `0x15` UI | UTF-16 "ser8989_DXETurboHack" |
| 4 | `0x14` VERSION | "1.0" |

PE32+: image base `0x400000`, entry at RVA `0x1000`, subsystem `EFI_BOOT_SERVICE_DRIVER` (11). Sections: `.text` VA `0x1000` raw `0x200`, `.data` VA `0x2000` raw `0x600`. **File-offset mapping used throughout: `FFS_offset = RVA − 0x1000 + 0x200 + 0x7C`** (0x7C = FFS header + DEPEX + alignment before the PE32 body).

Only three functions exist. No imports, no relocations beyond the standard EFI relocation applied by DxeCore.

## 2. DEPEX

`PUSH g1 AND PUSH g2 AND PUSH g3 AND PUSH g4 AND PUSH g5 END` with:

| GUID | Protocol |
|------|----------|
| `e49d33ed-513d-4634-b698-6f55aa751c1b` | (unidentified) |
| `0067835f-9a50-433a-8cbb-852078197814` | (unidentified) |
| `13a3f0f6-264a-3ef0-f2e0-dec512342f34` | PCD protocol |
| `e857caf6-c046-45dc-be3f-ee0765fba887` | S3 Save State |
| `3fdda605-a76e-4f46-ad29-12f4531b3d08` | MP Services |

**Dell-critical fact**: on Dell PowerEdge 13G this DEPEX dispatches the driver very early (before the console stack exists), and the driver's unconditional `ConOut->OutputString` then hangs POST at "Loading BIOS Drivers". Removing the S3 Save State GUID from the DEPEX and NOPing both print calls is the proven fix (the removal alone is insufficient — both prints must die).

## 3. `_ModuleEntryPoint` (RVA 0x1000)

Annotated pseudocode (decompiler output, lightly edited):

```c
EFI_STATUS ModuleEntryPoint(EFI_HANDLE ImageHandle, EFI_SYSTEM_TABLE *ST)
{
    gImageHandle = ImageHandle;        // 0x402000
    gST          = ST;                 // 0x402008
    gEntryPointRsp = rsp;              // 0x402010 — manual stack restore later

    ST->ConOut->OutputString(ST->ConOut, L"\nXeon v3 2CPU_EFI/DXE Driver by ser8989 v1.0");
    //  ^ RVA 0x102b — Dell: HANG. Patch target #1 (3×NOP).

    if (EFI_ERROR(gBS->LocateProtocol(&gEfiMpServiceProtocolGuid, NULL, &Mp)) // ST+0x60, BS+0x140
     || EFI_ERROR(Mp->GetNumberOfProcessors(Mp, &NumProc, &NumEnabled))       // vtable +0x00
     || EFI_ERROR(Mp->WhoAmI(Mp, &Me)))                                       // vtable +0x30
        Msg = L"Failure - Error EFI_MP_SERVICES_PROTOCOL.";
    else {
        if (Me != 0)
            SwitchBSP(0);                          // vtable +0x20 — defensive: get to CPU0
        wrmsr(0x8B, 0);                            // clear IA32_BIOS_SIGN_ID before read
        if (cpuid_eax(1) == 0x306F2) {             // Haswell-EP production stepping
            if (rdmsr_edx(0x8B) != 0)
                Msg = L"Failure - Microcode update detected.";
            else if (rdmsr(0x194) & BIT20)
                Msg = L"Failure - Overclocking lock detected.";
            else {
                // ---- program CPU A (original BSP) ----
                Payload = {core=-30mV, cache=-30mV, sa=-30mV, vccin=0x8000073F, uncore=0x2121};
                MailboxProgram();                  // sub_401254, RVA 0x1254
                SwitchBSP(NumProc - 1);            // hop to the other package
                if (rdmsr(0x194) & BIT20) {        // other CPU already locked?
                    SwitchBSP(Me);                 // switch back
                    Msg = L"Success - 1 CPU OK, failure on the second CPU or no second CPU.";
                } else {
                    // ---- program CPU B ----
                    Payload = { ... same values ... };
                    MailboxProgram();
                    SwitchBSP(Me);                 // switch back
                    Msg = L"Success - 2 CPU OK.";
                }
            }
        } else
            Msg = L"Failure - NOT the correct processor model.";
    }

    ST->ConOut->OutputString(ST->ConOut, Msg);
    //  ^ RVA 0x11f0 — Dell: HANG. Patch target #2 (3×NOP).

    // Beep (PIT ch.2): in 61h | 3; out 43h,0xB6; out 42h, divisor.lo; out 42h, divisor.hi;
    // delay 3000×3000 `loop` iters; in 61h & 0xFC.   RVA 0x1201..0x122c, divisor imm at 0x1211.
    // S3TurboTool writes a 44-byte BeepCode blob at FFS 1149 when enabled, 44×NOP when not.

    rsp = gEntryPointRsp;                          // manual unwind
    return EFI_SUCCESS;                            // boot-service driver stays resident
}
```

Notes:

* The failure path for mailbox errors lives *inside* the entry function at RVA 0x11cf (`"Failure - Mailbox Error."`); the mailbox programmer tail-jumps there.
* On the mailbox-error path the BSP is **not** switched back — quirk, harmless in practice.
* `Payload` is a 5-dword table in `.data` (`0x40201A..0x40202A`), rewritten before each CPU so the same `MailboxProgram()` services both sockets.
* Beep divisor tone table (S3TurboTool): Low = 4000, Medium = 1000, High = 256.

## 4. `SwitchBSP` wrapper (RVA 0x1235)

```c
void SwitchBSP(UINTN ProcessorNumber)
{
    if (Mp->SwitchBSP(Mp, ProcessorNumber, /*EnableOldBSP=*/TRUE) != EFI_SUCCESS)
        goto Failure_MP;        // tail-jump to the MP-failure print path
}
```

`EFI_MP_SERVICES_PROTOCOL` is used at its **standard EDK2 layout** (7 pointers):

| offset | function |
|--------|----------|
| +0x00 | GetNumberOfProcessors |
| +0x08 | GetProcessorInfo |
| +0x10 | StartupAllAPs |
| +0x18 | StartupThisAP |
| +0x20 | SwitchBSP |
| +0x28 | EnableDisableAP |
| +0x30 | WhoAmI |

No non-standard vtable usage — a rewrite can use stock `r-efi` bindings.

## 5. `MailboxProgram` (RVA 0x1254) — the FIVR/OC-mailbox sequence

```c
// MSR 0x150 = OC mailbox: EDX:EAX = command:data. Status = DL of the read-back.
wrmsr(0x150, 0x80000001_00000000);          // read OC mailbox, core domain
if ((rdmsr(0x150) >> 8) & 0xFF) goto MBX_ERR;
core_max_ratio = (u8)rdmsr_eax(0x150);       // saved at 0x402018

wrmsr(0x150, 0x80000201_00000000);          // read OC mailbox, cache/ring domain
if ((rdmsr(0x150) >> 8) & 0xFF) goto MBX_ERR;
cache_max_ratio = (u8)rdmsr_eax(0x150);     // saved at 0x402019

wrmsr(0x150, 0x80000011_(core_payload   & 0xFFFFFF00 | core_max_ratio));
if (dl) goto MBX_ERR;                        // Core voltage offset   (cmd 0x11)
wrmsr(0x150, 0x80000211_(cache_payload  & 0xFFFFFF00 | cache_max_ratio));
if (dl) goto MBX_ERR;                        // Cache(ring) offset    (cmd 0x211)
wrmsr(0x150, 0x80000311_(sa_payload));      // SA offset             (cmd 0x311)
if (dl) goto MBX_ERR;                        // low byte NOT replaced

wrmsr(0x150, 0x80000013_(vccin_payload));   // VCCIN fixed + SVID ctrl
// NOTE: no DL status check on cmd 0x13 — fire and forget.

wrmsr(0x620, (rdmsr(0x620) & 0xFFFFFFFF00000000) | uncore_dword);
// uncore: preserve high 32 bits, write low dword = max | (min << 8)

replicated = core_max_ratio * 0x01010101;   // broadcast ratio to all byte lanes
wrmsr(0x1AD, replicated:replicated);        // MSR_TURBO_RATIO_LIMIT
wrmsr(0x1AE, replicated:replicated);        // (secondary)
wrmsr(0x1AF, (replicated|BIT31):replicated);// (activation) — BIT63 set = OC semaphore

wrmsr(0x194, rdmsr(0x194) | BIT20);         // MSR_FLEX_RATIO.OC_LOCK — sticky until reset
```

### 5.1 Voltage payload bitfield (32-bit data of cmds 0x11/0x211/0x311)

| bits | field | notes |
|------|-------|-------|
| 7:0 | max ratio | replaced at runtime with the value read by cmds 0x01/0x201 |
| 19:8 | static voltage | S3TurboTool leaves 0 (offset mode) |
| 20 | fixed-voltage mode | 0 = offset mode |
| 31:21 | offset, signed quanta | `q = ((mv << 15) / 1000) & 0xFFE0` |

Offset quantum table (negative mv): −25→−832, −30→−992, −50→−1664, −60→−1984, −70→−2304, −90→−2976, −100→−3328. Equivalently the dword for a pure offset is `q << 16` (−25 mV → `0xFCC00000`, −30 mV → `0xFC200000`).

### 5.2 VCCIN payload (cmd 0x13 data)

`bit31 = SVID-telemetry/FIVR "bug" disable` (PowerCut-like), low 16 bits = fixed VccIn in SVID quanta: **`quanta = trunc(mV / 0.97)`** (S3TurboTool `comboBoxVCCIN_TextChanged`; 1800 mV → 1855 = 0x73F, 1850 mV → 1907 = 0x773).

Known limitation (documented in S3TurboTool help): the FIVR bug only engages at VCCIN = 1800 mV; other VCCIN values take effect only after a **full power-off**, not a warm reboot.

### 5.3 Status checking

Exactly **one** read-back check per command (`cmp dl, 0`); no retry loop. DL is the mailbox completion byte. `cmd 0x13` is never checked.

## 6. Feature toggles = instruction patching

S3TurboTool enables/disables features by rewriting opcode bytes in the driver:

| FFS offset | instruction | enabled | disabled |
|------------|-------------|---------|----------|
| 1306 | `wrmsr` of cmd 0x11 (Core) | `0F 30` (12303) | `90 90` NOP |
| 1336 | `wrmsr` of cmd 0x211 (Cache) | `0F 30` | `90 90` / `EB 0B` jmp |
| 1360 | `wrmsr` of cmd 0x311 (SA) | `0F 30` | `90 90` / `EB 0B` |
| 1384 | `wrmsr` of cmd 0x13 (VCCIN) | `0F 30` | `90 90` |
| 1399 | `wrmsr` of MSR 0x620 (uncore) | `0F 30` | `90 90` |
| 1423 | `wrmsr` of MSR 0x1AD (turbo group) | `0F 30` | `EB 0C` jmp — still writes 0x1AD once (restores stock ratio), skips 0x1AE/0x1AF/semaphore |
| 1149 | 44-byte beep code | BeepCode blob | 44× NOP |

Immediate/config offsets (DXE): Core/Cache/SA/CPU1 = 897/907/917, VCCIN = 927 (u16) + 930 (bit31 byte), uncore = 937 (max) + 938 (min); CPU2 = 981/991/1001, 1011 + 1014, 1021 + 1022. Beep tone divisor is embedded inside the BeepCode blob (bytes 14–15).

## 7. Precondition checks (all mandatory, all fatal)

1. `cpuid(1).eax == 0x306F2` — exact stepping match (Broadwell 406F1 etc. refused).
2. `rdmsr(0x8B) >> 32 == 0` — no microcode update loaded (requires the 306F2 patch to be absent from flash/FIT).
3. `rdmsr(0x194) & BIT20 == 0` — OC lock not yet set (it is sticky per boot).

## 8. The three S3TurboTool delivery routes

| | PEI (`S3TurboHack`) | DXE (`DXETurboHack`) | RAW (`RAWTurboHack`) |
|---|---|---|---|
| shape | replaces `PchS3Peim` (271DD6F2-54CB-45E6-8585-8C923C1AC706) | inserted after last DXE driver in FV `8C8CE578-…` | 118-byte 16-bit blob injected into the image |
| sockets | **1 only** | **2 (independent configs)** | 1 only |
| sleep (S3) | yes | no | yes |
| rationale | earliest execution timing | MP services / dual socket | no free FFS slot / no new file possible |

The DXE dual-socket driver is a strict superset (its CPU2 payload is gated by processor-count logic and never executes on 1S systems). `turboedge` therefore implements only the DXE behavior plus a UEFI Shell application.

## 9. Known quirks & limitations

* Both `ConOut->OutputString` calls are unconditional → fatal on any firmware that dispatches the driver before console init (Dell PowerEdge; fixed by the 2×3-byte NOP patches, or by design in the rewrite).
* Mailbox-error path leaves the BSP switched to the other package.
* FIVR offsets are volatile (lost on reset); OC_LOCK (MSR 0x194 bit 20) is sticky until reset — a runtime tuner that runs after the lock is set can no longer program ratios (voltage via mailbox is also blocked once locked).
* VCCIN ≠ 1800 mV + previously-enabled FIVR bug: changes apply only after full power-off.
* `BeepOff` companion utility in S3TurboTool (suggested scan targets: StatusCodeDxe/StatusCodePei/Bds) rewrites `EC 0C 03 EE` beep-on sequences to `0C 24 FC EE` in *other* firmware modules to silence POST beeps — unrelated to driver construction. (Resolves the "StatusCodeDxe body" mystery: it is a user-supplied scan input for that silencer, not a build ingredient.)

## 10. Credits

* **ser8989 (Sergey Bakaev)** — original S3TurboHack/DXETurboHack/RAWTurboHack driver and S3TurboTool v1.53, released and supported on the [4PDA forum](https://4pda.to/forum/index.php?showtopic=1015953) (Russian, February 2021). This document describes how the closed-source binary behaves; no original code or binaries are distributed in this repo.
* [`freecableguy/v3x4`](https://github.com/freecableguy/v3x4) (GPL-3.0) — independent open-source Haswell-EP implementation whose public documentation of the same OC mailbox commands corroborates this analysis (consulted for documentation only).
* Dell PowerEdge hardware validation: R630/R730 (shared KM6P8 image, one machine) dual E5-2643v3 @ BIOS 2.19.0 — the same machine later ran this project's Rust driver.
