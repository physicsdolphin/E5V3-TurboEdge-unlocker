#!/usr/bin/env python3
"""One-shot build: compile both UEFI front-ends and assemble dist/.

Produces:
  dist/turboedge-dxe.ffs   <- the artifact you insert into a BIOS image
                              (UEFITool "Insert after..." / patch_dell_image.py)
  dist/turboedge-dxe.efi   <- the bare PE driver; also loadable from the
                              UEFI Shell via `load` as a no-reflash alternative
  dist/turboedge.efi       <- the UEFI Shell application (diagnostics/tuning)

Usage:  python tools/build_all.py [extra TURBOEDGE_* env vars are honored]
"""
import hashlib
import pathlib
import shutil
import subprocess
import sys

HERE = pathlib.Path(__file__).resolve().parent
ROOT = HERE.parent
DIST = ROOT / "dist"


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

    # The deliverable for BIOS injection: the FFS container.
    ffs = DIST / "turboedge-dxe.ffs"
    run([sys.executable, HERE / "pack_ffs.py", dxe_pe, ffs], ROOT)

    shutil.copy2(dxe_pe, DIST / "turboedge-dxe.efi")
    shutil.copy2(app_pe, DIST / "turboedge.efi")

    print()
    for f in sorted(DIST.iterdir()):
        print(f"  {f.name:22s} {f.stat().st_size:6d} bytes  sha256:{sha(f)}")
    print("\nnext: python tools/patch_dell_image.py --image <base.bin> "
          f"--ffs {ffs} --preset r630|r430 --out <patched.bin>")


if __name__ == "__main__":
    main()
