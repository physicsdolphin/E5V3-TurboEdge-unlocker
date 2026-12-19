# E5V3-TurboEdge-unlocker

**All-core turbo unlock, FIVR/SVID undervolt and uncore tuning for Intel Xeon E5 v3 (Haswell-EP, CPUID 0x306F2) on Dell PowerEdge 13G servers — R430 / T430 / R630 / T630 / M630 / FC430 / FC630 / C4130 / C6320 and their siblings.**

Scope: **the unlock/undervolt is 13G + E5 v3 only**. The 12G (Rx20) and 11G (Rx10) images do not get the unlock — `dellimg` only inserts `NvmExpressDxe` into them (legacy BIOS with the EFIL UEFI compatibility layer, nothing overclocking-related).

A clean-room, fully source-owned Rust successor to the closed-source `ser8989` DXETurboHack driver distributed with S3TurboTool: the same hardware sequence (every mailbox payload matches the ones flashed on real hardware), none of the black boxes. The reverse-engineering report this code implements is [docs/ser8989-re.md](docs/ser8989-re.md).

## Status

* **Hardware-validated on two machines**:
  * Dell R630 (dual E5-2678 v3, BIOS 2.19.0) with the patched ser8989 driver this project was derived from — the original unlock sequence and the Dell-specific findings (early dispatch, ConOut hang, DEPEX) in [docs/ser8989-re.md](docs/ser8989-re.md).
  * Dell R730 (dual E5-2643 v3, BIOS 2.19.0, image built from the machine's own flash readout so its NVRAM settings survived) with the Rust `turboedge-dxe` driver: per-core-count turbo bins (37/37/36/36/35/35 on CPU1, 34/34/33/33/32/32 on CPU2), per-socket SVID disable + fixed VCCIN on one socket only, per-socket uncore windows (a pinned 30 and a 10..35 window that still throttles down at idle), and a core offset — all confirmed from the OS.
* **Structurally verified**: the complete pipeline was run over **every BIOS version Dell lists for the generation — 167 versions across the 7 product lines** ([below](#validation-across-the-13g-line-up)). The driver fits in every one of them and each one carries the firmware structures it depends on. Encodings are unit-tested against the hardware-validated payloads.
* **12G/11G EFI compatibility layer**: `dellimg` also supports the 12G (Rx20, 8 MiB LZMA) and 11G (Rx10, 4 MiB Tiano) legacy BIOS images with an `EFIL` UEFI compatibility layer. All **200 official BIOS versions** across 14 distinct 12G and 8 distinct 11G product lines contain the layer and its `DXEMain` DXE volume; `--nvme 4` inserts and verifies (raw + `.hdr`) in 200/200, and the R720/R420 2.9.0 outputs are byte-identical to the golden reference images ([below](#validation-across-the-12g-and-11g-line-up-efi-compatibility-layer)). This is static/structural validation, not a hardware test.
* **Not verified**: anything on hardware other than those two machines, and the BIOS versions whose firmware differs statically from the validated image (listed below).

## What is in the box

| component | what it is |
|---|---|
| `src/turboedge-core` | `no_std` protocol library: OC-mailbox commands, voltage/SVID encodings, MSR plans, precondition checks, and the `TECF` parameter block format — 23 unit tests aligned to hardware-validated builds. Linked into both front-ends; not deployed on its own |
| `src/turboedge-dxe` | UEFI boot-service driver, the FFS payload for BIOS injection. Dual-socket, **no ConOut by design**, MP-Services-only DEPEX; its configuration is a checked parameter block read back at boot |
| `src/turboedge-efi` | UEFI Shell application: runtime tuning and per-socket diagnostics from a USB stick |
| `tools/dellimg` | cross-platform Rust image pipeline, one binary: read the official package (Windows or Linux), extract 13G/12G/11G BIOS images, insert `NvmExpressDxe` / driver FFS files (including 12G/11G EFIL compatibility-layer DXE volumes), erase the 306F2 microcode and repair the FIT on 13G, write optional `$RBU` `.hdr` wrappers, pack FFS, report, verify, `bake`/`tune` — 24 unit tests |
| `tools/nvmexpressdxe` | `NvmExpressDxe` driver variants selectable through `dellimg --nvme` |

## How it works

Haswell-EP ships with an on-die base microcode ROM; the BIOS also loads a patch (306F2) from flash that — among other things — closes an overclocking mailbox hole. If the 306F2 patch is absent from flash/FIT, the CPU runs its base ROM microcode (`IA32_BIOS_SIGN_ID` reads 0), the OC mailbox (MSR 0x150) accepts voltage/ratio commands, and MSR 0x194 bit 20 (OC lock) has not been set by firmware. The driver reads each socket's max ratio from the mailbox, programs Core/Cache/SA voltage offsets, fixed VCCIN (± the SVID-telemetry "FIVR bug" bit), the uncore ratio window (MSR 0x620), replicates the max ratio into MSR 0x1AD/0x1AE with the activation semaphore on 0x1AF, then sets OC lock. Everything except the microcode removal is volatile and resets on reboot; the 306F2 deletion is the one permanent flash change and it is recoverable by reflashing stock.

## Quick start

```bash
# host-side unit tests: 23 in turboedge-core, 24 in dellimg
cargo xt
cargo test --manifest-path tools/dellimg/Cargo.toml

# build the UEFI front-ends (aliases in .cargo/config.toml); the builds are reproducible
cargo uefi          # target/x86_64-unknown-uefi/release/turboedge-dxe.efi + turboedge-efi.efi
cargo dxe           # or each front-end on its own (cargo efi)
# build the image tool; one command compiles the driver with the given parameters and wraps it
cargo build --release --manifest-path tools/dellimg/Cargo.toml
d=tools/dellimg/target/release/dellimg            # add .exe on Windows
$d bake dist/turboedge-dxe.ffs                    # defaults = the validated R630 preset
$d bake my-driver.ffs -- core -50 cache -30 vccin 1850 uncore 12 33 beep low

# official Dell package -> patched image -> verify (the firmware never leaves your machine)
$d BIOS_KM6P8_WN64_2.19.0.EXE --ffs dist/turboedge-dxe.ffs --out r630.bin                   # R630 / R730 / R730xd
$d BIOS_PVDNH_WN64_2.19.0.EXE --nvme 5 --ffs dist/turboedge-dxe.ffs --ffs-fv 1 --out r430.bin   # R430 / R530 / T430
$d verify r630.bin r430.bin
```

The other deliverables are the compiled PE images: `turboedge-dxe.efi` (the bare driver, also loadable from the UEFI Shell with `load`) and `turboedge.efi` (the Shell application). `dist/` holds the default build:

| file | sha256 |
|---|---|
| `turboedge-dxe.efi` | `adca93c91b3ee92d3ac5007c6add036123b21e65827ad7cfc1578e20e1ecc709` |
| `turboedge-dxe.ffs` | `5a9a090b067199836cb1f104e581d01e315550a5e695167a3dc92254eb5438ab` |
| `turboedge.efi` | `e973878320bd78abde439d4252583589cb04df601959d1b665430b330f534881` |

Identical sources give identical bytes (`/Brepro`: the PE time stamp is a content hash), so a rebuilt default driver must reproduce these hashes. A driver built with other parameters differs in exactly its 96-byte parameter block and 8 bytes of that time stamp.

### Driver parameters

The driver has no command line. Its configuration is a 96-byte parameter block (`TECF`, in its own `.tepara` section, with a checksum) that the driver reads back at boot: the block is the **only** place the values live — the code does not depend on them. A damaged block (failed checksum) makes the driver a no-op instead of applying unknown values.

There are two ways to get an FFS with the parameters you want, and they give the same driver:

```bash
# 1. bake: compile with the parameters on the command line
$d bake my-driver.ffs -- core -50 cache -30 vccin 1850 uncore 12 33

# 2. tune: rewrite the parameter block of any built driver (default or baked) — no compiler needed
$d tune dist/turboedge-dxe.ffs my-driver.ffs -- core -50 cache -30 vccin 1850 uncore 12 33
```

`tune` changes the 96 bytes of the block and its checksum, nothing else: the result differs from `bake` only in 8 bytes of content-keyed linker time stamp that firmware never reads. Start from the default build, or from a tuned one to move on from there (`dellimg params <file>` shows what a driver or image currently carries).

| parameter | meaning |
|---|---|
| `core`, `cache`, `sa` `<mV>` | FIVR voltage offsets, −1000…1000 (0 = leave alone) |
| `vccin` `<mV\|none>` | fixed VCCIN, 1000…2500 |
| `svid` `[1\|2]` `on\|off` | the SVID-telemetry "FIVR bug" bit, one per socket; rides on that socket's VCCIN command — `svid on` gives a socket without a VCCIN the validated 1800 mV unless its `vccin` is named |
| `uncore` `<min> <max>\|none` | uncore ratio window, 8…63 (MSR 0x620); the hardware clamps what it does not like |
| `cpu2` `same\|off\|custom` | second socket: same as the first / untouched / its own values |
| `core2`, `cache2`, `sa2`, `vccin2`, `uncore2` | the second socket's own values (implies `cpu2 custom`) |
| `ratio` `[1\|2]` `<n\|none>` | all-core ratio to request instead of the fused single-core maximum (8…120): the value written to the mailbox request byte and to every bin of MSR 0x1AD/0x1AE/0x1AF. `ratio` with no number of cores = the fused maximum (the unlock as ser8989 does it) |
| `ring` `[1\|2]` `<n\|none>` | ring / cache ratio of the cache-domain mailbox request (8…120), same default |
| `bins` `[1\|2]` `<list\|none>` | per-active-core-count ratios, 1C through 18C: 1..=18 comma-separated values in one token (e.g. `bins 36,35,34,32`), trailing bins inherit the last value, 0 = the `ratio` / fused default. Written to the 18 byte lanes of MSR 0x1AD (1–8C), 0x1AE (9–16C) and 0x1AF (17–18C + the activation semaphore) |
| `turbo` `[1\|2]` `on\|off` | the all-core unlock (MSR 0x1AD/0x1AE/0x1AF), one switch per socket |
| `lock` `[1\|2]` `on\|off` | lock the overrides (MSR 0x194 bit 20) once programmed, one switch per socket |
| `beep` `off\|low\|med\|high` | one confirmation tone |

A knob without a `2` applies to both sockets while `cpu2` is `same`. Unlisted knobs keep the value they had (`bake` starts from the defaults, `tune` from the template); anything out of range is refused.

The same parameters are environment variables for `cargo dxe` — `TURBOEDGE_CORE_MV`, `TURBOEDGE_CACHE_MV`, `TURBOEDGE_SA_MV`, `TURBOEDGE_VCCIN_MV`, `TURBOEDGE_SVID`, `TURBOEDGE_UNCORE_MIN`, `TURBOEDGE_UNCORE_MAX`, `TURBOEDGE_CPU2`, then for `TURBOEDGE_CPU2=custom` `TURBOEDGE_CPU2_CORE_MV`, `TURBOEDGE_CPU2_CACHE_MV`, `TURBOEDGE_CPU2_SA_MV`, `TURBOEDGE_CPU2_VCCIN_MV`, `TURBOEDGE_CPU2_UNCORE_MIN`, `TURBOEDGE_CPU2_UNCORE_MAX`, and `TURBOEDGE_TURBO`, `TURBOEDGE_TURBO2`, `TURBOEDGE_OC_LOCK`, `TURBOEDGE_OC_LOCK2` (`all` follows the first socket), `TURBOEDGE_BEEP`; `dellimg params` prints the exact set a driver was built with. `bake` is that, in one command.

### `dellimg`

| argument | effect |
|---|---|
| `<package.exe \| package.BIN \| payload.hdr \| image.bin> --out <file>` | read the BIOS image out of the official Dell Update Package for Windows (`.exe`) or Linux (`.BIN`), the `payload/*.hdr` it contains, or a raw 4/8/16 MB image — recognised by content, never by name. Without a transform the output is the extracted image, byte for byte |
| `--nvme 5\|4\|small\|min` | put that `NvmExpressDxe` variant into `--nvme-fv`; any `NvmExpressDxe` already in the image is removed, wherever it lives |
| `--nvme-fv <N>` | volume receiving `--nvme` (default 1). On 13G images `1`/`2` are the compressed DXE volumes and `0` the outer FV; on 12G/11G EFIL images `1..` are the embedded DXE volumes (normally just `1`) |
| `--ffs <path>` | insert a driver FFS into `--ffs-fv` (13G: after the last DXE driver; 12G/11G EFIL: at the free-space start after existing files). A TurboEdge DXE already in the image is listed with its parameters and replaced only after a prompt |
| `--ffs-fv <N>` | volume receiving `--ffs` (default 2 on 13G, 1 on 12G/11G EFIL images) |
| `--fit-patch` | erase the 306F2 microcode and repair the FIT on 13G images; implied by `--ffs` (rejected explicitly on EFIL images) |
| `--brand` / `--no-brand` | the POST banner's model line changes `PowerEdge` to `TurboEdge` — same length, rewritten in place, **on by default**. The strings live in `DpiPlatformIdPei`, a raw uncompressed platform table behind the microcode; they are the only plain-text `PowerEdge` outside the compressed volumes, so the patch touches exactly those bytes (UTF-16 only — the PK certificate stores ASCII and cannot match), no volume is recompressed for it, and the splash logo is an image no string replace can reach |
| `--hdr-out <path>` | also write the modified `$RBU` `.hdr` wrapper (original 0x54-byte header + modified image + original trailer). Needs an input package/`.hdr` carrying a `$RBU` wrapper; Dell's `.hdr` signature is no longer valid, so flash the raw image (or use a programmer) |
| `--yes` | answer the overwrite prompt with yes (for scripts); a declined or unanswered prompt writes nothing and exits with code 3 |
| `--nvme-dir <dir>` | where the `NvmExpressDxe*.ffs` variants are (default: next to the tool) |
| `bake <out.ffs> [-- <parameters...>]` | compile the TurboEdge DXE with these parameters and wrap it (needs the sources; `--repo <dir>` when not run inside them) |
| `tune <template.ffs> <out.ffs> [-- <parameters...>]` | the same without a compiler: rewrite the parameter block of a built driver |
| `pack <in.efi> <out.ffs>` | wrap a PE driver in the FFS container (MP-Services-only DEPEX) |
| `params <file>...` | print the TurboEdge parameters inside a driver (`.efi`/`.ffs`), package or image |
| `info [--tsv] <file>...` | what an image is made of: 13G volumes/FIT/microcodes or 12G/11G EFIL descriptors/DXEMain volume, free space, checksums, boot block, the TurboEdge / NvmExpressDxe files found. Changes nothing |
| `verify <image>...` | re-parse images from disk: FFS checksums, every compressed stream (13G GUIDed-LZMA, 12G LZMA-alone, 11G Tiano), descriptor slots, boot block, microcodes/FIT on 13G, patch state. Exits non-zero on any defect |

Volumes are numbered by position: on 13G, `1` and `2` are the compressed DXE volumes and `0` is the outer firmware volume that holds them (uncompressed). On 12G (8 MB) and 11G (4 MB) images the BIOS is a legacy firmware with an `EFIL` UEFI compatibility layer; its descriptor table points at EfiLdr, DxeIpl/DxeCore and one embedded `DXEMain` DXE volume, numbered `1`. On 13G, a file goes into the volume asked for; when that one has no room it goes into the next one that has — the other compressed volume, then the outer FV — and a note says so. On 12G/11G the modified DXE volume is recompressed into its existing descriptor slot; the new stream must be no larger than the old one (the remainder of the slot is filled with `0xFF`), preserving EFIL total size, Efildr64 module sizes and the boot block.

**Incremental use.** An image that already went through `dellimg` can be fed back in for the next step, in any order; doing the steps one at a time gives the same image as doing them in one run. A transform that is already in effect is reported and leaves the image alone, and an image never ends up with two TurboEdge drivers:

```
--nvme 5: ALREADY DONE - the image already carries that identical driver (NvmExpressDxe_5.ffs) in FV2 @ 0xa3ace8; nothing changed
--ffs: NOTICE - this image already contains a TurboEdge DXE:
  TurboEdgeDxe in FV2 @ 0xa35ee8 (4706 bytes, sha256[..12] 6249a797b423)
    parameter block at PE+0x1000:
      CPU1: core -25 mV, cache 0 mV, SA 0 mV; VCCIN 1800 mV (SVID disable on); uncore untouched
      ...
--ffs: overwrite it with my-driver.ffs? [y/N]
--fit-patch: ALREADY DONE - the 306F2 microcode is absent and no FIT entry refers to it (erased by an earlier run, or never present); FIT untouched
```

`dellimg` is pure Rust end to end — no C toolchain and no external `lzma` binary — and writes the stock EDK2/Tiano stream shapes. 13G uses the hardware-validated GUIDed-LZMA settings (16 MiB dictionary, lc3/lp0/pb2, 64 fast bytes); 12G uses LZMA-alone with the 7-Zip `-mx=9`-normalized settings (273 fast bytes, 152 match cycles) that reproduce the R720/R420 golden images byte for byte; 11G uses the built-in Tiano/EFI 5-bit Huffman compressor. Every volume it recompresses is decoded again (independent decoder for LZMA; EDK2-compatible decoder for Tiano) and compared before it is written.

## Validation across the 13G line-up

Every BIOS version Dell still offers for the 13G Xeon E5 servers was downloaded from the support site and pushed through the pipeline (SHA-256 checked against the page): **167 versions, 1.0.x to 2.19.0** — R630/R730/R730xd (26), R430/R530/T430 (22), T630 (24), M630/FC630 (24), FC430 (22), C4130 (27), C6320 (22).

**What the driver needs from the firmware** (`dellimg info`, static):

| precondition | versions |
|---|---|
| outer firmware volume at 0x310000 with two compressed DXE volumes | 167 / 167 |
| `CpuMpDxe` present and producing the MP Services protocol the driver waits for | 167 / 167 |
| `CpuMpDxe` using MSR 0x1AD/0x1AE/0x1AF/0x8B and `PpmInitialize` MSR 0x194/0x1AD/0x1AE/0x1AF — the same register set as the validated image | 167 / 167 |
| 306F2 patch microcode present, with its FIT entry (15 revisions at 13 offsets) | 167 / 167 |
| no second 306F2 copy inside the DXE volumes that would defeat the erase | 167 / 167 |
| room for the 4706-byte driver | 167 / 167 |

**The complete pipeline** (`--nvme 5 --ffs turboedge-dxe.ffs`, 167 / 167): the output re-parses with every checksum intact (`verify` PASS); running the same transforms on the output again is a byte-for-byte no-op with every step reported as already done; and starting from the extracted `payload/*.hdr` instead of the `.exe` gives the identical image. Package reading was checked on the Linux packages too: 19 of them, three per product line, yield exactly the image of their Windows counterpart.

**Where the files land** with the default flags: `NvmExpressDxe_5` goes into volume 1 in 147 versions and into volume 2 in 20 (volume 1 too small); the TurboEdge driver goes into volume 2 — the validated placement — in 144 versions, into volume 1 in 21 (volume 2 nearly full) and into the outer volume in 2 (M630 2.1.5 and 2.18.1, where no compressed volume has room left once the NVMe driver is in).

**Differences from the validated image.** 105 versions use the driver's registers through exactly the same modules as R630 2.19.0. The other 62 differ only in the modules listed here:

* 35 versions (all 1.x, every product line): `PerformanceControlDxe` also references the ratio registers 0x1AD/0x1AE/0x1AF. Whether it runs before or after the driver, and whether it undoes the unlock, was not examined.
* 9 versions (2.0.1 – 2.4.2): `DellHiiSetup` references the uncore register 0x620 — only relevant with a driver built with an uncore window.
* 1 version (FC430 2.16.0): `PchSpiSmm` references 0x194.
* The rest is the opposite direction — modules that reference fewer of these registers than in 2.19.0 (`DellBdsDxe` in 57 versions, `DapcSmm` in 46).

The register references are a static fingerprint (the MSR index as an immediate next to a `wrmsr`/`rdmsr` in the same module), not a trace of what runs; and nothing in this section is a hardware test. For a first flash stay with 2.19.0 on an R630/R730/R730xd or R430, the images closest to the validated one.

## Validation across the 12G and 11G line-up (EFI compatibility layer)

Dell's 12G (Rx20, 8 MiB image) and 11G (Rx10, 4 MiB image) PowerEdge BIOSes are legacy firmware with a UEFI compatibility layer: an `EFIL` container holds an `Efildr64` loader module plus four `0x40`-byte descriptors — the raw `EfiLdr` PE, compressed DxeIpl and DxeCore PEs, and the compressed `DXEMain` DXE volume (12G: LZMA-alone; 11G: Tiano/EFI 5-bit Huffman). `dellimg` inserts `NvmExpressDxe` (or a driver FFS) at the free-space start of that DXE volume, recompresses the modified volume into the existing descriptor slot (the new stream must be no larger than the old one; the rest of the slot is filled with `0xFF`), patches only the descriptor's stored-size field, and preserves the EFIL total size, `Efildr64` module sizes and the last `0x20000`-byte boot block. `--hdr-out` writes the modified image back into the original `$RBU` wrapper; its Dell signature is no longer valid, so flash the raw image (programmer/SPI) rather than expecting the vendor update flow to accept the `.hdr`.

**Coverage**: every BIOS version Dell lists for the 14 distinct 12G products (**151 versions**, 1.0.4–2.9.0; R720xd shares R720 packages, XC720xd has no separate Dell BIOS entry) and the 8 distinct 11G products (**49 versions**, 1.0.5–6.6.0; PE VRTX uses the M520/M620/M820 blade packages): **200 packages, 123 unique images, 200/200 contain an EFIL layer with one `DXEMain` DXE volume.** There are no legacy-only images in this set.

| family | versions | unique images | EFIL + DXEMain | `--nvme 4` OK + verify raw/.hdr | stream margin (old − new) | smallest free after |
|---|---:|---:|---:|---:|---:|---:|
| 12G (Rx20, LZMA) | 151 | 91 | 151/151 | 151/151 | 0x23ce..0x3555 | 0x356b0 |
| 11G (Rx10, Tiano) | 49 | 32 | 49/49 | 49/49 | 0x2b6f..0x438a | 0x149238 |
| **total** | **200** | **123** | **200/200** | **200/200** | **0x23ce..0x438a** | **0x356b0** |

**Golden check**: R720 2.9.0 output SHA-256 is `68e3216906b43221e050a3ddcd7bc2e9e4f4b31a3d7021e62c0331a79d37a3f1` (exact golden; R620/T620 2.9.0 share the same input image and produce the same output); R420 2.9.0 output SHA-256 is `993915dd7682a9b2cfae4bae6a19ce460914e6636d5fa819fc8c5da9627b3d82` (exact golden; R320/R520 2.9.0 share it). The golden FFS offsets are preserved (R720 `0x7c57f0`, R420 `0x7c3610`). Re-running the same `--nvme 4` on the modified raw image reports `ALREADY DONE` and writes a byte-identical image.

**Variant sweep**: on the latest BIOS of each product line (14 unique images, 22 model entries) all four variants `5`, `4`, `small`, and `min` insert and `verify` PASS in every case: 56/56 unique-image variant runs and 88/88 model-variant rows.

## Safety notes

* Flashing carries brick risk. Keep a programmer (CH341A + clip) or a second known-good path before experimenting, and run `dellimg verify` on anything you are about to flash.
* FIVR offsets are volatile (cleared by reset); OC lock is sticky until reset. A runtime tuner that runs after the lock is set can no longer program ratios — reboot and retry.
* The FIVR "bug" (SVID telemetry disable) only engages at VCCIN 1800 mV; other VCCIN values apply after a **full power-off**, not a warm reboot.
* Dell PowerEdge does not suspend (S3), so the ser8989 S3-resume DEPEX path is intentionally absent.
* Requires E5 **v3** CPUs. v4 (Broadwell, 406F1) is not supported by the underlying hardware hole — the driver checks CPUID and refuses politely.

## Credits

* **ser8989 (Sergey Bakaev)** — the original S3TurboHack/DXETurboHack/RAWTurboHack driver and S3TurboTool v1.53. This project would not exist without his work; the behavior of his closed binaries was reverse-engineered for interoperability and documented in [docs/ser8989-re.md](docs/ser8989-re.md). No original code or binaries are distributed here.
* `freecableguy/v3x4` (GPL-3.0) — independent open-source Haswell-EP implementation; its public documentation of the same OC mailbox commands was consulted (documentation only, no code).
* The Win-Raid X99 community and the Huananzhi BIOS mod scene.

## License

MIT OR Apache-2.0 at your option. Dell firmware images and ser8989 binaries are **not** part of this repository — download the official package from support.dell.com and extract it locally with `dellimg`. The `NvmExpressDxe*.ffs` files under `tools/nvmexpressdxe/` are prebuilt driver files collected from existing firmware images (EDK2-derived `NvmExpressDxe` builds); they are the only binaries in the repository.
