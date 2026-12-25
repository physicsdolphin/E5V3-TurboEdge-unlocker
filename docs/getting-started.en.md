# Usage and Recovery Guide: From Identifying Hardware to Flashing and Recovery

[中文](getting-started.md) | [English](getting-started.en.md) | [README](../README.md) | [README (EN)](../README.en.md)

This guide is for readers who want to actually use this project. In order, it covers: identifying your model / CPU / BIOS, understanding the modification and recovery paths, backing up the original firmware, downloading prebuilt artifacts or building drivers from source, modifying the BIOS image, running `dellimg verify`, flashing, first boot and OS-side verification, and troubleshooting and recovery.

**Read the safety information first:** Flashing a modified BIOS carries a brick risk. Before starting, read [README's Important safety information](../README.en.md#important-safety-information) as well as Chapter 5 (Modification and recovery paths) and Chapter 6 (Backing up the original firmware) of this document. All commands in this document are taken from the project's existing documentation; do not change parameter semantics on your own or perform destructive operations without understanding the consequences.

> For an in-depth understanding of the mechanisms or terminology (UEFI, DXE, PEI, FIT, FIVR, SVID, OC mailbox, MSR, FFS, FV, DEPEX, etc.), see [architecture.en.md](architecture.en.md); for validation data and evidence levels, see [validation.en.md](validation.en.md); for the complete command-line reference, see [dellimg.en.md](dellimg.en.md).

## Quick Workflow (Six Steps)

These six steps are the shortest path; detailed instructions and all limitations are in the chapters below.

1. **Confirm platform and CPU**: Dell PowerEdge 13G + Xeon E5 v3 with CPUID `306F2`, `306F3`, or `306F4` (Chapters 2 and 3).
2. **Download the tools and default driver**: get `dellimg` (Windows or Linux zip) and the default `turboedge-dxe.ffs` from [Release v0.2.0](https://github.com/physicsdolphin/E5V3-TurboEdge-unlocker/releases/tag/v0.2.0) (Section 7.1).
3. **Verify SHA-256 and back up the original BIOS**: check downloaded files against the release's `SHA256SUMS.txt` and back up the official package / chip readout image (Chapter 6).
4. **Transform the BIOS image**: use `dellimg <official package> --ffs turboedge-dxe.ffs --out r730.bin` or equivalent (Section 8.2).
5. **Verify the finished image**: run `dellimg verify <out.bin>`; it must output `PASS` (Chapter 9).
6. **Flash and verify first boot**: flash the raw image offline with an external SPI programmer per Chapter 10, then confirm first boot and OS-side parameters per Chapter 11.

## 1. Before You Start

### 1.1 First Determine Which Type of User You Are

| Your situation | Applicable features | Reading path |
|---|---|---|
| Dell PowerEdge 13G + Xeon E5 v3, want to use the default validated preset | Turbo Unlock, FIVR/SVID undervolt, uncore tuning | Follow Chapters 2–11 of this guide in order; download `dellimg` and the default `turboedge-dxe.ffs` from the Release (R630 baseline preset; see Section 7.1) |
| Dell 13G + E5 v3, want custom parameters or to build from source | Same as above, with custom driver parameters | Chapter 7 for custom `bake`/`tune`, all other chapters the same; full parameter table in [dellimg.en.md](dellimg.en.md) |
| Want 13G / 12G / 11G to support booting from NVMe (the stock BIOS does not support booting from arbitrary NVMe) | Insert `NvmExpressDxe`: on 13G this can be used together with the unlock/undervolt; on 12G/11G it is NVMe insertion only, **with no unlock/undervolt** | NVMe flow in Chapters 2–6 and 8–11; on 13G add `--ffs` as usual if you also want the unlock; on 12G/11G skip `--ffs`, `--fit-patch` and the unlock parameters |
| Compatible non-Dell X99 boards (normal-boot unlock) | DXE driver `turboedge-dxe.ffs` (same driver and parameters as Dell 13G), manually injected into the DXE volume | Chapter 7 obtain/build driver artifacts, Section 8.3 non-Dell board flow, Chapter 12; not part of the Dell image pipeline |
| Compatible non-Dell X99 boards (need parameters preserved after S3 wake) | Optional use of the PEI module `turboedge-pei.ffs` (IA32; you can also use DXE alone or install both) | Chapter 7 obtain/build driver artifacts, Section 8.3 non-Dell board flow, Chapter 12; real-machine S3 resume validation of PEI awaits community reports |

**Unsupported scope:**

* **Xeon E5 v4** (Broadwell-EP, CPUID 406F1) does not support Turbo Unlock/undervolt; the driver checks CPUID and then refuses to execute. E5 v4 can be used for emergency boot recovery on 13G (Chapters 5 and 12).
* **12G/11G** support only NVMe boot-related features; their BIOS images are not used for Turbo Unlock/undervolt, and the NVMe feature is unrelated to the overclocking mechanism.
* **Non-Dell boards**: do not go through the Dell image pipeline; non-Dell X99 can use `turboedge-dxe.ffs` (manually injected into the DXE volume, normal-boot unlock) and/or the optional `turboedge-pei.ffs` (manually injected into the PEI volume, covering S3 resume); both require you to remove the 306F2 microcode yourself; real-machine S3-resume validation of PEI is still incomplete.

### 1.2 Required Tools and Materials

* The **official** Dell BIOS update package downloaded from support.dell.com (`.exe` / `.BIN`) or a `.hdr` / chip readout image; firmware is always processed locally on your machine (`dellimg` is a local tool).
* The `dellimg` executable and corresponding driver artifacts: download the prebuilt versions from the Release (Section 7.1) or build from source (Section 7.2). The default DXE driver is `turboedge-dxe.ffs` (also usable on non-Dell X99; if you want PEI to cover S3 resume, you additionally need `turboedge-pei.ffs`).
* An **external SPI programmer** (such as CH341A + clip) and disassembly tools for flashing on 13G (modified images cannot be flashed through an iDRAC Normal Firmware Update or the vendor online update process; see Chapters 5 and 10).
* Separate storage media to hold the original image backup.
* Only building from source or compiling custom drivers requires a Rust toolchain (`cargo` / `rustup`); building the PEI module additionally requires running `rustup target add i686-unknown-uefi`. Using the prebuilt Release assets does not require Rust.

### 1.3 Overall Workflow

```text
Official Dell update package (.exe/.BIN) / payload/*.hdr / chip readout image
        │   dellimg <input> --out <out.bin> [transforms...]
        ▼
   Extract the 4/8/16 MiB BIOS image
        │   13G + E5 v3: --ffs inserts turboedge-dxe.ffs (implies --fit-patch); optional --nvme N inserts the NVMe driver
        │   12G/11G: --nvme 4 (NVMe boot only)
        ▼
   Transformed raw image ── dellimg verify <out.bin> ──> PASS
        │
        ▼
   Flash the raw image offline with an SPI programmer (complete the safety and backup steps in Chapters 5 and 6 first)
```

## 2. Identify the Server Model and Generation

Dell PowerEdge BIOS is tightly tied to the server generation; **the unlock/undervolt applies only to 13G + E5 v3**.

| Generation | Role in this project | Examples / notes |
|---|---|---|
| **13G** (Rx30 / sibling models) | Turbo Unlock, FIVR/SVID undervolt, uncore tuning; can also insert the NVMe driver with `dellimg --nvme` (the stock BIOS does not support booting from arbitrary NVMe) | R430 / R530 / T430, R630 / R730 / R730xd, T630, M630 / FC630, FC430, C4130, C6320 and sibling models. The KM6P8 firmware is shared by R630/R730/R730xd (the hardware-validated machine reports model R730) |
| **12G** (Rx20) | NVMe boot support only (`NvmExpressDxe` insertion); **not involved in unlock/undervolt** | Legacy BIOS + EFIL UEFI compatibility layer. Validation coverage includes R720/R720xd (R720xd shares the package with R720), R620/T620, R420/R320/R520, etc.; XC720xd has no separate BIOS entry |
| **11G** (Rx10) | NVMe boot support only; **not involved in unlock/undervolt** | Legacy BIOS + EFIL UEFI compatibility layer. Validation coverage includes 8 11G products; PE VRTX uses the M520/M620/M820 blade package |
| **Non-Dell X99 platforms** | DXE driver path (`turboedge-dxe.ffs`, the same driver as 13G) and optional PEI module path (`turboedge-pei.ffs`, IA32, covering S3 resume) | For non-Dell boards with compatible 32-bit PEI cores; requires manual UEFITool injection into the appropriate volumes; not part of the Dell `dellimg` image pipeline |

Identification methods:

* Check the model / service tag on the chassis model label, the BIOS boot screen, or in the system management interface.
* Note shared firmware packages: KM6P8 is shared by R630 / R730 / R730xd; R720xd shares its package with R720; R620/T620 2.9.0 and other shared images. Use the product and BIOS package that the Dell support site lists for your machine as the reference.
* If the model line in the BIOS boot banner shows `TurboEdge` instead of `PowerEdge`, the image already has the default-on `--brand` transform applied (`--no-brand` keeps it unchanged).

## 3. Identify the CPU and CPUID

This project uses CPUID to determine whether the processor is supported:

| Processor | CPUID (EAX of CPUID leaf 1) | Support status |
|---|---|---|
| Intel Xeon E5 v3 (Haswell-EP) production steppings | `306F2` | Turbo Unlock/undervolt/uncore supported |
| Intel Xeon E5 v3 (Haswell-EP) ES/QS steppings | `306F3` / `306F4` | Supported (thresholds match freecableguy/v3x4; all three are allowed) |
| Intel Xeon E5 v4 (Broadwell-EP) | `406F1` | **Not supported** for Turbo Unlock/undervolt; the driver politely refuses after checking CPUID |

How to check: confirm in the BIOS system information, the OS, or a CPU identification tool that the processor model is **E5-… v3**, and verify that its CPUID is `306F2`, `306F3`, or `306F4`. If it is not one of these three Haswell-EP CPUIDs (for example, the E5 v4 `406F1`), do not attempt the unlock/undervolt.

The microcode that is erased is the **Haswell-EP family** (306F2/F3/F4); Broadwell (406F1) microcode is preserved as-is — this is exactly why an E5 v4 can boot under modified 13G firmware as an emergency recovery CPU, not because v4 supports unlocking.

## 4. Check BIOS Compatibility

### 4.1 Obtain the Official Package

Download the official BIOS update package for the corresponding model from support.dell.com and keep the original file. The SHA-256 of the 13G official packages used for validation was verified against the official site after download from the Dell support site; use an official package as the modification input, and do not use third-party modified images of unknown origin as the baseline.

`dellimg` identifies inputs by **content**, not by extension: official Windows `.exe` installers, Linux `.BIN` (a shell script containing a tar.gz), `payload/*.hdr`, `$RBU`-wrapped `.BIN`, and raw 4/8/16 MiB images are all accepted; with no transforms, the output is simply the extracted image.

### 4.2 Firmware Preconditions for 13G + E5 v3

Static checks on all 167 BIOS versions of the 13G product line (1.0.x–2.19.0) pass **167 / 167**: the image contains two compressed DXE volumes, `CpuMpDxe` provides the MP Services protocol the driver waits for, a Haswell-EP patch microcode with FIT entries is present, and there is enough room in the volumes for the driver. The full precondition table and per-version data are in Section 6 of [validation.en.md](validation.en.md).

**Recommendation for the first flash:** use the version closest to the validated image — **2.19.0** for R630 / R730 / R730xd or R430 (corresponding official packages such as `BIOS_KM6P8_WN64_2.19.0.EXE`, `BIOS_PVDNH_WN64_2.19.0.EXE`).

### 4.3 Static Differences from the Validated Image

Of the 167 13G versions, 105 have the same MSR register-reference fingerprint as R630 2.19.0; the remaining 62 differ in references in some modules. These are static fingerprints (MSR immediates near `wrmsr`/`rdmsr` within the same module), **not runtime traces, and not hardware testing**. The full difference list and per-item numbers are in Section 8 of [validation.en.md](validation.en.md). Prefer the 2.19.0 versions above for the first flash.

### 4.4 BIOS for 12G/11G and NVMe Boot

The BIOSes of 12G (Rx20) and 11G (Rx10) are legacy firmware with an EFIL UEFI compatibility layer and do not natively recognize NVMe drives; inserting `NvmExpressDxe` with `dellimg --nvme 4` lets them boot an OS natively from a PCIe NVMe drive (adapter cards and U.2 backplanes both work). 12G/11G **are not involved in unlock/undervolt**; across 200 packages / 123 unique images, NVMe insertion and structural validation pass **200/200**. Detailed coverage, EFIL layout and recompression/refill rules are in Sections 7 and 11 of [validation.en.md](validation.en.md).

**13G + E5 v3 also supports NVMe insertion:** the stock 13G BIOS does not support booting from arbitrary NVMe drives; `dellimg --nvme 5` (or another `NvmExpressDxe` variant) can insert the NVMe driver into 13G images, either on its own or together with the `--ffs` unlock driver in the same transform (see Section 8.2). All 167 versions across the 13G line pass 167/167 under the full `--nvme 5 --ffs` pipeline; the real-machine NVMe flash validation record is R720 (12G), and the rest is firmware pipeline/structural validation.

## 5. Understanding the Modification and Recovery Paths

Before modifying or flashing, understand which changes are persistent image modifications, which are volatile runtime hardware state, and the three independent recovery paths.

### 5.1 Persistent Image Modifications vs. Volatile Runtime State

| Change | Persistence | Notes |
|---|---|---|
| Haswell-EP family microcode erase (306F2 production + 306F3/F4 ES/QS) + FIT repair | **Permanent microcode-prerequisite modification** (the only one) | Performed by `dellimg --fit-patch` (on 13G, `--ffs` implies this step). This is the only permanent microcode-prerequisite modification required for Turbo Unlock; the 406F1 (Broadwell) patch is left untouched |
| TurboEdge DXE/PEI driver and `TECF` parameter block written into the image | **Persistent image modification** | The driver programs the parameters at every boot; flashing back the official image reverts it |
| 13G / 12G / 11G: `NvmExpressDxe` insertion | **Persistent image modification** | The stock BIOS does not support booting from arbitrary NVMe; on 13G it can be used together with the unlock/undervolt; on 12G/11G it is for NVMe boot only and unrelated to the unlock; flashing back the official image reverts it |
| POST banner rename (`--brand`, on by default) | **Persistent image modification** | Equal-length in-place change of `PowerEdge` to `TurboEdge` in the model line of the platform table `DpiPlatformIdPei`; `--no-brand` disables it; flashing back the official image reverts it |
| FIVR voltage offsets, fixed VCCIN, SVID masking, uncore window, Turbo Ratio MSR settings | **Volatile runtime hardware state** | Written to mailbox/MSR, cleared on reboot/reset; re-applied from the parameter block by the driver/PEIM on every boot |
| OC lock (MSR 0x194 bit 20) | **Held until reset** | Once set, blocks further multiplier/voltage programming in the current boot session; cleared on reset, reboot to retry |

**Persistence summary:** the only permanent microcode-prerequisite modification required for Turbo Unlock is the removal of the Haswell-EP microcode family and the corresponding FIT repair. Driver injection, the parameter block, NVMe driver insertion and POST branding are also persistent contents of the modified BIOS image. All these image modifications are reverted by restoring the official BIOS image. FIVR, VCCIN, SVID, Uncore and Turbo Ratio settings are volatile runtime hardware state and are re-applied by the driver or PEIM on each boot; OC_LOCK remains set until reset.

The FIVR "bug" (SVID telemetry masking) only takes effect at VCCIN **1800 mV**; other VCCIN values require a **full power-off** to take effect — a warm reboot does not work.

### 5.2 Three Recovery Paths (Independent Mechanisms — Do Not Conflate Them)

```text
                      Modified 13G BIOS image
                       │
        ┌──────────────┼────────────────────────┐
        ▼              ▼                        ▼
 E5 v4 emergency   iDRAC BIOS Recovery      SPI programmer + original
 boot              (13G official recovery   backup
 (Broadwell 406F1  path; accepts only       (reflash the original
  microcode kept    official images)         image backup offline)
  + driver skips
  CPUID check)
```

| Operation | Result |
|---|---|
| Modified image + **iDRAC Normal Firmware Update** | Normal Dell firmware validation rejects it |
| Official image + **iDRAC BIOS Recovery** (Dell 13G) | Available; accepts only official images and can restore the official BIOS |
| Modified image + external SPI programmer | Available; flash the raw image offline per Chapter 10 |
| Original image backup + external SPI programmer | Available; restore the original backup offline |

1. **E5 v4 emergency boot recovery (established mechanism)**
   1. The modified 13G BIOS removes the Haswell-EP microcode family: CPUID `306F2/F3/F4`.
   2. The Broadwell microcode family (including CPUID `406F1`) is preserved.
   3. The TurboEdge driver checks CPUID before executing the unlock sequence.
   4. Therefore an E5 v4 processor does not execute the Haswell-EP unlock path.
   5. Install a supported E5 v4 processor and the system can boot under the modified firmware.
   6. Once booted, use it to flash back the official BIOS image, or to reconfigure the modification (for example, lower the undervolt parameters and reflash).

   This applies to scenarios such as an excessive undervolt causing a crash, and is limited to the 13G implementation described in this document; **it is not a generic recovery solution for arbitrary motherboard or firmware failures**.

2. **Dell 13G iDRAC BIOS Recovery (official BIOS recovery)**
   Dell PowerEdge 13G provides the **iDRAC BIOS Recovery** path through iDRAC out-of-band management; it accepts only official BIOS images and can be used to reflash the latest official BIOS for recovery/brick rescue. It is a different operation from **iDRAC Normal Firmware Update** (normal update rejects modified images): the fact that a modified image cannot pass the normal firmware update validation **does not mean iDRAC BIOS Recovery is unavailable**, nor does it mean a modified image can be uploaded through normal update. Distinguish:
   * **iDRAC Normal Firmware Update**: rejects modified images (normal Dell firmware validation fails);
   * **iDRAC BIOS Recovery**: available, accepts only official images, restores the official BIOS;
   * **External SPI programmer**: an independent route that can install the modified raw image or restore the original backup (see below).

3. **SPI programmer (independent route)**
   Flash offline with an external SPI programmer: remove the motherboard, locate the BIOS chip on the back (SOP-16 package), and flash with CH341A + clip. It can install the modified **raw image** or restore the original firmware from the original image backup. This is the third route, mutually independent of iDRAC BIOS Recovery and E5 v4 emergency boot.

## 6. Back Up the Original Firmware

Before any modification or flashing:

1. **Keep the original official package and the extracted original image**: do not overwrite the original files; place the backup on separate storage media.
2. **Preferably keep a full original image read from the chip**: the R730 image in the hardware validation was built from that machine's own chip readout and preserves NVRAM settings. A chip readout file can be fed directly to `dellimg` as input for incremental modification (`dellimg` identifies it by content). The example below is for Bash (Linux / Git Bash):
   ```bash
   d=tools/dellimg/target/release/dellimg        # add .exe on Windows
   $d R730_CHIP_READOUT.BIN --ffs my.ffs --no-brand --out modded.bin && $d verify modded.bin
   ```
   (This is just an example: replace `my.ffs` with the driver FFS obtained in Chapter 7; `--no-brand` keeps the original POST banner.)
3. **Confirm that the backup is readable and intact**; store the original backup and the modified images separately, and record the corresponding model and BIOS version.

> The SPI programmer recovery route relies on this original backup; do not continue modifying without a backup.

## 7. Obtain or Build the Driver Artifacts

The driver itself has no command line: the configuration is a 336-byte parameter block (`TECF` v7, with checksum, 8 socket slots) read back at boot; a corrupted block turns the driver into a no-op. The old v6 dual-socket driver (96-byte block) is still supported and displayed by `tune`/`params`.

Prebuilt Release artifacts can be used directly; only custom compilation or reproducing builds from source requires a Rust toolchain. Distinguish three cases:

* **Prebuilt `dellimg` executable**: download the zip for your platform from the GitHub Release and extract it;
* **Prebuilt default FFS driver**: download the ready-made `turboedge-dxe.ffs` (and optional `turboedge-pei.ffs`) from the GitHub Release;
* **Custom driver / parameterized FFS**: use `tune` to rewrite the `TECF` parameter block on the downloaded FFS template (no compiler needed), or `bake` to compile a new driver from source (requires a Rust toolchain).

### 7.1 Download Prebuilt Release Assets

The current Release is [v0.2.0](https://github.com/physicsdolphin/E5V3-TurboEdge-unlocker/releases/tag/v0.2.0). Published assets include:

| Asset | Purpose |
|---|---|
| `dellimg-x86_64-pc-windows-msvc.zip` | Windows `dellimg.exe` |
| `dellimg-x86_64-unknown-linux-musl.zip` | Linux `dellimg` |
| `turboedge-dxe.efi`, `turboedge-dxe.ffs` | Default DXE driver (**hardware-validated R630 baseline preset**) |
| `turboedge-pei.efi`, `turboedge-pei.ffs` | Optional IA32 PEI module (non-Dell boards / S3-resume coverage) |
| `turboedge.efi` | UEFI runtime tool: same-volume `\turbo-unlock.ini` full multi-socket execution + OS chainload; Shell diagnostics and CLI tuning |
| `turbo-unlock.ini` | Same-volume root INI template |
| `SHA256SUMS.txt` | SHA-256 of all release assets |

The v0.2.0 assets were rebuilt and re-uploaded in place to include the 18-channel `bins` fix; use the currently published assets, not obsolete v0.1.0 checksums or artifacts. **SHA-256 verification is required:** check downloaded files against `SHA256SUMS.txt` in the release before use; do not use artifacts whose hash does not match.

**Note on the `dist/` directory:** the repository does not commit a `dist/` directory (`.gitignore` excludes `*.efi`, `*.ffs`, `*.bin`). `dist/` is only a local working/build directory; you can create it to hold downloaded or built artifacts, or replace `dist/` in the examples below with your actual path.

**Windows PowerShell (download, extract and verify):**

```powershell
New-Item -ItemType Directory -Force .\dist | Out-Null

Invoke-WebRequest -Uri "https://github.com/physicsdolphin/E5V3-TurboEdge-unlocker/releases/download/v0.2.0/SHA256SUMS.txt" -OutFile .\dist\SHA256SUMS.txt
Invoke-WebRequest -Uri "https://github.com/physicsdolphin/E5V3-TurboEdge-unlocker/releases/download/v0.2.0/dellimg-x86_64-pc-windows-msvc.zip" -OutFile .\dist\dellimg-x86_64-pc-windows-msvc.zip
Invoke-WebRequest -Uri "https://github.com/physicsdolphin/E5V3-TurboEdge-unlocker/releases/download/v0.2.0/turboedge-dxe.ffs" -OutFile .\dist\turboedge-dxe.ffs

Expand-Archive .\dist\dellimg-x86_64-pc-windows-msvc.zip -DestinationPath .\dist -Force
# yields .\dist\dellimg.exe

# Verify SHA-256 against SHA256SUMS.txt
$sums = Get-Content .\dist\SHA256SUMS.txt
foreach ($f in @("dellimg-x86_64-pc-windows-msvc.zip", "turboedge-dxe.ffs")) {
    $expected = ($sums | Where-Object { $_ -match " $([regex]::Escape($f))$" }).Split()[0]
    $actual = (Get-FileHash ".\dist\$f" -Algorithm SHA256).Hash.ToLower()
    if ($actual -ne $expected) { throw "SHA-256 mismatch: $f" }
}
```

**Linux (Bash, download, extract and verify):**

```bash
mkdir -p dist && cd dist
base=https://github.com/physicsdolphin/E5V3-TurboEdge-unlocker/releases/download/v0.2.0
curl -LO "$base/SHA256SUMS.txt"
curl -LO "$base/dellimg-x86_64-unknown-linux-musl.zip"
curl -LO "$base/turboedge-dxe.ffs"
unzip dellimg-x86_64-unknown-linux-musl.zip
chmod +x dellimg
grep -E ' (dellimg-x86_64-unknown-linux-musl\.zip|turboedge-dxe\.ffs)$' SHA256SUMS.txt | sha256sum -c -
```

**Release asset SHA-256 (matches `SHA256SUMS.txt` in the Release):**

| File | sha256 |
|---|---|
| `dellimg-x86_64-pc-windows-msvc.zip` | `94d4d4ed2c6f5e31fbd5961aa8965079bc2e94cf4bb5bc9d4d9a25adec9c675b` |
| `dellimg-x86_64-unknown-linux-musl.zip` | `ae3ea57d7f9e417ce93111a42dcb5a0b3703f222eb29ec61a457e984ba411e0d` |
| `turboedge-dxe.efi` | `610cb25324696e99b7ee646fc5c18072c7587eb5d30abd298ba98b35b553d5be` |
| `turboedge-dxe.ffs` | `28dc05a1bd7069d029e167fbbab3f4480c1ca4c1f26534436c13186f52e12b74` |
| `turboedge.efi` | `4e2dc71f2632bccec56494337a7d60d3f6e7ea9fc1cfc7a9d7fd9089dddfe9bd` |
| `turboedge-pei.efi` | `75ea708521fb7f845133b3a26dc22d4686391088d758b2be053914e5003f7dd1` |
| `turboedge-pei.ffs` | `457ab9eee1edcf6c776e9d70f88a5674fd8dc7056556c62ef20f41c5e1d138fd` |
| `turbo-unlock.ini` | `8aa642ebeb423996b6a4bed3895ef70f26f6634699654edcbde0186cc4e74735` |

Identical source always yields identical bytes; a driver with other parameters differs by exactly the parameter block + an 8-byte timestamp. The prebuilt `turboedge-dxe.ffs` carries only the default R630 parameters; for custom parameters use `tune` (no compiler) or `bake` in Section 7.3.

### 7.2 Build from Source (Optional)

Requires a Rust toolchain (`cargo` / `rustup`). Run the following Bash commands (Linux / Git Bash; on Windows use Git Bash or the corresponding PowerShell commands) from the repository root:

```bash
# Host unit tests: 43 in turboedge-core, 38 in dellimg
cargo xt
cargo test --manifest-path tools/dellimg/Cargo.toml

# Build the UEFI front ends (aliases in .cargo/config.toml); builds are reproducible
cargo uefi          # target/x86_64-unknown-uefi/release/turboedge-dxe.efi + turboedge-efi.efi
rustup target add i686-unknown-uefi
cargo pei           # target/i686-unknown-uefi/release/turboedge-pei.efi (IA32 PEIM, for non-Dell boards)

# Build the image tool
cargo build --release --manifest-path tools/dellimg/Cargo.toml
d=tools/dellimg/target/release/dellimg            # add .exe on Windows
```

When building the driver, `bake` uses an isolated `target/bake` directory, so the parameter environment never pollutes the shared cache; identical source always yields identical bytes (`/Brepro`).

### 7.3 Build with Parameters or Rewrite the Parameter Block

The driver (DXE and PEI) uses the same parameter syntax and defaults; there are two equivalent ways to produce a parameterized FFS (`dist/` in the examples below means the local working directory created in Section 7.1):

```bash
$d bake dist/turboedge-dxe.ffs                    # default = hardware-validated R630 preset
$d bake my-driver.ffs -- core -50 cache -30 vccin 1850 uncore 12 33 beep low
$d tune dist/turboedge-dxe.ffs my-driver.ffs -- core -50 cache -30 vccin 1850 uncore 12 33
```

* `bake`: compiles TurboEdge DXE with parameters and packs it into an FFS (requires the repository source; produces a v7 parameter block / 8 socket slots). `--repo <dir>` specifies the source repository location (defaults to searching upward from the current directory).
* `tune`: does not need a compiler; reads the template FFS and rewrites only the `TECF` parameter block and its checksum, with everything else byte-identical to the `bake` output. A v7 template is written back as v7 (336 bytes, 8 sockets); an old v6 dual-socket template (its 96-byte section cannot hold 336 bytes) is written back as v6 and rejects `cpu3`..`cpu8` — use `bake` to create a new driver for 8-socket parameters.
* `dellimg params <file>` shows the parameters currently carried by any driver/image.

Common parameter examples (for the full parameter table, value ranges, and `TURBOEDGE_*` environment variables, see [dellimg.en.md](dellimg.en.md)):

```bash
# Reproduce the validation machine's configuration (per-core-count turbo bins + independent per-socket uncore + beep)
$d tune dist/turboedge-dxe.ffs my.ffs -- \
    bins 37,37,36,36,35,35 bins2 34,34,33,33,32,32 uncore 30 30 uncore2 10 35 beep low

# 4-way R930 / 8-way boards: per-socket parameters (by default all mirror socket 1)
$d tune dist/turboedge-dxe.ffs r930.ffs -- \
    bins 36,35,34,33,32,31,30,29,28 bins2 34,33,32,31,30 core2 -40 cpu4 off cpu8 custom core8 -20 uncore8 12 33

# Non-Dell X99: PEI module (optional, covers S3 resume; the DXE artifact is also usable, for UEFITool injection into the DXE volume)
$d bake --pei dist/turboedge-pei.ffs
$d bake --pei dist/turboedge-pei.ffs -- core -50 uncore 12 33
$d tune dist/turboedge-pei.ffs pei.ffs -- core -50 uncore 12 33
$d params dist/turboedge-pei.ffs
```

Parameter semantics rules (see [dellimg.en.md](dellimg.en.md) for details):

* Knobs without a socket number apply to socket 1; knobs with a socket number (`core3`, `turbo5`…, socket numbers 2..8) apply only to that socket and imply `custom` for that socket.
* Sockets not individually addressed **mirror socket 1** (`cpu2..cpu8` default to `same`); which sockets are actually populated on the board is determined by driver enumeration at boot — on a 2-socket machine, slots 3..8 are naturally idle.
* Knobs not mentioned keep the template value (`tune`) or the default value (`bake`); out-of-range values are always rejected, never clamped.
* The same parameter set is also the `TURBOEDGE_*` environment variables for `cargo dxe` / `cargo pei` / `dellimg bake`; `dellimg params` prints the exact set.
* Defaults (hardware-validated R630 preset): `core` = −25 mV, `cache` / `sa` = 0, `vccin` = 1800 mV, `svid` = on, `uncore` / `ratio` / `ring` / `bins` unset, `cpu2..cpu8` = same, `turbo` / `lock` = on / on, `beep` = off.

**Note on the PEI artifact:** PEI and DXE use the same parameter syntax and `TECF` v7 block format, but they are two independent artifacts, each `bake`d/`tune`d on its own (the FFS container and target differ; a parameter block cannot be moved directly from a DXE artifact to a PEI artifact). `bake --pei` compiles `turboedge-pei` (`i686-unknown-uefi`, requiring `rustup target add i686-unknown-uefi` first) and packs it into a PEIM FFS (type `0x06`); `pack` wraps a DXE driver FFS (type `0x07`, DEPEX only MP Services), and `pack-pei` wraps a PEIM FFS (type `0x06`, PEI depex is the OR of two MP-services PPIs). `tune` also applies to PEIM templates (type-agnostic, located via `TECF`).

## 8. Modify the BIOS Image

### 8.1 Pre-Modification Checklist

* Model/generation, CPU, and CPUID confirmed to match Chapters 2 and 3;
* Chapter 5 recovery paths read;
* Chapter 6 original firmware backup completed;
* Driver artifacts obtained or built and parameters confirmed (default preset or custom `tune` result);
* Understood that the modified image cannot pass an **iDRAC Normal Firmware Update** / the normal Dell firmware update process, so installing the modified image is done via an external SPI programmer (Chapter 10).

### 8.2 13G + E5 v3 Modification Flow

```text
Official Dell package / .hdr / chip readout image
        │
        │  dellimg <input> --out <out.bin> [--nvme N] --ffs <driver.ffs>
        │      ├─ --fit-patch: erase 306F2/F3/F4 microcode and repair FIT (implied by --ffs on 13G)
        │      ├─ --ffs: insert TurboEdge DXE (default volume 2; automatically tries other volumes if it does not fit)
        │      ├─ --nvme N: insert NvmExpressDxe variant (any existing NvmExpressDxe is removed first)
        │      └─ --brand / --no-brand: rename the model line in the POST banner (on by default)
        ▼
   Recompress / repair checksums / write back the raw image
        │  dellimg verify <out.bin>
        ▼
   PASS → flash per Chapter 10
```

The stock 13G BIOS does not support booting from arbitrary NVMe drives; the `--nvme` option below can be used alone (adds only the NVMe driver, no unlock involved) or together with the `--ffs` unlock driver. `--nvme` uses variant `5` by default (`4` for 12G/11G).

The Bash examples below apply to Linux / Git Bash and assume `$d` points to `dellimg` (`tools/dellimg/target/release/dellimg` for a source build; the extracted `dellimg` when using the Release binary). A Windows PowerShell example is at the end of this section.

**R630 / R730 / R730xd (shares KM6P8 firmware with the validated image):**

```bash
$d BIOS_KM6P8_WN64_2.19.0.EXE --ffs dist/turboedge-dxe.ffs --out r630.bin
```

**R430 / R530 / T430 (example also inserting the NVMe driver into volume 1):**

```bash
$d BIOS_PVDNH_WN64_2.19.0.EXE --nvme 5 --ffs dist/turboedge-dxe.ffs --ffs-fv 1 --out r430.bin
```

**R730 with NVMe driver also inserted (the stock BIOS does not support booting from arbitrary NVMe; can be done together with the unlock):**

```bash
$d BIOS_KM6P8_WN64_2.19.0.EXE --nvme 5 --ffs dist/turboedge-dxe.ffs --out r730.bin
```

**Using a custom-parameter driver (`tune` first, then inject):**

```bash
$d tune dist/turboedge-dxe.ffs my.ffs -- \
    bins 37,37,36,36,35,35 bins2 34,34,33,33,32,32 uncore 30 30 uncore2 10 35 beep low
$d BIOS_KM6P8_WN64_2.19.0.EXE --ffs my.ffs --out r730.bin && $d verify r730.bin
```

**4-way R930 / 8-way boards (example; multi-socket hardware validation on 4-way/8-way machines is not yet complete, and the v7 parameter block is only structurally tested):**

```bash
$d BIOS_R930_WN64_2.5.2.EXE --ffs r930.ffs --out r930.bin && $d verify r930.bin
```

**Incremental modification from a chip readout image (preserves NVRAM settings):**

```bash
$d R730_CHIP_READOUT.BIN --ffs my.ffs --no-brand --out modded.bin && $d verify modded.bin
```

**12G/11G NVMe boot only (no unlock/undervolt):**

```bash
$d BIOS_XXX_WN64_2.9.0.EXE --nvme 4 --out r720.bin && $d verify r720.bin
```

(`BIOS_XXX_WN64_2.9.0.EXE` is a placeholder example; replace it with the official package for the corresponding model; 12G/11G use `--nvme 4`, while the default 13G examples use `--nvme 5`. 13G + E5 v3 also supports `--nvme` insertion; the stock BIOS does not support booting from arbitrary NVMe.)

**`dellimg` transforms and behavior notes:**

* Inputs are identified by content: official `.exe` / `.BIN` / `payload/*.hdr` / `$RBU`-wrapped `.BIN` / raw images; with no transforms, the output = extraction result. An already-processed image can be fed back in for incremental operations (any order; step-by-step and single-shot execution are equivalent).
* `--nvme 5|4|small|min`: inserts the specified `NvmExpressDxe` variant; any existing `NvmExpressDxe` in the image is **removed first** and then inserted. See [tools/nvmexpressdxe/README.md](../tools/nvmexpressdxe/README.md) for variant differences.
* `--nvme-fv <N>` / `--ffs-fv <N>`: the volume that receives `--nvme` / `--ffs`. On 13G the defaults are `--nvme-fv 1` and `--ffs-fv 2`; on 13G, 1, 2, … are compressed DXE volumes and 0 is the outer FV; in 12G/11G EFIL images, 1, … are embedded DXE volumes (usually only volume 1 exists; `--ffs-fv` defaults to 1).
* `--ffs <path>`: inserts a driver FFS. When the image already contains a TurboEdge DXE, its parameters are listed first and it is replaced after confirmation (`--yes` skips the prompt; exit code `3` means an existing TurboEdge DXE was not replaced). On 13G this implies `--fit-patch`. `--ffs` explicitly rejects a PEIM (Dell images do not need a PEI module).
* `--fit-patch`: 13G: erases Haswell-EP family microcode (306F2 production + 306F3/F4 ES/QS) and repairs the FIT table (13G only; implied by `--ffs`). This is the only permanent microcode-prerequisite modification required for Turbo Unlock; driver injection, parameter block, NVMe insertion and POST branding are also persistent image modifications, all reverted by restoring the official image; the 406F1 patch is left untouched.
* `--brand` / `--no-brand`: in the platform table (`DpiPlatformIdPei`, the source of the POST banner model line string), `PowerEdge` → `TurboEdge`, equal-length in-place overwrite, **on by default**; `--no-brand` keeps it unchanged. Strings in any other module are never touched (including the ASCII "Dell UEFI PK PowerEdge" in the PK certificate).
* `--hdr-out <path>`: additionally writes a modified `$RBU` `.hdr` wrapper (original header + modified image + original tail); requires the input itself to have `$RBU` wrapping. **The Dell signature is invalidated — flash the raw image, do not expect the vendor update flow to accept the `.hdr`**.
* `--nvme-dir <dir>`: `NvmExpressDxe` variant directory (defaults to auto-discovery of `tools/nvmexpressdxe` in the current directory or on the path upward from the executable).
* `--yes`: do not prompt when replacing an existing TurboEdge DXE (script mode).
* `--extract`: explicitly no transforms (equivalent to omitting all transforms), extract only.
* `bake` / `tune` / `pack` / `pack-pei` / `params` / `info` / `verify`: full description and exit codes (`0` success, `1` error, `2` usage error, `3` existing TurboEdge DXE not replaced) are in [dellimg.en.md](dellimg.en.md).

**Volume placement and refill rules:**

* **13G**: a file goes into the volume you specify; if it does not fit in that volume, the next volume with space is tried automatically (the other compressed DXE volume, and failing that the outer FV), and this is noted in the output. Observed placement on 13G with the default parameters: `NvmExpressDxe_5` goes into volume 1 in 147 versions and volume 2 in 20 versions (volume 1 too small); the TurboEdge driver goes into volume 2 in 144 versions (the validated placement), volume 1 in 21 versions (volume 2 nearly full), and the outer volume in 2 versions (M630 2.1.5 and 2.18.1, where after placing the NVMe driver no compressed volume had space left).
* **12G/11G EFIL**: the modified DXE volume must be recompressed back into the original descriptor slot — the new compressed stream **must not be larger than** the old stream, and the remaining space in the slot is filled with `0xFF`; the total EFIL size, the `Efildr64` module size, and the trailing `0x20000`-byte boot block all remain unchanged. Measured stream slack across the whole series is 0x23ce..0x438a, and the minimum free space after modification is 0x356b0 (see [validation.en.md](validation.en.md)).
* **Idempotence**: repeated transforms are reported (`ALREADY DONE`) rather than redone — an identical `NvmExpressDxe`, an already-erased 306F2, or a byte-identical TurboEdge DXE all let the image pass through unchanged. An image **never** ends up with two TurboEdge DXEs. Doing the steps separately and doing them all at once produce the same image (in any order).

**Diagnostic commands:**

```bash
$d info r730.bin          # Image composition: architecture, volume layout, applied transforms, driver parameters; modifies nothing
$d info --tsv r730.bin    # Tab-separated format (header INFO_TSV_HEADER) for easier scripting
$d params r730.bin        # Parameters currently carried by the TurboEdge driver in the image
$d params my.ffs          # Parameters of a single driver FFS
```

**Windows PowerShell example (using the prebuilt `dellimg.exe` extracted in Section 7.1):**

```powershell
$d = ".\dist\dellimg.exe"

& $d BIOS_KM6P8_WN64_2.19.0.EXE `
    --ffs .\dist\turboedge-dxe.ffs `
    --out .\r730.bin

& $d verify .\r730.bin
& $d info .\r730.bin
& $d params .\r730.bin
```

In PowerShell, invoke the executable with `& $d`; the line-continuation character is a backtick (`` ` ``), not Bash's backslash. Do not copy Bash variable assignments or `\` continuations directly into PowerShell. Other transform options (`--nvme 5`, `--brand` / `--no-brand`, etc.) are the same as in the Bash examples.

### 8.3 Non-Dell X99 Boards (DXE and PEI Module Paths)

`turboedge-dxe.ffs` and `turboedge-pei.ffs` are both outside the Dell `dellimg` image pipeline and are aimed at **manually modified non-Dell boards** (X99 workstations, etc.). **The DXE driver approach also applies to non-Dell X99**: after `turboedge-dxe.ffs` is injected into the DXE volume, the DXE driver programs the parameters at normal boot (the same driver / parameter block / defaults as Dell 13G). `turboedge-pei.ffs` (IA32 PEIM) is an optional supplemental or alternative path: the DXE driver is dispatched only on normal boot, and after S3 wake the whole machine returns to the locked state; the PEIM runs in the PEI phase and re-applies the parameters on every boot (including S3 resume) — this is the approach discussed and verified in [v3x4 #9](https://github.com/freecableguy/v3x4/issues/9) (upstream uses S3TurboTool's PEI module + UEFITool injection), and it is also the single-socket user's "inject just one PEI module" usage in miyconst's guide.

1. **Prerequisite microcode handling**: as with X99 overclocking mods — remove the 306F2 microcode with a microcode tool (such as mmtool); otherwise the driver/module politely refuses per its preconditions (safe no-op).
2. **Inject the DXE driver (normal-boot approach)**: open the BIOS with UEFITool and insert `turboedge-dxe.ffs` into the DXE volume (the same DXE driver FFS as Dell 13G; non-Dell images do not go through the Dell image pipeline of `dellimg --ffs`, so inject manually with UEFITool). At normal boot the DXE driver programs the parameters; with DXE only, S3 resume does not re-dispatch DXE, and parameters after sleep/wake are re-applied on the next normal boot (reboot).
3. **Inject the PEI module (optional, covers S3 resume)**: use UEFITool to insert `turboedge-pei.ffs` into the PEI volume (Insert after any PEIM); if the PEI volume has no free space, you can also do Replace as is on an existing `PchS3Peim` (our module uses **its own GUID** and does not depend on the replacement slot; replacing makes the platform lose the real PCH S3 resume module, so prefer inserting). You can use DXE only, PEI only, or install both.
4. **PEI and DXE installed together**: there is no conflict with `turboedge-dxe.ffs` — PEI runs first, and DXE sees that OC lock is already set and skips automatically. When installing both artifacts, it is recommended to set `beep off` in the PEI version so one beep does not become two. If only the AMI anchor PPI is present and you want DXE to fill in the remaining sockets at normal boot, see the `lock off` note in the next item.
5. **Single-socket/multi-socket**: boards with the PI-spec MP-services PPI (`EE16160A-…`) program socket by socket per package, with the same capability as the DXE driver; boards with only the AMI variant PPI program only the first socket as the BSP — this is exactly the capability limit of the ser8989 PEI module. When DXE is needed to fill in the remaining sockets at normal boot, note that the DXE precondition check runs on the current BSP (the package containing socket 0): if PEI keeps the default `lock on` and has set OC_LOCK on socket 0, DXE fails its preconditions and skips entirely, so it will not fill in the remaining sockets; in that case set the PEI version to `lock off` (or configure it otherwise), and only then can DXE pass the preconditions and program socket by socket with the full v7 parameters.
6. **Dell does not need it**: Dell PowerEdge has no S3 (measured on R730, `powercfg /a` reports S1/S2/S3/hibernate/S0 low-power idle all as "The system firmware does not support this standby state"), so the Dell image pipeline does not inject the PEI module, and `dellimg --ffs` explicitly rejects PEIMs.
7. **Note**: an IA32 PEIM is not dispatched on firmware with a 64-bit PEI core (AMI firmware of the X99 era is almost always 32-bit PEI). Real-machine S3 validation still awaits community reports; the PEI build, FFS container, and parameter pipeline have been verified so far, but real-machine S3 wake has not.

## 9. Run `dellimg verify`

**Always run `dellimg verify` on the image you are about to flash before every flash** (Bash example, Linux / Git Bash):

```bash
$d verify r630.bin r430.bin
```

`verify` re-parses the finished image, performs checksum checks item by item, and outputs `PASS` / `FAIL`. Only proceed to flashing on `PASS`; do not flash on `FAIL`. Together with `info` and `params`, it confirms the image composition, applied transforms, and driver parameters:

```bash
$d info r630.bin
$d params r630.bin
```

`verify` is a pre-flash check and does not replace the original image backup in Chapter 6.

## 10. Flash the Modified Firmware

> **Before starting to flash, confirm once more that you have read the three recovery paths in Chapter 5, completed the original backup in Chapter 6, and obtained `verify` PASS in Chapter 9.** The recovery steps below are not merged into a generic procedure; choose the recovery path that matches the failure type.

* **13G (installing the modified BIOS image)**: you must remove the motherboard, locate the BIOS chip on the back (SOP-16 package), and flash the **raw image** (the `.bin` output of `--out`) offline with an external SPI programmer (CH341A + clip). The modified image cannot pass an **iDRAC Normal Firmware Update**'s Dell firmware validation, and the vendor online update flow will not accept it; installing the modified image does not use iDRAC update/recovery flows. **iDRAC BIOS Recovery** is an independent official recovery path that accepts only official BIOS images and restores the official BIOS (see Section 5.2); it cannot be used to flash a modified image. Do not use the `.hdr` generated by `--hdr-out` to flash through the vendor update flow (its Dell signature has been invalidated).
* **12G/11G**: likewise flash the modified **raw image** offline with an external SPI programmer; a `.hdr` written by `--hdr-out` no longer has a valid signature, so do not expect the vendor update flow to accept the `.hdr`.
* **Non-Dell X99 (DXE / PEI paths)**: follow Section 8.3 to inject `turboedge-dxe.ffs` into the DXE volume with UEFITool (normal-boot unlock) and/or inject `turboedge-pei.ffs` into the PEI volume (covers S3 resume), remove 306F2 with a microcode tool, and treat the resulting modified BIOS according to the normal BIOS flashing method for that board/community (this guide does not invent platform-specific flash commands).

## 11. First Boot and OS-Side Verification

1. **First boot**: if the parameter block sets a confirmation beep (`beep low` / `med` / `high`), one confirmation beep sounds after the unlock programming sequence succeeds (`off` is the default, silent). Note that when both artifacts (PEI + DXE) are installed, it is recommended to set `beep off` in the PEI version to avoid two beeps.
2. **Confirm the BIOS modification took effect**:
   * With the default `--brand` enabled, the POST banner model line shows `TurboEdge` instead of `PowerEdge` (`--no-brand` keeps it unchanged);
   * The system boots normally, with no anomalies such as a hang at "Loading BIOS Drivers".
3. **Confirm the hardware parameters in the OS**:
   * Under all-core load, confirm each core's ratio/frequency matches the configuration (the default unlock sets all active-core-count bins to the fused single-core maximum ratio; `bins`/`ratio`/`ring` take effect per the parameters);
   * If an uncore window is set, confirm the uncore/ring frequency stays within the window (it may downclock at idle);
   * Use monitoring tools to confirm Core/Cache/SA voltage offsets, VCCIN, and SVID behavior;
   * Example on the hardware validation machine: R730 dual E5-2643 v3 (BIOS 2.19.0), per-core-count turbo bins CPU1 37/37/36/36/35/35, CPU2 34/34/33/33/32/32, per-socket SVID masking + per-socket fixed VCCIN, independent per-socket uncore windows (one pinned at 30, the other 10..35 and still downclocking at idle), and a core voltage offset — all confirmed in the OS.
4. **UEFI runtime tool / `\turbo-unlock.ini` / OS chainload**: `turboedge.efi` (download from the Release, or use the local build output) runs in the UEFI Shell for runtime tuning and per-socket diagnostics, and can also be renamed to `\EFI\BOOT\BOOTX64.EFI` and started directly by firmware:
   * **Same-volume root `\turbo-unlock.ini`**: put `turboedge.efi` and the template [turbo-unlock.ini](turbo-unlock.ini) at the root of the same volume (USB root). Running `turboedge.efi` with no arguments (or `turboedge.efi apply` with no parameters) reads the file, programs every multi-socket setting in it, then chainloads the OS (`LoadImage/StartImage`) exactly in nv-uefi-unlocker order: pinned `chain_target` → firmware BootOrder (full volume prefix / bulk scan, short-form HD identity + tail nodes, short-form FILE searching every volume with our own last) → built-in candidates (Windows `bootmgfw`, Ubuntu/Fedora/Debian/Arch shim/grub, …) → generic `\EFI\BOOT\BOOTX64.EFI` on another volume (5-second any-key abort to the shell); once a target is selected there is no fallback to later candidates. Without the file it continues to chainload with no settings; a read/parse/value/duplicate-key error refuses the whole file (nothing written, no chainload, control returns to the firmware boot manager). Use `turboedge.efi info` for per-socket diagnostics.
   * **INI grammar**: UTF-8 (BOM accepted, UTF-16 BOM refused), CRLF/LF/CR, `#`/`;` comment lines, `key = value`; all parameters are supported: `core/cache/sa`, `vccin`, `svid`, `uncore`, `ratio`, `ring`, `bins`, `turbo`, `lock`, `beep`, plus `chainload`, `chain_target`, `chain_target_disk`. Bare keys cover all 8 socket slots (only present packages are programmed); `core2`, `uncore2`, `turbo2` suffixes or `[cpu1]`..`[cpu8]` sections target one socket. `svid = on` without an explicit `vccin` auto-selects 1800 mV (the immediate-effect FIVR-bug point); an explicit `vccin = none` does not auto-select and masks that socket's SVID bit off because there is no VCCIN command. Syntax/value/duplicate-key errors refuse the whole file (no hardware write); unknown keys warn and are ignored. `chainload = off` keeps the INI flow in the shell.
   * **Commands**: `turboedge.efi info` is diagnostics only; `turboedge.efi apply <params...>` programs from the command line only (no chainload); `turboedge.efi help` prints help. The parameter vocabulary is the same as `bake/tune` (see [dellimg.en.md](dellimg.en.md)).
   * **Validation status**: the INI parser has host unit tests; same-volume INI loading, precondition refusal and the `LoadImage/StartImage` chainload round trip were smoke-tested under QEMU/OVMF; real-machine validation is still pending (especially shell vs non-shell launch and multi-volume chainload targets).
5. **Runtime limitations**:
   * FIVR offsets are volatile (cleared on reboot); OC lock persists until reset; once the lock is set, a runtime tuner can no longer program ratios/voltage — reboot to retry.
   * The FIVR "bug" (SVID telemetry masking) only takes effect at VCCIN 1800 mV; other VCCIN values require a **full power-off** to take effect — a warm reboot does not work.
   * Restoring the official image reverts all persistent image modifications (microcode erase, driver/parameter block, NVMe driver, POST branding); volatile runtime state is re-applied by the driver/PEIM at boot.

## 12. Troubleshooting and Recovery

| Symptom / issue | Cause and action |
|---|---|
| Modified BIOS rejected by **iDRAC Normal Firmware Update** / the vendor online update flow | Expected behavior: a modified image cannot pass Dell's normal firmware signature validation. Installing a modified image requires disassembling the machine and flashing the raw image offline with an external SPI programmer; do not flash the `.hdr` (signature invalid). See Chapters 5 and 10 |
| Modified image cannot pass **iDRAC Normal Firmware Update**; want to restore the official BIOS | Dell 13G's **iDRAC BIOS Recovery** path is available and accepts only official BIOS images, so it can be used to reflash the latest official BIOS. This is a different matter from "a modified image cannot pass the normal firmware update validation". See Section 5.2 |
| Interrupted/failed flash or flashing the wrong image leaves the system unable to boot | Two independent routes: (1) reflash offline with the original image backup via an external SPI programmer; (2) on 13G, reflash the official BIOS via **iDRAC BIOS Recovery**. Neither is E5 v4 emergency boot; do not mix them up. See Section 5.2 |
| Excessive undervolt causes crashes or instability | Emergency plan: install an E5 **v4** CPU and the system boots normally — only the Haswell-EP family (306F2/F3/F4) microcode was erased, the v4 406F1 microcode is preserved as-is, and the injected driver checks CPUID and becomes a no-op on v4. Once booted, flash back the official image, or lower the undervolt parameters and reflash. See Section 5.2 and [faq.en.md](faq.en.md) |
| No unlock / ratios unchanged after flashing | Check: (1) whether the CPU is E5 v3 with CPUID 306F2/F3/F4 (v4 is refused); (2) whether `--ffs` was used to inject the driver (on 13G this implies `--fit-patch` erasing the Haswell-EP microcode); (3) whether the precondition check failed (`IA32_BIOS_SIGN_ID` microcode revision is not 0, or MSR 0x194 bit 20 is already set — OC lock persists until reset, so a reboot is required); (4) whether the parameter block is corrupted (a corrupted block turns the driver into a no-op; check with `$d params <file>`); (5) whether the parameters apply to the intended socket (a knob without a socket number applies to socket 1, and other sockets default to mirroring socket 1); (6) whether the image is `verify` PASS and the correct driver was injected. |
| Runtime tuner has no effect on ratios | OC lock (MSR 0x194 bit 20) is already set — it persists until reset; retry after a reboot. FIVR offsets are also cleared on reboot. |
| FIVR "bug" (SVID telemetry masking) has no effect | That bit only takes effect at VCCIN = 1800 mV; other VCCIN values require a full power-off (cold boot) to take effect — a warm reboot does not work. A socket with `svid on` whose `vccin` is not specified automatically gets the validated 1800 mV, unless its `vccin` is named explicitly. |
| Unlock lost after S3 wake on non-Dell boards | The DXE driver is dispatched only on normal boot, and the S3 resume path does not re-run DXE (PEI is not mandatory on non-Dell X99: the DXE approach works for normal boot). Inject `turboedge-pei.ffs` (IA32 PEIM) into the PEI volume to re-apply parameters on every boot (including resume). Note that a 64-bit PEI core silently skips IA32 PEIMs; real-machine S3 wake validation awaits community reports. See Section 8.3 and [faq.en.md](faq.en.md) |
| Do Dell machines need the PEI module? | No. Dell PowerEdge does not support S3 (measured on R730, `powercfg /a` reports "The system firmware does not support this standby state" for all sleep states); `dellimg --ffs` rejects PEIMs. |
| `dellimg --ffs` rejects the PEI module | Expected behavior: a PEIM belongs in the board's PEI volume and is injected manually with UEFITool on non-Dell boards; on non-Dell X99 you can also inject the DXE volume (`turboedge-dxe.ffs`) manually with UEFITool. Dell images do not need PEI. |
| `tune` rejects `cpu3`..`cpu8` | The template is an old v6 dual-socket block (96 bytes, 2 sockets), and the physical section cannot hold 336 bytes of v7; use `bake` to generate a new v7 driver (8 socket slots). The old v6 driver behaves the same as the new version on 2-socket machines. |
| Driver/NVMe placed in a "non-default volume" in a 13G image | Normal: when the specified volume does not have enough space, other volumes with space are tried automatically (the other compressed DXE volume, and failing that the outer FV), and this is noted in the output. See Section 8.2 and [validation.en.md](validation.en.md) for observed placement |
| Want to confirm whether a BIOS version has static differences | See Section 8 of [validation.en.md](validation.en.md): 105 versions have the same register references as R630 2.19.0; the module differences of the remaining 62 are listed item by item. Static fingerprints are not runtime traces and not hardware testing; for the first flash prefer 2.19.0 from R630/R730/R730xd or R430 |
| Are 4-way / 8-way machines validated? | The v7 parameter block and 8 socket slots are structurally tested; the older v6 dual-socket path was validated on R730 hardware, while the current v7 `GetProcessorInfo`/`StatusFlag` path needs re-validation with a correct 13G EPP PSU and healthy iDRAC; real-machine validation of multi-socket enumeration on 4-way/8-way machines is not yet complete. See Section 12 of [validation.en.md](validation.en.md) |
| My hardware/BIOS version is not in the validation list | Other than R730 (dual E5-2643 v3, BIOS 2.19.0) and R720 (12G, NVMe insertion image), and beyond the structural validation scope above, no hardware has been validated on real machines; check [validation.en.md](validation.en.md) and [faq.en.md](faq.en.md) first |

More questions (why microcode must be removed, DXE vs PEI, the VCCIN/SVID relationship, OC_LOCK semantics, NVMe insertion on 13G/12G/11G, why 12G/11G support only NVMe, etc.) are covered in [faq.en.md](faq.en.md); mechanism details are in [architecture.en.md](architecture.en.md); complete validation data and known limitations are in [validation.en.md](validation.en.md).
