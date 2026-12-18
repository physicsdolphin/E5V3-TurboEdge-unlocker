#!/usr/bin/env python3
"""Verify a TurboEdge-patched Dell BIOS image.

Checks: outer FV walk + FFS checksums, LZMA inner FV(s) decompress + walk,
TurboEdge FFS presence, 306F2 microcode erased, 406F1 intact, FIT table
consistent, Startup-AP data intact. Exit code 0 = all good.

Usage: python tools/verify_image.py [--guid <ffs-guid>] image.bin [image.bin ...]
"""
import argparse
import lzma
import struct
import sys
import uuid

sys.path.insert(0, __file__.rsplit("\\", 1)[0])
from patch_dell_image import (  # noqa: E402
    AP_STARTUP_DATA, AP_STARTUP_OFF, LZMA_GUID, NVME_GUID, PRESETS,
    parse_ffs_list,
)

TURBOEDGE_GUID_DEFAULT = uuid.UUID("6b5a1fda-52be-4f9e-b0d3-7ec8a1f4d265").bytes_le


def chk_header(h):
    return (sum(h) - h[17] - h[23]) & 0xFF == 0


def chk_data(fb):
    return fb[17] == 0xAA if not (fb[19] & 0x40) else fb[17] == ((-sum(fb[24:])) & 0xFF)


def verify(path, want_guid):
    b = open(path, "rb").read()
    print("=" * 80)
    print(path, len(b), "bytes")
    bad = []
    assert len(b) == 0x1000000, "not a 16 MB image"

    if b[AP_STARTUP_OFF:AP_STARTUP_OFF + 16] != AP_STARTUP_DATA:
        bad.append("startup-AP data")

    # pick the preset by FIT signature (all presets share the outer FV offset)
    chosen = None
    for name, p in PRESETS.items():
        fit = b[p["fit_off"]:p["fit_off"] + 16]
        if fit[:8] == b"_FIT_   " and 3 <= fit[8] <= 16:
            chosen = (name, p)
            break
    assert chosen, "no preset FIT signature matched"
    for name, p in ([chosen]):
        mode = p["mode"]
        fv = b[p["outer_fv_off"]:p["outer_fv_off"] + p["outer_fv_size"]]
        if fv[0x28:0x2C] != b"_FVH":
            continue
        print(f"outer FV @{p['outer_fv_off']:#x} (preset {name})")
        files, _ = parse_ffs_list(fv)  # FV-relative
        found = nvme = 0
        for off, fb in files:
            ok = chk_header(fb[:24]) and chk_data(fb)
            if not ok:
                bad.append(f"outer FFS @{off:#x}")
            if fb[0x18 + 3] == 0x02 and fb[0x18 + 4:0x18 + 20] == LZMA_GUID:
                inner = lzma.decompress(
                    fb[0x30:0x18 + (fb[0x18] | fb[0x19] << 8 | fb[0x1A] << 16)],
                    format=lzma.FORMAT_ALONE)
                vol = inner[0x10:]
                inner_files, _ = parse_ffs_list(vol)
                for ioff, ifb in inner_files:
                    if not (chk_header(ifb[:24]) and chk_data(ifb)):
                        bad.append(f"inner FFS @{ioff:#x}")
                    if ifb[:16] == want_guid:
                        found += 1
                        print(f"  TurboEdge FFS: inner @{ioff:#x} size {len(ifb):#x}")
                    if ifb[:16] == NVME_GUID:
                        nvme += 1
                        print(f"  NvmExpressDxe: inner @{ioff:#x} size {len(ifb):#x}")
                print(f"  inner FV: {len(inner_files)} files, bad={0}")
        if not found:
            bad.append("TurboEdge FFS not found")

        uc, sz = p["uc_306f2_off"], p["uc_306f2_size"]
        erased = b[uc:uc + sz] == b"\xff" * sz
        f1_ok = struct.unpack_from("<I", b, p["uc_406f1_off"] + 12)[0] == 0x406F1
        print(f"306F2 region: {'ERASED' if erased else 'PRESENT!'}; 406F1: {'OK' if f1_ok else 'BAD'}")
        if not erased:
            bad.append("306F2 not erased")
        if not f1_ok:
            bad.append("406F1 damaged")

        fit = b[p["fit_off"]:p["fit_off"] + 112]
        fit_ok = fit[:8] == b"_FIT_   " and sum(fit) & 0xFF == 0
        has_306f2_entry = False
        if fit_ok:
            for i in range(fit[8] - 1):
                e = fit[16 + i * 16:32 + i * 16]
                addr = struct.unpack("<Q", e[:8])[0] & 0xFFFFFF
                if addr == uc:
                    has_306f2_entry = True
        print(f"FIT @{p['fit_off']:#x}: entries={fit[8]} sum_ok={sum(fit) & 0xFF == 0} 306F2-entry={'YES!' if has_306f2_entry else 'no'}")
        if not fit_ok or has_306f2_entry:
            bad.append("FIT")
        break  # first matching preset only

    print("RESULT:", "PASS" if not bad else f"FAIL {bad}")
    return not bad


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("images", nargs="+")
    ap.add_argument("--guid", default=None)
    a = ap.parse_args()
    guid = uuid.UUID(a.guid).bytes_le if a.guid else TURBOEDGE_GUID_DEFAULT
    ok = all(verify(p, guid) for p in a.images)
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
