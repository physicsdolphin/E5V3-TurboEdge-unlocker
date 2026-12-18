#!/usr/bin/env python3
"""Extract the 16 MB BIOS-region image from a Dell firmware update package.

The user downloads the official package themselves (support.dell.com), we
just unpack it — the firmware never leaves their machine through this repo.
Chain it straight into the patcher:

    python tools/extract_dell_pkg.py BIOS_KM6P8_WN64_2.19.0.EXE --out base.bin
    python tools/patch_dell_image.py --image base.bin --ffs dist/turboedge-dxe.ffs ...

Layout (validated on R630/R730/R430 2.19.0 packages): the .exe is a PE with a
ZIP overlay; the archive contains payload/<model>-<version>.hdr, which is a
small "$RBUT"-style header followed by the raw 16 MB BIOS region at 0x54.
"""
import argparse
import hashlib
import pathlib
import struct
import sys
import zipfile

BIOS_SIZE = 0x1000000
HDR_DATA_OFF = 0x54


def sanity(img: bytes, what: str):
    assert len(img) == BIOS_SIZE, f"{what}: {len(img):#x} bytes, want {BIOS_SIZE:#x}"
    assert img[0x310000 + 0x28:0x310000 + 0x2C] == b"_FVH", f"{what}: no outer FV at 0x310000"
    assert img[0xFFC000:0xFFC000 + 16] == bytes.fromhex("EAD0FF00F0000000000000000000272D"), \
        f"{what}: Startup-AP data missing"
    for off, name in ((0xD70060, "406F1"), (0xD78C60, "306F2")):
        cpuid = struct.unpack_from("<I", img, off + 12)[0]
        expected = 0x406F1 if name == "406F1" else 0x306F2
        assert cpuid == expected, f"{what}: microcode at {off:#x} is CPUID {cpuid:#x}, want {expected:#x}"
    print(f"  {what}: OK (FV, AP data, both microcode headers)")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("package", help="Dell firmware update .exe (as downloaded from support.dell.com)")
    ap.add_argument("--out", required=True, help="output 16 MB BIOS image path")
    a = ap.parse_args()

    pkg = pathlib.Path(a.package)
    with zipfile.ZipFile(pkg) as z:
        # payload/<model>-<ver>.hdr — pick the largest .hdr under payload/
        hdrs = [i for i in z.infolist() if i.filename.lower().endswith(".hdr") and "payload" in i.filename.lower()]
        if not hdrs:
            hdrs = [i for i in z.infolist() if i.filename.lower().endswith(".hdr")]
        assert hdrs, "no payload .hdr found in the package (is this a Dell BIOS exe?)"
        hdr = max(hdrs, key=lambda i: i.file_size)
        print(f"payload: {hdr.filename} ({hdr.file_size} bytes)")
        data = z.read(hdr)

    assert len(data) >= HDR_DATA_OFF + BIOS_SIZE, \
        f"hdr too small: {len(data):#x} (want >= {HDR_DATA_OFF + BIOS_SIZE:#x})"
    img = data[HDR_DATA_OFF:HDR_DATA_OFF + BIOS_SIZE]
    sanity(img, hdr.filename)
    sanity_tail = hashlib.sha256(img).hexdigest()

    out = pathlib.Path(a.out)
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_bytes(img)
    print(f"wrote {out} ({len(img)} bytes)")
    print(f"sha256 {sanity_tail}")


if __name__ == "__main__":
    main()
