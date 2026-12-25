# Frequently Asked Questions (FAQ)

[中文](faq.md) | [English](faq.en.md) | [README](../README.md) | [README (EN)](../README.en.md)

This page answers the most common questions about using and understanding this project in Q&A form. Each answer starts with a direct conclusion, followed by the necessary technical details; for deeper mechanisms see [architecture.en.md](architecture.en.md), for full validation data see [validation.en.md](validation.en.md), for step-by-step instructions see [getting-started.en.md](getting-started.en.md), for the command-line reference see [dellimg.en.md](dellimg.en.md), and for the reverse-engineering report see [ser8989-re.md](ser8989-re.md).

## Mechanisms and Compatibility

### What does TurboEdge actually change?

**In one sentence:** In a modified Dell PowerEdge 13G BIOS, it erases the Haswell-EP microcode patch and injects a driver that programs the OC mailbox/MSRs at boot, enabling all-core unlocking, FIVR/SVID undervolting, and uncore tuning on E5 v3; it also provides NVMe driver insertion for 13G/12G/11G (stock 13G BIOS does not support booting from arbitrary NVMe, and this can be used together with unlocking), a DXE driver usable on non-Dell X99, and an optional PEI module for non-Dell motherboards (covering S3 resume).

The changes fall into two categories:

* **Persistent contents of the modified BIOS image**: on 13G, `dellimg --ffs` injects `turboedge-dxe.ffs` and implicitly applies `--fit-patch` — erasing the Haswell-EP family microcode (306F2/F3/F4) and repairing the FIT, the only permanent microcode-prerequisite modification required for Turbo Unlock (406F1 is kept). Driver injection, the `TECF` parameter block, optional `--nvme` NVMe driver insertion (stock BIOS does not support booting from arbitrary NVMe; can be performed together with unlocking) and `--brand` (on by default), which changes `PowerEdge` to `TurboEdge` in the model line of the POST banner, are also persistent image modifications; all are reverted by flashing back the official image.
* **Volatile runtime hardware state**: on each boot the driver reads its configuration from the `TECF` parameter block and, via the OC mailbox (MSR 0x150) and MSRs, sets Core/Cache/SA voltage offsets, fixed VCCIN, SVID telemetry masking, uncore windows, and Turbo multiplier MSRs, and optionally sets OC_LOCK. FIVR offsets, VCCIN, SVID, uncore and multiplier settings are cleared on reset and re-applied by the driver/PEIM at boot; OC_LOCK remains set until reset. See Sections 3–8 and 14 of [architecture.en.md](architecture.en.md).

### Why is the Xeon E5 v3 Turbo multiplier limited by default?

**In one sentence:** The Xeon fuses define only a Turbo multiplier table that steps down with the number of active cores, and the microcode patch loaded by the server BIOS blocks the overclocking mailbox.

Haswell-EP defines a maximum single-core multiplier and lower bin steps for multiple cores in its fuses. Without unlocking, the CPU can only run the lower multi-core multipliers when all cores are fully loaded; the microcode patch loaded by the BIOS (such as 306F2) makes the OC mailbox reject overclocking writes, and firmware may also set the OC lock. The unlocking principle is to make the CPU run the base microcode ROM (`IA32_BIOS_SIGN_ID` reads 0) so that the OC mailbox is opened, then request the fused single-core maximum multiplier for all core bins (or specify each bin via `bins`). See Sections 1, 2, and 6 of [architecture.en.md](architecture.en.md).

### Why must the Haswell-EP microcode be removed?

**In one sentence:** Because the 306F2 (and ES/QS 306F3/F4) microcode patch blocks the overclocking mailbox; if it is not removed, the driver's precondition check makes it safely no-op and it will not perform any unlock programming.

Haswell-EP contains a built-in base microcode ROM; the BIOS also loads a patch microcode from flash. If a Haswell-EP family patch is still present in flash/FIT, the OC mailbox rejects voltage/multiplier commands. `dellimg --fit-patch` erases the entire Haswell-EP family (306F2 production + 306F3/F4 ES/QS), removes its FIT entries, and repairs the FIT table—erasing only 306F2 is not enough, otherwise ES/QS chips would still load the 306F3/F4 patch. This is the only permanent microcode-prerequisite modification required for Turbo Unlock; flashing back the official image restores it, and the 406F1 (Broadwell) patch is left untouched. Driver injection, the parameter block, NVMe driver insertion and POST branding are also persistent image modifications, and are likewise reverted by restoring the official image. Before programming, the driver checks CPUID ∈ {306F2, 306F3, 306F4}, that the upper 32 bits of `IA32_BIOS_SIGN_ID` (MSR 0x8B) are 0, and that MSR 0x194 bit20 is 0. See Section 2 of [architecture.en.md](architecture.en.md) and §5, §7 of [ser8989-re.md](ser8989-re.md).

### Do the modifications persist after a reboot?

**In one sentence:** There are three categories: the microcode-prerequisite modification and other image modifications persist in the BIOS image; runtime hardware state such as FIVR voltage offsets is volatile and is cleared on reboot, then re-applied by the driver/PEIM; OC_LOCK remains set until reset.

* **Permanent microcode-prerequisite modification**: Haswell-EP family microcode erasure + FIT repair — the only permanent microcode-prerequisite modification required for Turbo Unlock; the 406F1 (Broadwell) patch is kept.
* **Other persistent image modifications**: driver injection, the `TECF` parameter block, NVMe driver insertion and POST branding; these are also stored in the modified BIOS image and are all reverted by flashing back the official image.
* **Volatile runtime hardware state**: FIVR offsets (cleared on reboot), fixed VCCIN, SVID masking, uncore windows, and Turbo multiplier settings; re-applied from the parameter block on every boot by `turboedge-dxe` (normal boot) or `turboedge-pei` (every boot, including S3 resume).
* **Held until reset**: OC lock (MSR 0x194 bit 20) remains set within the same boot session until reset; once set, the runtime tuner can no longer program multipliers/voltages; reboot to retry.
* The FIVR "bug" (SVID telemetry masking) only takes effect at VCCIN 1800 mV; other VCCIN values require a full power-off to take effect; a warm reboot is not enough.

See Sections 8 and 14 of [architecture.en.md](architecture.en.md).

### Why do voltage offsets reset while OC_LOCK is held until reset?

**In one sentence:** Both are cleared on reset; the difference is that OC_LOCK continuously blocks reprogramming **before** reset, whereas FIVR offsets are volatile state that is cleared on reset but does not itself constitute a lock.

FIVR offsets are written to FIVR state and cleared on reboot/reset; OC_LOCK is `MSR 0x194` (`MSR_FLEX_RATIO`) bit 20, which remains set (sticky) within the current boot session and blocks subsequent multiplier/voltage mailbox reprogramming. Therefore: changing parameters with the runtime tuner without a reset fails because of the lock; after a reboot the lock and volatile offsets are cleared together, and the driver/PEIM re-applies them from the `TECF` parameter block on the next boot. See Sections 8 and 14 of [architecture.en.md](architecture.en.md).

### What is the relationship between VCCIN and SVID?

**In one sentence:** The SVID telemetry mask bit (the "FIVR bug" bit) rides on the payload of the fixed VCCIN command (cmd 0x13); without a VCCIN command there is no payload to carry it.

* `vccin <mV|none>` (1000…2500) sets the fixed VCCIN via OC mailbox cmd `0x8000_0013`; the low 16 bits encode the voltage in SVID quanta: `quanta = trunc(mV / 0.97) = (mV * 100) / 97` (1800 mV → 1855 = `0x73F`; 1850 mV → 1907 = `0x773`).
* `svid [1..8] on|off` sets bit31 of that command's payload (SVID telemetry/FIVR "bug" masking).
* If a socket with `svid on` has not been explicitly given `vccin`, it automatically configures the validated **1800 mV** (unless its `vccin` is explicitly named); with `vccin none`, the SVID bit cannot take effect.
* The default preset is `vccin 1800`, `svid on`, i.e. payload `0x8000_073F`.

See Section 5 of [architecture.en.md](architecture.en.md) and §5.2 of [ser8989-re.md](ser8989-re.md).

### Why does VCCIN have special 1800 mV behavior?

**In one sentence:** The hardware enables the FIVR "bug" (SVID telemetry masking) immediately only when VCCIN = 1800 mV; other VCCIN values take effect only after a full power-off.

This is a hardware limitation also documented in the S3TurboTool help (see §5.2 of [ser8989-re.md](ser8989-re.md)): the FIVR "bug" takes effect only at VCCIN 1800 mV; if you set `svid on` with any other VCCIN value, that bit takes effect only after a **full power-off**; a warm reboot is not enough. The reason a socket with `svid on` and no specified `vccin` automatically gets 1800 mV is to hit this validated effective point. See Sections 5 and 14 of [architecture.en.md](architecture.en.md).

### Why is E5 v3 supported while E5 v4 is rejected?

**In one sentence:** The underlying OC mailbox/voltage vulnerability applies to Haswell-EP (E5 v3, CPUID 306F2/F3/F4); E5 v4 is Broadwell-EP (CPUID 406F1), which is not supported by this hardware mechanism, so the driver politely refuses it after the CPUID check.

The driver precondition requires `CPUID(1).EAX ∈ {0x306F2, 0x306F3, 0x306F4}` (production and ES/QS steppings, matching the freecableguy/v3x4 threshold); any other CPUID (including Broadwell 406F1) returns `EFI_SUCCESS` as a no-op without programming. Rejecting v4 is also precisely why v4 can be safely used for emergency boot. See Sections 2.3 and 14.4 of [architecture.en.md](architecture.en.md).

### Can E5 v4 be used for emergency boot recovery?

**In one sentence:** Yes—this is an established mechanism that applies to the 13G implementation described in this documentation; install a supported E5 v4 and the system boots under the modified firmware, after which you can restore the official BIOS or reconfigure the modifications.

How the mechanism works:

1. The modified 13G BIOS removes the Haswell-EP microcode family (CPUID 306F2/F3/F4).
2. The Broadwell microcode family (including CPUID 406F1) is preserved.
3. The TurboEdge driver checks CPUID before executing the unlock sequence.
4. Therefore an E5 v4 processor does not execute the Haswell-EP unlock path.
5. With a supported E5 v4 processor installed, the system boots normally under the modified firmware.
6. After booting, you can flash back the official BIOS image or reconfigure the modifications (for example, reduce the undervolt parameters and reflash).

The scope is limited to the 13G implementation described in this documentation; it is not a general recovery solution for arbitrary motherboard/firmware failures. A common scenario is a crash caused by excessive undervolting: swap in an E5 v4 to get the system to POST, then flash back the official image or reduce the undervolt parameters and reflash. See Section 5.2 of [getting-started.en.md](getting-started.en.md).

### Can iDRAC BIOS Recovery restore the official BIOS?

**In one sentence:** Yes. **iDRAC BIOS Recovery** on Dell PowerEdge 13G (the official BIOS recovery path through iDRAC out-of-band management) is available; it accepts only official BIOS images and can reflash the latest official BIOS. It is a different operation from **iDRAC Normal Firmware Update** (normal firmware update, which rejects modified images).

| Operation | Result |
|---|---|
| Modified image + **iDRAC Normal Firmware Update** | Normal Dell firmware validation rejects it |
| Official image + **iDRAC BIOS Recovery** (Dell 13G) | Available; accepts only official images and restores the official BIOS |
| Modified image + external SPI programmer | Available (the way to install a modified image) |
| Original image backup + external SPI programmer | Available (restore the original backup) |

Be sure to distinguish:

* **A modified BIOS image cannot pass iDRAC Normal Firmware Update / Dell's normal firmware signature validation** — so the vendor online update process does not accept it, and it cannot be uploaded through normal update;
* **iDRAC BIOS Recovery (13G)** — an independent, available official recovery path that accepts only official images and can be used to restore the official BIOS / recover a bricked system;
* **External SPI programmer** — can install the modified raw image offline or restore the original backup; independent of both paths above.

The fact that a modified image cannot pass normal validation does not mean iDRAC BIOS Recovery is unavailable. See Section 5.2 of [getting-started.en.md](getting-started.en.md) and the important safety information in [README.en.md](../README.en.md#important-safety-information).

### Can a modified BIOS be upgraded through the regular Dell update process?

**In one sentence:** No. A modified image cannot pass **iDRAC Normal Firmware Update** (or regular Dell firmware validation), and the vendor online update process does not accept it.

On 13G, installing a modified BIOS image requires removing the motherboard, locating the BIOS chip on the back (SOP-16 package), and using an external SPI programmer (CH341A + clip) to flash the **raw image** (`.bin` from `--out`) offline; **iDRAC BIOS Recovery** accepts only official images and can restore the official BIOS, but cannot be used to flash a modified image. The `$RBU` `.hdr` wrapper written by `--hdr-out` has an invalidated Dell signature, so do not expect the vendor update process to accept `.hdr`, and do not flash it. Before flashing, always run `dellimg verify` and keep a backup of the original image. See Chapters 5, 6, 9, and 10 of [getting-started.en.md](getting-started.en.md).

### What is the difference between DXE and PEI?

**In one sentence:** They are two different phases of UEFI boot: PEI is the early initialization phase (PEIMs are dispatched by PEI DEPEX and communicate through PPIs), and DXE is the driver execution phase (DXE drivers are dispatched by DEPEX and communicate through Protocols); **S3 resume re-runs PEI but does not re-dispatch DXE drivers**.

* **PEI (Pre-EFI Initialization)**: early memory/chipset initialization; the PEI core dispatches PEIMs according to the PEI DEPEX of section type `0x1B`, and PEIMs communicate with each other through PPIs. `turboedge-pei` is an IA32 PEIM.
* **DXE (Driver Execution Environment)**: the DXE core dispatches DXE drivers according to the DEPEX of section type `0x13`; drivers communicate through Protocols and provide Boot/Runtime Services. `turboedge-dxe` is a UEFI boot-service DXE driver whose DEPEX depends only on MP Services.
* A normal boot passes through both; the S3 sleep wake path goes through PEI recovery and **does not re-dispatch DXE drivers**. Therefore, since Dell 13G has no S3, the DXE driver is sufficient; non-Dell X99 can also use the DXE driver for normal-boot unlocking, and the PEI module is only needed (or added) if unlocking must be maintained after S3 wake. See Sections 9, 10, and 11 of [architecture.en.md](architecture.en.md).

### Why does S3 resume need a PEI module?

**In one sentence:** Because DXE drivers are dispatched only on a normal boot and DXE does not re-run on S3 wake, unlocking is lost after sleep; a PEIM executes at the PEI stage on every boot (including resume). Non-Dell X99 is not required to use PEI: the DXE driver can be used for normal boot, and PEI is only an optional path to cover S3 resume.

This is the pain point and solution discussed and validated in [v3x4 #9](https://github.com/freecableguy/v3x4/issues/9): both the upstream and ser8989 solutions place an additional module in the PEI stage (`S3TurboHack`, reverse-engineered in §10 of [ser8989-re.md](ser8989-re.md)). Our `turboedge-pei.ffs` shares the same parameter syntax/`TECF` block format and preconditions with the DXE driver and re-applies them on every boot (including resume); it is an **IA32** PEIM (X99-era AMI firmware has a 32-bit PEI core; 64-bit PEI firmware silently skips it). For injection instructions see Section 8.3 of [getting-started.en.md](getting-started.en.md). On-hardware S3 wake validation is still awaiting community reports; builds, FFS containers, and the parameter pipeline have been validated so far.

### Is the PEI module mandatory on non-Dell X99?

**In one sentence:** Not necessarily. Non-Dell X99 can also use the same DXE driver as Dell 13G (`turboedge-dxe.ffs`, manually injected into a DXE volume); the PEI module (`turboedge-pei.ffs`, IA32) is an optional addition or alternative for covering S3 resume (DXE is dispatched only on normal boot and does not re-run after S3 wake).

* **DXE only**: Remove the 306F2 microcode with a microcode tool (such as mmtool), and inject `turboedge-dxe.ffs` into a DXE volume; unlocking takes effect on normal boot, and parameters are lost after S3 wake (DXE re-applies them only on the next normal boot).
* **PEI only**: Inject `turboedge-pei.ffs` into a PEI volume (removing the 306F2 microcode is also required); it re-applies on every boot (including S3 resume), and single-/multi-socket capability depends on the PPIs exposed by the board (see Section 8.3 of [getting-started.en.md](getting-started.en.md)).
* **Both installed**: PEI runs first and sets OC_LOCK, and DXE skips afterward; setting `beep off` in the PEI build is recommended. If only the AMI anchor PPI is available and you want DXE to fill in the remaining sockets, note that PEI's default `lock on` makes DXE skip entirely, so PEI must be set to `lock off`.
* Non-Dell images do not go through the `dellimg --ffs` Dell image pipeline and use manual injection with UEFITool; on-hardware S3 validation is still awaiting community reports. See Section 8.3 of [getting-started.en.md](getting-started.en.md) and Section 11 of [architecture.en.md](architecture.en.md).

### Why is the Dell PowerEdge workflow different from that for X99 motherboards?

**In one sentence:** Dell 13G has no S3, its BIOS is a signed official image, and `dellimg` manages the complete 13G/12G/11G official image pipeline; X99 motherboards are manually modified, requiring UEFITool to inject the DXE volume (and optionally the PEI volume) and manual microcode removal, so they follow a separate non-Dell manual injection path.

* **Dell 13G**: official BIOS upgrade package → `dellimg` extracts it, erases the Haswell-EP family microcode and repairs the FIT, injects `turboedge-dxe.ffs`, and optionally inserts the NVMe driver → `verify` → SPI offline flashing of the raw image. Dell does not support S3 (on an R730, `powercfg /a` reports "system firmware does not support this standby state" for all of S1/S2/S3/hibernate/S0 low-power idle), so the Dell image pipeline has no S3-resume DEPEX path and does not inject a PEI module; `dellimg --ffs` rejects PEIMs.
* **Non-Dell X99**: manual modification route—remove the 306F2 microcode with a microcode tool (such as mmtool); optionally first inject `turboedge-dxe.ffs` into a DXE volume with UEFITool (the same driver as Dell 13G, unlocking on normal boot), and if S3 resume coverage is needed, inject `turboedge-pei.ffs` into a PEI volume (Insert after any PEIM; if there is no free space, you can Replace as is `PchS3Peim`, but that loses the real PCH S3 recovery module, so insertion is preferred), or inject only the PEI module. When installed together with `turboedge-dxe.ffs`: PEI runs first and sets the OC lock, and DXE sees the lock already set and skips automatically; setting `beep off` in the PEI build is recommended when both are installed. If only the AMI anchor PPI is available and you want DXE to fill in the remaining sockets on normal boot, note that DXE performs the precondition check on the BSP: PEI's default `lock on` sets OC_LOCK on socket 0, which makes DXE skip entirely, so the PEI build must be set to `lock off` for DXE to pass the precondition and program each socket. Neither is related to the Dell image pipeline. See Section 8.3 of [getting-started.en.md](getting-started.en.md) and Section 11 of [architecture.en.md](architecture.en.md).

## Safety and Recovery

### What recovery paths are available if flashing fails or the system does not boot?

**In one sentence:** Three mutually independent paths with different mechanisms: E5 v4 emergency boot, 13G **iDRAC BIOS Recovery**, and external SPI programmer (original backup); choose based on the failure type rather than merging them into one general procedure.

1. **E5 v4 emergency boot**: For instability or crashes caused by settings/undervolting; swap in an E5 v4 to get the system to POST (Broadwell 406F1 microcode is preserved and the driver's CPUID check skips the Haswell-EP path), then flash back the official BIOS or reduce the parameters and reflash. The scope is limited to the 13G implementation described in this documentation.
2. **iDRAC BIOS Recovery (Dell 13G)**: Use iDRAC out-of-band management to reflash the latest official BIOS; **iDRAC BIOS Recovery** accepts only official images and cannot be used to upload a modified image (that is what **iDRAC Normal Firmware Update** rejects). A modified image failing normal Dell signature validation does not mean iDRAC BIOS Recovery is unavailable. This is an independent official recovery path.
3. **SPI programmer recovery**: Disassemble the machine, access the SOP-16 BIOS chip on the back, and use a CH341A + clip to reflash offline from the original image backup; an external SPI programmer is also used to install the modified raw image. Independent of the two above.

See Chapters 5.2 and 12 of [getting-started.en.md](getting-started.en.md).

### Why does the driver deliberately avoid touching ConOut?

**In one sentence:** Dell PowerEdge 13G firmware lacks the S3 Save State DXE protocol, so the 5-dependency DEPEX of ser8989's original driver cannot be satisfied and the driver cannot run; after removing that dependency the driver is dispatched too early (the console stack is not yet established), and its unconditional `ConOut->OutputString` hangs POST at "Loading BIOS Drivers"; TurboEdge therefore does not touch ConOut at all and only reports status via PC speaker beeps.

The DEPEX of ser8989's driver depends on 5 protocols (including S3 Save State); Dell 13G lacks the S3 Save State DXE protocol, so the original driver cannot run. The verified workaround is to remove the S3 Save State GUID so that it can run, but after removal the driver is dispatched too early, so two print calls must also be NOPed (both steps are required; removing the GUID alone is not enough). Design constraints of this project's rewrite: the DEPEX depends only on MP Services, ConOut is never touched, and failures always return `EFI_SUCCESS` (a tuning driver must never block boot). See Sections 9.3 and 10 of [architecture.en.md](architecture.en.md) and §2, §3 of [ser8989-re.md](ser8989-re.md).

## Usage and Parameters

### Is my machine/BIOS supported? How thoroughly has it been validated?

**In one sentence:** Unlocking/undervolting is limited to Dell 13G + E5 v3 (CPUID 306F2/F3/F4); on-hardware validation has been done only on an R730 with dual E5-2643 v3 and BIOS 2.19.0, and on an R720 (12G NVMe); 167/200 refer to firmware pipeline/structural validation, not the number of machines.

* **On-hardware validation**: Dell R730 (dual E5-2643 v3, BIOS 2.19.0)—both the ser8989-lineage driver and `turboedge-dxe` were validated in turn; per-core-count bins CPU1 `37/37/36/36/35/35`, CPU2 `34/34/33/33/32/32`, single-socket SVID masking + fixed VCCIN, independent uncore windows for the two sockets (one pinned at 30, the other 10..35 allowing idle downclocking), and core voltage offsets were all confirmed within the OS. The R720 (12G) NVMe-inserted image has been flashed and run on real hardware.
* **13G firmware pipeline validation**: 167 BIOS versions (1.0.x–2.19.0) passed static analysis/transformation/integrity/golden-reference checks (167/167, including the full `--nvme 5 --ffs` pipeline)—**this does not mean 167 physical machines were tested**.
* **11G/12G firmware pipeline validation**: 200 packages and 123 unique images passed NVMe insertion structural validation (200/200)—**this does not mean Turbo Unlock works on these machines**.
* **Not validated**: other hardware/BIOS versions; multi-socket enumeration on 4-/8-socket machines (the v7 parameter block is structurally tested only; 2-socket behavior matches the previous version); non-Dell X99 real-hardware validation; `bins` 9C–18C bin writes (implemented according to the architecture.md §6.3 layout with unit-test coverage; on-hardware validation samples are ≤6C, and flat multipliers are unaffected); `turboedge-pei` on-hardware S3 resume (build/FFS/parameter pipeline validated).
* For the first flash, use 2.19.0 for R630/R730/R730xd or R430 (closest to the validated image); for static differences see Section 8 of [validation.en.md](validation.en.md).

See [validation.en.md](validation.en.md).

### Why distinguish between on-hardware validation, firmware pipeline validation, and unit tests?

**In one sentence:** Because they prove completely different scopes: on-hardware validation proves actual boot and in-OS effectiveness; firmware pipeline validation only proves that official images are correctly parsed, transformed, and verified byte-by-byte; unit/structural tests only prove that the code logic and format are correct.

For example, 167/167 means all 167 official BIOS versions successfully passed through the image pipeline, **not** that 167 machines were flashed; 200/200 means NVMe driver insertion was structurally complete for all 200 12G/11G packages, **not** that 12G/11G support Turbo Unlock (they do not participate in unlocking/undervolting at all). See Section 1 of [validation.en.md](validation.en.md).

### Does stock 13G support booting from NVMe?

**In one sentence:** It does not support booting from arbitrary NVMe drives; after inserting `NvmExpressDxe` into the 13G image with `dellimg --nvme`, the system can natively boot an operating system from a PCIe NVMe drive, and this can be injected together with the unlock driver.

The 13G + E5 v3 BIOS image also supports `--nvme 5` (or other `NvmExpressDxe` variants) insertion: stock BIOS does not support booting from arbitrary NVMe, and this transformation can be used on 13G alone or completed in the same image transformation as the `--ffs` unlock driver (see Section 8.2 of [getting-started.en.md](getting-started.en.md)). All 167 BIOS versions in the 13G family passed **167/167** under the full `--nvme 5 --ffs` pipeline; the on-hardware NVMe flashing validation record is an R720 (12G), with the rest being firmware pipeline/structural validation. 12G/11G, on the other hand, are older EFIL BIOSes that natively do not recognize NVMe, and similarly use `--nvme 4`.

### Why do 12G/11G only support NVMe?

**In one sentence:** Their BIOS is legacy firmware with an EFIL UEFI compatibility layer, and the modification targets only NVMe boot—`dellimg` inserts `NvmExpressDxe` into the `DXEMain` DXE volume and recompresses it back into the original descriptor slot; this generation does not participate in Turbo Unlock/undervolting.

12G (Rx20, 8 MiB)/11G (Rx10, 4 MiB) BIOS natively does not recognize NVMe; after inserting `NvmExpressDxe`, the system can natively boot an OS from a PCIe NVMe drive (PCIe adapter card, U.2 backplane) without extra software in the boot chain. Of the 200 packages / 123 unique images, 200/200 contain EFIL + `DXEMain` (no pure legacy images). Note: the NVMe feature is unrelated to overclocking and does not mean Turbo Unlock works on these machines. See Sections 7 and 11 of [validation.en.md](validation.en.md).

### Are 4-socket / 8-socket machines supported? Have they been validated?

**In one sentence:** The software supports independent parameters for up to 8 sockets (`TECF` v7 has 8 slots, and the same driver programs each present package at boot); the older v6 dual-socket path was validated on R730 hardware, while the current v7 `GetProcessorInfo`/`StatusFlag` path needs re-validation with a correct 13G EPP PSU and healthy iDRAC; 4-/8-socket multi-socket enumeration has not been validated on hardware and has only structural-level testing.

* Parameters such as `cpu2..cpu8 same|off|custom`, `core2`..`uncore8`, and `bins2`..`bins8` can set independent values per socket; [dellimg.en.md](dellimg.en.md) has parameter examples for R930 (4-socket)/8-socket EX boards.
* Slots 3..8 are naturally absent (`None`) on 2-socket machines and are skipped; the R730 dual-socket hardware validation record comes from the older v6 path, and the December 2026 v7/R730XD experiments were confounded by the R620 12G non-EPP PSU / iDRAC mismatch, so they do not validate the current v7 path.
* On-hardware testing has not covered 4-/8-socket enumeration; do not assume that R930/EX boards have hardware validation results. See Sections 5.3 and 12 of [validation.en.md](validation.en.md) and Section 12 of [architecture.en.md](architecture.en.md).

### Where is the driver configuration? How can I change parameters without recompiling?

**In one sentence:** The configuration is a 336-byte `TECF` v7 parameter block (with checksum, 8 socket slots) in the driver's PE section `.tepara`; `dellimg tune` only rewrites the parameter block and checksum, requires no compiler, and produces byte-for-byte identical results to `bake`.

```bash
$d bake my-driver.ffs -- core -50 cache -30 vccin 1850 uncore 12 33 beep low
$d tune turboedge-dxe.ffs my-driver.ffs -- core -50 cache -30 ...
$d params turboedge-dxe.ffs
```

(`turboedge-dxe.ffs` comes from the Release download or a local build; `dist/` is only a local working/build directory and is not committed to the repository — see Section 7.1 of [getting-started.en.md](getting-started.en.md).)

* The driver has no command line; at boot it reads back the parameter block, and if the block is corrupted (bad checksum) the driver becomes a no-op; the block is the single source of truth (compile-time constants are not compared), so `tune` modifying the block works.
* Older v6 dual-socket drivers (96-byte block) are still recognized and displayed by `tune`/`params`; `tune` writes v6 back for v6 templates and rejects `cpu3`..`cpu8` (the section is only 96 bytes); for 8-socket parameters, use `bake` to create a new v7 driver.
* Options without a socket suffix apply to socket 1; sockets not addressed individually mirror socket 1 (`cpu2..cpu8` default to `same`); unmentioned options keep the template's original/default values; out-of-range values are rejected.
* The same parameter set is used as `TURBOEDGE_*` environment variables by `cargo dxe` / `cargo pei` / `dellimg bake`; `dellimg params` prints the exact set. PEI and DXE use the same parameter syntax/format but are two separate artifacts, each with its own `bake`/`tune`.

For the full parameter table, value ranges, defaults, and typical workflows see [dellimg.en.md](dellimg.en.md); for the parameter block layout see Section 13 of [architecture.en.md](architecture.en.md).

### What is `turbo-unlock.ini`? Will `turboedge.efi` boot the OS automatically?

**In one sentence:** Started with no arguments, `turboedge.efi` reads `\turbo-unlock.ini` from the root of its own volume, applies every multi-socket setting in it, then chainloads the OS loader with `LoadImage/StartImage` in nv-uefi-unlocker order; without the file it continues to chainload with no settings (use `turboedge info` for per-socket diagnostics).

* Template and grammar: [turbo-unlock.ini](turbo-unlock.ini) and Section 11 of [getting-started.en.md](getting-started.en.md); all parameters are supported (`core/cache/sa/vccin/svid/uncore/ratio/ring/bins/turbo/lock/beep`), bare keys cover all 8 socket slots, `core2` suffixes or `[cpu1]..[cpu8]` sections override per socket; `svid = on` without an explicit `vccin` auto-selects 1800 mV, while an explicit `vccin = none` does not auto-select and masks that socket's SVID bit off.
* With `chainload = on` (default) it tries the pinned `chain_target` path → firmware BootOrder (full volume prefix / empty-path bulk scan, short-form HD identity + tail nodes, short-form FILE searching every volume with our own last; BootCurrent and our own volume skipped) → built-in `bootmgfw`/Linux candidates → generic `\EFI\BOOT\BOOTX64.EFI` on another volume (5-second any-key abort to the shell); once a target is selected there is no fallback to later candidates; `chainload = off` stays in the shell; `turboedge info` is diagnostics only, `turboedge apply <params...>` programs from the command line without chainload.
* Syntax/value/duplicate-key errors refuse the whole file (no hardware write and no chainload; control returns to the firmware boot manager); unknown keys warn and are ignored. INI mode shares the DXE preconditions: CPUID 306F2/F3/F4, microcode rev 0, MSR 0x194 bit20 == 0; the OC-lock state at shell time on a microcode-only BIOS should be checked first with `turboedge info`.

### Does `svid on` automatically set 1800 mV?

**In one sentence:** Yes—the `svid` bit rides on that socket's VCCIN command; if a socket with `svid on` has not been explicitly given `vccin`, it automatically configures the validated 1800 mV, unless its `vccin` is explicitly named.

Likewise, if that socket has `vccin none`, there is no VCCIN command to attach to and the SVID bit does not take effect. On hardware, the FIVR "bug" takes effect immediately only at VCCIN=1800 mV; other values require a full power-off. See Section 5 of [architecture.en.md](architecture.en.md) and the parameter table in [dellimg.en.md](dellimg.en.md).

### Why does `--ffs` reject PEI modules?

**In one sentence:** Because a PEIM belongs to the motherboard's PEI volume, while `dellimg` only manages the DXE volume of Dell images; Dell has no S3, so a PEI module is not needed.

`dellimg --ffs` explicitly rejects PEIMs (type `0x06`); on non-Dell X99 motherboards you can use UEFITool to manually inject `turboedge-dxe.ffs` into the DXE volume (normal-boot unlocking) and/or insert `turboedge-pei.ffs` into the PEI volume (S3 resume coverage). See Section 8.3 of [getting-started.en.md](getting-started.en.md) and Section 11 of [architecture.en.md](architecture.en.md).

### What does `--brand` change?

**In one sentence:** `--brand`, enabled by default, changes `PowerEdge` to `TurboEdge` in place with equal length in the platform table (`DpiPlatformIdPei`, the source of the string in the POST banner model line); all other module strings (including the ASCII `Dell UEFI PK PowerEdge` in the PK certificate) are left untouched, and `--no-brand` keeps the original.

This is the default behavior, so a BIOS modified with defaults shows `TurboEdge` in the boot banner model line; it is not part of the unlocking mechanism—use `--no-brand` if you do not want it. See [dellimg.en.md](dellimg.en.md) and Section 11.1 of [validation.en.md](validation.en.md).

### How can I confirm that the image and driver types are correct?

**In one sentence:** Before every flash, run `dellimg verify <image.bin>` (re-parses and verifies each checksum; must PASS), and you can use `dellimg info` / `dellimg params` to inspect the image composition, applied transformations, and the parameters carried by the driver.

```bash
$d verify r630.bin r430.bin
$d info r730.bin
$d params r730.bin
```

`verify` does not replace an original image backup; exit codes are `0` success, `1` error, `2` usage error, and `3` an existing TurboEdge DXE was not replaced (answering no in prompt mode). For full details see [dellimg.en.md](dellimg.en.md) and Chapter 9 of [getting-started.en.md](getting-started.en.md).

### Why does `tune` reject `cpu3`..`cpu8` on old v6 templates?

**In one sentence:** Because the PE section of a v6 dual-socket driver is physically only 96 bytes for the parameter block, it cannot hold the 336-byte v7 block.

`tune` writes v6 back for v6 templates and rejects `cpu3`..`cpu8`; `bake` always produces v7 (336 bytes, 8 socket slots). The new driver's default parameters behave identically to the old v6 driver on ≤2-socket machines (slots 3..8 are absent and skipped automatically). See Section 13.3 of [architecture.en.md](architecture.en.md) and [dellimg.en.md](dellimg.en.md).

### What should I do if excessive undervolting causes a crash?

**In one sentence:** Swap in an E5 v4 CPU for emergency boot (none of the performance modifications affect v4: only the Haswell-EP family 306F2/F3/F4 microcode was erased, v4's 406F1 is preserved, and the driver no-ops after the CPUID check); once it boots, flash back the official image or reduce the undervolt parameters and reflash.

The scope of this mechanism is limited to the 13G implementation described in this documentation; it is not a general recovery solution for arbitrary firmware/motherboard failures. The other recovery paths (**iDRAC BIOS Recovery**, SPI programmer recovery) are independent of it; see Chapters 5.2 and 12 of [getting-started.en.md](getting-started.en.md).
