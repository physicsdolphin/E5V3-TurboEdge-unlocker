#!/usr/bin/env python3
"""Dell BIOS image pipeline: extract -> patch -> verify.

One entry point for everything that touches a 16 MB Dell BIOS image:

    # 1. unpack the official package you downloaded from support.dell.com
    python tools/dell_image.py extract BIOS_KM6P8_WN64_2.19.0.EXE --out base.bin

    # 2. inject a TurboEdge FFS, erase the 306F2 microcode, repair the FIT
    python tools/dell_image.py patch --image base.bin --ffs dist/turboedge-dxe.ffs \
        --preset r630 --lzma /path/to/lzma.exe --out patched.bin

    # 3. verify the result (re-parses the file from disk; also usable on any
    #    image, whatever produced it)
    python tools/dell_image.py verify patched.bin

The firmware never leaves the user's machine — this tool ships no images.
"""
import argparse
import hashlib
import lzma
import struct
import sys
import uuid
import zipfile
from pathlib import Path

# ---------------------------------------------------------------------------
# Shared constants
# ---------------------------------------------------------------------------

# Raw GUID byte order as stored in FFS/FV structures (NOT uuid.bytes_le).
LZMA_GUID = bytes.fromhex("98584EEE143959429D6EDC7BD79403CF")
NVME_GUID = bytes.fromhex("F4BDE35BCF53A346A6A973C34A6E5EE3")

TURBOEDGE_DXE_GUID = uuid.UUID("6b5a1fda-52be-4f9e-b0d3-7ec8a1f4d265").bytes_le

PRESETS = {
    "r630": {
        "models": "R630/R730/R730xd 2.19.0",
        "mode": "fv2end",
        "outer_fv_off": 0x310000,
        "outer_fv_size": 0x470000,
        "outer_file2_off": 0x204790,
        "uc_306f2_off": 0xD78C60,
        "uc_306f2_size": 0x9800,
        "uc_406f1_off": 0xD70060,
        "fit_off": 0xF99510,
    },
    "r430": {
        "models": "R430 (PVDNH) 2.19.0",
        "mode": "fv1",
        "outer_fv_off": 0x310000,
        "outer_fv_size": 0x470000,
        "outer_file1_guid": bytes.fromhex("93FD219E729C154C8C4BE77F1DB2D792"),
        "outer_file2_guid": bytes.fromhex("C1C746EEDCC9474F87106F89F0F50357"),
        "uc_306f2_off": 0xD78C60,
        "uc_306f2_size": 0x9800,
        "uc_406f1_off": 0xD70060,
        "fit_off": 0xF9CF90,
    },
}

AP_STARTUP_OFF = 0xFFC000
AP_STARTUP_DATA = bytes.fromhex("EAD0FF00F0000000000000000000272D")
UC_406F1_REV = 0x8C00
UC_306F2_SIZE_FIELD = 0x9800
BIOS_SIZE = 0x1000000


def align(v, n):
    return (v + n - 1) & ~(n - 1)


# ---------------------------------------------------------------------------
# FV / FFS parsing
# ---------------------------------------------------------------------------

def ffs_size(h):
    return h[20] | (h[21] << 8) | (h[22] << 16)


def fv_start(fv):
    hdrlen = struct.unpack_from("<H", fv, 0x30)[0]
    ext = struct.unpack_from("<H", fv, 0x34)[0]
    start = hdrlen
    if ext:
        extsz = struct.unpack_from("<I", fv, ext + 16)[0]
        start = max(start, ext + extsz)
    return align(start, 8)


def parse_ffs_list(fv, base=0):
    off = fv_start(fv)
    out = []
    while off + 24 <= len(fv):
        h = fv[off:off + 24]
        if h[:16] == b"\xff" * 16:
            break
        sz = ffs_size(h)
        if sz < 24 or off + sz > len(fv):
            raise ValueError(f"bad FFS at {off:#x} size {sz:#x}")
        out.append((base + off, fv[off:off + sz]))
        off = align(off + sz, 8)
    return out, base + off


def chk_header(h):
    return (sum(h) - h[17] - h[23]) & 0xFF == 0


def chk_data(fb):
    return fb[17] == 0xAA if not (fb[19] & 0x40) else fb[17] == ((-sum(fb[24:])) & 0xFF)


def fix_ffs_header_checksum(h):
    h = bytearray(h)
    h[16] = 0
    h[16] = (-(sum(h) - h[17] - h[23])) & 0xFF
    return bytes(h)


# ---------------------------------------------------------------------------
# LZMA (EDK2-compatible: ALONE header with a real uncompressed size field)
# ---------------------------------------------------------------------------

def get_lzma_stream(ffs):
    assert ffs[0x18 + 3] == 0x02, "not a GUIDed compressed section"
    sec_size = ffs[0x18] | (ffs[0x18 + 1] << 8) | (ffs[0x18 + 2] << 16)
    assert ffs[0x18 + 4:0x18 + 20] == LZMA_GUID, "not LZMA"
    dataoff = struct.unpack_from("<H", ffs, 0x18 + 20)[0]
    assert dataoff == 0x18 and struct.unpack_from("<H", ffs, 0x18 + 22)[0] == 1
    return ffs[0x18 + dataoff:0x18 + sec_size]


def lzma_compress_alone(data: bytes, lzma_exe=None) -> tuple[bytes, str]:
    """Prefers the proven external lzma.exe (marker-less stream, same encoder
    as the hardware-validated builds). Falls back to Python's lzma, whose
    ALONE stream carries an end-of-stream marker — accepted by EDK2 (decode
    success is judged by SZ_OK only), but not byte-identical to the stock
    format, so a warning is printed."""
    if lzma_exe:
        import os
        import subprocess
        import tempfile
        with tempfile.TemporaryDirectory() as td:
            i = os.path.join(td, "in.bin")
            o = os.path.join(td, "out.lzma")
            with open(i, "wb") as f:
                f.write(data)
            subprocess.run(
                [lzma_exe, "e", i, o, "-d24", "-fb64", "-lc3", "-lp0", "-pb2", "-a1"],
                check=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
            out = bytearray(open(o, "rb").read())
        assert out[0] == 0x5D and struct.unpack_from("<I", out, 1)[0] == 1 << 24
        assert struct.unpack_from("<Q", out, 5)[0] == len(data)
        assert lzma.decompress(bytes(out), format=lzma.FORMAT_ALONE) == data
        return bytes(out), "lzma.exe (validated format)"

    filt = [{"id": lzma.FILTER_LZMA1, "preset": 9 | lzma.PRESET_EXTREME, "dict_size": 1 << 24,
             "nice_len": 64, "lc": 3, "lp": 0, "pb": 2}]
    c = lzma.LZMACompressor(format=lzma.FORMAT_ALONE, filters=filt)
    out = bytearray(c.compress(data) + c.flush())
    assert out[0] == 0x5D, f"props byte {out[0]:#x}"
    assert struct.unpack_from("<I", out, 1)[0] == 1 << 24
    out[5:13] = struct.pack("<Q", len(data))
    check = bytearray(out)
    check[5:13] = b"\xff" * 8  # Python's strict decoder wants the unknown-size form
    assert lzma.decompress(bytes(check), format=lzma.FORMAT_ALONE) == data
    return bytes(out), "python-lzma (stream carries an EOS marker — EDK2-legal, untested on Dell)"


def rebuild_lzma_ffs(orig_ffs, new_stream):
    sec_off = 0x18
    guid_tail = orig_ffs[sec_off + 4:sec_off + 24]
    new_sec_size = 4 + len(guid_tail) + len(new_stream)
    new_sec = new_sec_size.to_bytes(3, "little") + bytes([0x02]) + guid_tail + new_stream
    hdr = bytearray(orig_ffs[:24])
    total = 24 + len(new_sec)
    hdr[20:23] = total.to_bytes(3, "little")
    hdr = bytearray(fix_ffs_header_checksum(hdr))
    return bytes(hdr) + new_sec


# ---------------------------------------------------------------------------
# extract: official Dell package -> 16 MB BIOS image
# ---------------------------------------------------------------------------

def extract_sanity(img: bytes, what: str):
    assert len(img) == BIOS_SIZE, f"{what}: {len(img):#x} bytes, want {BIOS_SIZE:#x}"
    assert img[0x310000 + 0x28:0x310000 + 0x2C] == b"_FVH", f"{what}: no outer FV at 0x310000"
    assert img[AP_STARTUP_OFF:AP_STARTUP_OFF + 16] == AP_STARTUP_DATA, f"{what}: Startup-AP data missing"
    for off, expected in ((0xD70060, 0x406F1), (0xD78C60, 0x306F2)):
        cpuid = struct.unpack_from("<I", img, off + 12)[0]
        assert cpuid == expected, f"{what}: microcode at {off:#x} is CPUID {cpuid:#x}, want {expected:#x}"


def cmd_extract(a):
    pkg = Path(a.package)
    with zipfile.ZipFile(pkg) as z:
        hdrs = [i for i in z.infolist() if i.filename.lower().endswith(".hdr") and "payload" in i.filename.lower()]
        if not hdrs:
            hdrs = [i for i in z.infolist() if i.filename.lower().endswith(".hdr")]
        assert hdrs, "no payload .hdr found in the package (is this a Dell BIOS exe?)"
        hdr = max(hdrs, key=lambda i: i.file_size)
        print(f"payload: {hdr.filename} ({hdr.file_size} bytes)")
        data = z.read(hdr)

    HDR_DATA_OFF = 0x54
    assert len(data) >= HDR_DATA_OFF + BIOS_SIZE, \
        f"hdr too small: {len(data):#x} (want >= {HDR_DATA_OFF + BIOS_SIZE:#x})"
    img = data[HDR_DATA_OFF:HDR_DATA_OFF + BIOS_SIZE]
    extract_sanity(img, hdr.filename)

    out = Path(a.out)
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_bytes(img)
    print(f"wrote {out} ({len(img)} bytes)")
    print(f"sha256 {hashlib.sha256(img).hexdigest()}")


# ---------------------------------------------------------------------------
# patch: inject FFS + erase 306F2 + repair FIT
# ---------------------------------------------------------------------------

def inject_fv2end(img: bytearray, p, ffs: bytes, lzma_exe=None):
    """R630/R730: write the FFS into the free tail of the compressed FV2."""
    off = p["outer_file2_off"]
    fv_end = p["outer_fv_off"] + p["outer_fv_size"]
    outer, _ = parse_ffs_list(bytes(img[p["outer_fv_off"]:fv_end]))  # FV-relative offsets
    target = None
    for foff, fb in outer:
        if foff == off:
            target = fb
    if target is None:
        for foff, fb in outer:
            if fb[0x18 + 4:0x18 + 20] == LZMA_GUID:
                target = fb
                off = foff
    assert target is not None, "outer FV2 file not found"
    inner = lzma.decompress(get_lzma_stream(target), format=lzma.FORMAT_ALONE)
    stream_hdr, vol = inner[:0x10], inner[0x10:]
    assert vol[0x28:0x2C] == b"_FVH"
    files, fend = parse_ffs_list(vol)
    free = len(vol) - fend
    assert free >= len(ffs), f"FV2 free space {free:#x} < FFS {len(ffs):#x}"
    newvol = vol[:fend] + ffs + b"\xff" * (len(vol) - fend - len(ffs))
    stream, method = lzma_compress_alone(stream_hdr + newvol, lzma_exe)
    new_ffs_file = rebuild_lzma_ffs(target, stream)
    hdr_len = fv_start(bytes(img[p["outer_fv_off"]:fv_end]))
    new_fv = bytearray(img[p["outer_fv_off"]:p["outer_fv_off"] + hdr_len])
    for foff, fb in outer:
        new_fv += new_ffs_file if foff == off else fb
        new_fv += b"\xff" * (align(len(new_fv), 8) - len(new_fv))
    assert len(new_fv) <= p["outer_fv_size"], "outer FV overflow"
    new_fv += b"\xff" * (p["outer_fv_size"] - len(new_fv))
    img[p["outer_fv_off"]:fv_end] = new_fv
    return off, method


def inject_fv1(img: bytearray, p, ffs: bytes, nvme5: bytes | None, lzma_exe=None):
    """R430: rebuild the compressed FV1; optional NvmExpressDxe_5 replace."""
    fv = bytes(img[p["outer_fv_off"]:p["outer_fv_off"] + p["outer_fv_size"]])
    outer, _ = parse_ffs_list(fv)
    f1 = f2 = None
    for foff, fb in outer:
        if fb[:16] == p["outer_file1_guid"]:
            f1 = (foff, fb)
        elif fb[:16] == p["outer_file2_guid"]:
            f2 = (foff, fb)
    assert f1 and f2, "outer FV1/FV2 files not found"
    inner = lzma.decompress(get_lzma_stream(f1[1]), format=lzma.FORMAT_ALONE)
    stream_hdr, vol = inner[:0x10], inner[0x10:]
    files, _ = parse_ffs_list(vol)
    newvol = bytearray(vol[:fv_start(vol)])
    done = nvme_seen = False
    for foff, fb in files:
        if fb[:16] == NVME_GUID:
            nvme_seen = True
            if nvme5 is not None:
                fb = nvme5
        newvol += fb
        newvol += b"\xff" * (align(len(newvol), 8) - len(newvol))
        if nvme_seen and not done:
            newvol += ffs
            newvol += b"\xff" * (align(len(newvol), 8) - len(newvol))
            done = True
    assert nvme_seen, "NvmExpressDxe not found in FV1 (insertion anchor)"
    assert len(newvol) <= len(vol), "FV1 overflow"
    newvol += b"\xff" * (len(vol) - len(newvol))
    stream, method = lzma_compress_alone(stream_hdr + bytes(newvol), lzma_exe)
    new_f1 = rebuild_lzma_ffs(f1[1], stream)

    new_fv = bytearray(fv[:fv_start(fv)])
    new_fv += new_f1
    new_fv += b"\xff" * (align(len(new_fv), 8) - len(new_fv))
    new_fv += f2[1]
    new_fv += b"\xff" * (align(len(new_fv), 8) - len(new_fv))
    assert len(new_fv) <= p["outer_fv_size"], "outer FV overflow"
    new_fv += b"\xff" * (p["outer_fv_size"] - len(new_fv))
    img[p["outer_fv_off"]:p["outer_fv_off"] + p["outer_fv_size"]] = new_fv
    return f1[0], method


def wipe_306f2_and_fix_fit(img: bytearray, p):
    uc, fit_off = p["uc_306f2_off"], p["fit_off"]
    assert len(img) == BIOS_SIZE
    assert struct.unpack_from("<I", img, uc + 12)[0] == 0x306F2, "306F2 microcode header mismatch"
    assert struct.unpack_from("<I", img, uc + 32)[0] == UC_306F2_SIZE_FIELD
    assert struct.unpack_from("<I", img, p["uc_406f1_off"] + 12)[0] == 0x406F1
    assert struct.unpack_from("<I", img, p["uc_406f1_off"] + 32)[0] == UC_406F1_REV

    fit = bytes(img[fit_off:fit_off + 112])
    assert fit[:8] == b"_FIT_   ", "FIT signature not found at preset offset"
    n = fit[8]
    assert fit[12:16] == bytes.fromhex("00018039")
    entries = [fit[16 + i * 16:32 + i * 16] for i in range(n - 1)]
    assert struct.unpack_from("<Q", img, fit_off + 16)[0] & 0xFFFFFF == p["uc_406f1_off"], "FIT[0] not 406F1"
    uc_entry = None
    for i, e in enumerate(entries):
        if (struct.unpack("<Q", e[:8])[0] & 0xFFFFFF) == uc:
            uc_entry = i
    assert uc_entry is not None, "306F2 entry not found in FIT"
    del entries[uc_entry]

    hdr = bytearray(fit[:16])
    hdr[8] = n - 1
    table = bytearray(hdr + b"".join(entries))
    table[15] = 0
    table[15] = (-sum(table)) & 0xFF
    region = bytes(table) + b"\x00" * 16
    assert len(region) == 112 and sum(region) & 0xFF == 0
    img[fit_off:fit_off + 112] = region
    img[uc:uc + p["uc_306f2_size"]] = b"\xff" * p["uc_306f2_size"]


def cmd_patch(a):
    p = PRESETS[a.preset]
    img = bytearray(open(a.image, "rb").read())
    assert len(img) == BIOS_SIZE, f"expected 16 MB image, got {len(img):#x}"
    assert img[AP_STARTUP_OFF:AP_STARTUP_OFF + 16] == AP_STARTUP_DATA, "Startup-AP data missing (wrong image?)"
    ffs = open(a.ffs, "rb").read()
    assert chk_header(ffs[:24]), "FFS header checksum bad"

    import os
    lzma_exe = a.lzma or os.environ.get("TURBOEDGE_LZMA_EXE")
    if lzma_exe and not os.path.exists(lzma_exe):
        raise SystemExit(f"lzma.exe not found at {lzma_exe}")

    if p["mode"] == "fv2end":
        assert a.nvme5 is None, "--nvme5 is only valid for r430"
        where, method = inject_fv2end(img, p, ffs, lzma_exe)
    else:
        nvme5 = open(a.nvme5, "rb").read() if a.nvme5 else None
        where, method = inject_fv1(img, p, ffs, nvme5, lzma_exe)
    print(f"compressor: {method}")

    wipe_306f2_and_fix_fit(img, p)

    assert img[AP_STARTUP_OFF:AP_STARTUP_OFF + 16] == AP_STARTUP_DATA
    out = bytes(img)
    open(a.out, "wb").write(out)
    print(f"preset {a.preset} ({p['models']}): FFS injected at outer-file {where:#x}")
    print(f"wrote {a.out}: {len(out)} bytes")
    print(f"sha256 {hashlib.sha256(out).hexdigest()}")


# ---------------------------------------------------------------------------
# verify: re-parse a patched image from disk
# ---------------------------------------------------------------------------

def cmd_verify(a):
    guid = uuid.UUID(a.guid).bytes_le if a.guid else TURBOEDGE_DXE_GUID
    ok = True
    for path in a.images:
        ok &= verify_one(path, guid)
    sys.exit(0 if ok else 1)


def verify_one(path, want_guid):
    b = open(path, "rb").read()
    print("=" * 80)
    print(path, len(b), "bytes")
    bad = []
    assert len(b) == BIOS_SIZE, "not a 16 MB image"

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
    name, p = chosen

    fv = b[p["outer_fv_off"]:p["outer_fv_off"] + p["outer_fv_size"]]
    assert fv[0x28:0x2C] == b"_FVH", "outer FV header missing"
    print(f"outer FV @{p['outer_fv_off']:#x} (preset {name})")
    files, _ = parse_ffs_list(fv)
    found = nvme = 0
    for off, fb in files:
        if not (chk_header(fb[:24]) and chk_data(fb)):
            bad.append(f"outer FFS @{off:#x}")
        if fb[0x18 + 3] == 0x02 and fb[0x18 + 4:0x18 + 20] == LZMA_GUID:
            inner = lzma.decompress(get_lzma_stream(fb), format=lzma.FORMAT_ALONE)
            inner_files, _ = parse_ffs_list(inner[0x10:])
            for ioff, ifb in inner_files:
                if not (chk_header(ifb[:24]) and chk_data(ifb)):
                    bad.append(f"inner FFS @{ioff:#x}")
                if ifb[:16] == want_guid:
                    found += 1
                    print(f"  TurboEdge FFS: inner @{ioff:#x} size {len(ifb):#x}")
                if ifb[:16] == NVME_GUID:
                    nvme += 1
                    print(f"  NvmExpressDxe: inner @{ioff:#x} size {len(ifb):#x}")
            print(f"  inner FV: {len(inner_files)} files")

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
            if (struct.unpack("<Q", e[:8])[0] & 0xFFFFFF) == uc:
                has_306f2_entry = True
    print(f"FIT @{p['fit_off']:#x}: entries={fit[8]} sum_ok={sum(fit) & 0xFF == 0} "
          f"306F2-entry={'YES!' if has_306f2_entry else 'no'}")
    if not fit_ok or has_306f2_entry:
        bad.append("FIT")

    print("RESULT:", "PASS" if not bad else f"FAIL {bad}")
    return not bad


# ---------------------------------------------------------------------------
# CLI
# ---------------------------------------------------------------------------

def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)

    ex = sub.add_parser("extract", help="official Dell exe -> 16 MB BIOS image")
    ex.add_argument("package")
    ex.add_argument("--out", required=True)
    ex.set_defaults(func=cmd_extract)

    pa = sub.add_parser("patch", help="inject FFS + erase 306F2 + repair FIT")
    pa.add_argument("--image", required=True)
    pa.add_argument("--ffs", required=True)
    pa.add_argument("--preset", required=True, choices=sorted(PRESETS))
    pa.add_argument("--nvme5", help="r430 only: replacement NvmExpressDxe_5 FFS")
    pa.add_argument("--lzma", default=None, help="path to 7-Zip lzma.exe (recommended)")
    pa.add_argument("--out", required=True)
    pa.set_defaults(func=cmd_patch)

    ve = sub.add_parser("verify", help="re-parse and check a patched image")
    ve.add_argument("images", nargs="+")
    ve.add_argument("--guid", default=None, help="expected TurboEdge FFS GUID")
    ve.set_defaults(func=cmd_verify)

    a = ap.parse_args()
    a.func(a)


if __name__ == "__main__":
    main()
