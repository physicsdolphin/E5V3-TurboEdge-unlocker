//! Read-only reports. `info` states what an image is made of — the survey
//! used to check, across models and BIOS versions, that the TurboEdge DXE
//! driver finds the firmware it expects (MP Services producer, 306F2 patch
//! microcode + FIT entry, room in the DXE volumes). `verify` re-parses a
//! finished image from disk and passes or fails it.

use std::path::Path;

use crate::fw::*;
use crate::image::{Image, NvmeSet};

/// MSRs the TurboEdge driver depends on: anything the firmware itself writes
/// here is worth knowing about before flashing.
pub const WATCHED_MSRS: [u32; 7] = [0x150, 0x194, 0x1AD, 0x1AE, 0x1AF, 0x620, 0x8B];

/// Camel-case words that mark a module as CPU / clock / microcode related.
const CPU_STEMS: &[&str] = &[
    "cpu", "mp", "oc", "turbo", "ppm", "micro", "microcode", "fit", "freq", "perf", "power", "throttle", "speed", "ratio",
];

fn stems(name: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for c in name.chars() {
        if c.is_ascii_uppercase() && !cur.is_empty() {
            out.push(cur.to_ascii_lowercase());
            cur.clear();
        }
        if c.is_ascii_alphanumeric() {
            cur.push(c);
        } else if !cur.is_empty() {
            out.push(cur.to_ascii_lowercase());
            cur.clear();
        }
    }
    if !cur.is_empty() {
        out.push(cur.to_ascii_lowercase());
    }
    out
}

fn is_cpu_module(name: &str) -> bool {
    stems(name).iter().any(|s| CPU_STEMS.contains(&s.as_str()))
}

fn module_label(m: &Module) -> String {
    if m.name.is_empty() { guid_hex(&m.guid) } else { m.name.clone() }
}

pub struct VolFacts {
    pub off: usize,
    pub size: usize,
    pub files: usize,
    pub drivers: usize,
    pub free: usize,
    pub broken: usize,
    pub fv_header_ok: bool,
}

/// A TurboEdge driver found in an image. `fv` is the compressed-volume number
/// (1-based) or 0 for a file stored directly in the outer FV.
pub struct TeInfo {
    pub fv: usize,
    pub off: usize,
    pub params: Result<ParamBlock, String>,
    pub sha12: String,
}

/// A file stored directly (uncompressed) in the outer FV, next to the
/// compressed volumes — the FC430 / M630 BIOS versions carry six drivers there.
pub struct OuterFileFacts {
    pub off: usize,
    pub name: String,
    pub kind: &'static str,
    pub size: usize,
}

pub struct Facts {
    pub sha: String,
    pub outer_off: usize,
    pub outer_len: usize,
    pub outer_files: usize,
    pub outer_header_ok: bool,
    pub outer_broken: usize,
    pub outer_plain: Vec<OuterFileFacts>,
    /// Erased space left in the outer FV after its last file.
    pub outer_free: usize,
    pub ap_startup: bool,
    pub vols: Vec<VolFacts>,
    pub microcodes: Vec<Microcode>,
    pub fit_off: Option<usize>,
    pub fit_entries: usize,
    pub fit_uc_entries: usize,
    pub fit_dangling: usize,
    pub fit_checksum_ok: bool,
    pub fit_306f2: bool,
    /// Modules referencing the MP Services protocol: (fv, name).
    pub mp_users: Vec<(usize, String)>,
    /// CPU / clock modules: (fv, name, FFS sha256[..12], watched MSR indices
    /// used as immediates).
    pub cpu_modules: Vec<(usize, String, String, Vec<u32>)>,
    /// Modules executing wrmsr/rdmsr: (fv, name, wrmsr count, rdmsr count).
    pub msr_modules: Vec<(usize, String, usize, usize)>,
    /// Microcode blobs inside the DXE volumes ("FV1:306F2@0x...").
    pub uc_in_vols: Vec<String>,
    pub turboedge: Vec<TeInfo>,
    /// NvmExpressDxe files: (fv, offset, variant or sha256[..12]).
    pub nvme: Vec<(usize, usize, String)>,
}

fn classify(fv: usize, m: &Module, f: &mut Facts, nvme: Option<&NvmeSet>) {
    let label = module_label(m);
    if let Some(pe) = &m.pe {
        let msrs = msr_refs(pe, &WATCHED_MSRS);
        let (wr, rd) = msr_ops(pe);
        if wr > 0 || rd > 0 {
            f.msr_modules.push((fv, label.clone(), wr, rd));
        }
        let uses_mp = find_bytes(pe, &MP_SERVICES_GUID).is_some();
        if uses_mp {
            f.mp_users.push((fv, label.clone()));
        }
        if is_cpu_module(&label) || uses_mp || !msrs.is_empty() {
            f.cpu_modules.push((fv, label.clone(), sha256_hex(&m.ffs)[..12].to_string(), msrs));
        }
        if m.guid == TURBOEDGE_DXE_GUID {
            let blocks = tecf_blocks(pe);
            let params = match blocks.as_slice() {
                [( _, b)] => Ok(*b),
                [] if find_bytes(pe, b"TECF").is_some() => {
                    Err("outdated parameter block: this driver was built before the block became its configuration - bake it again".into())
                }
                [] => Err("no readable TECF parameter block (not a TurboEdge build of this project?)".into()),
                _ => Err("several TECF parameter blocks".into()),
            };
            f.turboedge.push(TeInfo { fv, off: m.off, params, sha12: sha256_hex(&m.ffs)[..12].to_string() });
        }
    }
    if m.guid == NVME_GUID {
        let what = match nvme {
            Some(set) => set.identify(&m.ffs).map(|k| format!("variant {k}")).unwrap_or_else(|| "not a known variant".to_string()),
            None => "unidentified".to_string(),
        };
        f.nvme.push((fv, m.off, what));
    }
}

/// Collect everything `info` and `verify` have to say about one image.
pub fn gather(img: &[u8], nvme: Option<&NvmeSet>) -> Result<Facts, String> {
    if img.len() != IMAGE_SIZE {
        return Err(format!("{} bytes, want a 16 MB image", img.len()));
    }
    let image = Image::open(img.to_vec())?;
    let mut f = Facts {
        sha: sha256_hex(img),
        outer_off: image.outer_off,
        outer_len: 0,
        outer_files: 0,
        outer_header_ok: false,
        outer_broken: 0,
        outer_plain: Vec::new(),
        outer_free: 0,
        ap_startup: img[AP_STARTUP_OFF..AP_STARTUP_OFF + 16] == AP_STARTUP_DATA,
        vols: Vec::new(),
        microcodes: Vec::new(),
        fit_off: None,
        fit_entries: 0,
        fit_uc_entries: 0,
        fit_dangling: 0,
        fit_checksum_ok: false,
        fit_306f2: false,
        mp_users: Vec::new(),
        cpu_modules: Vec::new(),
        msr_modules: Vec::new(),
        uc_in_vols: Vec::new(),
        turboedge: Vec::new(),
        nvme: Vec::new(),
    };
    let outer = &img[image.outer_off..];
    f.outer_len = fv_length(outer);
    f.outer_header_ok = fv_header_ok(outer);
    f.outer_free = image.outer_free();
    let (files, _) = try_walk_fv(&outer[..f.outer_len])?;
    f.outer_files = files.len();
    for (off, sz) in &files {
        let b = &outer[*off..*off + *sz];
        if !ffs_header_ok(&b[..24]) || !ffs_data_ok(b) {
            f.outer_broken += 1;
        }
    }
    for (i, c) in image.containers.iter().enumerate() {
        let (inner, end) = try_walk_fv(&c.vol).map_err(|e| format!("FV{}: {e}", i + 1))?;
        let mut v = VolFacts {
            off: image.outer_off + c.off,
            size: c.vol.len(),
            files: inner.len(),
            drivers: 0,
            free: c.vol.len() - end,
            broken: 0,
            fv_header_ok: fv_header_ok(&c.vol),
        };
        for (ioff, isz) in &inner {
            let g = &c.vol[*ioff..*ioff + isz];
            if !ffs_header_ok(&g[..24]) || !ffs_data_ok(g) {
                v.broken += 1;
            }
            if ffs_type(g) == FFS_TYPE_DRIVER {
                v.drivers += 1;
            }
        }
        for m in c.modules() {
            classify(i + 1, &m, &mut f, nvme);
        }
        // a second copy of the 306F2 patch inside a DXE volume would defeat the erase
        for off in (0..c.vol.len().saturating_sub(47)).step_by(16) {
            if let Some(m) = microcode_at(&c.vol, off) {
                f.uc_in_vols.push(format!("FV{}:{:#X}@{off:#x}", i + 1, m.cpuid));
            }
        }
        f.vols.push(v);
    }
    // files stored directly (uncompressed) in the outer FV: classified like
    // the modules of the compressed volumes
    for (off, ffs) in image.outer_plain_files() {
        let typ = ffs_type(&ffs);
        if typ == FFS_TYPE_FFS_PAD {
            continue;
        }
        let modules = modules_of_ffs(off, &ffs, 0);
        let name = modules.last().map(module_label).unwrap_or_default();
        f.outer_plain.push(OuterFileFacts { off, name, kind: ffs_kind(typ), size: ffs.len() });
        for m in modules {
            classify(0, &m, &mut f, nvme);
        }
    }
    f.microcodes = list_microcodes(img);
    if let Some(fit_off) = find_fit(img) {
        f.fit_off = Some(fit_off);
        f.fit_entries = img[fit_off + 8] as usize;
        f.fit_checksum_ok = fit_checksum_ok(img);
        for (_, t, target) in fit_entries(img) {
            if t != FIT_TYPE_MICROCODE {
                continue;
            }
            f.fit_uc_entries += 1;
            match microcode_at(img, target) {
                Some(m) if m.cpuid == 0x306F2 => f.fit_306f2 = true,
                None => f.fit_dangling += 1,
                _ => {}
            }
        }
    }
    Ok(f)
}

fn onoff(v: bool) -> &'static str {
    if v { "ok" } else { "BAD" }
}

fn yesno(v: bool) -> &'static str {
    if v { "yes" } else { "no" }
}

/// PI FFS file type as a word.
fn ffs_kind(typ: u8) -> &'static str {
    match typ {
        0x01 => "raw",
        0x02 => "freeform",
        0x03 => "security core",
        0x04 => "PEI core",
        0x05 => "DXE core",
        0x06 => "PEIM",
        0x07 => "DXE driver",
        0x08 => "PEIM+driver",
        0x09 => "application",
        0x0A => "SMM",
        0x0B => "firmware volume image",
        0x0D => "SMM core",
        0xF0 => "pad",
        _ => "unknown",
    }
}

fn params_text(params: &Result<ParamBlock, String>) -> String {
    match params {
        Ok(b) => b.to_string(),
        Err(e) => e.clone(),
    }
}

pub fn info_human(path: &Path, source: &str, f: &Facts) {
    println!("{}", "=".repeat(78));
    println!("{}", path.display());
    println!("source: {source}");
    println!("image sha256 {}", f.sha);
    println!(
        "outer FV @{:#x} ({:#x} bytes, header checksum {}): {} files, {} compressed volume(s); AP startup code @{:#x}: {}",
        f.outer_off,
        f.outer_len,
        onoff(f.outer_header_ok),
        f.outer_files,
        f.vols.len(),
        AP_STARTUP_OFF,
        if f.ap_startup { "matches" } else { "DIFFERS" }
    );
    for (i, v) in f.vols.iter().enumerate() {
        println!(
            "  {} @{:#x}: inner {:#x} bytes, {} files ({} DXE drivers), free {:#x}, {} broken, header {}",
            vol_name(i + 1),
            v.off,
            v.size,
            v.files,
            v.drivers,
            v.free,
            v.broken,
            onoff(v.fv_header_ok)
        );
    }
    if !f.outer_plain.is_empty() {
        let l: Vec<String> = f.outer_plain.iter().map(|p| format!("{} @{:#x} ({}, {} B)", p.name, p.off, p.kind, p.size)).collect();
        println!("stored directly in the outer FV ({} file(s), free {:#x} after them): {}", f.outer_plain.len(), f.outer_free, l.join("; "));
    } else {
        println!("no uncompressed files in the outer FV (free {:#x} after the volumes)", f.outer_free);
    }
    let ucs: Vec<String> = f.microcodes.iter().map(|m| format!("{:#010X} rev {:#x} @{:#x} ({} B)", m.cpuid, m.rev, m.off, m.size)).collect();
    println!("microcode: {}", if ucs.is_empty() { "none found".to_string() } else { ucs.join("; ") });
    match f.fit_off {
        Some(off) => println!(
            "FIT @{off:#x}: {} entries ({} microcode, {} dangling), checksum {}, 306F2 entry: {}",
            f.fit_entries,
            f.fit_uc_entries,
            f.fit_dangling,
            onoff(f.fit_checksum_ok),
            yesno(f.fit_306f2)
        ),
        None => println!("FIT: not found"),
    }
    let by_fv = |fv: usize| vol_name(fv);
    if f.mp_users.is_empty() {
        println!("MP Services referenced by: no module");
    } else {
        let l: Vec<String> = f.mp_users.iter().map(|(fv, n)| format!("{n} ({})", by_fv(*fv))).collect();
        println!("MP Services referenced by: {}", l.join(", "));
    }
    println!("CPU / clock modules (name, FFS sha256[..12], watched MSR indices used as immediates):");
    for (fv, name, sha, msrs) in &f.cpu_modules {
        let msrs: Vec<String> = msrs.iter().map(|m| format!("{m:#x}")).collect();
        println!("  {:<5} {:<28} {sha}  [{}]", by_fv(*fv), name, msrs.join(" "));
    }
    let ops: Vec<String> = f.msr_modules.iter().map(|(fv, n, w, r)| format!("{n} ({}: wr{w} rd{r})", by_fv(*fv))).collect();
    println!("modules with wrmsr/rdmsr: {}", if ops.is_empty() { "none".to_string() } else { ops.join(", ") });
    println!("microcode inside the DXE volumes: {}", if f.uc_in_vols.is_empty() { "none".to_string() } else { f.uc_in_vols.join(", ") });
    for (fv, off, what) in &f.nvme {
        println!("NvmExpressDxe in {} @ {off:#x}: {what}", by_fv(*fv));
    }
    if f.turboedge.is_empty() {
        println!("TurboEdge DXE: none");
    } else {
        println!("TurboEdge DXE: {} found", f.turboedge.len());
        for te in &f.turboedge {
            println!("  {} @ {:#x} (FFS sha256[..12] {}):", by_fv(te.fv), te.off, te.sha12);
            for line in params_text(&te.params).lines() {
                println!("    {line}");
            }
            if let Ok(b) = &te.params {
                println!("    env: {}", b.knobs());
            }
        }
    }
}

pub const INFO_TSV_HEADER: &str = "file\tsha16\touter_fv\tvols(size/files/drivers/free)\tap_startup\tmicrocodes(cpu:rev@off)\tfit_off\tfit_entries\tfit_306f2\tfit_checksum\tmp_users\tcpu_modules(fv:name:sha12:msrs)\tmsr_modules(fv:name:wr:rd)\tuc_in_vols\tturboedge(fv:off:sha12)\tnvme\touter_free\touter_plain(off:name:kind:size)";

/// One tab-separated line per image (header: [`INFO_TSV_HEADER`]).
pub fn info_tsv(path: &Path, f: &Facts) -> String {
    let vols: Vec<String> = f.vols.iter().map(|v| format!("{:x}/{}/{}/{}", v.size, v.files, v.drivers, v.free)).collect();
    let ucs: Vec<String> = f.microcodes.iter().map(|m| format!("{:X}:{:x}@{:x}", m.cpuid, m.rev, m.off)).collect();
    let cpu: Vec<String> = f
        .cpu_modules
        .iter()
        .map(|(fv, n, s, m)| format!("{fv}:{n}:{s}:{}", m.iter().map(|x| format!("{x:x}")).collect::<Vec<_>>().join("+")))
        .collect();
    let mp: Vec<String> = f.mp_users.iter().map(|(fv, n)| format!("{fv}:{n}")).collect();
    let te: Vec<String> = f.turboedge.iter().map(|t| format!("{}:{:x}:{}", t.fv, t.off, t.sha12)).collect();
    let nvme: Vec<String> = f.nvme.iter().map(|(fv, o, w)| format!("{fv}:{o:x}:{w}")).collect();
    let plain: Vec<String> = f.outer_plain.iter().map(|p| format!("{:x}:{}:{}:{}", p.off, p.name.replace(' ', "_"), p.kind.replace(' ', "_"), p.size)).collect();
    [
        path.display().to_string(),
        f.sha[..16].to_string(),
        format!("{:#x}", f.outer_off),
        vols.join(";"),
        if f.ap_startup { "1" } else { "0" }.to_string(),
        ucs.join(","),
        f.fit_off.map(|o| format!("{o:#x}")).unwrap_or_default(),
        f.fit_entries.to_string(),
        if f.fit_306f2 { "1" } else { "0" }.to_string(),
        if f.fit_checksum_ok { "1" } else { "0" }.to_string(),
        mp.join(","),
        cpu.join(","),
        f.msr_modules.iter().map(|(fv, n, w, r)| format!("{fv}:{n}:{w}:{r}")).collect::<Vec<_>>().join(","),
        f.uc_in_vols.join(","),
        te.join(","),
        nvme.join(","),
        format!("{:#x}", f.outer_free),
        plain.join(","),
    ]
    .join("\t")
}

// ---------------------------------------------------------------------------
// verify
// ---------------------------------------------------------------------------

/// Re-parse an image from disk and PASS/FAIL it.
pub fn verify_one(path: &Path, nvme: Option<&NvmeSet>) -> bool {
    println!("{}", "=".repeat(78));
    let Ok(b) = std::fs::read(path) else {
        println!("cannot read {}", path.display());
        println!("RESULT: FAIL [unreadable]");
        return false;
    };
    println!("{} ({} bytes)", path.display(), b.len());
    if b.len() != IMAGE_SIZE {
        println!("RESULT: FAIL [not a 16 MB image]");
        return false;
    }
    let f = match gather(&b, nvme) {
        Ok(f) => f,
        Err(e) => {
            println!("{e}");
            println!("RESULT: FAIL [unparseable]");
            return false;
        }
    };
    let mut bad: Vec<String> = Vec::new();
    if !f.ap_startup {
        bad.push("Startup-AP data at 0xFFC000 is not intact".into());
    }
    if !f.outer_header_ok {
        bad.push("outer FV header checksum".into());
    }
    if f.outer_broken > 0 {
        bad.push(format!("{} outer FFS file(s) fail their checksum(s)", f.outer_broken));
    }
    println!("outer FV @{:#x}: {} files ({} stored uncompressed), {} compressed volume(s)", f.outer_off, f.outer_files, f.outer_plain.len(), f.vols.len());
    for (i, v) in f.vols.iter().enumerate() {
        println!("  {}: {:#x} bytes, {} files, {} broken, free {:#x}", vol_name(i + 1), v.size, v.files, v.broken, v.free);
        if v.broken > 0 {
            bad.push(format!("{}: {} FFS file(s) fail their checksum(s)", vol_name(i + 1), v.broken));
        }
        if !v.fv_header_ok {
            bad.push(format!("{}: header checksum", vol_name(i + 1)));
        }
    }
    for (fv, off, what) in &f.nvme {
        println!("NvmExpressDxe in {} @ {off:#x} ({what})", vol_name(*fv));
    }
    for te in &f.turboedge {
        println!("TurboEdge DXE in {} @ {:#x} (FFS sha256[..12] {}):", vol_name(te.fv), te.off, te.sha12);
        for line in params_text(&te.params).lines() {
            println!("  {line}");
        }
        if te.params.is_err() {
            bad.push(format!("{}: TurboEdge DXE with an unreadable parameter block", vol_name(te.fv)));
        }
    }
    for m in &f.microcodes {
        println!("microcode @ {:#x}: CPUID {:#010X} rev {:#x} ({} bytes)", m.off, m.cpuid, m.rev, m.size);
    }
    let uc_present = f.microcodes.iter().any(|m| m.cpuid == 0x306F2);
    match f.fit_off {
        Some(off) => {
            println!(
                "FIT @ {off:#x}: {} entries, {} microcode entries ({} dangling), checksum {}",
                f.fit_entries,
                f.fit_uc_entries,
                f.fit_dangling,
                onoff(f.fit_checksum_ok)
            );
            if !f.fit_checksum_ok {
                bad.push("FIT checksum".into());
            }
            if f.fit_dangling > 0 {
                bad.push(format!("{} dangling FIT microcode entries", f.fit_dangling));
            }
            if uc_present != f.fit_306f2 {
                bad.push(if uc_present { "306F2 microcode present but not in the FIT" } else { "FIT still points at a 306F2 microcode that is gone" }.into());
            }
        }
        None => {
            println!("FIT: not found");
            bad.push("FIT table not found".into());
        }
    }
    if f.turboedge.len() > 1 {
        bad.push(format!("{} TurboEdge DXE drivers (must never be more than one)", f.turboedge.len()));
    }
    if f.nvme.len() > 1 {
        bad.push(format!("{} NvmExpressDxe drivers (must never be more than one)", f.nvme.len()));
    }
    println!(
        "patch state: TurboEdge DXE {}; 306F2 microcode {}; FIT {} entries",
        if f.turboedge.is_empty() { "none" } else { "present (see above)" },
        if uc_present { "PRESENT" } else { "absent" },
        f.fit_entries
    );
    println!("sha256 {}", f.sha);
    if bad.is_empty() {
        println!("RESULT: PASS");
        true
    } else {
        println!("RESULT: FAIL [{}]", bad.join("; "));
        false
    }
}
