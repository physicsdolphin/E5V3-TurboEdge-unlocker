#!/usr/bin/env python3
"""One-shot build: compile both UEFI front-ends, pack the FFS, assemble dist/.

Why this exists (and why plain `cargo build --release` at the workspace root
is not enough): each front-end crate carries its own .cargo/config.toml with
the UEFI target and the subsystem/entry link flags, so cargo must run inside
each crate directory. This script also converts the compiled PE driver into
the FFS firmware-file container flash volumes dispatch (the step ser8989's
ecosystem knows as "the .ffs file").

Produces:
  dist/turboedge-dxe.ffs   <- the artifact you insert into a BIOS image
                              (UEFITool "Insert after..." / dell_image.py patch)
  dist/turboedge-dxe.efi   <- the bare PE driver; also loadable from the
                              UEFI Shell via `load` as a no-reflash alternative
  dist/turboedge.efi       <- the UEFI Shell application (diagnostics/tuning)

Usage:  python tools/build_all.py      (extra TURBOEDGE_* env vars are honored)
"""
import hashlib
import pathlib
import shutil
import struct
import subprocess
import sys
import uuid

HERE = pathlib.Path(__file__).resolve().parent
ROOT = HERE.parent
DIST = ROOT / "dist"

# gEfiMpServiceProtocolGuid 3FDDA605-A76E-4F46-AD29-12F4531B3D08 (mixed-endian)
MP_SERVICES_GUID_BYTES = uuid.UUID("3fdda605-a76e-4f46-ad29-12f4531b3d08").bytes_le
DEXP_OP_PUSH = 0x02
DEXP_OP_END = 0x08
TURBOEDGE_DXE_GUID = uuid.UUID("6b5a1fda-52be-4f9e-b0d3-7ec8a1f4d265")


def align(v, n):
    return (v + n - 1) & ~(n - 1)


def make_section(typ: int, content: bytes) -> bytes:
    return (4 + len(content)).to_bytes(3, "little") + bytes([typ]) + content


def build_ffs(pe: bytes, name: str = "TurboEdgeDxe", guid: uuid.UUID = TURBOEDGE_DXE_GUID,
              version: str = "0.1") -> bytes:
    """PE -> FFS container, layout mirroring the proven ser8989 file: DEPEX /
    PE32 / UI / VERSION sections, 4-byte section alignment, state 0xF8 (Dell
    erase polarity). The DEPEX depends on MP Services only — the Dell-critical
    divergence from the original's five-protocol DEPEX."""
    depex = bytes([DEXP_OP_PUSH]) + MP_SERVICES_GUID_BYTES + bytes([DEXP_OP_END])
    body = make_section(0x13, depex)  # DEPEX
    for typ, content in (
        (0x10, pe),  # PE32
        (0x15, name.encode("utf-16-le") + b"\x00\x00"),  # UI
        (0x14, struct.pack("<H", 0) + version.encode("utf-16-le") + b"\x00\x00"),  # VERSION
    ):
        body += b"\x00" * (align(len(body), 4) - len(body))
        body += make_section(typ, content)

    total = 24 + len(body)
    hdr = bytearray(24)
    hdr[0:16] = guid.bytes_le
    hdr[16] = 0      # header checksum, computed below
    hdr[17] = 0xAA   # fixed data checksum (Attributes bit 6 clear)
    hdr[18] = 0x07   # EFI_FV_FILETYPE_DXE
    hdr[19] = 0x00
    hdr[20:23] = total.to_bytes(3, "little")
    hdr[23] = 0xF8   # state: DATA_VALID etc., Dell erase polarity
    hdr[16] = (-(sum(hdr) - hdr[17] - hdr[23])) & 0xFF
    assert (sum(hdr) - hdr[17] - hdr[23]) & 0xFF == 0
    return bytes(hdr) + body


def run(cmd, cwd):
    print("+", " ".join(str(c) for c in cmd), f"(in {cwd})")
    subprocess.run([str(c) for c in cmd], cwd=cwd, check=True)


def sha(p):
    return hashlib.sha256(p.read_bytes()).hexdigest()[:16]


def main():
    DIST.mkdir(exist_ok=True)

    # cargo must run inside each crate dir (per-crate .cargo/config.toml
    # carries the target + subsystem/entry link flags)
    run(["cargo", "build", "--release"], ROOT / "crates" / "turboedge-dxe")
    run(["cargo", "build", "--release"], ROOT / "crates" / "turboedge-efi")

    uefi = ROOT / "target" / "x86_64-unknown-uefi" / "release"
    dxe_pe = uefi / "turboedge-dxe.efi"
    app_pe = uefi / "turboedge-efi.efi"

    ffs = DIST / "turboedge-dxe.ffs"
    ffs.write_bytes(build_ffs(dxe_pe.read_bytes()))
    print(f"packed {ffs.name}: {ffs.stat().st_size} bytes, GUID {TURBOEDGE_DXE_GUID}")

    shutil.copy2(dxe_pe, DIST / "turboedge-dxe.efi")
    shutil.copy2(app_pe, DIST / "turboedge.efi")

    print()
    for f in sorted(DIST.iterdir()):
        print(f"  {f.name:22s} {f.stat().st_size:6d} bytes  sha256:{sha(f)}")
    print(f"\nnext: python tools/dell_image.py extract <dell.exe> --out base.bin")
    print(f"      python tools/dell_image.py patch --image base.bin --ffs {ffs} "
          f"--preset r630|r430 --out patched.bin")
    print(f"      python tools/dell_image.py verify patched.bin")


if __name__ == "__main__":
    main()
