//! dellimg — Dell PowerEdge 13G/12G/11G BIOS image pipeline in one cross-platform binary.
//!
//!   dellimg <package.exe|payload.hdr|image.bin> --out <out.bin> [transforms...]
//!   dellimg servicetag <image.bin> <TAG> --out <out.bin>
//!   dellimg pack <in.efi> <out.ffs>
//!   dellimg params <file>...
//!   dellimg info [--tsv] <file>...
//!   dellimg verify <image.bin>...
//!
//! Inputs are recognised by content, not by name: the official Dell Update
//! Package for Windows (`.exe`, PE with a zip overlay) or Linux (`.BIN`, shell
//! script with a tar.gz appended), the `payload/*.hdr` it contains ("$RBU"
//! header + 4/8/16 MB image + trailer), or a raw 4/8/16 MB image. An image that
//! already went through dellimg can be fed back in for further transforms;
//! a transform that is already in effect is reported and leaves the image
//! alone, and an image never ends up with two TurboEdge DXE drivers.
//!
//! Dell 13G images (16 MB) carry a GUIDed-LZMA DXE volume inside an outer FV;
//! 12G/Rx20 images (8 MB, LZMA) and 11G/Rx10 images (4 MB, Tiano/EFI 5-bit
//! Huffman) carry an `EFIL` compatibility-layer descriptor table pointing at
//! DxeIpl/DxeCore and one embedded DXE volume (`DXEMain`). Both layouts support
//! the same `--nvme 5|4|small|min` insertion; EFI-layer images recompress the
//! modified DXE volume into its existing descriptor slot, requiring the new
//! stream to fit in the old one.
//!
//! Compression is pure Rust: 13G uses lzma-sdk-rs with the hardware-validated
//! 16 MiB dictionary/lc3-lp0-pb2/64-fast-byte settings; 12G uses LZMA-alone
//! with the 7-Zip `-mx=9` normalized settings (273 fast bytes, 152 match
//! cycles) that reproduce the R720/R420 golden images byte for byte; 11G uses
//! the built-in Tiano/EFI compressor. Every recompressed volume is decoded and
//! compared before it is written.

mod efildr;
mod fw;
mod image;
mod nvram;
mod report;
mod tiano;
mod tune;

use std::env;
use std::io::Write;
use std::path::{Path, PathBuf};

use fw::*;
use turboedge_core::params::PARAM_SIZE;
use image::{fit_patch, is_image_container, load_input, AnyImage, FitOutcome, Found, NvmeSet, Placed};
use report::{gather, info_human, info_tsv, verify_one, INFO_TSV_HEADER};
use tune::{cmd_bake, cmd_tune, BakeTarget, PARAMS_HELP};

const USAGE: &str = "dellimg - Dell PowerEdge 13G/12G/11G BIOS image pipeline

usage:
  dellimg <package.exe|package.BIN|payload.hdr|image.bin> --out <out.bin> [transforms...]
        extract the 4/8/16 MB BIOS image and apply transforms; an image that
        already went through dellimg may be fed back in for further transforms
  dellimg bake [--pei] <out.ffs> [--repo <dir>] [--] <parameters...>
                                     compile the TurboEdge DXE driver (with
                                     --pei: the PEI module) with these
                                     parameters and wrap it (needs the sources)
  dellimg tune <template.ffs> <out.ffs> [--] <parameters...>
                                     the same, without a compiler: rewrite
                                     the parameter block of a built driver
  dellimg servicetag <image.bin> <TAG> --out <out.bin>
                                     change only the Dell ServiceTag stored in
                                     the image's NVRAM stores (BIOS_NVRAM and
                                     BIOS_NVRAM_BACKUP): 7 letters/digits, case
                                     folded to upper case; every other byte of
                                     the image is preserved
  dellimg pack <in.efi> <out.ffs>    wrap a PE driver in its FFS container
  dellimg pack-pei <in.efi> <out.ffs> wrap a PE module in its PEIM FFS container
                                     (PEI depex: PI-spec OR AMI MP-services PPI)
  dellimg params <file>...           show the TurboEdge DXE parameters inside a
                                     driver (.efi/.ffs), package or image
  dellimg info [--tsv] <file>...     what an image is made of (changes nothing)
  dellimg verify <image.bin>...      re-parse finished images, PASS/FAIL

transforms:
  --nvme 5|4|small|min   put that NvmExpressDxe variant into --nvme-fv; any
                         NvmExpressDxe already in the image is removed first
  --nvme-fv <N>          volume receiving --nvme (default 1): on 13G images 1,
                         2, ... are the compressed DXE volumes and 0 the outer
                         FV; on 12G/11G EFIL images 1.. are the embedded DXE
                         volumes (normally just volume 1)
  --ffs <path>           insert a driver FFS into --ffs-fv (in the free space
                         after existing files); a TurboEdge DXE already in the
                         image is reported with its parameters and replaced
  --ffs-fv <N>           volume receiving --ffs (default 2 on 13G, 1 on EFI)
  --fit-patch            erase the Haswell-EP-family microcodes (306F2/F3/F4)
                         + repair the FIT (implied by --ffs; 13G images only)
  --brand / --no-brand   the model strings in the platform table (the source
                         of the POST banner line next to the BIOS version and
                         the iDRAC IP) change \"PowerEdge\" to \"TurboEdge\"
                         (same length, in place) — on by default; every other
                         module keeps Dell's stock strings
  --hdr-out <path>       also write the modified $RBU .hdr wrapper (original
                         header + image + original trailer; Dell signature
                         becomes invalid). Needs an input package/.hdr with a
                         $RBU wrapper
  --nvme-dir <dir>       NvmExpressDxe variant directory
  --yes                  replace an existing TurboEdge DXE without asking
  --extract              no-op: extraction is the default when no transform is given

A file goes into the volume asked for; on 13G, when that one has no room it
goes into the next one that has (other compressed volume, then the outer FV)
and a note says so. On 12G/11G EFIL images the modified DXE volume must
recompress into the existing descriptor slot; the new stream must be no larger
than the original and the remainder of the slot is filled with 0xFF (same
layout, total EFIL/module sizes and boot block preserved). Repeated transforms
are reported, not redone: an identical NvmExpressDxe, an already-erased 306F2
microcode or a byte-identical TurboEdge DXE leave the image unchanged. The
image never ends up with more than one TurboEdge DXE.
Exit codes: 0 ok, 1 error, 2 usage, 3 an existing TurboEdge DXE was not
overwritten.

parameters (bake / tune):
PARAMS_HELP";

fn usage_text() -> String {
    USAGE.replacen("PARAMS_HELP", PARAMS_HELP, 1)
}

fn usage() -> ! {
    eprintln!("{}", usage_text());
    std::process::exit(2);
}

struct Args {
    input: PathBuf,
    out: PathBuf,
    hdr_out: Option<PathBuf>,
    nvme: Option<String>,
    nvme_fv: usize,
    nvme_fv_given: bool,
    nvme_dir: Option<PathBuf>,
    ffs: Option<PathBuf>,
    ffs_fv: usize,
    ffs_fv_given: bool,
    fit_patch: bool,
    yes: bool,
    /// `--brand` is on by default; `--no-brand` turns it off. `brand_given`
    /// distinguishes an explicit `--brand` (hard error on unsupported images)
    /// from the default (silently skipped there).
    brand: bool,
    brand_given: bool,
}


fn val<'a>(av: &'a [String], i: &mut usize, flag: &str) -> &'a str {
    *i += 1;
    av.get(*i).map(String::as_str).unwrap_or_else(|| {
        eprintln!("dellimg: missing value for {flag}");
        usage();
    })
}

/// A volume argument: 0 = the outer FV itself, 1.. = a compressed DXE volume.
fn parse_fv(av: &[String], i: &mut usize, flag: &str) -> usize {
    let v = val(av, i, flag);
    match v.parse::<usize>() {
        Ok(n) => n,
        _ => {
            eprintln!("dellimg: {flag} expects a volume number (0 = the outer FV, 1, 2, ...), got {v:?}");
            usage();
        }
    }
}

fn parse_image_args(av: &[String]) -> Args {
    let mut a = Args {
        input: PathBuf::new(),
        out: PathBuf::new(),
        hdr_out: None,
        nvme: None,
        nvme_fv: 1,
        nvme_fv_given: false,
        nvme_dir: None,
        ffs: None,
        ffs_fv: 2,
        ffs_fv_given: false,
        fit_patch: false,
        yes: false,
        brand: true,
        brand_given: false,
    };
    let (mut have_input, mut have_out) = (false, false);
    let mut i = 0;
    while i < av.len() {
        match av[i].as_str() {
            "--out" => {
                a.out = PathBuf::from(val(av, &mut i, "--out"));
                have_out = true;
            }
            "--hdr-out" => a.hdr_out = Some(PathBuf::from(val(av, &mut i, "--hdr-out"))),
            "--nvme" => a.nvme = Some(val(av, &mut i, "--nvme").to_owned()),
            "--nvme-fv" => {
                a.nvme_fv = parse_fv(av, &mut i, "--nvme-fv");
                a.nvme_fv_given = true;
            }
            "--ffs" => a.ffs = Some(PathBuf::from(val(av, &mut i, "--ffs"))),
            "--ffs-fv" => {
                a.ffs_fv = parse_fv(av, &mut i, "--ffs-fv");
                a.ffs_fv_given = true;
            }
            "--fit-patch" | "--fit_patch" => a.fit_patch = true,
            "--brand" => {
                a.brand = true;
                a.brand_given = true;
            }
            "--no-brand" => {
                a.brand = false;
                a.brand_given = true;
            }
            "--nvme-dir" => a.nvme_dir = Some(PathBuf::from(val(av, &mut i, "--nvme-dir"))),
            "--yes" | "-y" => a.yes = true,
            "--extract" => {}
            s if !s.starts_with("--") && !have_input => {
                a.input = PathBuf::from(s);
                have_input = true;
            }
            s => {
                eprintln!("dellimg: unexpected or duplicate argument {s:?}");
                usage();
            }
        }
        i += 1;
    }
    if !have_input {
        eprintln!("dellimg: an input package, .hdr or image is required");
        usage();
    }
    if !have_out {
        eprintln!("dellimg: --out is required");
        usage();
    }
    a
}

fn find_nvme_dir(explicit: &Option<PathBuf>) -> PathBuf {
    if let Some(d) = explicit {
        return d.clone();
    }
    let mut cands: Vec<PathBuf> = Vec::new();
    if let Ok(cwd) = env::current_dir() {
        cands.push(cwd.join("tools/nvmexpressdxe"));
        cands.push(cwd.join("nvmexpressdxe"));
    }
    if let Ok(exe) = env::current_exe() {
        // tools/dellimg/target/release/dellimg.exe -> tools/nvmexpressdxe
        for base in exe.ancestors().skip(1).take(5) {
            cands.push(base.join("nvmexpressdxe"));
            cands.push(base.join("tools/nvmexpressdxe"));
        }
    }
    cands.into_iter().find(|p| p.is_dir()).unwrap_or_else(|| PathBuf::from("tools/nvmexpressdxe"))
}

fn nvme_set(a: &Args) -> Result<NvmeSet, String> {
    NvmeSet::load(find_nvme_dir(&a.nvme_dir))
}

fn confirm(prompt: &str) -> bool {
    print!("{prompt}");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    match std::io::stdin().read_line(&mut line) {
        Ok(0) => {
            println!();
            false // end of input: nobody answered
        }
        Ok(_) => matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes"),
        Err(_) => false,
    }
}

const IS_NVME: fn(&[u8]) -> bool = |ffs: &[u8]| ffs.len() >= 16 && ffs[..16] == NVME_GUID;

/// The image already carries exactly the file that is about to be inserted:
/// `Some((where it is, true))` when the user named a volume and the file sits
/// in another one, `Some((where, false))` when it is where it belongs.
fn carried(existing: &[Found], want: &[u8], fv: usize, fv_given: bool) -> Option<(Found, bool)> {
    let [e] = existing else { return None };
    (e.ffs == want).then(|| (e.clone(), fv_given && e.fv != fv))
}

fn print_note(flag: &str, fv_flag: &str, p: &Placed) {
    if let Some(n) = &p.note {
        println!("{flag}: note: {n} - pass {fv_flag} {} to ask for that placement", p.fv);
    }
}

/// Describe a driver found in an image: where it is and what it is — and,
/// for a TurboEdge build, what it will do at boot.
fn print_found(e: &Found) {
    let m = module_of_ffs(e.off, e.ffs.clone());
    let name = if m.name.is_empty() { guid_hex(&m.guid) } else { m.name.clone() };
    println!("  {name} in {} ({} bytes, sha256[..12] {})", e.where_(), e.ffs.len(), &sha256_hex(&e.ffs)[..12]);
    if !is_turboedge(&e.ffs) {
        return;
    }
    let blocks = m.pe.as_deref().map(tecf_blocks).unwrap_or_default();
    match blocks.as_slice() {
        [(at, b)] => {
            println!("    parameter block at PE+{at:#x}:");
            for line in b.to_string().lines() {
                println!("      {line}");
            }
            println!("    build knobs: {}", b.knobs());
        }
        [] => println!("    no readable parameter block (FFS GUID match only)"),
        _ => println!("    {} parameter blocks (ambiguous)", blocks.len()),
    }
}

fn cmd_image(a: &Args) -> i32 {
    let loaded = load_input(&a.input);
    println!("source: {}", loaded.source);
    if a.hdr_out.is_some() && loaded.wrap.is_none() {
        die("--hdr-out requires a $RBU .hdr input (or a package containing one)");
    }
    let wrap = loaded.wrap;
    let mut image = match AnyImage::open(loaded.img) {
        Ok(im) => im,
        Err(e) => die(format!("{}: {e}", a.input.display())),
    };
    let is_efi = image.is_efildr();
    if let AnyImage::EfiLdr(efi) = &image {
        println!(
            "EFIL @{:#x} ({:#x} bytes): {} entries, {} embedded DXE volume(s), boot block @{:#x}",
            efi.base(),
            efi.total(),
            efi.entries.len(),
            efi.fv_count(),
            efi.boot_off()
        );
        if let Some(m) = &efi.layout.module {
            println!(
                "Efildr64 module @{:#x}: file {:#x}, mem {:#x}, codec hint {}",
                m.off, m.file_size, m.mem_size, m.codec_hint
            );
        }
        if a.fit_patch {
            die("--fit-patch: only supported for 13G outer-FV images; this is an EFI compatibility-layer image");
        }
    } else if let AnyImage::Gen13(im) = &image {
        println!(
            "outer FV @{:#x}: {} files, {} compressed DXE volume(s)",
            im.outer_off,
            im.file_count(),
            im.fv_count()
        );
        if im.outer_off != OUTER_FV_OFF {
            println!("note: the DXE volumes sit at {:#x}, not at the usual {OUTER_FV_OFF:#x}", im.outer_off);
        }
    }
    let vol = |fv: usize| if is_efi { format!("EFI volume {fv}") } else { vol_name(fv) };
    // 13G defaults --ffs-fv to 2; EFI images usually have a single embedded
    // DXE volume, so an unspecified --ffs-fv maps to volume 1.
    let ffs_fv = if is_efi && !a.ffs_fv_given { 1 } else { a.ffs_fv };
    let mut changed = false;

    // ---- --nvme ---------------------------------------------------------
    if let Some(variant) = &a.nvme {
        let set = nvme_set(a).unwrap_or_else(|e| die(e));
        let want = set.variant(variant).unwrap_or_else(|e| die(e));
        let Some((_, fname)) = NVME_VARIANTS.iter().find(|(k, _)| k == variant) else {
            eprintln!("dellimg: unknown --nvme variant {variant:?} (want 5|4|small|min)");
            usage();
        };
        let existing = image.find_all(IS_NVME);
        if let Some((e, false)) = carried(&existing, want, a.nvme_fv, a.nvme_fv_given) {
            println!(
                "--nvme {variant}: ALREADY DONE - the image already carries that identical driver ({fname}) in {}; nothing changed",
                e.where_()
            );
        } else {
            if let Some((e, true)) = carried(&existing, want, a.nvme_fv, a.nvme_fv_given) {
                println!(
                    "--nvme: NOTICE - the image already carries that identical driver in {}, but --nvme-fv {} was asked for: moving it",
                    e.where_(),
                    a.nvme_fv
                );
            }
            for e in existing.iter().filter(|e| e.ffs != want) {
                let known = set.identify(&e.ffs).map(|k| format!("variant {k}")).unwrap_or_else(|| "not one of the known variants".to_string());
                println!("--nvme {variant}: removing the existing NvmExpressDxe in {} ({known}, {} bytes)", e.where_(), e.ffs.len());
            }
            let had = existing.len();
            image.remove_all(IS_NVME);
            let p = image.insert_where_it_fits(a.nvme_fv, want).unwrap_or_else(|e| die(format!("--nvme: {e}")));
            println!(
                "--nvme {variant}: {fname} inserted into {} at offset {:#x}{}",
                vol(p.fv),
                p.at,
                if had == 0 { " (the image had no NvmExpressDxe)" } else { "" }
            );
            print_note("--nvme", "--nvme-fv", &p);
            changed = true;
        }
    }

    // ---- --ffs ----------------------------------------------------------
    if let Some(ffs_path) = &a.ffs {
        let new = read(ffs_path);
        if !ffs_looks_complete(&new) {
            die(format!("--ffs: {} is not a complete FFS file (header/data checksum or size)", ffs_path.display()));
        }
        if new.len() >= 24 && new[18] == FFS_TYPE_PEIM {
            die(
                "--ffs: this is a PEIM (the TurboEdge PEI module) - it belongs in a board's PEI volume, \
                 not a Dell DXE volume: inject it with UEFITool/mmtool instead (Dell has no S3, so Dell \
                 images need no PEIM at all)",
            );
        }
        // A TurboEdge DXE driver is recognised by its GUID or its parameter
        // block, any other file by its GUID alone: an image never holds a
        // driver twice. The FFS type is part of the identity — a TurboEdge
        // PEIM (type 0x06) must never be deduplicated against the DXE driver.
        let is_te = is_turboedge(&new);
        let same_driver = |f: &[u8]| {
            f.len() >= 24 && f[18] == new[18]
                && ((f[..16] == new[..16]) || (is_te && is_turboedge(f)))
        };
        let existing = image.find_all(same_driver);
        let same = carried(&existing, &new, ffs_fv, a.ffs_fv_given);
        if existing.is_empty() {
            let p = image.insert_where_it_fits(ffs_fv, &new).unwrap_or_else(|e| die(format!("--ffs: {e}")));
            println!("--ffs: {} inserted into {} at offset {:#x}", ffs_path.display(), vol(p.fv), p.at);
            print_note("--ffs", "--ffs-fv", &p);
            changed = true;
        } else {
            println!(
                "--ffs: NOTICE - this image already contains {}:",
                if is_te { "a TurboEdge DXE" } else { "a file with this GUID" }
            );
            for e in &existing {
                print_found(e);
            }
            if let Some((e, false)) = &same {
                println!(
                    "--ffs: ALREADY DONE - {} is byte-identical to the driver already present in {}; nothing changed",
                    ffs_path.display(),
                    e.where_()
                );
            } else {
                if let Some((e, true)) = &same {
                    println!(
                        "--ffs: --ffs-fv {} was asked for, but the identical driver sits in {}: moving it",
                        ffs_fv,
                        e.where_()
                    );
                } else if a.yes {
                    println!("--ffs: --yes given, replacing it");
                } else if !confirm(&format!("--ffs: overwrite it with {}? [y/N] ", ffs_path.display())) {
                    println!("--ffs: not overwritten - nothing was written (rerun with --yes to replace the existing driver)");
                    return 3;
                }
                let n = image.remove_all(same_driver);
                let p = image.insert_where_it_fits(ffs_fv, &new).unwrap_or_else(|e| die(format!("--ffs: {e}")));
                println!(
                    "--ffs: removed {n} existing driver(s) and inserted {} into {} at offset {:#x}",
                    ffs_path.display(),
                    vol(p.fv),
                    p.at
                );
                print_note("--ffs", "--ffs-fv", &p);
                changed = true;
            }
        }
        if is_te {
            let m = module_of_ffs(0, new);
            if let Some(pe) = &m.pe {
                for (_, b) in tecf_blocks(pe) {
                    println!("  new driver parameters:");
                    for line in b.to_string().lines() {
                        println!("    {line}");
                    }
                }
            }
        }
    }

    let was_dirty = image.is_dirty();
    if let Err(e) = image.flush() {
        die(e);
    }
    changed |= was_dirty;

    // ---- --brand (13G only; on by default, --no-brand opts out) ---------
    // Runs on the flushed image: the POST banner's model line comes from
    // DpiPlatformIdPei, a raw uncompressed module behind the microcode whose
    // UTF-16 strings are the only plain-text "PowerEdge" outside the
    // compressed volumes (the PK certificate stores ASCII).
    if a.brand {
        match &mut image {
            AnyImage::Gen13(im) => {
                let n = im.brand("PowerEdge", "TurboEdge");
                if n == 0 {
                    println!("--brand: ALREADY DONE - no plain-text \"PowerEdge\" model strings left; nothing changed");
                } else {
                    println!("--brand: {n} × \"PowerEdge\" → \"TurboEdge\" (POST banner model strings)");
                    changed = true;
                }
            }
            _ if a.brand_given => die("--brand: only supported for 13G outer-FV images"),
            // the default silently skips image shapes without Dell boot strings
            _ => {}
        }
    }

    // Never two TurboEdge DXE drivers in one image (a TurboEdge PEIM, type
    // 0x06, lives in a PEI volume this tool does not manage and does not count).
    let left = image.find_all(is_turboedge_dxe);
    if left.len() > 1 {
        die(format!("refusing to write: the image would hold {} TurboEdge DXE drivers", left.len()));
    }

    // ---- --fit-patch (13G only; --ffs implies it there) ------------------
    if !is_efi && (a.ffs.is_some() || a.fit_patch) {
        let AnyImage::Gen13(im) = &mut image else { unreachable!() };
        match fit_patch(&mut im.img) {
            Ok(FitOutcome::Erased { patches, fit_off }) => {
                for p in &patches {
                    println!(
                        "--fit-patch: erased the {:#x} microcode (rev {:#x}) at {:#x} ({:#x} bytes), removed FIT entry {} in the FIT at {fit_off:#x}",
                        p.cpuid, p.rev, p.off, p.size, p.entry
                    );
                }
                changed = true;
            }
            Ok(FitOutcome::AlreadyAbsent) => println!(
                "--fit-patch: ALREADY DONE - no Haswell-EP (306F2/F3/F4) microcode is present and no FIT entry refers to one (erased by an earlier run, or never present); FIT untouched"
            ),
            Err(e) => die(format!("--fit-patch: {e}")),
        }
    }

    if !changed {
        println!("no transform changed anything - the output is the input image as extracted");
    }
    if let Some(p) = a.out.parent() {
        if !p.as_os_str().is_empty() {
            std::fs::create_dir_all(p).ok();
        }
    }
    let out_img = image.img();
    std::fs::write(&a.out, out_img).unwrap_or_else(|e| die(format!("cannot write {}: {e}", a.out.display())));
    println!("wrote {} ({} bytes)\nsha256 {}", a.out.display(), out_img.len(), sha256_hex(out_img));
    if let Some(hout) = &a.hdr_out {
        let wrap = wrap.as_ref().expect("checked above");
        let mut full = Vec::with_capacity(wrap.header.len() + out_img.len() + wrap.trailer.len());
        full.extend_from_slice(&wrap.header);
        full.extend_from_slice(out_img);
        full.extend_from_slice(&wrap.trailer);
        if let Some(p) = hout.parent() {
            if !p.as_os_str().is_empty() {
                std::fs::create_dir_all(p).ok();
            }
        }
        std::fs::write(hout, &full).unwrap_or_else(|e| die(format!("cannot write {}: {e}", hout.display())));
        println!(
            "wrote {} ({} bytes; $RBU header + modified image + original trailer; Dell's .hdr signature is no longer valid)\nsha256 {}",
            hout.display(),
            full.len(),
            sha256_hex(&full)
        );
    }
    0
}

// ---------------------------------------------------------------------------
// params: TurboEdge parameters inside a driver, package or image
// ---------------------------------------------------------------------------

fn cmd_params(paths: &[String]) {
    for p in paths {
        let path = Path::new(p);
        println!("{}", "=".repeat(78));
        println!("{}", path.display());
        let d = read(path);
        if is_image_container(&d) {
            let loaded = load_input(path);
            let img = &loaded.img;
            match AnyImage::open(img.clone()) {
                Ok(image) => {
                    let found = image.find_all(is_turboedge);
                    if found.is_empty() {
                        println!("no TurboEdge DXE in this image");
                    }
                    for e in &found {
                        print_found(e);
                    }
                }
                Err(e) => println!("cannot parse the image: {e}"),
            }
        } else if d.starts_with(b"MZ") {
            let blocks = tecf_blocks(&d);
            if blocks.is_empty() {
                println!("no TECF parameter block in this PE image");
            }
            for (at, b) in &blocks {
                println!("parameter block at PE+{at:#x} ({} bytes):", PARAM_SIZE);
                for line in b.to_string().lines() {
                    println!("  {line}");
                }
                println!("build knobs: {}", b.knobs());
            }
        } else {
            let m = module_of_ffs(0, d.clone());
            let blocks = m.pe.as_deref().map(tecf_blocks).unwrap_or_default();
            if blocks.is_empty() {
                println!("no TECF parameter block in this FFS file");
            }
            for (at, b) in &blocks {
                println!("FFS {} ({}): parameter block at PE+{at:#x}:", guid_hex(&m.guid[..4]), m.name);
                for line in b.to_string().lines() {
                    println!("  {line}");
                }
                println!("build knobs: {}", b.knobs());
            }
        }
    }
}

// ---------------------------------------------------------------------------
// info
// ---------------------------------------------------------------------------

fn cmd_info(paths: &[String], tsv: bool) {
    let nvme = NvmeSet::load(find_nvme_dir(&None)).ok();
    if tsv {
        println!("{INFO_TSV_HEADER}");
    }
    for p in paths {
        let path = Path::new(p);
        let loaded = load_input(path);
        match gather(&loaded.img, nvme.as_ref()) {
            Ok(f) => {
                if tsv {
                    println!("{}", info_tsv(path, &f));
                } else {
                    info_human(path, &loaded.source, &f);
                }
            }
            Err(e) => {
                if tsv {
                    println!("{}\tERROR\t{e}", path.display());
                } else {
                    println!("{}: {e}", path.display());
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// servicetag: change only the Dell ServiceTag in the NVRAM stores
// ---------------------------------------------------------------------------

fn cmd_service_tag(av: &[String]) -> i32 {
    let mut out: Option<PathBuf> = None;
    let mut pos: Vec<String> = Vec::new();
    let mut i = 0;
    while i < av.len() {
        match av[i].as_str() {
            "--out" => {
                i += 1;
                let Some(v) = av.get(i) else {
                    eprintln!("dellimg: missing value for --out");
                    usage();
                };
                out = Some(PathBuf::from(v));
            }
            s if s.starts_with("--") => {
                eprintln!("dellimg: unexpected argument {s:?}");
                usage();
            }
            s => pos.push(s.to_owned()),
        }
        i += 1;
    }
    if pos.len() != 2 || out.is_none() {
        eprintln!("dellimg: usage: dellimg servicetag <image.bin> <TAG> --out <out.bin>");
        usage();
    }
    let input = Path::new(&pos[0]);
    let out = out.unwrap();
    let loaded = load_input(input);
    println!("source: {}", loaded.source);
    let mut img = loaded.img;
    if img.len() != IMAGE_SIZE {
        die(format!(
            "servicetag: only 16 MB 13G images carry the Dell NVRAM attribute stores ({} is {} bytes)",
            input.display(),
            img.len()
        ));
    }
    let edit = match nvram::set_service_tag(&mut img, &pos[1]) {
        Ok(e) => e,
        Err(e) => die(format!("servicetag: {e}")),
    };
    if edit.stores.iter().any(|c| c.changed) {
        let mut olds: Vec<String> = edit.stores.iter().filter_map(|c| c.old_tag.clone()).collect();
        olds.sort();
        olds.dedup();
        let from = if olds.is_empty() { "(none)".to_string() } else { olds.join("/") };
        println!("servicetag: {from} -> {} (only the Dell NVRAM ServiceTag records change)", edit.tag);
    } else {
        println!(
            "servicetag: ALREADY DONE - all {} store(s) already hold {}; nothing changed",
            edit.stores.len(),
            edit.tag
        );
    }
    for c in &edit.stores {
        if c.changed {
            let old = match c.old_record {
                Some(o) => format!("marked record @{o:#x} inactive, "),
                None => "no previous live record, ".to_string(),
            };
            println!(
                "  store @{:#x}: {old}appended {}-byte live ServiceTag record @{:#x}{}",
                c.base,
                c.new_size,
                c.new_record,
                if edit.compacted.contains(&c.base) { " (after compacting inactive records)" } else { "" }
            );
        } else {
            println!("  store @{:#x}: already {} (live record @{:#x})", c.base, edit.tag, c.new_record);
        }
    }
    if let Some(p) = out.parent() {
        if !p.as_os_str().is_empty() {
            std::fs::create_dir_all(p).ok();
        }
    }
    std::fs::write(&out, &img).unwrap_or_else(|e| die(format!("cannot write {}: {e}", out.display())));
    println!("wrote {} ({} bytes)\nsha256 {}", out.display(), img.len(), sha256_hex(&img));
    0
}

// ---------------------------------------------------------------------------
// pack: PE driver -> FFS container (DEPEX: MP Services only)
// ---------------------------------------------------------------------------

fn make_section(typ: u8, content: &[u8]) -> Vec<u8> {
    let sz = 4 + content.len();
    let mut s = Vec::with_capacity(sz);
    s.extend_from_slice(&(sz as u32).to_le_bytes()[..3]);
    s.push(typ);
    s.extend_from_slice(content);
    s
}

fn utf16z(s: &str) -> Vec<u8> {
    s.encode_utf16().chain(std::iter::once(0)).flat_map(u16::to_le_bytes).collect()
}

/// The FFS bytes for a TurboEdge driver or PEIM. Same shape for both —
/// DEPEX + PE32 + UI + VERSION, attributes 0 (fixed `0xAA` data checksum) —
/// with exactly three differences: the file GUID, the FFS type (0x07 vs
/// 0x06) and the dependency expression. The DXE driver waits for the MP
/// Services protocol; the PEI module waits for *either* MP-services PPI —
/// the PI-spec GUID it actually calls through, or the AMI variant
/// ser8989's module anchors on (docs/ser8989-re.md §10.1) — so it dispatches
/// on whichever one the board installs.
fn build_ffs(pe: &[u8], target: BakeTarget) -> (Vec<u8>, Vec<(usize, ParamBlock)>) {
    let (guid, ffs_type, depex_type, depex, ui) = match target {
        BakeTarget::Dxe => (
            TURBOEDGE_DXE_GUID,
            FFS_TYPE_DRIVER,
            SEC_TYPE_DEPEX,
            vec![vec![0x02], MP_SERVICES_GUID.to_vec(), vec![0x08]].concat(),
            "TurboEdgeDxe",
        ),
        BakeTarget::Pei => (
            TURBOEDGE_PEI_GUID,
            FFS_TYPE_PEIM,
            SEC_TYPE_PEI_DEPEX,
            vec![
                vec![0x02],
                MP_SERVICES_PPI_GUID.to_vec(),
                vec![0x04], // OR
                vec![0x02],
                MP_SERVICES_PPI_GUID_AMI.to_vec(),
                vec![0x08], // END
            ]
            .concat(),
            "TurboEdgePei",
        ),
    };

    let blocks = tecf_blocks(pe);
    let mut body = make_section(depex_type, &depex);
    for (typ, content) in [
        (0x10u8, pe.to_vec()),                          // PE32
        (0x15, utf16z(ui)),                             // UI
        (0x14, [vec![0u8, 0], utf16z("0.1")].concat()), // VERSION
    ] {
        body.resize(align(body.len(), 4), 0);
        body.extend_from_slice(&make_section(typ, &content));
    }

    let total = 24 + body.len();
    let mut hdr = [0u8; 24];
    hdr[..16].copy_from_slice(&guid);
    hdr[17] = 0xAA; // fixed data checksum (Attributes bit 6 clear)
    hdr[18] = ffs_type;
    wr24(&mut hdr[20..23], total);
    hdr[23] = 0xF8; // file state (erase polarity 1)
    fix_ffs_header_checksum(&mut hdr);
    let mut ffs = Vec::with_capacity(total);
    ffs.extend_from_slice(&hdr);
    ffs.extend_from_slice(&body);
    (ffs, blocks)
}

fn pack_ffs(pe_path: &Path, out_path: &Path, target: BakeTarget) {
    let pe = read(pe_path);
    if &pe[..2] != b"MZ" {
        die(format!("pack: {} is not a PE image", pe_path.display()));
    }
    let (ffs, blocks) = build_ffs(&pe, target);
    if let Some(p) = out_path.parent() {
        if !p.as_os_str().is_empty() {
            std::fs::create_dir_all(p).ok();
        }
    }
    std::fs::write(out_path, &ffs).unwrap_or_else(|e| die(format!("cannot write {}: {e}", out_path.display())));
    let kind = match target {
        BakeTarget::Dxe => "packed",
        BakeTarget::Pei => "packed PEIM",
    };
    println!("{} {} ({} bytes), sha256 {}", kind, out_path.display(), ffs.len(), sha256_hex(&ffs));
    for (_, b) in &blocks {
        println!("driver parameters:");
        for line in b.to_string().lines() {
            println!("  {line}");
        }
    }
}

fn cmd_pack(pe_path: &Path, out_path: &Path) {
    pack_ffs(pe_path, out_path, BakeTarget::Dxe)
}

fn cmd_pack_pei(pe_path: &Path, out_path: &Path) {
    pack_ffs(pe_path, out_path, BakeTarget::Pei)
}

fn main() {
    let av: Vec<String> = env::args().skip(1).collect();
    let code = match av.first().map(String::as_str) {
        None => usage(),
        Some("pack") if av.len() == 3 => {
            cmd_pack(Path::new(&av[1]), Path::new(&av[2]));
            0
        }
        Some("pack-pei") if av.len() == 3 => {
            cmd_pack_pei(Path::new(&av[1]), Path::new(&av[2]));
            0
        }
        Some("params") if av.len() >= 2 => {
            cmd_params(&av[1..]);
            0
        }
        Some("info") => {
            let tsv = av.iter().skip(1).any(|a| a == "--tsv");
            let rest: Vec<String> = av[1..].iter().filter(|a| a.as_str() != "--tsv").cloned().collect();
            if rest.is_empty() {
                usage();
            }
            cmd_info(&rest, tsv);
            0
        }
        Some("verify") if av.len() >= 2 => {
            let nvme = NvmeSet::load(find_nvme_dir(&None)).ok();
            let ok = av[1..].iter().map(|p| verify_one(Path::new(p), nvme.as_ref())).fold(true, |a, b| a & b);
            if ok { 0 } else { 1 }
        }
        Some("bake") if av.len() >= 2 => cmd_bake(&av[1..], |t, pe, out| match t {
            BakeTarget::Dxe => cmd_pack(pe, out),
            BakeTarget::Pei => cmd_pack_pei(pe, out),
        }),
        Some("tune") if av.len() >= 3 => cmd_tune(&av[1..]),
        Some("servicetag") if av.len() >= 2 => cmd_service_tag(&av[1..]),
        Some("help") | Some("--help") | Some("-h") => {
            println!("{}", usage_text());
            0
        }
        Some("pack" | "pack-pei" | "params" | "verify" | "bake" | "tune" | "servicetag") => usage(),
        _ => cmd_image(&parse_image_args(&av)),
    };
    std::process::exit(code);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A minimal fake PE image ("MZ" + padding) carrying one valid parameter
    /// block — enough for the packer and the identity guards.
    fn fake_pe() -> Vec<u8> {
        let cpu1 = turboedge_core::CpuConfig {
            core_mv: -25,
            cache_mv: 0,
            sa_mv: 0,
            vccin_mv: Some(1800),
            svid_disable: true,
            uncore: None,
            core_ratio: None,
            ring_ratio: None,
            bins: None,
        };
        let cfg = turboedge_core::Config {
            cpus: std::array::from_fn(|k| if k == 0 { cpu1 } else { turboedge_core::CpuConfig::IDENTITY }),
            turbo: std::array::from_fn(|k| k == 0),
            lock: std::array::from_fn(|k| k == 0),
            beep: None,
        };
        let block = turboedge_core::params::ParamBlock::encode(&cfg);
        let mut pe = vec![0x4Du8, 0x5A];
        pe.resize(0x40, 0);
        pe.extend_from_slice(unsafe {
            core::slice::from_raw_parts(&block as *const _ as *const u8, PARAM_SIZE)
        });
        pe
    }

    fn depex_content(ffs: &[u8], typ: u8) -> Vec<u8> {
        let s = sections(ffs).into_iter().find(|s| s.typ == typ).expect("no such section");
        ffs[s.off..s.off + s.len].to_vec()
    }

    fn section_types(ffs: &[u8]) -> Vec<u8> {
        sections(ffs).iter().map(|s| s.typ).collect()
    }

    #[test]
    fn the_dxe_container_keeps_its_validated_shape() {
        let (ffs, blocks) = build_ffs(&fake_pe(), BakeTarget::Dxe);
        assert!(ffs_looks_complete(&ffs));
        assert_eq!(ffs[18], FFS_TYPE_DRIVER);
        assert_eq!(&ffs[..16], &TURBOEDGE_DXE_GUID);
        assert_eq!(blocks.len(), 1);
        // DEPEX first: PUSH MP Services END, section type 0x13
        let mut want = vec![0x02u8];
        want.extend_from_slice(&MP_SERVICES_GUID);
        want.push(0x08);
        assert_eq!(depex_content(&ffs, SEC_TYPE_DEPEX), want);
        assert_eq!(section_types(&ffs), [SEC_TYPE_DEPEX, SEC_TYPE_PE32, SEC_TYPE_UI, 0x14]);
        assert!(is_turboedge_dxe(&ffs));
    }

    #[test]
    fn the_peim_container_depexes_on_either_mp_services_ppi() {
        let (ffs, blocks) = build_ffs(&fake_pe(), BakeTarget::Pei);
        assert!(ffs_looks_complete(&ffs));
        assert_eq!(ffs[18], FFS_TYPE_PEIM);
        assert_eq!(&ffs[..16], &TURBOEDGE_PEI_GUID);
        assert_eq!(blocks.len(), 1);
        // PEI depex (section type 0x1B): PUSH {PI-spec} OR PUSH {AMI} END
        assert_eq!(
            MP_SERVICES_PPI_GUID_AMI,
            [0x25, 0x4D, 0xF3, 0x01, 0xE2, 0x4D, 0xAD, 0x23, 0x3F, 0xF3, 0x36, 0x35, 0x3F, 0xF3, 0x23, 0xF1]
        );
        let mut want = vec![0x02u8];
        want.extend_from_slice(&MP_SERVICES_PPI_GUID);
        want.push(0x04);
        want.push(0x02);
        want.extend_from_slice(&MP_SERVICES_PPI_GUID_AMI);
        want.push(0x08);
        assert_eq!(depex_content(&ffs, SEC_TYPE_PEI_DEPEX), want);
        assert_eq!(section_types(&ffs), [SEC_TYPE_PEI_DEPEX, SEC_TYPE_PE32, SEC_TYPE_UI, 0x14]);
        let ui = utf16z("TurboEdgePei");
        assert!(ffs.windows(ui.len()).any(|w| w == ui.as_slice()));
    }

    #[test]
    fn a_peim_is_never_deduplicated_or_counted_as_a_dxe_driver() {
        let (dxe, _) = build_ffs(&fake_pe(), BakeTarget::Dxe);
        let (pei, _) = build_ffs(&fake_pe(), BakeTarget::Pei);
        // both are TurboEdge (their GUIDs say so), but only the DXE one is a
        // DXE driver — the `--ffs` dedupe and the one-per-image guard key on
        // the FFS type, so a PEIM in the image never trips them
        assert!(is_turboedge(&dxe) && is_turboedge(&pei));
        assert!(is_turboedge_dxe(&dxe));
        assert!(!is_turboedge_dxe(&pei));
        let image = [&dxe[..], &pei[..]];
        assert_eq!(image.iter().copied().filter(|f| is_turboedge_dxe(f)).count(), 1);
        // and the params view treats the PEIM as first-class
        let m = module_of_ffs(0, pei.clone());
        assert_eq!(tecf_blocks(m.pe.as_deref().unwrap()).len(), 1);
    }
}
