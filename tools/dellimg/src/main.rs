//! dellimg — Dell PowerEdge 13G BIOS image pipeline in one cross-platform binary.
//!
//!   dellimg <package.exe|payload.hdr|image.bin> --out <out.bin> [transforms...]
//!   dellimg pack <in.efi> <out.ffs>
//!   dellimg params <file>...
//!   dellimg info [--tsv] <file>...
//!   dellimg verify <image.bin>...
//!
//! Inputs are recognised by content, not by name: the official Dell Update
//! Package for Windows (`.exe`, PE with a zip overlay) or Linux (`.BIN`, shell
//! script with a tar.gz appended), the `payload/*.hdr` it contains ("$RBU"
//! header + 16 MB image + trailer), or the raw 16 MB image. An image that
//! already went through dellimg can be fed back in for further transforms;
//! a transform that is already in effect is reported and leaves the image
//! alone, and an image never ends up with two TurboEdge DXE drivers.
//!
//! Compression is pure Rust (lzma-sdk-rs, a bit-exact port of the 7-Zip LZMA
//! SDK encoder) with the settings of the hardware-validated pipeline (16 MiB
//! dictionary, lc3/lp0/pb2, 64 fast bytes, BT4). The emitted stream has the
//! stock EDK2 shape: 13-byte header carrying the real unpacked size and no
//! end-of-stream marker. Decompression uses lzma-rs, an independent
//! implementation, which doubles as the round-trip check for everything this
//! tool writes.

mod fw;
mod image;
mod report;
mod tune;

use std::env;
use std::io::Write;
use std::path::{Path, PathBuf};

use fw::*;
use turboedge_core::params::PARAM_SIZE;
use image::{fit_patch, is_image_container, load_input, FitOutcome, Found, Image, NvmeSet, Placed};
use report::{gather, info_human, info_tsv, verify_one, INFO_TSV_HEADER};
use tune::{cmd_bake, cmd_tune, PARAMS_HELP};

const USAGE: &str = "dellimg - Dell PowerEdge 13G BIOS image pipeline

usage:
  dellimg <package.exe|package.BIN|payload.hdr|image.bin> --out <out.bin> [transforms...]
        extract the 16 MB BIOS image and apply transforms; an image that
        already went through dellimg may be fed back in for further transforms
  dellimg bake <out.ffs> [--repo <dir>] [--] <parameters...>
                                     compile the TurboEdge DXE with these
                                     parameters and wrap it (needs the sources)
  dellimg tune <template.ffs> <out.ffs> [--] <parameters...>
                                     the same, without a compiler: rewrite
                                     the parameter block of a built driver
  dellimg pack <in.efi> <out.ffs>    wrap a PE driver in its FFS container
  dellimg params <file>...           show the TurboEdge DXE parameters inside a
                                     driver (.efi/.ffs), package or image
  dellimg info [--tsv] <file>...     what an image is made of (changes nothing)
  dellimg verify <image.bin>...      re-parse finished images, PASS/FAIL

transforms:
  --nvme 5|4|small|min   put that NvmExpressDxe variant into --nvme-fv; any
                         NvmExpressDxe already in the image is removed first
  --nvme-fv <N>          volume receiving --nvme (default 1): 1, 2, ... are the
                         compressed DXE volumes, 0 the outer FV itself
  --ffs <path>           insert a driver FFS after the last DXE driver of
                         --ffs-fv; a TurboEdge DXE already in the image is
                         reported with its parameters and replaced
  --ffs-fv <N>           volume receiving --ffs (default 2)
  --fit-patch            erase the 306F2 microcode + repair the FIT (implied
                         by --ffs)
  --nvme-dir <dir>       NvmExpressDxe variant directory
  --yes                  replace an existing TurboEdge DXE without asking
  --extract              no-op: extraction is the default when no transform is given

A file goes into the volume asked for; when that one has no room it goes into
the next one that has (other compressed volume, then the outer FV) and a note
says so. Repeated transforms are reported, not redone: an identical
NvmExpressDxe, an already-erased 306F2 microcode or a byte-identical TurboEdge
DXE leave the image unchanged. The image never ends up with more than one
TurboEdge DXE.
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
    nvme: Option<String>,
    nvme_fv: usize,
    nvme_fv_given: bool,
    nvme_dir: Option<PathBuf>,
    ffs: Option<PathBuf>,
    ffs_fv: usize,
    ffs_fv_given: bool,
    fit_patch: bool,
    yes: bool,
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
        nvme: None,
        nvme_fv: 1,
        nvme_fv_given: false,
        nvme_dir: None,
        ffs: None,
        ffs_fv: 2,
        ffs_fv_given: false,
        fit_patch: false,
        yes: false,
    };
    let (mut have_input, mut have_out) = (false, false);
    let mut i = 0;
    while i < av.len() {
        match av[i].as_str() {
            "--out" => {
                a.out = PathBuf::from(val(av, &mut i, "--out"));
                have_out = true;
            }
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
    let mut image = match Image::open(loaded.img) {
        Ok(im) => im,
        Err(e) => die(format!("{}: {e}", a.input.display())),
    };
    println!(
        "outer FV @{:#x}: {} files, {} compressed DXE volume(s)",
        image.outer_off,
        image.file_count(),
        image.fv_count()
    );
    if image.outer_off != OUTER_FV_OFF {
        println!("note: the DXE volumes sit at {:#x}, not at the usual {OUTER_FV_OFF:#x}", image.outer_off);
    }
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
                vol_name(p.fv),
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
        // A TurboEdge driver is recognised by its GUID or its parameter block,
        // any other file by its GUID alone: an image never holds a driver twice.
        let is_te = is_turboedge(&new);
        let same_driver = |f: &[u8]| (f.len() >= 16 && f[..16] == new[..16]) || (is_te && is_turboedge(f));
        let existing = image.find_all(same_driver);
        let same = carried(&existing, &new, a.ffs_fv, a.ffs_fv_given);
        if existing.is_empty() {
            let p = image.insert_where_it_fits(a.ffs_fv, &new).unwrap_or_else(|e| die(format!("--ffs: {e}")));
            println!("--ffs: {} inserted into {} at offset {:#x}", ffs_path.display(), vol_name(p.fv), p.at);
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
                        a.ffs_fv,
                        e.where_()
                    );
                } else if a.yes {
                    println!("--ffs: --yes given, replacing it");
                } else if !confirm(&format!("--ffs: overwrite it with {}? [y/N] ", ffs_path.display())) {
                    println!("--ffs: not overwritten - nothing was written (rerun with --yes to replace the existing driver)");
                    return 3;
                }
                let n = image.remove_all(same_driver);
                let p = image.insert_where_it_fits(a.ffs_fv, &new).unwrap_or_else(|e| die(format!("--ffs: {e}")));
                println!(
                    "--ffs: removed {n} existing driver(s) and inserted {} into {} at offset {:#x}",
                    ffs_path.display(),
                    vol_name(p.fv),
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

    // Never two drivers in one image.
    let left = image.find_all(is_turboedge);
    if left.len() > 1 {
        die(format!("refusing to write: the image would hold {} TurboEdge DXE drivers", left.len()));
    }

    // ---- --fit-patch ----------------------------------------------------
    if a.ffs.is_some() || a.fit_patch {
        match fit_patch(&mut image.img) {
            Ok(FitOutcome::Erased { rev, off, size, fit_off, entry }) => {
                println!("--fit-patch: erased the 306F2 microcode (rev {rev:#x}) at {off:#x} ({size:#x} bytes), removed FIT entry {entry} in the FIT at {fit_off:#x}");
                changed = true;
            }
            Ok(FitOutcome::AlreadyAbsent) => println!(
                "--fit-patch: ALREADY DONE - the 306F2 microcode is absent and no FIT entry refers to it (erased by an earlier run, or never present); FIT untouched"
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
    std::fs::write(&a.out, &image.img).unwrap_or_else(|e| die(format!("cannot write {}: {e}", a.out.display())));
    println!("wrote {} ({} bytes)\nsha256 {}", a.out.display(), image.img.len(), sha256_hex(&image.img));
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
            match Image::open(img.clone()) {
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

fn cmd_pack(pe_path: &Path, out_path: &Path) {
    let pe = read(pe_path);
    if &pe[..2] != b"MZ" {
        die(format!("pack: {} is not a PE image", pe_path.display()));
    }

    let blocks = tecf_blocks(&pe);
    let mut body = make_section(0x13, &[vec![0x02], MP_SERVICES_GUID.to_vec(), vec![0x08]].concat());
    for (typ, content) in [
        (0x10u8, pe),                                   // PE32
        (0x15, utf16z("TurboEdgeDxe")),                 // UI
        (0x14, [vec![0u8, 0], utf16z("0.1")].concat()), // VERSION
    ] {
        body.resize(align(body.len(), 4), 0);
        body.extend_from_slice(&make_section(typ, &content));
    }

    let total = 24 + body.len();
    let mut hdr = [0u8; 24];
    hdr[..16].copy_from_slice(&TURBOEDGE_DXE_GUID);
    hdr[17] = 0xAA; // fixed data checksum (Attributes bit 6 clear)
    hdr[18] = FFS_TYPE_DRIVER;
    wr24(&mut hdr[20..23], total);
    hdr[23] = 0xF8; // file state (erase polarity 1)
    fix_ffs_header_checksum(&mut hdr);
    let mut ffs = Vec::with_capacity(total);
    ffs.extend_from_slice(&hdr);
    ffs.extend_from_slice(&body);
    if let Some(p) = out_path.parent() {
        if !p.as_os_str().is_empty() {
            std::fs::create_dir_all(p).ok();
        }
    }
    std::fs::write(out_path, &ffs).unwrap_or_else(|e| die(format!("cannot write {}: {e}", out_path.display())));
    println!("packed {} ({} bytes), sha256 {}", out_path.display(), ffs.len(), sha256_hex(&ffs));
    for (_, b) in &blocks {
        println!("driver parameters:");
        for line in b.to_string().lines() {
            println!("  {line}");
        }
    }
}

fn main() {
    let av: Vec<String> = env::args().skip(1).collect();
    let code = match av.first().map(String::as_str) {
        None => usage(),
        Some("pack") if av.len() == 3 => {
            cmd_pack(Path::new(&av[1]), Path::new(&av[2]));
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
        Some("bake") if av.len() >= 2 => cmd_bake(&av[1..], cmd_pack),
        Some("tune") if av.len() >= 3 => cmd_tune(&av[1..]),
        Some("help") | Some("--help") | Some("-h") => {
            println!("{}", usage_text());
            0
        }
        Some("pack" | "params" | "verify" | "bake" | "tune") => usage(),
        _ => cmd_image(&parse_image_args(&av)),
    };
    std::process::exit(code);
}
