#!/usr/bin/env python3
"""Pack a UEFI PE into an FFS firmware file for Dell BIOS injection.

Mirrors the layout of the proven ser8989 DXETurboHack FFS byte-for-byte in
structure (section order, alignment, checksums, state byte 0xF8 for Dell's
erase polarity), but with a DEPEX that depends on MP Services only — the
Dell-critical divergence discovered during the R630 debugging (the original's
S3-Save-State-bearing DEPEX dispatched the driver before the console stack
existed).

Usage:
    python tools/pack_ffs.py <in.efi> <out.ffs> [--name TurboEdgeDxe] [--guid ...]
"""
import argparse
import struct
import uuid


def align(v, n):
    return (v + n - 1) & ~(n - 1)


def make_section(typ: int, content: bytes) -> bytes:
    size = 4 + len(content)
    return size.to_bytes(3, "little") + bytes([typ]) + content


# EFI DEPEX opcodes
DEXP_OP_PUSH = 0x02
DEXP_OP_END = 0x08

# gEfiMpServiceProtocolGuid 3FDDA605-A76E-4F46-AD29-12F4531B3D08 (mixed-endian)
MP_SERVICES_GUID_BYTES = uuid.UUID("3fdda605-a76e-4f46-ad29-12f4531b3d08").bytes_le

TURBOEDGE_DXE_GUID = uuid.UUID("6b5a1fda-52be-4f9e-b0d3-7ec8a1f4d265")


def build_ffs(pe: bytes, name: str, guid: uuid.UUID, version: str) -> bytes:
    # Section 1: DEPEX — MP Services only (single PUSH + END)
    depex = bytes([DEXP_OP_PUSH]) + MP_SERVICES_GUID_BYTES + bytes([DEXP_OP_END])
    depex_sec = make_section(0x13, depex)

    # Section 2: PE32
    pe32_sec = make_section(0x10, pe)

    # Section 3: UI name (UTF-16LE, NUL-terminated)
    ui = name.encode("utf-16-le") + b"\x00\x00"
    ui_sec = make_section(0x15, ui)

    # Section 4: VERSION — UINT16 build number + UTF-16LE string + NUL
    ver = struct.pack("<H", 0) + version.encode("utf-16-le") + b"\x00\x00"
    ver_sec = make_section(0x14, ver)

    body = depex_sec
    body += b"\x00" * (align(len(body), 4) - len(body))
    body += pe32_sec
    body += b"\x00" * (align(len(body), 4) - len(body))
    body += ui_sec
    body += b"\x00" * (align(len(body), 4) - len(body))
    body += ver_sec

    total = 24 + len(body)
    hdr = bytearray(24)
    hdr[0:16] = guid.bytes_le
    hdr[16] = 0  # header checksum, computed below
    hdr[17] = 0xAA  # fixed data checksum (Attributes bit 6 clear)
    hdr[18] = 0x07  # EFI_FV_FILETYPE_DXE
    hdr[19] = 0x00  # no alignment/checksum features
    hdr[20:23] = total.to_bytes(3, "little")
    hdr[23] = 0xF8  # state: DATA_VALID etc., Dell erase polarity (as in ser8989 FFS)
    hdr[16] = (-(sum(hdr) - hdr[17] - hdr[23])) & 0xFF
    assert (sum(hdr) - hdr[17] - hdr[23]) & 0xFF == 0

    ffs = bytes(hdr) + body
    assert len(ffs) == total
    return ffs


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("pe")
    ap.add_argument("out")
    ap.add_argument("--name", default="TurboEdgeDxe")
    ap.add_argument("--guid", default=str(TURBOEDGE_DXE_GUID))
    ap.add_argument("--version", default="0.1")
    a = ap.parse_args()
    pe = open(a.pe, "rb").read()
    ffs = build_ffs(pe, a.name, uuid.UUID(a.guid), a.version)
    open(a.out, "wb").write(ffs)
    import hashlib
    print(f"{a.out}: {len(ffs)} bytes, GUID {a.guid}")
    print(f"  sha256 {hashlib.sha256(ffs).hexdigest()}")


if __name__ == "__main__":
    main()
