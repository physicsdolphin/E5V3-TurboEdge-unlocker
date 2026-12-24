[中文](README.md) | [English](README.en.md)

# E5V3-TurboEdge-unlocker

**First publicly available Turbo Unlock solution for Dell PowerEdge servers running Intel Xeon E5 v3 processors** — all-core turbo unlock, FIVR/SVID undervolt and uncore tuning for Intel Xeon E5 v3 (Haswell-EP, CPUID 306F2/F3/F4 — production plus ES/QS steppings) on Dell PowerEdge 13G servers. No publicly available Dell PowerEdge Xeon E5 v3 Turbo Unlock implementation existed before.

Supported systems: R430 / R530 / T430, R630 / R730 / R730xd, T630, M630 / FC630, FC430, C4130, C6320 and their 13G siblings. **The unlock/undervolt is 13G + E5 v3 only**; Xeon E5 v4 (Broadwell-EP, CPUID 406F1) is not supported (the driver checks CPUID and refuses to execute). Dell PowerEdge 13G + E5 v3 also supports inserting the NVMe driver via `dellimg --nvme` (the stock BIOS does not support booting from arbitrary NVMe drives); this can be combined with the unlock. The 12G (Rx20) and 11G (Rx10) images do not get the unlock — `dellimg` only inserts `NvmExpressDxe` into them (legacy BIOS with the EFIL UEFI compatibility layer, nothing overclocking-related). Compatible non-Dell X99 platforms can use the same DXE driver (`turboedge-dxe.ffs`, injected manually into the DXE volume) and/or the separate PEI module (`turboedge-pei.ffs`, IA32, targeting 32-bit PEI cores, for S3-resume coverage).

A clean-room Rust rewrite of the closed-source `ser8989` DXETurboHack driver (S3TurboTool) — extended with new features and compatibility handling for the entire Dell PowerEdge line-up: the same hardware sequence (every mailbox payload matched against hardware-validated builds), **up to 8 independently parameterized sockets** (one driver for 2-way / 4-way / 8-way boards — it enumerates the packages present at boot), per-core-count turbo ratios, plus a pure-Rust image pipeline covering every 13G/12G/11G BIOS. For non-Dell boards there is also `turboedge-pei` (a clean-room rewrite of ser8989's `S3TurboHack`) that re-applies the parameters on every boot, S3 resume included. Mechanisms (with a glossary of UEFI, DXE, PEI, FIT, FIVR, SVID, OC mailbox, MSR and the other acronyms): [docs/architecture.en.md](docs/architecture.en.md); experimental evidence: [docs/validation.en.md](docs/validation.en.md); full reverse-engineering report: [docs/ser8989-re.md](docs/ser8989-re.md).

<img width="1280" height="720" alt="image" src="https://github.com/user-attachments/assets/d44d6384-b958-4654-99ba-ec8c49384078" />

## Download prebuilt assets (v0.2.0)

Current release: [v0.2.0](https://github.com/physicsdolphin/E5V3-TurboEdge-unlocker/releases/tag/v0.2.0). No Rust installation is needed to use the prebuilt assets:

* `dellimg-x86_64-pc-windows-msvc.zip`, `dellimg-x86_64-unknown-linux-musl.zip` (`dellimg` executable)
* `turboedge-dxe.efi`, `turboedge-dxe.ffs` (default DXE driver, R630 baseline preset)
* `turboedge-pei.efi`, `turboedge-pei.ffs` (optional IA32 PEI module)
* `turboedge.efi` (UEFI runtime tool: same-volume `\turbo-unlock.ini` full multi-socket execution + OS chainload; also Shell diagnostics/CLI tuning)
* `turbo-unlock.ini` (same-volume root INI template)
* `SHA256SUMS.txt` (SHA-256 of all release assets)

The v0.2.0 assets were rebuilt and re-uploaded in place to include the 18-channel `bins` fix; use the currently published assets and verify them against `SHA256SUMS.txt`, not obsolete v0.1.0 checksums or artifacts. Download, extraction and verification steps are in [docs/getting-started.en.md](docs/getting-started.en.md) Section 7.1; the repository does not commit a `dist/` directory — it is only a local working/build directory.

## Capabilities

* **All-core turbo unlock**: replicate the fused single-core maximum ratio across every active-core-count bin, or request a specific all-core/ring ratio and per-core-count `bins` (1C–18C). 9C–18C per-bin writes are implemented with unit-test coverage, but still lack real-hardware validation on >8-core E5 v3 CPUs (the R730 validation CPU has six cores).
* **FIVR/SVID voltage control**: Core, Cache and SA voltage offsets; fixed VCCIN; per-socket SVID-telemetry ("FIVR bug") disable bit; per-socket OC lock.
* **Uncore tuning**: per-socket uncore (ring/cache domain) ratio window (MSR 0x620).
* **Multi-socket support**: one driver/core library for up to 8 sockets (2-way / 4-way / 8-way boards); the `TECF` v7 parameter block has 8 socket slots, programmed per package present at boot.
* **Runtime tooling with INI/chainload**: the `turboedge.efi` UEFI Shell application for runtime tuning and per-socket diagnostics from a USB stick; it also reads an optional `\turbo-unlock.ini` from the root of its own volume (UTF-8, every multi-socket knob — bare keys cover all 8 socket slots, `core2`-style suffixes or `[cpuN]` sections address one socket), applies all entries, then chainloads the OS with `LoadImage/StartImage` (`chain_target` / `chain_target_disk`, firmware BootOrder, built-in bootmgfw/Linux candidates and the generic `BOOTX64.EFI` fallback, mirroring nv-uefi-unlocker; `chainload = off` tunes only). Template: [docs/turbo-unlock.ini](docs/turbo-unlock.ini).
* **Pure-Rust BIOS image pipeline `dellimg`**: read official packages / `.hdr` / raw images, insert `NvmExpressDxe` / driver FFS files, erase the Haswell-EP-family microcode and repair the FIT, optionally rename the POST banner `PowerEdge` → `TurboEdge`, and run `bake`/`tune`/`pack`/`pack-pei`/`params`/`info`/`verify`.
* **NVMe boot support (13G / 12G / 11G)**: the stock BIOS does not support booting from arbitrary NVMe drives; `dellimg --nvme` inserts `NvmExpressDxe` into 13G images or into the EFIL UEFI compatibility layer of 12G/11G legacy BIOSes to boot natively from PCIe NVMe drives (on 13G it can be combined with the unlock driver; 12G/11G do not get the unlock/undervolt).
* **Non-Dell X99 platforms**: the same `turboedge-dxe.ffs` driver works on X99 (injected manually into the DXE volume; normal-boot unlock); the separately delivered `turboedge-pei.ffs` (IA32 PEIM, injected into the PEI volume) re-applies the parameters in the PEI phase on every boot, S3 resume included, and can be used to cover S3 resume (or on its own); both are outside the Dell image pipeline.
* **Reproducible builds**: identical sources give identical bytes; SHA-256 of the default builds in [docs/getting-started.en.md](docs/getting-started.en.md).

## Compatibility matrix

| Platform | Function |
|---|---|
| Dell PowerEdge 13G + Xeon E5 v3 | Turbo Unlock, FIVR/SVID voltage control, uncore tuning; NVMe driver insertion (`dellimg --nvme`; the stock BIOS does not support booting from arbitrary NVMe drives) |
| Dell PowerEdge 12G | NVMe boot support only |
| Dell PowerEdge 11G | NVMe boot support only |
| Compatible non-Dell X99 platforms | DXE driver (`turboedge-dxe.ffs`, injected into the DXE volume) and/or PEI module (`turboedge-pei.ffs`, IA32, for 32-bit PEI cores; S3-resume coverage) |
| Xeon E5 v4 | Not supported for Turbo Unlock; CPUID checks reject execution |

Scope notes:

* The 12G/11G NVMe functionality is unrelated to the Turbo Unlock mechanism, **and it does not mean Turbo Unlock works on those machines**.
* Non-Dell X99 boards can use the DXE driver (normal boot) and/or the PEI module (S3-resume coverage); real-machine validation of non-Dell X99 boards and of PEI S3 resume remains outstanding.
* Xeon E5 v4 is not supported for Turbo Unlock; it can be used for emergency boot recovery on 13G (see [Important safety information](#important-safety-information)).

## Hardware validation status

The evidence levels are strictly distinct and must not be conflated:

| Evidence type | Scope | Result / what was verified | What it does not mean |
|---|---|---|---|
| Real hardware validation | Dell R730 (dual E5-2643 v3, BIOS 2.19.0); Dell R720 (12G) | Two driver campaigns; per-core-count turbo bins, per-socket SVID disable + fixed VCCIN, independent per-socket uncore windows and a core voltage offset were all confirmed from the OS; the R720 NVMe insertion image was flashed and is running | Other models and BIOS versions are not hardware-verified by this |
| 13G firmware pipeline validation | 167 BIOS versions across the 13G product lines | Static firmware analysis, image transformation, integrity verification and golden-image byte checks (including the full `--nvme 5 --ffs` pipeline), **167 / 167** passed | **Does not mean 167 physical machines were tested** |
| 11G/12G firmware pipeline validation | 200 BIOS packages / 123 unique images across the 11G/12G product lines | NVMe driver insertion and structural integrity verification, **200 / 200** passed | **Does not mean Turbo Unlock works on these machines** |
| Unit and structural verification | 39 `turboedge-core` unit tests (including the `turbo-unlock.ini` parser and MP/package-enumeration logic), 35 `dellimg` unit tests, `TECF` v7 structural tests, PEI build / FFS / parameter pipeline | Static and unit-level checks, recorded separately from hardware validation | Does not establish real-machine behavior or S3 resume |

Hardware details:

* **R730 hardware validation**: dual E5-2643 v3, BIOS 2.19.0 — the ser8989-lineage patched driver and this project's `turboedge-dxe` driver were validated on the same machine in sequence; the Rust driver's per-core-count turbo bins (CPU1 37/37/36/36/35/35, CPU2 34/34/33/33/32/32), per-socket SVID disable + fixed VCCIN, per-socket uncore windows (one pinned at 30, the other 10..35 and still downclocking at idle) and a core voltage offset were all confirmed from the OS.
* **R720 (12G)**: the NVMe insertion image was flashed and is running.
* **Not verified**: hardware other than the machines above; a clean hardware validation of the current v7 `GetProcessorInfo`/`StatusFlag` dual-socket path (the R730 record comes from the older v6 path; the December 2026 R730XD experiments were confounded by the R620 12G non-EPP PSU / iDRAC mismatch and need a stock-vs-fixed A/B retest with a correct 13G EPP PSU and healthy iDRAC); the multi-socket enumeration of 4-/8-way boards (the v7 parameter block is structurally tested); real-machine validation of non-Dell X99 boards; `turboedge-pei` real-machine S3-resume validation (build, FFS container and parameter pipeline verified); 9C–18C per-bin `bins` real-hardware validation (implemented with unit-test coverage; the R730 validation CPU has six cores); the list of versions that differ statically from the validated image is in [docs/validation.en.md](docs/validation.en.md).

## Important safety information

**Flashing carries a brick risk.** Installing a modified BIOS image requires removing the motherboard, locating the BIOS chip on its back (SOP-16 package) and flashing the **raw image** offline with an external SPI programmer (CH341A + clip). A modified image cannot pass Dell's firmware validation in an **iDRAC Normal Firmware Update** and will not be accepted by the vendor online update process; the `.hdr` generated by `--hdr-out` has an invalid Dell signature — do not use it with vendor update flows. Run `dellimg verify` on every image before flashing and keep a backup of the original image.

### Persistent image modifications vs volatile runtime state

* **Permanent microcode-prerequisite modification (the only one)**: erasing the Haswell-EP family microcode (306F2 production plus 306F3/F4 ES/QS steppings) and repairing the corresponding FIT table — the only permanent microcode-prerequisite modification required for Turbo Unlock; the 406F1 (Broadwell) patch is left untouched.
* **Other persistent BIOS image modifications**: TurboEdge driver injection, the `TECF` parameter block, NVMe driver insertion and POST banner renaming (`--brand`) are also stored in the modified BIOS image; all of them are reverted only by restoring the official BIOS image.
* **Volatile runtime hardware state**: FIVR voltage offsets, fixed VCCIN, SVID telemetry disable, uncore windows and Turbo Ratio MSR settings are applied by the driver/PEIM at boot, cleared on reset/reboot, and re-applied on subsequent executions.
* **OC_LOCK (MSR 0x194 bit 20)**: unlike volatile settings, it remains set until reset and blocks further multiplier/voltage programming within the current boot session; reboot and retry.
* The FIVR "bug" (SVID telemetry disable) only engages at VCCIN = 1800 mV; other VCCIN values take effect only after a **full power-off**, not a warm reboot.

### Recovery paths (three, independent mechanisms)

| Operation | Result |
|---|---|
| Modified image + **iDRAC Normal Firmware Update** | Normal Dell firmware validation rejects it |
| Official image + **iDRAC BIOS Recovery** (Dell 13G) | Available; accepts only official images and can restore the official BIOS |
| Modified image + external SPI programmer | Available; flash the raw image as described in [docs/getting-started.en.md](docs/getting-started.en.md) Chapter 10 |
| Original image backup + external SPI programmer | Available; restore the original backup offline |

1. **E5 v4 emergency boot recovery (established 13G mechanism)**: the modified 13G BIOS removes only the Haswell-EP microcode family (CPUID 306F2/F3/F4) and preserves the Broadwell microcode family, including CPUID 406F1. The TurboEdge driver checks CPUID before executing the unlock sequence, so an E5 v4 processor does not execute the Haswell-EP unlock path. Installing a supported E5 v4 processor lets the system boot under the modified firmware; the system can then be used to restore the official BIOS image or reconfigure the modification. This mechanism is scoped to the documented 13G implementation and is not a generic solution for arbitrary motherboard or firmware failures.
2. **Dell 13G iDRAC BIOS Recovery (official BIOS recovery)**: Dell PowerEdge 13G provides the **iDRAC BIOS Recovery** path through iDRAC out-of-band management; it accepts only official BIOS images and can be used to reflash the latest official BIOS. It is a different operation from **iDRAC Normal Firmware Update** (normal update rejects modified images): the fact that a modified image cannot pass normal firmware update validation does not imply that iDRAC BIOS Recovery is unavailable, nor does it mean a modified image can be uploaded through normal update.
3. **SPI programmer (independent route)**: an external SPI programmer can install the modified raw image or restore the original image backup offline (disassemble, SOP-16 BIOS chip, CH341A + clip). This is independent of both paths above.

## Getting started

Choose your entry point (see [docs/README.en.md](docs/README.en.md) for the documentation map):

* **Dell 13G user (default validated preset)**: first get `dellimg` and `turboedge-dxe.ffs` from [Download prebuilt assets](#download-prebuilt-assets-v020) above, then start with [docs/getting-started.en.md](docs/getting-started.en.md) and follow the sequence: identify model/CPU/BIOS, back up, modify the image, run `dellimg verify`, flash and verify.
* **Custom driver parameters / building from source**: see Chapter 7 of [docs/getting-started.en.md](docs/getting-started.en.md) (7.1 release download, 7.2 source build, 7.3 parameterized build) and the complete [docs/dellimg.en.md](docs/dellimg.en.md) parameter reference.
* **NVMe boot only (13G / 12G / 11G; the stock 13G BIOS does not support booting from arbitrary NVMe drives)**: see the NVMe flow in [docs/getting-started.en.md](docs/getting-started.en.md); inserting only the NVMe driver on 13G involves no unlock/undervolt, and it can also be combined with the unlock/undervolt.
* **Non-Dell X99 user**: the same DXE driver as 13G can be used (see Section 8.3 of [docs/getting-started.en.md](docs/getting-started.en.md)); add/use the PEI module (`turboedge-pei.ffs`, IA32) if S3-resume coverage is needed; see the PEI module architecture in [docs/architecture.en.md](docs/architecture.en.md) §11.
* **Want the mechanisms, validation evidence or full reverse engineering**: see [docs/architecture.en.md](docs/architecture.en.md), [docs/validation.en.md](docs/validation.en.md) and [docs/ser8989-re.md](docs/ser8989-re.md) respectively.

**Before doing anything, read [Important safety information](#important-safety-information) and the destructive-operation and recovery notes in [docs/getting-started.en.md](docs/getting-started.en.md).**

## Documentation index

| Document | Contents |
|---|---|
| [docs/README.en.md](docs/README.en.md) ([中文](docs/README.md)) | Documentation map: choose Getting Started, FAQ, Architecture, Validation, CLI reference or the reverse-engineering report by reader goal, with a reading-path diagram |
| [docs/getting-started.en.md](docs/getting-started.en.md) ([中文](docs/getting-started.md)) | Usage and Recovery Guide: identify model/CPU/BIOS, modification and recovery paths, backup, download or build driver artifacts, modify the image, `dellimg verify`, flash, first boot and OS-side verification, troubleshooting and recovery; covers default config, custom build, NVMe-only and non-Dell X99 (DXE/PEI) user paths |
| [docs/architecture.en.md](docs/architecture.en.md) ([中文](docs/architecture.md)) | Technical architecture from concept to implementation to register level: Haswell-EP Turbo Unlock background, microcode and FIT, OC Mailbox, FIVR voltage control, VCCIN/SVID, Turbo Ratio programming, uncore control, OC_LOCK, UEFI boot process, DXE driver, PEI module, multi-socket programming, parameter-block design, runtime behavior and reset semantics |
| [docs/validation.en.md](docs/validation.en.md) ([中文](docs/validation.md)) | Verification and experimental evidence: evidence classification, hardware validation machines, R730 experiments, ser8989 lineage comparison, Rust driver validation, 13G 167-version / 12G·11G 200-version structural validation, static firmware reference analysis, golden-image SHA-256, idempotence and reproducibility, compression algorithms and firmware layout, known unverified cases and limitations |
| [docs/faq.en.md](docs/faq.en.md) ([中文](docs/faq.md)) | Question-oriented FAQ: mechanisms, compatibility, recovery, v4 emergency boot, iDRAC BIOS Recovery, DXE vs PEI, VCCIN/SVID, OC lock and more |
| [docs/dellimg.en.md](docs/dellimg.en.md) ([中文](docs/dellimg.md)) | Complete `dellimg` reference: commands, image transforms, volume placement and refill rules, driver parameters (`bake`/`tune`), `TURBOEDGE_*` environment variables and defaults, parameter-block versions, typical workflows |
| [docs/ser8989-re.md](docs/ser8989-re.md) | Complete reverse-engineering report of ser8989 DXETurboHack (the specification this project implements), plus the S3TurboHack PEI module analysis (§10) and the 16-bit RAWTurboHack blob analysis (§11) |
| [docs/rawturbohack-recon.asm](docs/rawturbohack-recon.asm) | Annotated reconstructed assembly listing of the 118-byte 16-bit RAWTurboHack blob (assembles byte-identically to the original) |
| [tools/nvmexpressdxe/README.md](tools/nvmexpressdxe/README.md) | `NvmExpressDxe` variants, sizes, use cases, SHA-256 and provenance |

Chinese is the primary documentation language; `docs/architecture.en.md`, `docs/getting-started.en.md`, `docs/faq.en.md`, `docs/validation.en.md` and `docs/dellimg.en.md` are the corresponding English versions and `docs/README.en.md` is the English documentation map; `docs/ser8989-re.md` is an English reverse-engineering report; `README.en.md` is structurally aligned with the Chinese README.

## Development overview

| Component | What it is |
|---|---|
| `src/turboedge-core` | `no_std` protocol library: OC-mailbox commands, voltage/SVID encodings, MSR plans, precondition checks, the `TECF` parameter-block format, the `\turbo-unlock.ini` parser, and the generic PI MP/package-enumeration logic — 39 unit tests aligned to hardware-validated builds, INI grammar and PI specification semantics |
| `src/turboedge-dxe` | UEFI boot-service driver, the FFS payload for BIOS injection. Up to 8 independently parameterized sockets, **no ConOut by design**, MP-Services-only DEPEX |
| `src/turboedge-pei` | UEFI PEI module (**IA32** PEIM, aimed at non-Dell boards with 32-bit PEI cores; optional): re-applies the parameters on every boot, S3 resume included — the piece that closes the gap where a DXE driver is never dispatched after waking from sleep (the fix discussed in [v3x4 #9](https://github.com/freecableguy/v3x4/issues/9); a clean-room rewrite of ser8989's `S3TurboHack`, analysis in [docs/ser8989-re.md](docs/ser8989-re.md) §10); non-Dell X99 boards can also use `turboedge-dxe` |
| `src/turboedge-efi` | UEFI Shell application: runtime tuning and per-socket diagnostics from a USB stick, same-volume `\turbo-unlock.ini` full execution and `LoadImage/StartImage` OS chainload |
| `tools/dellimg` | cross-platform Rust image pipeline, one binary: read the official packages, extract images, insert `NvmExpressDxe` / driver FFS files, erase the 306F2/F3/F4 microcodes and repair the FIT, `bake` (with `--pei`)/`tune`/`pack`/`pack-pei`/`params`/`info`/`verify`, `servicetag` — 35 unit tests |
| `tools/nvmexpressdxe` | `NvmExpressDxe` driver variants selectable through `dellimg --nvme` ([provenance](tools/nvmexpressdxe/README.md)) |

Build/test aliases (`cargo xt`, `cargo test --manifest-path tools/dellimg/Cargo.toml`, `cargo uefi`, `cargo pei`, `cargo build --release --manifest-path tools/dellimg/Cargo.toml`), release asset download and verification, the complete build procedure, default artifact SHA-256 table, parameter examples and `TURBOEDGE_*` environment variables are documented in chapter 7 of [docs/getting-started.en.md](docs/getting-started.en.md) and in [docs/dellimg.en.md](docs/dellimg.en.md).

## Credits

* **ser8989 (Sergey Bakaev)** — the original S3TurboHack/DXETurboHack/RAWTurboHack driver and S3TurboTool v1.53, released and supported on the [4PDA forum](https://4pda.to/forum/index.php?showtopic=1015953) (Russian, opened February 2021, the author answers questions in person), with a [Pikabu announcement](https://pikabu.ru/story/s3turbotool_programma_dlya_anloka_i_andervoltinga_protsessorov_xeon_e5_v3_obnovlenie_2_8034402) (2021-02-21). This project would not exist without his work; the behavior of his closed binaries was reverse-engineered for interoperability and documented; no original code or binaries are distributed here. The tool later circulated through community channels (Koshak1013's HuananzhiX99_BIOS_mods, miyconst's Turbo Boost Unlock packs, Telegram groups).
* [`freecableguy/v3x4`](https://github.com/freecableguy/v3x4) (GPL-3.0) — independent open-source Haswell-EP implementation; its public documentation of the same OC mailbox commands was consulted (documentation only, no code).
* **Community threads and guides** (typical X99-unlock discussions):
  * WinRaid: [Haswell-E/EP Xeon CPUID:306F2 Turbo Unlock](https://winraid.level1techs.com/t/guide-haswell-e-ep-xeon-cpuid-306f2-turbo-unlock/32696) (the v3x4 companion guide) and [Overclock BIOS mods for Chinese X99 MBs](https://winraid.level1techs.com/t/guide-overclock-bios-mods-for-chinese-x99-mbs/104683) (an S3TurboTool step-by-step)
  * [Koshak1013/HuananzhiX99_BIOS_mods](https://github.com/Koshak1013/HuananzhiX99_BIOS_mods) — the Chinese X99 modding aggregator (crediting ser8989) and [miyconst's Turbo Boost Unlock guide](https://miyconst.github.io/hardware/cpu/intel/2023/11/18/tbu-s3turbotool.html) (S3TurboTool steps and tool packs)
  * AnandTech: [What controls Turbo Core in Xeons?](https://forums.anandtech.com/threads/what-controls-turbo-core-in-xeons.2496647/) — the long-running thread, many pages on 306F2 unlocks
* The Win-Raid X99 community and the Huananzhi BIOS mod scene.

## License

MIT OR Apache-2.0 at your option. Dell firmware images and ser8989 binaries are **not** part of this repository — download the official package from support.dell.com and extract it locally with `dellimg`. The `NvmExpressDxe*.ffs` files under `tools/nvmexpressdxe/` are the driver files circulated by the Win-Raid community and similar forums; they are the only binaries in the repository.
