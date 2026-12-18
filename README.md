# E5V3-TurboEdge-unlocker

**All-core turbo unlock, FIVR/SVID undervolt and uncore tuning for Intel Xeon E5 v3 (Haswell-EP, CPUID 0x306F2) on Dell PowerEdge 13G servers (R430 / R630 / R730 / R730xd, BIOS 2.19.0).**

A clean-room, fully source-owned Rust successor to the closed-source `ser8989` DXETurboHack driver distributed with S3TurboTool: the same hardware sequence (every mailbox payload matches the ones flashed on real hardware), none of the black boxes. The reverse-engineering report this code implements is [docs/ser8989-re.md](docs/ser8989-re.md).

## Status

* **Hardware-validated**: the unlock sequence on a Dell R630 (dual E5-2678 v3, BIOS 2.19.0), using the patched ser8989 driver this project was derived from. The Dell-specific findings (early dispatch, ConOut hang, DEPEX) are in [docs/ser8989-re.md](docs/ser8989-re.md).
* **Structurally verified, not yet flashed**: the Rust `turboedge-dxe` driver and the images `dellimg` produces. The encodings are unit-tested against the hardware-validated payloads, and `dellimg`'s R630 output decompresses to exactly the content of the validated image.
* R730 / R730xd share the R630 image; R430 has its own and replaces `NvmExpressDxe` with a newer build. Neither has been tested individually yet.

## What is in the box

| component | what it is |
|---|---|
| `src/turboedge-core` | `no_std` protocol library: OC-mailbox commands, voltage/SVID encodings, MSR plans, precondition checks — 14 unit tests aligned to hardware-validated builds. Linked into both front-ends; not deployed on its own |
| `src/turboedge-dxe` | UEFI boot-service driver, the FFS payload for BIOS injection. Dual-socket, **no ConOut by design**, MP-Services-only DEPEX |
| `src/turboedge-efi` | UEFI Shell application: runtime tuning and per-socket diagnostics from a USB stick |
| `tools/dellimg` | cross-platform Rust image pipeline: extract, insert drivers, erase the 306F2 microcode, repair the FIT, pack FFS, verify |
| `tools/nvmexpressdxe` | `NvmExpressDxe` driver variants selectable through `dellimg --nvme` |

## How it works

Haswell-EP ships with an on-die base microcode ROM; the BIOS also loads a patch (306F2) from flash that — among other things — closes an overclocking mailbox hole. If the 306F2 patch is absent from flash/FIT, the CPU runs its base ROM microcode (`IA32_BIOS_SIGN_ID` reads 0), the OC mailbox (MSR 0x150) accepts voltage/ratio commands, and MSR 0x194 bit 20 (OC lock) has not been set by firmware. The driver reads each socket's max ratio from the mailbox, programs Core/Cache/SA voltage offsets, fixed VCCIN (± the SVID-telemetry "FIVR bug" bit), the uncore ratio window (MSR 0x620), replicates the max ratio into MSR 0x1AD/0x1AE with the activation semaphore on 0x1AF, then sets OC lock. Everything except the microcode removal is volatile and resets on reboot; the 306F2 deletion is the one permanent flash change and it is recoverable by reflashing stock.

## Quick start

```bash
# host-side unit tests (alias for `cargo test -p turboedge-core`)
cargo xt

# build the UEFI front-ends (aliases in .cargo/config.toml)
cargo uefi          # target/x86_64-unknown-uefi/release/turboedge-dxe.efi + turboedge-efi.efi
cargo dxe           # or each front-end on its own (cargo efi)
# custom baked driver config, defaults = the validated R630 preset
TURBOEDGE_CORE_MV=-30 TURBOEDGE_UNCORE_MIN=12 TURBOEDGE_UNCORE_MAX=33 cargo dxe

# build the image tool, then wrap the driver in its FFS container
cargo build --release --manifest-path tools/dellimg/Cargo.toml
tools/dellimg/target/release/dellimg pack \
    target/x86_64-unknown-uefi/release/turboedge-dxe.efi dist/turboedge-dxe.ffs

# official Dell package -> patched image -> verify (the firmware never leaves your machine)
d=tools/dellimg/target/release/dellimg            # add .exe on Windows
$d BIOS_PVDNH_WN64_2.19.0.EXE --out base.bin       # extract only (R430 2.19.0)
$d <R630/R730 2.19.0 package>.EXE --ffs dist/turboedge-dxe.ffs --out r630.bin
$d BIOS_PVDNH_WN64_2.19.0.EXE --nvme 5 --ffs dist/turboedge-dxe.ffs --ffs-fv 1 --out r430.bin
$d verify r630.bin r430.bin
```

The two other deployables are the compiled PE images themselves: `target/x86_64-unknown-uefi/release/turboedge-dxe.efi` (the bare driver, also loadable from the UEFI Shell with `load`) and `turboedge-efi.efi` (the Shell application).

### `dellimg`

| argument | effect |
|---|---|
| `<package.exe \| image.bin> --out <file>` | extract the 16 MB BIOS image out of the official Dell package (a raw 16 MB image passes through) |
| `--nvme 5\|4\|small\|min` | insert that `NvmExpressDxe` variant after the last DXE driver of `--nvme-fv` (default 1); any existing `NvmExpressDxe` is removed wherever it lives |
| `--ffs <path>` | insert a driver FFS after the last DXE driver of `--ffs-fv` (default 2, the validated R630/R730 placement) |
| `--fit-patch` | erase the 306F2 microcode and repair the FIT; implied by `--ffs` |
| `pack <in.efi> <out.ffs>` | wrap a PE driver in the FFS container (MP-Services-only DEPEX) |
| `verify <image>...` | re-parse images from disk: FFS checksums, every compressed volume, remaining microcodes, FIT checksum and dangling entries, patch state. Exits non-zero on any defect |

The 2.19.0 images carry two compressed DXE volumes; `--nvme-fv` / `--ffs-fv` select one by position. `dellimg` is pure Rust end to end — no C toolchain and no external `lzma` binary — and writes the stock EDK2 stream shape (real unpacked size, no end marker). Package extraction is verified against the R430 (PVDNH) 2.19.0 package; the other 13G packages use the same wrapper layout but are untested so far.

The Shell application needs no BIOS work at all beyond the one-time microcode removal: put `turboedge.efi` on a USB stick, boot the UEFI Shell:

```
Shell> turboedge.efi                       # diagnostics for both sockets
Shell> turboedge.efi apply core -30 vccin 1800 svid on uncore 12 33 turbo on lock on
```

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
