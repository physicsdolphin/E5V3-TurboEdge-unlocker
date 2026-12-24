# Validation and Experimental Evidence

[中文](validation.md) | [English](validation.en.md) | [README](../README.md) | [README (EN)](../README.en.md)

This document records the project's validation evidence and strictly distinguishes evidence levels: **real hardware validation**, **firmware pipeline validation**, **unit and structural validation**, and **static firmware reference analysis**. Do not treat any one level as proof of another.

See [architecture.en.md](architecture.en.md) for mechanism principles; see [getting-started.en.md](getting-started.en.md) for operating steps; see [dellimg.en.md](dellimg.en.md) for the command-line reference.

## 1. Evidence classification

| Evidence type | Scope | What it proves | What it does not mean / cannot be inferred |
|---|---|---|---|
| **Real hardware validation** | Dell PowerEdge R730 (dual E5-2643 v3, BIOS 2.19.0); Dell PowerEdge R720 (12G, NVMe insertion image) | Boot on actual machines, parameters confirmed effective from within the OS (R730); R720 image flashed and running on real hardware | Does not mean other models, other BIOS versions, or 4-/8-way machines have been hardware-validated |
| **13G firmware pipeline validation** | 167 BIOS versions across the Dell 13G product line | Static firmware analysis, image transformation, integrity verification, byte-for-byte golden-image verification (full pipeline `--nvme 5 --ffs`): **167 / 167** passed | **Does not mean 167 physical machines were tested**; not a runtime trace, cannot prove the runtime behavior of each version |
| **11G/12G firmware pipeline validation** | 200 BIOS packages (123 unique images) across the Dell 11G/12G product lines | NVMe driver insertion and structural integrity verification: **200 / 200** passed; byte-for-byte golden-image verification for R720 2.9.0 / R420 2.9.0 | **Does not mean Turbo Unlock works on these machines** (12G/11G do not participate in unlock/undervolt; NVMe functionality is unrelated to overclocking); does not mean 200 machines were tested |
| **Unit and structural validation** | 39 `turboedge-core` unit tests (including the `turbo-unlock.ini` parser and MP/package-enumeration logic), 35 `dellimg` unit tests, `TECF` v7 parameter-block structural tests, PEI build / FFS container / parameter pipeline | Code-level static consistency of protocol encoding/steps/checksums/parameter blocks/image layout; test vectors aligned with hardware-validated payloads | Does not represent real hardware behavior, does not mean PEI real-machine S3 resume has been tested, does not mean 4-/8-way multi-socket enumeration has been tested |
| **Static firmware reference analysis** | MSR reference fingerprints of modules in the 167 13G versions; EFIL/DXEMain structure of 12G/11G | Which modules contain `wrmsr`/`rdmsr` and related MSR immediates in their code | Not a runtime trace, **not a hardware test**; cannot prove runtime ordering or whether the unlock is reverted |

## 2. Hardware validation machines

Real hardware validation was completed in two sequential rounds on the **same machine** (the KM6P8 firmware is shared by R630/R730/R730xd; the machine reports model R730):

* **Validation machine**: Dell PowerEdge R730, dual Intel Xeon E5-2643 v3, BIOS 2.19.0. The image was built from a read of the machine's own chip, preserving NVRAM settings.
* **First round (ser8989 lineage)**: the binary-patched closed-source `ser8989` driver — the original real-hardware validation of the unlock sequence, plus Dell-specific findings (the absence of the S3 Save State DXE protocol prevents the original driver from running; after removing that dependency it dispatches too early; ConOut hangs; MP-Services-only DEPEX), see [ser8989-re.md](ser8989-re.md) for the full analysis.
* **Second round (this project's Rust driver)**: `turboedge-dxe` validated on the same machine; per-core-count ratio bins, per-socket SVID disable + per-socket fixed VCCIN, independent dual-socket uncore windows, and core voltage offset were all confirmed effective from within the OS (see Sections 3 and 5).
* **R720 (12G, EFIL compatibility layer)**: the `NvmExpressDxe` insertion image was flashed and is running on real hardware.
* **Validation timeliness note**: the R730 dual-socket parameter-effective results above come from the older v6 dual-socket path (`SwitchBSP(n-1)`) and predate the v7 `GetProcessorInfo` package-enumeration path; the December 2026 R730XD experiments were also confounded by the R620 12G non-EPP PSU / iDRAC mismatch and cannot validate the current v7 MP/package path. The current v7 path needs a fresh stock-vs-fixed A/B hardware validation with a correct 13G EPP PSU and a healthy iDRAC.

Hardware other than the machines above has not been validated on real hardware; the 167 13G versions and 200 12G/11G packages are firmware pipeline / structural validation (see Sections 6 and 7), not machine counts.

## 3. R730 hardware experiments

### 3.1 Environment and image

* Machine: Dell R730 (KM6P8 firmware shared by R630/R730/R730xd; machine reports model R730)
* Processors: dual E5-2643 v3 (6 cores × 2 sockets)
* BIOS: 2.19.0
* Image source: read from the machine's own chip (NVRAM settings preserved); the modified image was verified with `dellimg verify` and flashed via SPI
* Validation method: two rounds completed sequentially on the same machine (first round ser8989 lineage, second round this project's Rust driver)

### 3.2 First round: ser8989 lineage

The binary patches of the closed-source `ser8989` DXETurboHack driver (the S3TurboTool route) completed the original real-hardware validation of the unlock sequence and exposed/confirmed several key characteristics of Dell PowerEdge 13G:

* Dell 13G firmware lacks the S3 Save State DXE protocol, so the original 5-dependency DEPEX cannot be satisfied and the driver cannot run;
* After removing the S3 Save State dependency, the driver dispatches too early (the console stack is not yet established);
* The unconditional `ConOut->OutputString` hangs POST at "Loading BIOS Drivers";
* Fixed by making the DEPEX depend only on MP Services + removing the two print calls; see [ser8989-re.md](ser8989-re.md) §2, §3, §9.

### 3.3 Second round: this project's Rust driver (`turboedge-dxe`)

Confirmed on dual E5-2643 v3 (BIOS 2.19.0, image built from a read of the machine's own chip, NVRAM settings preserved):

* **Per-core-count ratio bins (`bins`)**: CPU1 `37/37/36/36/35/35`, CPU2 `34/34/33/33/32/32`;
* **Per-socket SVID disable + per-socket fixed VCCIN**: the two sockets are configured independently (`svid` / `vccin` take effect per socket);
* **Independent dual-socket uncore windows**: one socket pinned at 30, the other at `10..35` can still downclock at idle;
* **Core voltage offset**: Core offset takes effect.

All of the above were **confirmed effective from within the OS** (not merely static firmware analysis). The default R630 baseline preset (Core −25 mV, VCCIN 1800 mV + SVID, turbo/lock on) is derived from these validated payloads/builds.

### 3.4 Measured observation: Dell 13G has no S3

Running Windows `powercfg /a` on the R730 reports S1/S2/S3/hibernate/S0 Low Power Idle all as "System firmware does not support this standby state". Therefore the Dell image pipeline does not include ser8989's S3-resume DEPEX path and does not inject the PEI module; `turboedge-pei` targets non-Dell motherboards that need S3-resume coverage (non-Dell X99 can also use the DXE driver).

## 4. Comparison with the ser8989 lineage

### 4.1 Specification source and cross-validation

The complete static analysis of `ser8989_DXETurboHack.ffs` (closed source, FFS GUID `E7DF4CFA-9E2E-4232-B86C-C44467A4AB20`, UI name "Xeon v3 2CPU_EFI/DXE Driver by ser8989 v1.0") is in [ser8989-re.md](ser8989-re.md). That report is cross-validated by three independent sources:

1. IDA Pro decompilation of the PE32 module;
2. The `S3TurboTool` v1.53 GUI (the byte-offset patch writer for that driver);
3. Runtime behavior on Dell PowerEdge R630/R730/R730xd/R430 2.19.0 (hardware validation).

TurboEdge implements the same hardware sequence: every mailbox payload is identical to the hardware-flashed ones (core library unit tests assert on the −25/−30 mV payloads, SVID quantization, uncore dword, ratio replication, etc.).

### 4.2 Intentional differences (documented)

| Behavior | ser8989 / S3TurboTool | TurboEdge |
|---|---|---|
| 0 mV voltage offset | Disabled by NOPing the corresponding `wrmsr` | Completely skips that mailbox write |
| OC_LOCK | Hardcoded, set at the end | Separate `lock` option (per-socket toggle, default on) |
| `turbo off` | The "off" patch still writes 0x1AD once with the stock ratio | Does not touch MSR 0x1AD/0x1AE/0x1AF at all |
| Socket count | 2 sockets | Up to 8 independently parameterized sockets (`TECF` v7, 8 slots) |
| Ratio bins | Copies a single maximum ratio into all byte lanes | Flat replication (default) or per-core-count `bins` 1C–18C (hardware-validated samples ≤6C; 9C–18C lane writes implemented per architecture.en.md §6.3 layout, awaiting >8-core hardware validation) |
| PEI module (non-Dell) | `S3TurboHack`: replaces the `PchS3Peim` GUID, depends on `{01F34D25-…}`, no precondition checks, single socket only, opcode patches | `turboedge-pei`: own GUID, dual DEPEX (PI MP PPI / AMI anchor), full precondition checks, per-package PI path, `TECF` parameter block (see [ser8989-re.md](ser8989-re.md) §10.6) |

### 4.3 S3TurboTool's three delivery routes

The ser8989 tool provides three carriers (full analysis in [ser8989-re.md](ser8989-re.md) §8, §10, §11):

| | PEI (`S3TurboHack`) | DXE (`DXETurboHack`) | RAW (`RAWTurboHack`) |
|---|---|---|---|
| Form | Replaces `PchS3Peim` (`271DD6F2-54CB-45E6-8585-8C923C1AC706`) | Inserted after the last DXE driver in the FV | 118-byte 16-bit blob injected into the image |
| Sockets | 1 only | 2 (independently configured) | 1 only |
| S3 sleep | Yes | No | Yes |
| Rationale | Earliest execution point | MP services / dual socket | No free FFS slot / cannot add a file |

The DXE dual-socket driver is a strict superset (the CPU2 payload is gated by processor-count logic and is not executed on single-socket systems). This project implements the DXE behavior, the UEFI Shell application, and the PEI module ([ser8989-re.md](ser8989-re.md) §10); the RAW blob is kept only for the complete record and reconstructed assembly ([rawturbohack-recon.asm](rawturbohack-recon.asm)), with no Dell applicability (13G has no S3, and there is no third-party-reachable 16-bit hook).

## 5. TurboEdge Rust driver validation

### 5.1 `turboedge-core` and unit tests

* `turboedge-core` is a `no_std` pure-logic library containing the OC mailbox commands, voltage/SVID quantization, MSR step plans, precondition checks, the `TECF` parameter-block format and checksums, the `\turbo-unlock.ini` parser, and the generic PI MP/package-enumeration logic; **39 unit tests** align with the hardware-validated payloads, INI parser rules and PI specification semantics.
* Example key assertions (see [ser8989-re.md](ser8989-re.md) §5 and the core library tests): `offset_quanta(-25) = -832`, `-30 = -992`, `-50 = -1664`, `-60 = -1984`, `-70 = -2304`, `-90 = -2976`, `-100 = -3296`; `voltage_payload(-25) = 0xFCC0_0000`, `-30 = 0xFC20_0000`, `-100 = 0xF320_0000`; `svid_quanta(1800) = 1855 (0x73F)`, `1850 = 1907 (0x773)`; `vccin_payload(1800, true) = 0x8000_073F`; `uncore_dword(12, 33) = 0x0000_0C21`, `(29,29) = 0x1D1D`, `(33,33) = 0x2121`; `replicate_ratio(33) = 0x2121_2121`.
* The 18-channel split of `bins` has 3 dedicated tests: `bins_msr_values_split_the_18_channels_across_three_msrs` (1C–8C → `0x1AD`, 9C–16C → `0x1AE`, 17C/18C → `0x1AF`), `flat_bins_reproduce_the_ser8989_replication_bit_for_bit` (the flat table matches ser8989 bit for bit) and `per_bin_table_reaches_the_9c_18c_msrs` (an explicit per-bin table really writes `0x1AE`/`0x1AF`).
* Step model: worst case 9 steps (3 offsets + VCCIN + uncore + 3 turbo MSRs + OC lock), `MAX_STEPS = 9`. `cargo xt` actually runs the core library's 39 tests and passes (`dellimg`'s 35 tests also pass).

### 5.2 `turboedge-dxe` and the UEFI Shell application

* `turboedge-dxe` was validated on real R730 hardware (see Section 3.3): per-core-count ratio bins CPU1 `37/37/36/36/35/35`, CPU2 `34/34/33/33/32/32`, per-socket SVID disable + per-socket fixed VCCIN, independent dual-socket uncore windows (one at 30, the other at 10..35 with idle downclocking), core voltage offset, all confirmed from within the OS.
* Design constraints verified/implemented: does not touch ConOut, DEPEX depends only on MP Services, failures return `EFI_SUCCESS`, OC lock checked separately per socket, corrupted parameter block is a no-op.
* The UEFI Shell application `turboedge.efi` provides runtime tuning and per-socket diagnostics (`turboedge` / `turboedge info` / `turboedge apply <params...>` / `turboedge help`), and reads a same-volume root `\turbo-unlock.ini` to apply every multi-socket setting and then chainload the OS with `LoadImage/StartImage` (`chain_target`/`chain_target_disk` pins, firmware BootOrder, built-in bootmgfw/Linux candidates, generic `BOOTX64.EFI` fallback). The INI grammar and multi-socket semantics are covered by host unit tests; same-volume INI loading, precondition refusal and the chainload round trip passed a QEMU/OVMF smoke test; **shell/non-shell launch and chainload targets have not been hardware-validated on real machines**, and no additional hardware-validation claims are made.

### 5.3 Parameter block and multi-socket

* `TECF` v7 (336 bytes, 8 socket slots) and v6 (96 bytes, 2 sockets) decoding/checksum/`tune` byte consistency are covered by `dellimg` unit tests (`dellimg` has **35 unit tests** in total).
* On 2-socket machines slots 3..8 are naturally absent and skipped; the v6 dual-socket path was validated on R730 hardware, but the current v7 `GetProcessorInfo` package-enumeration path has not yet been re-validated with a healthy PSU/iDRAC.
* **Multi-socket enumeration on 4-/8-way machines has not been validated on real hardware**: the v7 parameter block is structurally tested, and the same driver enumerates packages present; R930 (4-way) / 8-way EX boards are only parameter examples and have not been hardware-validated.

### 5.4 `turboedge-pei`

* Validated: IA32 build (`i686-unknown-uefi`), PEIM FFS container (type `0x06`, PEI DEPEX section `0x1B`), parameter pipeline (`bake --pei` / `tune` / `params` / `pack-pei`), `TECF` parameter block and shared-core step reuse.
* **Not validated**: real-machine S3-resume behavior (awaiting reports from X99/non-Dell motherboard users). PEI module build/FFS/parameter-pipeline validation is not equivalent to real-machine validation.

### 5.5 Reproducible build artifacts

SHA-256 of the default builds (identical sources always produce identical bytes; rebuilt artifact after the bins 18-channel fix; drivers with other parameters differ by exactly the parameter block + an 8-byte timestamp):

| File | sha256 |
|---|---|
| `turboedge-dxe.efi` | `610cb25324696e99b7ee646fc5c18072c7587eb5d30abd298ba98b35b553d5be` |
| `turboedge-dxe.ffs` | `28dc05a1bd7069d029e167fbbab3f4480c1ca4c1f26534436c13186f52e12b74` |
| `turboedge.efi` | `4e2dc71f2632bccec56494337a7d60d3f6e7ea9fc1cfc7a9d7fd9089dddfe9bd` |
| `turboedge-pei.efi` | `75ea708521fb7f845133b3a26dc22d4686391088d758b2be053914e5003f7dd1` |
| `turboedge-pei.ffs` | `457ab9eee1edcf6c776e9d70f88a5674fd8dc7056556c62ef20f41c5e1d138fd` |
| `turbo-unlock.ini` | `8aa642ebeb423996b6a4bed3895ef70f26f6634699654edcbde0186cc4e74735` |

## 6. 13G product-line validation (167 versions)

### 6.1 Coverage

Every BIOS version still listed on Dell's support site for 13G Xeon E5 servers was downloaded and run through the pipeline (SHA-256 checked against the official site): **167 versions, 1.0.x through 2.19.0**—

* R630/R730/R730xd: 26
* R430/R530/T430: 22
* T630: 24
* M630/FC630: 24
* FC430: 22
* C4130: 27
* C6320: 22

### 6.2 Driver requirements on firmware (`dellimg info`, static)

| Precondition | Versions |
|---|---|
| The outer firmware volume at 0x310000 contains two compressed DXE volumes | 167 / 167 |
| `CpuMpDxe` is present and produces the MP Services protocol the driver waits on | 167 / 167 |
| `CpuMpDxe` uses MSR 0x1AD/0x1AE/0x1AF/0x8B, `PpmInitialize` uses MSR 0x194/0x1AD/0x1AE/0x1AF — the same register set as the validated image | 167 / 167 |
| 306F2 patch microcode is present with FIT entries (15 revisions at 13 offsets) | 167 / 167 |
| No second 306F2 copy that would escape erasure exists in the DXE volumes | 167 / 167 |
| Room for the 4706-byte driver | 167 / 167 |

### 6.3 Full pipeline (`--nvme 5 --ffs turboedge-dxe.ffs`, 167 / 167)

Stock 13G + E5 v3 BIOS does not support booting from arbitrary NVMe; this full pipeline runs both `--nvme 5` (inserting `NvmExpressDxe`) and `--ffs turboedge-dxe.ffs` (unlock driver injection) on every 13G version, 167/167 passing. `--nvme` can also be used on its own.

* All checksums are intact when the output is re-parsed (`verify` PASS);
* Re-running the same transformations on the output is a byte-for-byte no-op, and each step reports already done (`ALREADY DONE`);
* Starting from the extracted `payload/*.hdr` yields the same image as starting from the `.exe`;
* Reading Linux packages was also validated: 19 of them (3 per product line) produce exactly the same image as the Windows packages.

### 6.4 File placement under default parameters

* `NvmExpressDxe_5` goes into **volume 1 in 147 versions**, **volume 2 in 20 versions** (volume 1 too small);
* The TurboEdge driver goes into **volume 2 in 144 versions** — the validated placement;
* **21 versions go into volume 1** (volume 2 nearly full);
* **2 versions go into the outer volume** (M630 2.1.5 and 2.18.1; after placing the NVMe driver, neither compressed volume has space left).

These placements are determined automatically by `dellimg`'s volume-placement fallback rules and noted in the output; see the volume placement and refill rules in [dellimg.en.md](dellimg.en.md).

### 6.5 Static differences from the validated image (summary)

105 versions reference the registers used by the driver with exactly the same modules as R630 2.19.0; the remaining 62 differ only in the modules listed below (complete per-item data in Section 8). These differences are static fingerprints, **not runtime traces, not hardware tests**. For the first flash use R630/R730/R730xd or R430 2.19.0 — the version closest to the validated image.

## 7. 11G/12G product-line validation (EFI compatibility layer, 200 versions)

### 7.1 Function and scope

This generation of BIOS does not natively understand NVMe drives: after inserting `NvmExpressDxe`, 12G/11G machines can boot an OS natively from any NVMe drive on a PCIe interface (PCIe adapter cards and U.2 backplanes alike), with no additional software in the boot chain.

**12G/11G do not participate in Turbo Unlock/undervolt**; the validation here covers only NVMe driver insertion and structural integrity. For the 12G/11G BIOS EFIL structure, insertion and recompression refill rules, and compression algorithm details, see Section 11.

### 7.2 Coverage

* Dell's **14 12G products**: **151 versions**, 1.0.4–2.9.0 (R720xd and R720 share the package; XC720xd has no separate BIOS entry);
* **8 11G products**: **49 versions**, 1.0.5–6.6.0 (PE VRTX uses the M520/M620/M820 blade package);
* Total: **200 packages, 123 unique images**, **200/200 contain an EFIL layer with one `DXEMain` DXE volume**.
* In this set there are **no pure legacy images without a UEFI layer**.

| Family | Versions | Unique images | EFIL + DXEMain | `--nvme 4` OK + raw/.hdr check | Stream margin (old − new) | Minimum free space after modification |
|---|---:|---:|---:|---:|---:|---:|
| 12G (Rx20, LZMA) | 151 | 91 | 151/151 | 151/151 | 0x23ce..0x3555 | 0x356b0 |
| 11G (Rx10, Tiano) | 49 | 32 | 49/49 | 49/49 | 0x2b6f..0x438a | 0x149238 |
| **Total** | **200** | **123** | **200/200** | **200/200** | **0x23ce..0x438a** | **0x356b0** |

### 7.3 Variant scan

On the latest BIOS for each product line (14 unique images, 22 model entries), all four `NvmExpressDxe` variants `5`, `4`, `small`, `min` insert and `verify` PASS:

* **56 / 56** unique-image variant runs;
* **88 / 88** model-variant rows.

### 7.4 Confirmed boundaries

* 200/200 is **firmware pipeline and structural validation**, not a claim that 200 machines were tested;
* 12G/11G **do not support Turbo Unlock/undervolt**; NVMe functionality is unrelated to overclocking;
* Only the R720 NVMe insertion image was flashed and run on real hardware (see Section 2); other models are structural/golden-image validation.

## 8. Static firmware reference analysis

### 8.1 Method

A "register reference" is a **static fingerprint**: the MSR immediate adjacent to `wrmsr`/`rdmsr` instructions in the same module. It is used to determine whether a module "touches" the registers used by the driver; it is **not a runtime trace** and cannot determine execution ordering, whether a conditional branch actually occurred, or whether the result was reverted; the content of this section **is not a hardware test**.

`dellimg info`'s static checks on 13G images (Section 6.2) and structural checks on the 12G/11G EFIL layer are both static analysis.

### 8.2 13G: module differences from R630 2.19.0

* **105 versions** reference the registers used by the driver with **exactly the same modules** as R630 2.19.0.
* The remaining **62 versions** differ only in the following modules:

| Version count | Version range / product line | Module | Difference and notes |
|---:|---|---|---|
| 35 | All 1.x, covering every product line | `PerformanceControlDxe` | Also references the ratio registers 0x1AD/0x1AE/0x1AF. Whether it runs before or after the driver, and whether it reverts the unlock, **has not been investigated** |
| 9 | 2.0.1 – 2.4.2 | `DellHiiSetup` | References the uncore register 0x620 — relevant only when a driver that builds an uncore window is used |
| 1 | FC430 2.16.0 | `PchSpiSmm` | References 0x194 |
| Remaining (opposite direction) | — | `DellBdsDxe` (57 versions), `DapcSmm` (46 versions) | Reference **fewer** of these registers than 2.19.0 |

**First-flash recommendation:** prefer R630/R730/R730xd or R430 2.19.0 — the version closest to the validated image.

### 8.3 Static evidence for the 13G preconditions

* `CpuMpDxe` uses MSR 0x1AD/0x1AE/0x1AF/0x8B, `PpmInitialize` uses MSR 0x194/0x1AD/0x1AE/0x1AF — the same register set as the validated image (167/167);
* 306F2 patch microcode has FIT entries: 15 revisions at 13 offsets (167/167);
* The outer firmware volume is at 0x310000 and contains two compressed DXE volumes (167/167);
* No second 306F2 copy that would escape erasure exists in the DXE volumes (167/167).

### 8.4 12G/11G static structure

* 200/200 contain an `EFIL` layer and one `DXEMain` DXE volume; no pure legacy images exist;
* After `--nvme 4` insertion, `verify` and raw/.hdr checks pass 200/200 (see the table in Section 7.2);
* Stream margin (old − new) and minimum free space after modification are in the table in Section 7.2.

## 9. Golden-image SHA-256 validation

### 9.1 12G/11G golden images

* **R720 2.9.0** output SHA-256: `68e3216906b43221e050a3ddcd7bc2e9e4f4b31a3d7021e62c0331a79d37a3f1` (exactly matches the golden image; R620/T620 2.9.0 share the same input image and produce the same output).
* **R420 2.9.0** output SHA-256: `993915dd7682a9b2cfae4bae6a19ce460914e6636d5fa819fc8c5da9627b3d82` (exactly matches the golden image; R320/R520 2.9.0 share it).
* Golden-image FFS offsets remain unchanged: R720 `0x7c57f0`, R420 `0x7c3610`.
* Re-running the same `--nvme 4` on the modified raw image reports `ALREADY DONE` and writes a byte-identical image.
* The R720 insertion image was flashed and is running on real hardware.

### 9.2 Byte-for-byte verification across all product lines

* All **167 / 167** 13G versions and all **200 / 200** 12G/11G versions passed the full pipeline (byte-for-byte golden-image verification).
* 13G: 167/167 outputs `verify` PASS; idempotent re-runs are byte-for-byte no-ops; `payload/*.hdr` and `.exe` inputs produce the same image; 19 Linux packages produce the same image as the Windows packages (see Section 6.3).
* 12G/11G: 200/200 `--nvme 4` OK + raw/.hdr check; stream margin range 0x23ce..0x438a; minimum free space after modification 0x356b0 (see Section 7.2).

## 10. Idempotence and reproducibility

### 10.1 Idempotence

* Already-applied transformations are reported (`ALREADY DONE`) instead of being redone — the same `NvmExpressDxe`, an already-erased 306F2, and a byte-identical TurboEdge DXE all let the image pass through unchanged.
* **Never** will two TurboEdge DXEs appear in an image.
* An already-processed image can be fed back for incremental operations (in any order; stepwise and one-shot are equivalent): stepwise and one-shot produce the same image.
* For all 167/167 13G versions, re-running the same transformations on the output is a byte-for-byte no-op and each step reports already done; for 12G/11G, re-running `--nvme 4` on the modified raw image reports `ALREADY DONE` and writes a byte-identical image.
* `verify` re-parses the finished image every time, checks every checksum item by item, and outputs PASS/FAIL.

### 10.2 Build reproducibility

* `dellimg` is **pure Rust** from start to finish — no C toolchain and no external `lzma` binary required — and writes the standard EDK2/Tiano stream format.
* When `bake` builds the driver it uses an isolated `target/bake` directory, so the parameter environment never pollutes the shared cache; identical sources always produce identical bytes (`/Brepro`).
* Drivers with other parameters differ by exactly the parameter block + an 8-byte timestamp; `tune` changes only the parameter block and checksum, leaving everything else byte-identical to `bake`.
* SHA-256 of the default builds is in Section 5.5.

## 11. Compression algorithms and firmware layout

### 11.1 13G image layout and compression

* 13G images are 16 MiB (input detection supports 4/8/16 MiB); the outer FV is at `0x310000` and contains two compressed DXE volumes (volume 1, volume 2) and the outer FV (volume 0).
* 13G uses GUIDed-LZMA DXE volumes; the compressor is the pure-Rust `lzma-sdk-rs` (the project introduces no C toolchain/external `lzma` binary), using **hardware-validated parameters**: 16 MiB dictionary, lc3/lp0/pb2, 64 fast bytes.
* Files enter the specified volume; if it does not fit, the next volume with space is tried automatically (the other compressed DXE volume, then the outer FV), and this is noted in the output. Measured placements are in Section 6.4.
* `--brand` modifies the platform table (`DpiPlatformIdPei`, the string source for the POST banner model line — displayed on the same line as the BIOS version and iDRAC IP) from `PowerEdge` → `TurboEdge`: equal-length in-place overwrite, enabled by default; `--no-brand` leaves it unchanged. Strings in any other module are never touched (including the ASCII "Dell UEFI PK PowerEdge" in the PK certificate).
* `--hdr-out` writes a modified `$RBU` `.hdr` wrapper (original header + modified image + original trailer); the input itself must have a `$RBU` wrapper. **Dell signature becomes invalid** — flash the raw image; do not expect the vendor update process to accept the `.hdr`.

### 11.2 12G/11G EFIL layout and refill

Dell 12G (Rx20, 8 MiB images) and 11G (Rx10, 4 MiB images) PowerEdge BIOSes are legacy firmware with a UEFI compatibility layer: an `EFIL` container holds the `Efildr64` loader module plus four `0x40`-byte descriptors — the raw `EfiLdr` PE, the compressed DxeIpl and DxeCore PEs, and the compressed `DXEMain` DXE volume (12G: LZMA-alone; 11G: Tiano/EFI 5-bit Huffman).

What `dellimg` does:

1. Insert `NvmExpressDxe` (or the driver FFS) at the start of free space in that DXE volume;
2. Recompress the modified volume back into the original descriptor slot (the new stream **must not be larger** than the old one; remaining space in the slot is filled with `0xFF`);
3. Change only the stored-size field in the descriptor;
4. Keep the total EFIL size, the `Efildr64` module size, and the final `0x20000`-byte boot block unchanged.

Compression parameters:

* **12G**: LZMA-alone normalized to 7-Zip `-mx=9` (273 fast bytes, 152 match cycles), byte-identical to the R720/R420 golden images;
* **11G**: built-in Tiano/EFI 5-bit Huffman compressor;
* Every recompressed stream is decoded again (an independent decoder for LZMA, an EDK2-compatible decoder for Tiano) and compared before it is written out.

`--hdr-out` writes the modified image back into the original `$RBU` wrapper; its Dell signature is no longer valid — flash the raw image (programmer/SPI); do not expect the vendor update process to accept the `.hdr`. Measured stream margins and minimum free space after modification across the whole line-up are in Section 7.2.

## 12. Unverified items and known limitations

### 12.1 Hardware and validation coverage

* **Real-hardware validation is limited to**: the ser8989-lineage driver and `turboedge-dxe` on a Dell R730 (dual E5-2643 v3, BIOS 2.19.0); the Dell R720 (12G) NVMe insertion image. Other models/BIOS versions have not been hardware-validated. 13G + E5 v3 also supports NVMe driver insertion via `dellimg --nvme` (the stock BIOS does not support booting from arbitrary NVMe), but 13G NVMe insertion is firmware pipeline validation (167/167; the full pipeline includes `--nvme 5 --ffs`) and is not separately listed as a hardware-flash validation item; the real-machine NVMe flash validation record is the R720 (12G).
* **Validation boundary of the v7 multi-socket path**: the R730 dual-socket parameter-effective record comes from the older v6 path; the current v7 `GetProcessorInfo`/`StatusFlag` package-enumeration path needs a fresh stock-vs-fixed A/B validation with a correct 13G EPP PSU and healthy iDRAC (the December 2026 R730XD experiments were confounded by the R620 12G non-EPP PSU/iDRAC mismatch). **Multi-socket enumeration on 4-/8-way machines has not been hardware-validated**: the v7 parameter block (8 slots) is structurally tested; R930 (4-way)/8-way EX boards are parameter examples only, and multi-socket enumeration needs hardware validation.
* **Non-Dell X99 platforms have not been hardware-validated**: the DXE driver (`turboedge-dxe.ffs`, manually injected into the DXE volume) can likewise be used on non-Dell X99 for normal-boot unlock; the PEI module (`turboedge-pei.ffs`, manually injected into the PEI volume) is for S3 resume / every boot. Neither has a hardware-validation record on non-Dell X99, and PEI real-machine S3-resume validation awaits community reports.
* **`bins` 9C–18C lanes**: implemented per the [architecture.en.md](architecture.en.md) §6.3 layout and covered by 3 dedicated core-library tests; the R730 hardware sample has 6 cores (≤8C), so per-bin writes for 9C–18C still await hardware validation on >8-core (10/12/14/16/18-core) E5 v3; the flat unlock and ≤8-core bin paths are unaffected.
* **`turboedge-pei` real-machine S3-resume is unvalidated**: build, FFS container, and parameter pipeline are validated; awaiting reports from X99/non-Dell board users. An IA32 PEIM is silently skipped by a 64-bit PEI core (AMI firmware of the X99 era is almost all 32-bit PEI); on boards with only the AMI anchor PPI, PEI programs only the first socket (BSP). When DXE is needed to cover the remaining sockets on normal boot, note: DXE performs precondition checks on the BSP; if PEI's default `lock on` has already set socket 0's OC_LOCK, DXE skips entirely (PEI must set `lock off` for DXE to pass preconditions and program per socket).
* The 13G **167 versions** and 12G/11G **200 packages** are firmware pipeline/structural validation, not physical machine count tests; 11G/12G do not participate in Turbo Unlock.

### 12.2 Unknowns in the static differences

* 62 13G versions have module reference differences from R630 2.19.0 (see Section 8.2):
  * 35 1.x versions' `PerformanceControlDxe` also references 0x1AD/0x1AE/0x1AF — whether it runs before or after the driver and whether it reverts the unlock **has not been investigated**;
  * 9 2.0.1–2.4.2 versions' `DellHiiSetup` references 0x620 (relevant only when building an uncore window);
  * 1 FC430 2.16.0 version's `PchSpiSmm` references 0x194;
  * another 57 versions' `DellBdsDxe` and 46 versions' `DapcSmm` reference fewer registers than 2.19.0.
* Register references are static fingerprints, not runtime traces, and are not hardware tests. For the first flash prefer R630/R730/R730xd or R430 2.19.0.

### 12.3 Functional and platform limitations

* **Xeon E5 v4 (Broadwell-EP, 406F1)** is not supported for Turbo Unlock/undervolt; the driver's CPUID check refuses execution. It can serve as a 13G emergency-boot recovery CPU: the modified 13G BIOS erases only the Haswell-EP family microcode (306F2/F3/F4) and preserves Broadwell 406F1; the driver checks CPUID and skips the Haswell-EP unlock path; this is not a generic recovery solution for arbitrary motherboard/firmware failures.
* **12G/11G** support only NVMe boot (EFIL insertion), not unlock/undervolt; there are no pure legacy images without a UEFI layer in this set (200/200 contain EFIL + DXEMain). 13G + E5 v3 also supports `--nvme` insertion (the stock BIOS does not support booting from arbitrary NVMe) and can be used together with unlock/undervolt.
* **Dell PowerEdge does not support S3** (on R730, `powercfg /a` reports all sleep states as unsupported by firmware), so the Dell image pipeline does not include the S3-resume DEPEX path and does not inject the PEI module; `dellimg --ffs` rejects PEIMs.
* **A modified BIOS cannot pass Dell's normal firmware validation** (**iDRAC Normal Firmware Update** rejects modified images and the vendor online update process does not accept them); installing a modified image requires flashing the raw image offline with an external SPI programmer; the `.hdr` signature is invalid, do not flash `.hdr`. Dell 13G's **iDRAC BIOS Recovery** is independently available and accepts only official BIOS images to restore the official BIOS; restoring the original SPI backup is a third independent path.
* **The FIVR "bug" (SVID telemetry disable)** takes effect only at VCCIN 1800 mV; other VCCIN values require a full power-off to take effect, a warm reboot is not enough. `svid on` without an explicit `vccin` automatically configures 1800 mV (unless `vccin` is named).
* **Volatile/sticky limitations**: FIVR offsets are cleared on reset; OC lock persists until reset; once set, the runtime tuner can no longer program ratios/voltage — reboot and retry.
* **Parameter-block limitations**: the old v6 dual-socket driver (96 bytes) is recognized and shown by `params`/`info`; `tune` writes back v6 and rejects `cpu3`..`cpu8`; 8-socket parameters require a new v7 driver built with `bake`.
