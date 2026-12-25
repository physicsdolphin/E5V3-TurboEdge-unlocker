# dellimg Complete Parameter Reference

[中文](dellimg.md) | [English](dellimg.en.md) | [README](../README.md) | [README (EN)](../README.en.md)

`dellimg` is a single-binary image pipeline: it reads an official Dell update package (or a raw image / chip readout), extracts a 4/8/16 MiB BIOS image, applies transforms on demand (NVMe driver insertion, TurboEdge driver injection + 306F2/F3/F4 microcode erasure + FIT fix, POST banner rebranding), and writes out a verified image. This document is its complete parameter reference; for how it works see [architecture.md](architecture.en.md), for validation data see [validation.md](validation.en.md), for step-by-step instructions see [getting-started.md](getting-started.en.md), and for FAQ see [faq.md](faq.en.md).

This document matches the contents of `dellimg --help` (the help text is generated from the same specification).

## Command overview

```
dellimg <package.exe|package.BIN|payload.hdr|image.bin> --out <out.bin> [transforms...]
dellimg bake [--pei] <out.ffs> [--repo <dir>] [--] <parameters...>
dellimg tune <template.ffs> <out.ffs> [--] <parameters...>
dellimg servicetag <image.bin> <TAG> --out <out.bin>
dellimg pack <in.efi> <out.ffs>
dellimg pack-pei <in.efi> <out.ffs>
dellimg params <file>...
dellimg info [--tsv] <file>...
dellimg verify <image.bin>...
```

| Command | Purpose |
|---|---|
| `<input> --out <output>` | Extracts the image and applies transforms. Input is identified by **content** (not by extension): an official `.exe` installer package, `payload/*.hdr`, a `.BIN` with `$RBU` wrapper, or a raw image all work. With no transforms, output = extraction result. Already-processed images can be fed back for incremental operations (e.g., building from a chip readout, preserving NVRAM) |
| `bake` | Compiles TurboEdge DXE with parameters and packages it into FFS (requires repository sources; uses an isolated `target/bake` directory so the shared build cache is not polluted). Produces a v7 parameter block (8 socket slots). `--repo` specifies the source repository location (defaults to searching upward from the current directory). **`--pei`** (as the first argument) instead compiles `turboedge-pei` (`i686-unknown-uefi`, requires `rustup target add i686-unknown-uefi`) and packages it as a PEIM FFS (type `0x06`): same parameter set, same defaults, for injecting into the PEI volume of non-Dell boards with UEFITool (covers S3 resume / every boot; non-Dell X99 can likewise use the normal DXE artifact injected manually into the DXE volume) (PEI depex = `PUSH {PI-spec MP-services PPI} OR PUSH {AMI variant} END`). PEI and DXE use the same parameter syntax and `TECF` block format, but they are independent artifacts, each `bake`/`tune`d separately (a DXE artifact's parameter block cannot be used directly as a PEI artifact) |
| `tune` | No compiler needed: reads a template FFS and rewrites only the `TECF` parameter block and its checksum; everything else is byte-for-byte identical to what `bake` produces. A v7 template is written back as v7 (336 bytes, 8-way); an old v6 dual-socket template (its 96-byte section cannot hold 336) is written back as v6 and rejects `cpu3`..`cpu8` — use `bake` to build a new driver for 8-way parameters. Works for PEIM templates too (type-agnostic, located via `TECF`) |
| `servicetag` | Changes only the Dell ServiceTag in the image (7 letters/digits, folded to upper case): updates the live `ServiceTag` record in the two Dell NVRAM attribute stores (main + backup) the way the firmware does; every other byte is preserved. See “ServiceTag (`servicetag` subcommand)” below |
| `pack` | Packages a PE driver (`.efi`) into a DXE driver FFS container (type `0x07`, DEPEX = MP Services only) |
| `pack-pei` | Packages a PE module (`.efi`) into a PEIM FFS container (type `0x06`, PEI depex = OR of the two MP-services PPIs) |
| `params` | Shows the parameters carried by TurboEdge inside a driver (`.efi`/`.ffs`), installer package, or image (DXE and PEIM treated alike; honestly reports when there is no parameter block) |
| `info` | Reports the image composition (architecture, volume layout, transforms already applied, driver parameters) without changing anything; `--tsv` outputs tab-separated format (header `INFO_TSV_HEADER`) for script processing |
| `verify` | Re-parses the finished image, verifies checksums item by item, and outputs PASS/FAIL. **Always run before flashing** |

**Exit codes**: `0` success, `1` error, `2` usage error (prints help), `3` the image already contains a TurboEdge DXE and it was not replaced (answered no at the prompt).

## Image transform options

| Option | Description |
|---|---|
| `--nvme 5\|4\|small\|min` | Inserts the specified `NvmExpressDxe` variant; any existing `NvmExpressDxe` in the image is **removed first**, then inserted. Applies to 13G (stock BIOS does not support booting from arbitrary NVMe; can be combined with `--ffs` unlock) and 12G/11G EFIL images. For variant differences and compatible models see [tools/nvmexpressdxe/README.md](../tools/nvmexpressdxe/README.md) |
| `--nvme-fv <N>` | Volume that receives `--nvme` (default 1). 13G image: 1, 2, ... are compressed DXE volumes, 0 is the outer FV; 12G/11G EFIL image: 1, ... are embedded DXE volumes (usually only volume 1) |
| `--ffs <path>` | Inserts the driver FFS into `--ffs-fv` (into free space after existing files). If the image already contains a TurboEdge DXE: first lists its parameters, then replaces it after confirmation (`--yes` skips the prompt). On 13G this implies `--fit-patch`. **Passing a PEIM is rejected outright** — PEI modules belong in the board's PEI volume, injected with UEFITool; Dell images do not need it (Dell has no S3) |
| `--ffs-fv <N>` | Volume that receives `--ffs` (default 2 for 13G, 1 for EFIL) |
| `--fit-patch` | Erases Haswell-EP family microcode (306F2 production steppings + 306F3/F4 ES/QS steppings) + fixes the FIT table (13G only; implied by `--ffs`). This is the only permanent microcode-prerequisite modification required for Turbo Unlock; flashing the official image back reverts it. Driver injection, the parameter block, NVMe insertion and POST branding are also persistent image modifications and are reverted together by restoring the official image. The 406F1 (Broadwell) patch is left untouched — that is the mechanism for v4 emergency boot |
| `--brand` / `--no-brand` | In the platform table (`DpiPlatformIdPei`, the source of the string for the POST banner line — displayed on the same line as the BIOS version and iDRAC IP), `PowerEdge` → `TurboEdge`: equal-length in-place overwrite, **enabled by default**; `--no-brand` leaves it as-is. Strings in any other module are never touched (the ASCII "Dell UEFI PK PowerEdge" in the PK certificate is not touched either) |
| `--hdr-out <path>` | Additionally writes the modified `$RBU` `.hdr` wrapper (original header + modified image + original trailer). **The Dell signature becomes invalid** — flash the raw image, do not expect the vendor update process to accept the `.hdr`. Requires the input itself to have the `$RBU` wrapper |
| `--nvme-dir <dir>` | `NvmExpressDxe` variant directory. Auto-discovered by default: `tools/nvmexpressdxe` in the current directory or searching upward from the executable (i.e., the repository layout) |
| `--yes` | Do not ask again when replacing an existing TurboEdge DXE (script mode) |
| `--extract` | Explicitly no transforms (equivalent to omitting all transforms): extract only |

### Volume placement and backfill rules

* **13G**: The file goes into the volume you specify; if that volume cannot hold it, the next volume with free space is tried automatically (the other compressed DXE volume, then the outer FV as a last resort), and this is noted in the output.
* **12G/11G EFIL**: The modified DXE volume must be recompressed back into the original descriptor slot — the new compressed stream **must not be larger** than the old stream, and the remaining space in the slot is filled with `0xFF`; the total EFIL size, the `Efildr64` module size, and the trailing `0x20000`-byte boot block all remain unchanged. For measured headroom across the whole series see [validation.md](validation.en.md) section 7.2.
* **Idempotent**: Repeated transforms are reported (`ALREADY DONE`) rather than redone — an identical `NvmExpressDxe`, an already-erased 306F2, and a byte-identical TurboEdge DXE all let the image pass through unchanged. There will **never** be two TurboEdge DXEs in an image. Doing the steps separately or all at once produces the same image (in any order).

### ServiceTag (`servicetag` subcommand)

On 13G the BIOS setup variables (`ServiceTag`, `AssetTag`, passwords, `AesNi`, `SlpMarkerState`, ...) do not live in the DXE volumes but in two 0x20000-byte Dell NVRAM attribute stores: the main store @`0x870000` (all setup variables) and the backup @`0x890000` (the critical subset mirrored by `DellNvramAttributeSmm`). Each store is a 32-byte header followed by an append-only record sequence; a record has a 15-byte header whose 16-bit state word at `+5` marks liveness in bit 0 (`0xFFFF` live, `0xFFFE` superseded), then an ASCIIZ variable name and data. `ServiceTag` is a 7-character UTF-16LE string (16 bytes including the terminating NUL).

`dellimg servicetag <image.bin> <TAG> --out <out.bin>` edits both stores exactly the way the firmware updates a variable: clear bit 0 of the old live `ServiceTag` record's state word and append a new live record at the store tail (compacting inactive records first if the store is full). `TAG` must be 7 letters/digits (lowercase is folded to upper case); when both stores already hold it the command reports `ALREADY DONE` and the output is byte-identical to the input. The command touches **only** the ServiceTag records — not branding, microcode, DXE volumes or any other variable; `dellimg info` shows the live ServiceTag of both stores.

## Driver parameters (shared by `bake` / `tune`)

The driver itself has no command line: configuration is a 336-byte parameter block (`TECF` v7, checksummed, 8 socket slots), read back at boot; if the block is corrupted the driver becomes a no-op. The parameter syntax is the same as the runtime commands of the `turboedge.efi` Shell application.

**Semantic rules**:

* Knobs without a socket number apply to socket 1; knobs with a socket number (`core3`, `turbo5`, ..., socket numbers 2..8) apply only to that socket (and imply `custom` for that socket).
* Sockets not individually addressed **mirror socket 1** (`cpu2..cpu8` default to `same`); which sockets are actually populated on the board is determined by the driver's boot-time enumeration — on a 2-socket machine, slots 3..8 are naturally idle.
* Knobs not mentioned **keep the template's original values** (`tune` reads them from the template block and then modifies; `bake` starts from defaults).
* Any out-of-range value is rejected outright, never clamped.

### Parameter table

| Parameter | Range | Description |
|---|---|---|
| `core` / `cache` / `sa` `<mV>` (+ `core2`..`core8` etc.) | −1000…999 | FIVR voltage offset (mV); 0 = leave unchanged |
| `vccin` `<mV\|none>` (+ `vccin2`..`vccin8`) | 1000…2500 | Fixed VCCIN input voltage; `none` = do not write a VCCIN command |
| `svid` `[1..8]` `on\|off` | — | SVID telemetry masking (the "FIVR bug" bit), one per socket. Attached to **that socket's VCCIN command**: a socket with `svid on` that is not given `vccin` automatically gets the validated 1800 mV (unless its `vccin` is explicitly named). Hardware limitation: this bit only takes effect when VCCIN = 1800 mV; other VCCIN values require a **full power-off** to take effect — a warm reboot is not enough |
| `uncore` `<min> <max>` / `uncore none` (+ `uncore2`..`uncore8`) | 8…63 | uncore (ring/cache domain) multiplier window (MSR 0x620); the hardware clamps values it does not like on its own |
| `ratio` `<n\|none>` (+ `ratio2`..`ratio8`) | 8…120 | all-core multiplier request, instead of the fused single-core maximum; `none` = do not write (ser8989-style default) |
| `ring` `<n\|none>` (+ `ring2`..`ring8`) | 8…120 | ring/cache domain multiplier request, default same as above |
| `bins` `<list\|none>` (+ `bins2`..`bins8`) | 1…18 values | multiplier bins per active core count, 1C to 18C: comma-separated (e.g. `bins 36,35,34,32`); **trailing bins inherit the last value**; `0` = use the default for that bin; writes the 18 channels of MSR 0x1AD/0x1AE/0x1AF (bit63 activation semaphore) |
| `turbo` `[1..8]` `on\|off` | — | all-core unlock switch, one per socket; bare `turbo` = socket 1 (other sockets mirror) |
| `lock` `[1..8]` `on\|off` | — | post-programming OC lock (MSR 0x194 bit20), one per socket. **Once set, the runtime tuner can no longer program multipliers/voltages** — reboot to retry; cleared on reset |
| `cpu2`..`cpu8` `same\|off\|custom` | — | per socket: same as socket 1 (default) / don't touch at all / its own values — for 4-socket R930 and 8-socket EX boards |
| `beep` `off\|low\|med\|high` | — | unlock-success confirmation beep (one beep at POST; S3TurboTool pitch table: low/med/high) |

### Defaults (R630 baseline preset validated on real hardware)

| Knob | Default |
|---|---|
| `core` | −25 mV |
| `cache` / `sa` | 0 (no change) |
| `vccin` | 1800 mV |
| `svid` | on |
| `uncore` / `ratio` / `ring` / `bins` | unset |
| `cpu2`..`cpu8` | same (all mirror socket 1) |
| `turbo` / `lock` | on / on (per socket) |
| `beep` | off |

### `TURBOEDGE_*` environment variables (`bake` at compile time)

They correspond one-to-one with the parameters (recognized by both `cargo dxe` and `dellimg bake`). The k = 2..8 variable group is completely isomorphic to CPU2:

| Variable | Corresponding parameter |
|---|---|
| `TURBOEDGE_CORE_MV` / `CACHE_MV` / `SA_MV` | `core` / `cache` / `sa` |
| `TURBOEDGE_VCCIN_MV` | `vccin` (`none` or empty = do not write) |
| `TURBOEDGE_SVID` / `TURBOEDGE_SVIDk` | `svid` / socket k (`all` = follow socket 1) |
| `TURBOEDGE_UNCORE_MIN` / `_MAX` | `uncore` (`none` = unset) |
| `TURBOEDGE_RATIO` / `RING` / `BINS` | same name (`none` = unset) |
| `TURBOEDGE_CPUk` (k = 2..8) | `same` (default) / `off` / `custom` |
| `TURBOEDGE_CPUk_CORE_MV` / `_CACHE_MV` / `_SA_MV` / `_VCCIN_MV` / `_UNCORE_MIN` / `_UNCORE_MAX` / `_RATIO` / `_RING` / `_BINS` | socket k's own values (setting any one implies `custom` unless `TURBOEDGE_CPUk` is set explicitly) |
| `TURBOEDGE_TURBO` / `TURBOEDGE_TURBOk` | `turbo` / socket k (`all` = follow) |
| `TURBOEDGE_OC_LOCK` / `TURBOEDGE_OC_LOCKk` | `lock` / socket k (`all` = follow) |
| `TURBOEDGE_BEEP` | `off` / `low` / `med` / `high` |

The build knobs printed by `dellimg params <file>` are the current values of this variable set.

### Parameter block versions (v6 / v7)

* **v7** (current): 336 bytes, 8 socket slots, each socket one 4-bit nibble (turbo/lock/svid/same).
* **v6** (old dual-socket driver): 96 bytes, 2 sockets, flat flags. `params`/`info` recognize and display it as usual; `tune` on a v6 template **writes back v6** (its PE section is physically only 96 bytes) and rejects `cpu3`..`cpu8`; `bake` always produces v7. The new driver's default parameters behave exactly like the old v6 driver on ≤2-socket machines (slots 3..8 are unpopulated and skipped automatically).

## Typical workflows

The examples below assume `dist/` is a local working directory holding Release downloads or local build artifacts — the repository does not commit a `dist/` directory (`.gitignore` excludes `*.efi` / `*.ffs` / `*.bin`); prebuilt artifacts are in [Release v0.2.0](https://github.com/physicsdolphin/E5V3-TurboEdge-unlocker/releases/tag/v0.2.0) and [getting-started.en.md](getting-started.en.md) Section 7.1. `$d` points to the `dellimg` executable (the release binary is `dellimg.exe` / `dellimg`; a source build uses the path below).

```bash
d=tools/dellimg/target/release/dellimg        # on Windows add .exe

# 13G: official package -> inject NVMe + driver -> verify
$d BIOS_KM6P8_WN64_2.19.0.EXE --nvme 5 --ffs dist/turboedge-dxe.ffs --out r730.bin
$d verify r730.bin

# 13G: parameterized driver (reproducing the validation machine's config), then inject
$d tune dist/turboedge-dxe.ffs my.ffs -- \
    bins 37,37,36,36,35,35 bins2 34,34,33,33,32,32 uncore 30 30 uncore2 10 35 beep low
$d BIOS_KM6P8_WN64_2.19.0.EXE --ffs my.ffs --out r730.bin && $d verify r730.bin

# 4-socket R930 / 8-socket board: per-socket parameters (by default all mirror socket 1)
$d tune dist/turboedge-dxe.ffs r930.ffs -- \
    bins 36,35,34,33,32,31,30,29,28 bins2 34,33,32,31,30 core2 -40 cpu4 off cpu8 custom core8 -20 uncore8 12 33
$d BIOS_R930_WN64_2.5.2.EXE --ffs r930.ffs --out r930.bin && $d verify r930.bin

# Incremental modification of a chip readout image (preserving NVRAM settings): use the readout file directly as input
$d R730_CHIP_READOUT.BIN --ffs my.ffs --no-brand --out modded.bin && $d verify modded.bin

# Change only the ServiceTag (7 letters/digits; every other byte preserved)
$d servicetag r730.bin NEWTAG7 --out r730_newtag.bin && $d verify r730_newtag.bin

# 12G/11G: insert NVMe (native OS boot from PCIe NVMe)
$d BIOS_XXX_WN64_2.9.0.EXE --nvme 4 --out r720.bin && $d verify r720.bin

# Diagnostics: what is in the image, what parameters the driver carries
$d info r730.bin
$d params r730.bin

# Non-Dell boards (X99 etc.): the DXE artifact works just as well (turboedge-dxe.ffs, injected manually into the DXE volume, unlocks on normal boot)
# The PEI module is an optional path (covers S3 resume), for injection into the PEI volume with UEFITool (Dell images don't need it)
rustup target add i686-unknown-uefi
$d bake --pei dist/turboedge-pei.ffs -- core -50 uncore 12 33     # omit parameters to use the default preset
$d tune dist/turboedge-pei.ffs pei.ffs -- core -50 uncore 12 33   # change parameters without a compiler; works the same way
$d params dist/turboedge-pei.ffs
```

For hardware-effect semantics (which changes are persistent image modifications, which are volatile runtime state, OC lock stickiness, the VCCIN 1800 special case) see [architecture.md](architecture.en.md) sections 8 and 14 and [faq.md](faq.en.md); for bricking and flash recovery (external SPI programmer, Dell 13G **iDRAC BIOS Recovery** official recovery path, E5 v4 emergency boot) see [getting-started.md](getting-started.en.md) chapters 5 and 12 and the important safety information in [README.md](../README.en.md#important-safety-information).
