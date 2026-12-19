[中文](README.md) | [English](README.en.md)

# E5V3-TurboEdge-unlocker

**🚀 The first publicly available turbo-unlock patch for Dell PowerEdge servers** (all-core unlock/undervolt for PowerEdge × Xeon E5 v3 — no public solution existed before)

**All-core turbo unlock, FIVR/SVID undervolt and uncore tuning for Intel Xeon E5 v3 (Haswell-EP, CPUID 306F2/F3/F4 — production plus ES/QS steppings) on Dell PowerEdge 13G servers — R430 / T430 / R630 / T630 / M630 / FC430 / FC630 / C4130 / C6320 and their siblings.**

Scope: **the unlock/undervolt is 13G + E5 v3 only**. The 12G (Rx20) and 11G (Rx10) images do not get the unlock — `dellimg` only inserts `NvmExpressDxe` into them (legacy BIOS with the EFIL UEFI compatibility layer, nothing overclocking-related).

A clean-room Rust rewrite of the closed-source `ser8989` DXETurboHack driver (S3TurboTool) — extended with new features and compatibility handling for the entire Dell PowerEdge line-up: the same hardware sequence (every mailbox payload matched against hardware-validated builds), **up to 8 independently parameterized sockets** (one driver for 2-way / 4-way / 8-way boards — it enumerates the packages present at boot), per-core-count turbo ratios, plus a pure-Rust image pipeline covering every 13G/12G/11G BIOS. Working principles, validation details and safety notes in [docs/faq.md](docs/faq.md); the ser8989 reverse-engineering report in [docs/ser8989-re.md](docs/ser8989-re.md).

<img width="1280" height="720" alt="image" src="https://github.com/user-attachments/assets/d44d6384-b958-4654-99ba-ec8c49384078" />

## Status

* **Hardware-verified**: R730 (dual E5-2643 v3, BIOS 2.19.0) — the ser8989-lineage patched driver and this project's `turboedge-dxe` driver were validated on the same machine in sequence; the Rust driver's per-core-count turbo bins (CPU1 37/37/36/36/35/35, CPU2 34/34/33/33/32/32), per-socket SVID disable + fixed VCCIN, per-socket uncore windows and a core offset were all confirmed from the OS. R720 (12G): the NVMe insertion image was flashed and is running.
* **Structurally verified**: the full pipeline passes on **167 / 167** 13G BIOS versions and **200 / 200** 12G/11G BIOS versions (byte-checked against golden images).
* **Not verified**: hardware other than the machines above; the multi-socket enumeration of 4-/8-way boards (the v7 parameter block is structurally tested; 2-socket behavior is unchanged from the previous release); the `turboedge-pei` PEIM (build, FFS container and parameter pipeline verified; real-machine S3-resume validation awaits reports from X99 / non-Dell owners); the list of versions that differ statically from the validated image is in [docs/faq.md](docs/faq.md).

## What is in the box

| component | what it is |
|---|---|
| `src/turboedge-core` | `no_std` protocol library: OC-mailbox commands, voltage/SVID encodings, MSR plans, precondition checks, the `TECF` parameter-block format — 24 unit tests aligned to hardware-validated builds |
| `src/turboedge-dxe` | UEFI boot-service driver, the FFS payload for BIOS injection. Up to 8 independently parameterized sockets, **no ConOut by design**, MP-Services-only DEPEX |
| `src/turboedge-pei` | UEFI PEI module (**IA32** PEIM, aimed at non-Dell boards with 32-bit PEI cores): re-applies the parameters on every boot, S3 resume included — the piece that closes the gap where a DXE driver is never dispatched after waking from sleep (the fix discussed in [v3x4 #9](https://github.com/freecableguy/v3x4/issues/9); a clean-room rewrite of ser8989's `S3TurboHack`, analysis in [docs/ser8989-re.md](docs/ser8989-re.md) §10) |
| `src/turboedge-efi` | UEFI Shell application: runtime tuning and per-socket diagnostics from a USB stick |
| `tools/dellimg` | cross-platform Rust image pipeline, one binary: read the official packages, insert `NvmExpressDxe` / driver FFS files, erase the 306F2 microcode and repair the FIT, `bake` (with `--pei`)/`tune`/`verify` — 30 unit tests |
| `tools/nvmexpressdxe` | `NvmExpressDxe` driver variants selectable through `dellimg --nvme` ([provenance](tools/nvmexpressdxe/README.md)) |

## Quick start

```bash
# host-side unit tests: 24 in turboedge-core, 30 in dellimg
cargo xt
cargo test --manifest-path tools/dellimg/Cargo.toml

# build the UEFI front-ends (aliases in .cargo/config.toml); reproducible builds
cargo uefi          # target/x86_64-unknown-uefi/release/turboedge-dxe.efi + turboedge-efi.efi
rustup target add i686-unknown-uefi
cargo pei           # target/i686-unknown-uefi/release/turboedge-pei.efi (IA32 PEIM, see "Non-Dell boards")
# build the image tool; one command compiles the driver with the given parameters and wraps it
cargo build --release --manifest-path tools/dellimg/Cargo.toml
d=tools/dellimg/target/release/dellimg            # add .exe on Windows
$d bake dist/turboedge-dxe.ffs                    # defaults = the validated R630 preset
$d bake my-driver.ffs -- core -50 cache -30 vccin 1850 uncore 12 33 beep low
$d bake --pei dist/turboedge-pei.ffs              # same parameters in the PEIM; for UEFITool on non-Dell boards

# official Dell package -> patched image -> verify (the firmware never leaves your machine)
$d BIOS_KM6P8_WN64_2.19.0.EXE --ffs dist/turboedge-dxe.ffs --out r630.bin                   # R630 / R730 / R730xd
$d BIOS_PVDNH_WN64_2.19.0.EXE --nvme 5 --ffs dist/turboedge-dxe.ffs --ffs-fv 1 --out r430.bin   # R430 / R530 / T430
$d verify r630.bin r430.bin
```

The default build in `dist/` (identical sources give identical bytes; a driver built with other parameters differs in exactly its parameter block and 8 bytes of timestamp):

| file | sha256 |
|---|---|
| `turboedge-dxe.efi` | `17dc94f2551c58c22944ee6d1f25506a83c4d239e5a9e4ab0cc0ca06dab7b439` |
| `turboedge-dxe.ffs` | `8958a3998be45ede4c17d111390a29e6743a480ac39ac6e31ac7756365f04814` |
| `turboedge.efi` | `8ba6a6eb515ac2f959dfd15e7c994fe12ef29982bc7aa0e9cdc8eab6556c3e8a` |
| `turboedge-pei.efi` | `e71d5fe3b0398a200ea5ace7280bd9af8d1581d7d648b37433d34d3c9fa95234` |
| `turboedge-pei.ffs` | `ce13a37b9c86f87f13b5741905c24f8046f94715adb4e523551176c72befc384` |

### Driver parameters

The driver has no command line: its configuration is a 336-byte parameter block (`TECF` v7, checksummed, 8 socket slots) read back at boot; a damaged block makes it a no-op. Old v6 dual-socket drivers (96-byte block) are still supported and displayed by `tune`/`params`. Two equivalent ways to get a parameterized FFS:

```bash
$d bake my-driver.ffs -- core -50 cache -30 vccin 1850 uncore 12 33          # compile with parameters
$d tune dist/turboedge-dxe.ffs my-driver.ffs -- core -50 cache -30 ...       # rewrite the block, no compiler
```

`tune` changes the block and its checksum only — everything else is byte-identical to `bake`. `dellimg params <file>` prints the parameters a driver/image currently carries.

| parameter | meaning |
|---|---|
| `core`, `cache`, `sa` `<mV>` | FIVR voltage offsets, −1000…1000 (0 = leave alone) |
| `vccin` `<mV\|none>` | fixed VCCIN, 1000…2500 |
| `svid` `[1\|2]` `on\|off` | the SVID-telemetry "FIVR bug" bit, one per socket; rides on that socket's VCCIN command — `svid on` gives a socket without a VCCIN the validated 1800 mV unless its `vccin` is named |
| `uncore` `<min> <max>\|none` | uncore ratio window, 8…63 (MSR 0x620); the hardware clamps what it does not like |
| `cpu2`…`cpu8` `same\|off\|custom` | each socket: same as the first (default) / untouched / its own values — for 4-way R930 and 8-way EX boards |
| `core2`…`core8`, `cache2`…, `sa2`…, `vccin2`…, `uncore2`… | each socket's own values (implies that socket's `custom`) |
| `ratio` `[1..8]` `<n\|none>` | all-core ratio to request instead of the fused single-core maximum (8…120); no socket number = the fused maximum (the ser8989-style unlock) |
| `ring` `[1..8]` `<n\|none>` | cache-domain ratio request (8…120), same default |
| `bins` `[1..8]` `<list\|none>` | per-active-core-count ratios, 1C through 18C: 1..=18 comma-separated values (e.g. `bins 36,35,34,32`), trailing bins inherit the last value, 0 = default; written to the 18 lanes of MSR 0x1AD/0x1AE/0x1AF |
| `turbo` `[1..8]` `on\|off` | the all-core unlock, one switch per socket |
| `lock` `[1..8]` `on\|off` | lock the overrides once programmed (MSR 0x194 bit 20), one switch per socket |
| `beep` `off\|low\|med\|high` | one confirmation tone |

A knob without a socket number applies to socket 1, and every socket not addressed individually mirrors it (`cpu2..cpu8` default to `same`); unlisted knobs keep their value; anything out of range is refused. The same parameters exist as environment variables for `cargo dxe` (`TURBOEDGE_*`; `dellimg params` prints the exact set).

### `dellimg`

| argument | effect |
|---|---|
| `<package.exe \| .BIN \| .hdr \| image.bin> --out <file>` | read the BIOS image out of the official Dell package / its `payload/*.hdr` / a raw image — recognised by content; without a transform the output is the extracted image |
| `--nvme 5\|4\|small\|min` | insert that `NvmExpressDxe` variant; any `NvmExpressDxe` already in the image is removed first |
| `--nvme-fv <N>` / `--ffs-fv <N>` | volumes receiving `--nvme` / `--ffs` (13G: compressed DXE volumes 1/2 + outer FV 0; 12G/11G: the embedded DXE volume 1) |
| `--ffs <path>` | insert a driver FFS; an existing TurboEdge DXE is listed with its parameters and replaced after a prompt |
| `--fit-patch` | 13G: erase the Haswell-EP-family microcodes (306F2/F3/F4) + repair the FIT (implied by `--ffs`) |
| `--brand` / `--no-brand` | the POST banner's model line changes `PowerEdge` to `TurboEdge` — same length, in place, **on by default** (see [docs/faq.md](docs/faq.md)) |
| `--hdr-out <path>` | also write the `$RBU` `.hdr` wrapper (Dell's signature becomes invalid; flash the raw image) |
| `--yes` | answer the overwrite prompt with yes (for scripts) |
| `bake` / `tune` / `pack` / `pack-pei` / `params` / `info` / `verify` | see above and `dellimg --help`; `--ffs` refuses a PEIM (Dell images need none) |

### Non-Dell boards (the PEI module)

`turboedge-pei.ffs` is independent of the Dell image pipeline — it is the second artifact, for **hand-modded non-Dell boards** (X99 workstations and the like): the DXE driver is dispatched on normal boots only, so after waking from S3 the machine is locked again; a PEIM runs in the PEI phase, which the resume path cannot skip. This is the approach discussed and validated in [v3x4 #9](https://github.com/freecableguy/v3x4/issues/9) (upstream shipped S3TurboTool's PEI module via UEFITool), and the single-socket "inject one PEI module only" flow of miyconst's guide.

* **Injection**: open the BIOS with UEFITool, insert `turboedge-pei.ffs` into the PEI volume (Insert after any PEIM); if the PEI volume has no room, `PchS3Peim` can be replaced as is (our module carries **its own GUID** and does not depend on the replaced slot; replacing does remove the platform's real PCH S3 module, so prefer inserting). Coexists cleanly with `turboedge-dxe.ffs`: PEI runs first and the DXE driver skips itself once it sees the OC lock set.
* **Prerequisite**: the same as any X99 unlock mod — remove the 306F2 microcode with mmtool; without it the module politely refuses (a safe no-op) via its precondition checks.
* **Single/multi socket**: boards exposing the PI-spec MP-services PPI (`EE16160A-…`) get per-package programming with the same capability as the DXE driver; boards with only the AMI-variant PPI get a BSP-only pass on the first socket — exactly the ceiling of ser8989's own PEI module, and the DXE driver covers the rest on normal boots.
* **Dell does not need it**: Dell PowerEdge has no S3 (on an R730, `powercfg /a` reports every sleep state unsupported by the firmware), and `dellimg --ffs` therefore refuses a PEIM outright.
* **Notes**: an IA32 PEIM is silently skipped by a 64-bit PEI core (X99-era AMI firmwares are almost all 32-bit PEI); with both artifacts injected, bake the PEI one with `beep off` so one beep does not become two. Real-machine S3 validation awaits community reports (see Status).

An image that already went through `dellimg` can be fed back in for the next step, in any order; steps done one at a time give the same image as one run. A transform already in effect is reported (`ALREADY DONE`) and leaves the image alone, and an image never ends up with two TurboEdge drivers. Principles, compression streams and reproducibility: [docs/faq.md](docs/faq.md).

## Documentation

* [docs/faq.md](docs/faq.md) — working principles (microcode patches and the OC mailbox), the validation machines and both hardware campaigns, the 13G (167 versions) and 12G/11G (200 versions) structural-validation details, compression streams and reproducibility, safety notes
* [docs/dellimg.md](docs/dellimg.md) — the complete dellimg reference: commands, image transforms, driver parameters (bake/tune), `TURBOEDGE_*` environment variables, defaults and typical workflows (Chinese)
* [docs/ser8989-re.md](docs/ser8989-re.md) — the complete reverse-engineering report of the ser8989 DXETurboHack driver and its S3TurboHack PEI module (§10; the specification this project implements)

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
