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

**Dell-critical fact**: Dell PowerEdge 13G firmware lacks the S3 Save State DXE protocol, so the original 5-protocol DEPEX is never satisfied and the driver does not run there. Removing the S3 Save State GUID lets it dispatch — but very early (before the console stack exists), and the driver's unconditional `ConOut->OutputString` then hangs POST at "Loading BIOS Drivers". Removing the S3 Save State GUID and NOPing both print calls is the proven fix (the removal alone is insufficient — both prints must die).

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

Offset quantum table (negative mv): −25→−832, −30→−992, −50→−1664, −60→−1984, −70→−2304, −90→−2976, −100→−3296. Equivalently the dword for a pure offset is `q << 16` (−25 mV → `0xFCC00000`, −30 mV → `0xFC200000`, −100 mV → `0xF3200000`). An earlier revision of this table listed −3328 for −100 mV; applying the formula above gives −3276 before masking and −3296 after masking, which also matches the Rust `offset_quanta()` / `full_domain_config_sequence` test vector.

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
| shape | replaces `PchS3Peim` (271DD6F2-54CB-45E6-8585-8C923C1AC706; full analysis in §10) | inserted after last DXE driver in FV `8C8CE578-…` | 118-byte 16-bit blob injected into the image (§11) |
| sockets | **1 only** | **2 (independent configs)** | 1 only |
| sleep (S3) | yes | no | yes |
| rationale | earliest execution timing | MP services / dual socket | no free FFS slot / no new file possible |

The DXE dual-socket driver is a strict superset (its CPU2 payload is gated by processor-count logic and never executes on 1S systems). `turboedge` implements the DXE behavior, the UEFI Shell application, and — since v3x4 issue #9 is exactly the S3-resume gap this PEI route fills — the PEI module as well (§10).

## 9. Known quirks & limitations

* Both `ConOut->OutputString` calls are unconditional → fatal on any firmware that dispatches the driver before console init (on Dell PowerEdge 13G the S3 Save State dependency must first be removed so the driver can run at all, after which it dispatches early; fixed by the 2×3-byte NOP patches, or by design in the rewrite).
* Mailbox-error path leaves the BSP switched to the other package.
* FIVR offsets are volatile (lost on reset); OC_LOCK (MSR 0x194 bit 20) is sticky until reset — a runtime tuner that runs after the lock is set can no longer program ratios (voltage via mailbox is also blocked once locked).
* VCCIN ≠ 1800 mV + previously-enabled FIVR bug: changes apply only after full power-off.
* `BeepOff` companion utility in S3TurboTool (suggested scan targets: StatusCodeDxe/StatusCodePei/Bds) rewrites `EC 0C 03 EE` beep-on sequences to `0C 24 FC EE` in *other* firmware modules to silence POST beeps — unrelated to driver construction. (Resolves the "StatusCodeDxe body" mystery: it is a user-supplied scan input for that silencer, not a build ingredient.)

## 10. `S3TurboHack` — the PEI module

Full static analysis of `S3TurboTool/S3TurboHack/ser8989_S3TurboHack.ffs` (7630 bytes, S3TurboTool v1.53), done in IDA on the extracted PE32. Cross-checked against a repatched copy circulating in the 华南 X99-ZD4 鸡血 BIOS pack (`60_S3TurboHack.ffs`, same size, **62 bytes different** — every delta is an S3TurboTool-style opcode patch, see §10.5).

This is the module v3x4 issue #9's resolution shipped: the PEI-phase route that re-applies the hack on S3 resume (and on every boot). It is the specification `turboedge-pei` implements — minus the parts noted in §10.6.

### 10.1 Container

FFS file, type `0x06` (**PEIM**), attributes `0x00`, file checksum `0xAA` (fixed), state `0xF8`, size `0x1DCE` (7630). Sections, in order:

| # | Type | Value |
|---|------|-------|
| 1 | `0x1B` PEI-DEPEX | `PUSH {01F34D25-4DE2-23AD-3FF3-36353FF323F1} END` |
| 2 | `0x10` PE32 | the module, 7520 bytes |
| 3 | `0x15` UI | UTF-16 "ser8989_S3TurboHack" |
| 4 | `0x14` VERSION | "1.0" |

Two facts worth calling out:

* **The FFS GUID is `PchS3Peim`'s (`271DD6F2-54CB-45E6-8585-8C923C1AC706`)** — the module is distributed as a drop-in *replacement* for the platform PCH S3 PEIM (UEFITool "Replace as is"), which is why miyconst's guide swaps it into that exact slot. All the bookkeeping in §10.4 exists to impersonate the replaced module.
* The DEPEX GUID `{01F34D25-…}` is **not** the EDK2 `gEfiPeiMpServicesPpiGuid {EE16160A-E8BE-47A6-820A-C6900DB0250A}` — and, verified against a flashed R730 image, **it is not an MP-services PPI at all**. In the Dell 13G firmware the GUID appears 46 times (always inside PEIM DEPEX sections of the PEI FV at `0xdb0000` — DxeIpl, HeciInit, MeUma, SpsPei, Tcg2Pei, …) plus one installed descriptor whose interface is a **23-function table** of get/set-style accessors dispatched through a common core (tag `0/1/2/4/8`, byte reads, byte stores at fixed struct offsets) — nothing MP-shaped (the MP-services PPI has exactly 7 functions, and the PI-spec GUID itself is absent from the whole 16 MB image). It is a config/access PPI of the Intel-reference-code lineage that both Dell 13G and the Chinese AMI X99 boards carry, and ser8989 used it **purely as a dispatch timing anchor** — his module never calls through it. The rewrite keeps exactly that role: anchor for the DEPEX, never invoked (see §10.6). DEPEX opcodes are shared with DXE (PUSH `0x02`, END `0x08`); only the section type differs (`0x1B` vs `0x13`).
* **Full-firmware re-verification (R730 chip readout, 16 MB)**: enumerating every statically-initialized `EFI_PEI_PPI_DESCRIPTOR` in the image (310 distinct GUIDs after filtering) turns up **no MP-services-shaped interface anywhere in PEI** — the only 7-function interface is the Intel WdtPei watchdog PPI (`{F38D1338-…}`, strings `(Wdt) ReloadAndStartTimer`), and the other short tables are the FFS2/FFS3 volume GUIDs (noise), a 23-fn config PPI (`{01F34D25-…}`), a PCH USB-policy PPI (`{09EA894A-…}`, strings `PchUsbPolicyPpi`), and a MeUma↔UncoreInitPeim 6-fn config pair. There are **zero LAPIC-MMIO or x2APIC ICR writes** (`0xFEE003xx`, `mov ecx,830h`) anywhere in the image; the only AP-wakeup constants (INIT `0x000C4500`, SIPI `0x000C06xx`) sit *inside* `UncoreInitPeim` as private data — internal machinery (S3-resume / per-socket memory training), not an exposed interface. **Conclusion: the Dell PEI phase exposes no processor-switching facility**; dual-socket programming needs the DXE MP-services protocol, exactly as the DXE driver uses.

### 10.2 PE image

IA32 (`machine 0x014C`), PE32 (`magic 0x10B`), subsystem `0x0B`, entry RVA `0x1B60`, section/file alignment `0x20`, image base `0xFFDB14EC`. Two sections:

| # | name | VA | raw | contents |
|---|------|----|-----|----------|
| 1 | `.text` (RO, "Not pageable") | `0x220` | `0x1920` | PeiServices bookkeeping + GUID/PPI-descriptor data (§10.4) |
| 2 | RWX | `0x1B60` | `0x200` (virtual 0x1000) | the hardware stub — **the entry point itself** |

32-bit is not incidental: X99-era AMI firmwares run a **32-bit PEI core** (32-bit PEI + 64-bit DXE is the classic Aptio layout). A 64-bit PEIM would be silently skipped there. Any PEI rewrite targeting these boards must be IA32.

### 10.3 Entry (RVA 0x1B60) — unconditional hardware work

Runs on **every dispatch, normal boot included** — the boot-mode check (§10.4) comes only *after* the hardware work:

```c
// 1. probe — same two READ commands as §5, values kept in registers/stack
wrmsr(0x150, 0x80000001_00000000); rdmsr(0x150);      // core caps, status byte saved
wrmsr(0x150, 0x80000201_00000000); rdmsr(0x150);      // cache caps, status byte saved

// 2. ~180 bytes of NOP sled: the S3TurboTool patch zone. Enabled knobs
//    (core/cache/SA offsets: mov eax,imm32 / mov edx,cmd / wrmsr) are
//    spliced into these NOPs by the GUI — the PEI analog of §6.

// 3. turbo ratios — replicate the probed max across all lanes
wrmsr(0x1AD, replicated); wrmsr(0x1AE, replicated);
wrmsr(0x1AF, replicated | BIT31);                      // activation semaphore, same as §5

// 4. uncore — read-modify-write of the low dword
uncore = rdmsr(0x620) hi preserved, low = max|(min<<8);   // stock: max 0x1D (29)

// 5. beep — PIT ch2, divisor 1000 (Medium), the 3000×3000 delay
//    (repatched copies have this NOPed out)

// 6. VCCIN — default fire-and-forget with the wrmsr NOPed:
mov eax, 0x773        // 1850 mV quanta, bit31 clear
mov edx, 0x80000013   // cmd 0x13
nop; nop              // <- the wrmsr, disabled in stock
jmp services_tail
```

**No CPUID, no MSR 0x8B microcode check, no MSR 0x194 OC-lock check anywhere in the module** — it programs blindly and relies on per-machine GUI patching. The Rust rewrite deliberately keeps the DXE driver's precondition set (§7): on a board where the microcode was not removed it no-ops instead of misprogramming.

There is **no MP-services call and no second-socket logic** — the module is BSP-only, single socket (§8's table row explained).

### 10.4 Services tail — PchS3Peim impersonation

After the hardware stub, control jumps into section 1. On IA32 the PEI services table has 4-byte pointers, so offsets are halved versus x64: InstallPpi 24, ReInstallPpi 28, LocatePpi 32, NotifyPpi 36, **GetBootMode 40**, SetBootMode 44, GetHobList 48, CreateHob 52.

* **`GetBootMode() != 17` (`0x11`, BOOT_ON_S3_RESUME)** — normal boot: `CreateHob(PeiServices, 4, 28, &Hob)`, then fill the 28-byte HOB with GUID `{78A83CD3-47D0-8FDE-9E47-4D81B1A09E88}` and a pointer to an `EFI_PEI_PPI_DESCRIPTOR { Flags = 0x80000020, Guid = &{A9338F26-CCCD-48BE-8817-86053AC32ED6}, Ppi = sub_…18DE }` (three more GUID constants sit next to it in `.text`). This re-creates the bookkeeping the real PchS3Peim would have produced.
* **`== 17`** — S3 resume: GetHobList (+48) and walk the HOB list (`sub_FFDB1AEB`: scan for type 4, step by the u16 length at +2, terminator `0xFFFF`), then a GUID-match loop over matches (full body not chased — replacement minutiae only).

None of this tail is needed when the module ships under its **own GUID** (insert into the PEI FV) instead of impersonating PchS3Peim — the platform keeps its real PCH S3 PEIM and its bookkeeping.

### 10.5 The 62-byte diff: stock vs the 华南 `60_` copy

Every delta is an S3TurboTool-style patch (§6 model) inside the entry stub — proving the payload encodings are identical to the DXE driver's:

| offset | stock v1.53 | `60_` repatch | meaning |
|--------|-------------|---------------|---------|
| 0x1CE3/0x1CE8 | `90 90` + `b8 00000000` | `0F 30` + `b8 00 00 40 F8` | cache-offset write enabled, payload `0xF8400000` (≈ −30 mV) |
| 0x1D2C | `1D 1D` + beep code | `1E 1E` + 44×NOP | uncore max 29→30, beep silenced |
| 0x1D64 | `73 07 00 00` + `90 90` | `3F 07 00 80` + `0F 30` | VCCIN 1850 mV → **1800 mV + FIVR-bug bit31 (`0x8000073F`)** — byte-identical to `vccin_payload(1800, svid_disable=true)` |

### 10.6 Rewrite deltas (deliberate)

| ser8989 PEI module | `turboedge-pei` |
|--------------------|-----------------|
| FFS GUID = PchS3Peim (replace-only) | own GUID — insert into the PEI FV; PchS3Peim stays intact |
| knobs patched as opcode bytes per machine | `TECF` parameter block in `.tepara`, rewritten by `bake`/`tune` |
| no CPUID/microcode/OC-lock checks | full §7 precondition set |
| socket 0 only — by necessity, not choice: the boards' PEI exposes no MP-services interface he could have used | dual path: full per-package programming (DXE parity) on boards exposing the PI-spec MP-services PPI `{EE16160A-…}`; BSP-only socket-0 pass where only the `{01F34D25-…}` anchor exists (§10.1 — that PPI is not MP services) |
| DEPEX on the `{01F34D25-…}` PPI alone | `PUSH {EE16160A-…} OR PUSH {01F34D25-…} END` — dispatch on whichever of the two the board installs |
| every-boot + PchS3Peim impersonation tail | every-boot, no impersonation (own GUID) |

## 11. `RAWTurboHack` — the 16-bit RAW blob

Full linear decode of `S3TurboTool/RAWTurboHack/ser8989_RAWTurboHack.bin` (**118 bytes**, v1.53). This is the third delivery route (§8): a raw 16-bit blob S3TurboTool injects directly into the BIOS image when there is no free FFS slot in either volume — hooked into a 16-bit execution path (bootblock/legacy), which is also why it covers S3 resume: every S3 restart passes the reset vector in 16-bit mode.

### 11.1 The whole blob, disassembled

16-bit real-mode-compatible, position-independent, **register-only**: `66`-prefixed 32-bit operand forms + `rdmsr`/`wrmsr`, no memory, no stack, no segment setup — callable anywhere a 16-bit hook can reach it. The same opcode-patching model as §6: five `90 90` sites stand in for the `wrmsr` of each disabled knob; S3TurboTool enables a knob by writing `0F 30` over the NOPs and rewriting the payload immediates.

| offset | sequence | knob | stock |
|--------|----------|------|-------|
| 0x00 | `mov ecx,0x150; mov eax,0xFAE00000; mov edx,0x80000211; 90 90` | cache offset −40 mV (quanta `0xFAE0`) | **disabled** |
| 0x14 | `mov eax,0xFAE00000; mov edx,0x80000011; 90 90` | core offset −40 mV | **disabled** |
| 0x22 | `mov eax,0xFF400000; mov edx,0x80000311; 90 90` | SA offset −5 mV (quanta `0xFF40`) | **disabled** |
| 0x30 | `mov eax,0x773; mov edx,0x80000013; 90 90` | VCCIN 1850 mV, no FIVR-bug bit — same stock value as the PEI module (§10.3) | **disabled** |
| 0x3E | `mov ecx,0x620; rdmsr; mov eax,0x121E; 90 90` | uncore 12..30 (`max\|(min<<8)` = `0x121E`, high dword preserved by the leftover `edx` from `rdmsr` — exactly our `Step::MsrWriteLowPreserveHigh`) | **disabled** |
| 0x4E | `mov eax,0xFFFFFFFF; mov edx,eax; mov ecx,0x1AD; wrmsr; inc ecx; wrmsr; inc ecx; wrmsr` | turbo unlock: ratio `0xFF` in every lane of 0x1AD/0x1AE/0x1AF (bit 63 of 0x1AF set = activation) | **active** |
| 0x6A | `mov ecx,0x194; rdmsr; bts eax,0x14; wrmsr` | OC lock (bit 20) after the unlock | **active** |

Total 118 bytes, fully accounted for; five patch sites at `0x12 / 0x20 / 0x2E / 0x3C / 0x4C`. Every payload matches the family encodings elsewhere in this document: `0xFAE00000` = −40 mV (§5.1 quanta table), `0x773` = 1850 mV (§5.2), `0x121E` = max 30 / min 18, `0xFF`-filled ratio lanes, `BIT20` lock.

### 11.2 What it does not have

No CPUID gate, no microcode/OC-lock precondition, no mailbox status read-back, no beep, no ConOut, no MP/BSP switching (single package, BSP only — like the PEI module, §10.3). It is the same unlock sequence in its smallest possible carrier: whoever injects it chooses the hook point, and whoever patches it chooses the knobs.

### 11.3 Applicability to this project

None for Dell: 13G images are UEFI-only flows with Dell-proprietary boot code — there is no 16-bit hook a third party can reach, and no S3 to cover. The RAW route is the X99 modding scene's last resort for boards whose PEI *and* DXE volumes are full. Our delivery matrix already spans the two FFS routes (`turboedge-dxe` + `turboedge-pei`); the RAW blob needs no rewrite and is documented here only to complete the ser8989 family picture.

### 11.4 Reconstructed source

The blob is small enough to reconstruct exactly: [docs/rawturbohack-recon.asm](rawturbohack-recon.asm) is an annotated NASM listing (BITS 16, one `MWR_OR_NOP` macro per knob = the two-NOP patch site) that assembles **byte-identical** to the original 118-byte image (verified). C equivalent:

```c
// 16-bit stub; every write is fire-and-forget — no status read-back anywhere.
// Stock: the four mailbox/uncore writes are NOPped out (patch sites), the
// ratio/lock writes are live.
void rawturbohack(void)
{
    wrmsr(0x150, 0xFAE00000, 0x80000211);            // cache offset -40 mV   [disabled]
    wrmsr(0x150, 0xFAE00000, 0x80000011);            // core  offset -40 mV   [disabled]
    wrmsr(0x150, 0xFF400000, 0x80000311);            // SA    offset  -5 mV   [disabled]
    wrmsr(0x150, 0x00000773, 0x80000013);            // VCCIN 1850 mV         [disabled]
    wrmsr(0x620, (rdmsr(0x620) & 0xFFFFFFFF00000000) | 0x121E);   // min18/max30 [disabled]
    wrmsr(0x1AD, 0xFFFFFFFFFFFFFFFF);                // every ratio lane = 0xFF
    wrmsr(0x1AE, 0xFFFFFFFFFFFFFFFF);
    wrmsr(0x1AF, 0xFFFFFFFFFFFFFFFF);                // bit 63 arms the table
    wrmsr(0x194, rdmsr(0x194) | BIT20);              // OC lock, sticky
    // no return: 118 bytes end here
}
```

Prerequisites and session semantics (zero internal checks; the conditions are external): the blob only runs if the injector placed it on a 16-bit execution path of the boot socket's BSP — and it only *takes effect* where the 306F2 microcode has been removed (otherwise the mailbox silently refuses the writes it never checks). OC lock makes it a once-per-power-session carrier: after the first run, ratio/offset re-writes inside the same session are silently blocked, while S3 resume (which clears all MSR state) replays cleanly.

## 12. Credits

* **ser8989 (Sergey Bakaev)** — original S3TurboHack/DXETurboHack/RAWTurboHack driver and S3TurboTool v1.53, released and supported on the [4PDA forum](https://4pda.to/forum/index.php?showtopic=1015953) (Russian, February 2021). This document describes how the closed-source binary behaves; no original code or binaries are distributed in this repo.
* [`freecableguy/v3x4`](https://github.com/freecableguy/v3x4) (GPL-3.0) — independent open-source Haswell-EP implementation whose public documentation of the same OC mailbox commands corroborates this analysis (consulted for documentation only).
* Dell PowerEdge hardware validation: R630/R730 (shared KM6P8 image, one machine) dual E5-2643v3 @ BIOS 2.19.0 — the same machine later ran this project's Rust driver.
