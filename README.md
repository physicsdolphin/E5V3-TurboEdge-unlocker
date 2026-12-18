# E5V3-TurboEdge-unlocker

**All-core turbo unlock, FIVR/SVID undervolt and uncore tuning for Intel Xeon E5 v3 (Haswell-EP, CPUID 0x306F2) — first working implementation on Dell PowerEdge 13G servers (R430 / R630 / R730 / R730xd, BIOS 2.19.0).**

A clean-room, fully source-owned Rust successor to the closed-source `ser8989` DXETurboHack driver distributed with S3TurboTool: same hardware sequence (byte-level parity on every mailbox payload we flash), none of the black boxes. The complete reverse-engineering report that this code implements is [docs/ser8989-re.md](docs/ser8989-re.md).

Deliverables:

| crate / tool | what it is |
|---|---|
| `turboedge-core` | no_std protocol library: OC-mailbox commands, voltage/SVID encodings, MSR plans, precondition checks — 14 unit tests aligned to hardware-validated builds |
| `turboedge-dxe` | UEFI boot-service driver (FFS payload for BIOS injection). Dual-socket, **no ConOut by design**, MP-Services-only DEPEX |
| `turboedge-efi` | UEFI Shell application: runtime tuning + per-socket diagnostics from a USB stick — no reflashing to change parameters |
| `tools/build_all.py` | compiles both front-ends (per-crate UEFI link flags), packs the FFS, assembles `dist/` |
| `tools/dell_image.py` | the image pipeline: `extract` (official Dell exe → 16 MB image) · `patch` (inject FFS, erase 306F2, repair FIT) · `verify` (re-parse and check) |

## How it works (one paragraph)

Haswell-EP ships with an on-die base microcode ROM; the BIOS also loads a patch (306F2) from flash that — among other things — closes an overclocking mailbox hole. If the 306F2 patch is absent from flash/FIT, the CPU runs its base ROM microcode (`IA32_BIOS_SIGN_ID` reads 0), the OC mailbox (MSR 0x150) accepts voltage/ratio commands, and MSR 0x194 bit 20 (OC lock) has not been set by firmware. The driver reads each socket's max ratio from the mailbox, programs Core/Cache/SA voltage offsets, fixed VCCIN (± the SVID-telemetry "FIVR bug" bit), the uncore ratio window (MSR 0x620), replicates the max ratio into MSR 0x1AD/0x1AE with the activation semaphore on 0x1AF, then sets OC lock. Everything except the microcode removal is volatile and resets on reboot; the 306F2 deletion is the one permanent flash change and it is recoverable by reflashing stock.

## Quick start

```bash
# unit tests (host) — alias for `cargo test -p turboedge-core`
cargo xt

# build the UEFI front-ends (root aliases; see .cargo/config.toml)
cargo uefi          # both front-ends
cargo dxe           # or each separately
cargo efi

# custom baked config for the driver (defaults = validated R630 preset)
TURBOEDGE_CORE_MV=-30 TURBOEDGE_UNCORE_MIN=12 TURBOEDGE_UNCORE_MAX=33 cargo dxe

# one-shot build assembles dist/:
#   turboedge-dxe.ffs  <- the artifact you insert into a BIOS image
#   turboedge-dxe.efi  <- bare PE driver (also loadable from the Shell via `load`)
#   turboedge.efi      <- the UEFI Shell application
python tools/build_all.py

# from the official Dell package to a patched image in three commands
# (the firmware stays on your machine - this repo ships tools only)
python tools/dell_image.py extract BIOS_KM6P8_WN64_2.19.0.EXE --out base.bin
python tools/dell_image.py patch --image base.bin --ffs dist/turboedge-dxe.ffs \
    --preset r630 --lzma /path/to/lzma.exe --out patched.bin
python tools/dell_image.py verify patched.bin
```

The Shell app needs no BIOS work at all (beyond the one-time microcode removal): drop `dist/turboedge.efi` on a USB stick, boot the UEFI Shell:

```
Shell> turboedge.efi                       # diagnostics for both sockets
Shell> turboedge.efi apply core -30 vccin 1800 svid on uncore 12 33 turbo on lock on
```

## Safety notes

* Flashing carries brick risk. Keep a programmer (CH341A + clip) or a second known-good path before experimenting.
* FIVR offsets are volatile (cleared by reset); OC lock is sticky until reset. A runtime tuner that runs after the lock is set can no longer program ratios — reboot and retry.
* The FIVR "bug" (SVID telemetry disable) only engages at VCCIN 1800 mV; other VCCIN values apply after a **full power-off**, not a warm reboot.
* Dell PowerEdge does not suspend (S3), so the ser8989 S3-resume DEPEX path is intentionally absent.
* Requires E5 **v3** CPUs. v4 (Broadwell, 406F1) is not supported by the underlying hardware hole — the driver checks CPUID and refuses politely.

## Credits

* **ser8989 (Sergey Bakaev)** — the original S3TurboHack/DXETurboHack driver and S3TurboTool. This project would not exist without his work; the behavior of his closed binaries was reverse-engineered for interoperability and documented in [docs/ser8989-re.md](docs/ser8989-re.md). No original code or binaries are distributed here.
* `freecableguy/v3x4` (GPL-3.0) — independent open-source Haswell-EP implementation; its public documentation of the same OC mailbox commands was consulted (documentation only, no code).
* The Win-Raid X99 community and the Huananzhi BIOS mod scene.

## License

MIT OR Apache-2.0 at your option. Dell firmware images, ser8989 binaries and other vendors' code are **not** part of this repository — download the official package from support.dell.com and extract it locally with `tools/dell_image.py extract`.
