//! `bake` and `tune`: two ways to the same FFS — compile the driver with the
//! parameters given on the command line, or rewrite the parameter block of an
//! already built driver. The block is the only place a driver keeps its
//! configuration (its entry point reads it back at boot), so the two give the
//! same block and differ only where a compiler would.

use std::path::{Path, PathBuf};
use std::process::Command;

use turboedge_core::params::flags;
use turboedge_core::{BeepTone, Config, CpuConfig};

use crate::fw::*;
use turboedge_core::params::PARAM_SIZE;

/// The VCCIN of the validated preset, assumed by `svid on`.
const DEFAULT_VCCIN_MV: u16 = 1800;

pub const PARAMS_HELP: &str = "parameters (the words of the Shell application; a knob without a 2 goes to both sockets):
  core|cache|sa <mV>     core2|cache2|sa2 <mV>     voltage offsets, -1000..1000 (0 = leave alone)
  ratio <n|none>        ratio2 <n|none>           all-core ratio instead of the fused maximum (8..120)
  ring <n|none>         ring2 <n|none>            ring / cache ratio instead of the fused maximum
  bins <list|none>      bins2 <list|none>         per-core-count ratios, 1..=18 comma-separated values
                                                  from 1C (e.g. bins 36,35,34,32); trailing bins
                                                  inherit the last value, 0 = the default
  vccin <mV|none>       vccin2 <mV|none>          fixed VCCIN, 1000..2500 mV
  svid [1|2] on|off                               SVID-telemetry \"FIVR bug\" bit per socket; rides on a VCCIN,
                                                 so a socket left without one gets 1800 mV
  uncore <min> <max>    uncore2 <min> <max>       uncore ratio window, 8..63; or uncore none
  cpu2 same|off|custom                            second socket: same as the first / untouched / its own
  turbo [1|2] on|off    lock [1|2] on|off          turbo unlock / OC lock per socket (bare = both)
  beep off|low|med|high";

/// What a parameter list adds up to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Second {
    /// Follows the first socket (`cpu2 same`, or a template that had it so).
    Follow,
    Off,
    Own,
}

struct Tune {
    cpu: [CpuConfig; 2],
    svid: bool,
    /// `None` follows `svid` (TURBOEDGE_SVID2=all).
    svid2: Option<bool>,
    turbo_unlock: bool,
    oc_lock: bool,
    /// `None` follows the first socket's switches (`TURBOEDGE_TURBO2=all`).
    turbo2: Option<bool>,
    lock2: Option<bool>,
    beep: Option<BeepTone>,
    second: Second,
}

impl Tune {
    /// The `build.rs` defaults: the hardware-validated R630 preset.
    fn build_defaults() -> Tune {
        let cpu = CpuConfig { core_mv: -25, cache_mv: 0, sa_mv: 0, vccin_mv: Some(1800), svid_disable: true, uncore: None, core_ratio: None, ring_ratio: None, bins: None };
        Tune { cpu: [cpu; 2], svid: true, svid2: None, turbo_unlock: true, oc_lock: true, turbo2: None, lock2: None, beep: None, second: Second::Follow }
    }

    /// The configuration a block describes; nothing is edited yet.
    fn from_block(b: ParamBlock) -> Tune {
        let cfg = b.to_config();
        let second = if b.flags & flags::CPU2_SAME != 0 { Second::Follow } else if b.cpu2.is_identity() { Second::Off } else { Second::Own };
        let svid2 = b.svid2();
        Tune {
            cpu: [cfg.cpu1, cfg.cpu2],
            svid: b.svid(),
            svid2: (svid2 != b.svid()).then_some(svid2),
            turbo_unlock: cfg.turbo_unlock,
            oc_lock: cfg.oc_lock,
            turbo2: (cfg.turbo_unlock2 != cfg.turbo_unlock).then_some(cfg.turbo_unlock2),
            lock2: (cfg.oc_lock2 != cfg.oc_lock).then_some(cfg.oc_lock2),
            beep: cfg.beep,
            second,
        }
    }

    /// The block for everything said so far; out-of-range values are refused
    /// here, as `build.rs` refuses them at build time.
    fn block(&self) -> Result<ParamBlock, String> {
        // The SVID flag rides on the VCCIN command; nothing to ride on, no flag.
        let svid = self.svid && self.cpu[0].vccin_mv.is_some();
        let svid2 = self.svid2.unwrap_or(self.svid) && self.cpu[1].vccin_mv.is_some();
        let cfg = Config {
            cpu1: CpuConfig { svid_disable: svid, ..self.cpu[0] },
            cpu2: CpuConfig { svid_disable: svid2, ..self.cpu[1] },
            turbo_unlock: self.turbo_unlock,
            oc_lock: self.oc_lock,
            turbo_unlock2: self.turbo2.unwrap_or(self.turbo_unlock),
            oc_lock2: self.lock2.unwrap_or(self.oc_lock),
            beep: self.beep,
        };
        // build.rs refuses an offset beyond ±1000 mV instead of clamping it
        for (i, c) in self.cpu.iter().enumerate() {
            for (what, mv) in [("core", c.core_mv), ("cache", c.cache_mv), ("sa", c.sa_mv)] {
                if !(-1000..=1000).contains(&mv) {
                    return Err(format!("CPU{} {what}: {mv} mV is outside -1000..1000", i + 1));
                }
            }
        }
        cfg.cpu1.validate().map_err(|e| format!("CPU1: {e}"))?;
        cfg.cpu2.validate().map_err(|e| format!("CPU2: {e}"))?;
        Ok(ParamBlock::encode(&cfg))
    }

    /// The `TURBOEDGE_*` environment that bakes exactly this configuration.
    fn env(&self) -> Vec<(&'static str, String)> {
        let opt = |v: Option<u16>| v.map(|v| v.to_string()).unwrap_or_else(|| "none".into());
        let (c1, c2) = (self.cpu[0], self.cpu[1]);
        let mut e = vec![
            ("TURBOEDGE_CORE_MV", c1.core_mv.to_string()),
            ("TURBOEDGE_CACHE_MV", c1.cache_mv.to_string()),
            ("TURBOEDGE_SA_MV", c1.sa_mv.to_string()),
            ("TURBOEDGE_VCCIN_MV", opt(c1.vccin_mv)),
            ("TURBOEDGE_SVID", if self.svid { "on".into() } else { "off".into() }),
            (
                "TURBOEDGE_SVID2",
                match self.svid2 {
                    None => "all".into(),
                    Some(true) => "on".into(),
                    Some(false) => "off".into(),
                },
            ),
            ("TURBOEDGE_UNCORE_MIN", c1.uncore.map(|w| w.0.to_string()).unwrap_or_else(|| "none".into())),
            ("TURBOEDGE_UNCORE_MAX", c1.uncore.map(|w| w.1.to_string()).unwrap_or_else(|| "none".into())),
            ("TURBOEDGE_RATIO", c1.core_ratio.map(|r| r.to_string()).unwrap_or_else(|| "none".into())),
            ("TURBOEDGE_RING", c1.ring_ratio.map(|r| r.to_string()).unwrap_or_else(|| "none".into())),
            ("TURBOEDGE_BINS", bins_env(c1.bins)),
        ];
        match self.second {
            Second::Follow => e.push(("TURBOEDGE_CPU2", "same".into())),
            Second::Off => e.push(("TURBOEDGE_CPU2", "off".into())),
            Second::Own => {
                e.push(("TURBOEDGE_CPU2", "custom".into()));
                e.extend([
                    ("TURBOEDGE_CPU2_CORE_MV", c2.core_mv.to_string()),
                    ("TURBOEDGE_CPU2_CACHE_MV", c2.cache_mv.to_string()),
                    ("TURBOEDGE_CPU2_SA_MV", c2.sa_mv.to_string()),
                    ("TURBOEDGE_CPU2_VCCIN_MV", opt(c2.vccin_mv)),
                    ("TURBOEDGE_CPU2_UNCORE_MIN", c2.uncore.map(|w| w.0.to_string()).unwrap_or_else(|| "none".into())),
                    ("TURBOEDGE_CPU2_UNCORE_MAX", c2.uncore.map(|w| w.1.to_string()).unwrap_or_else(|| "none".into())),
                    ("TURBOEDGE_CPU2_RATIO", c2.core_ratio.map(|r| r.to_string()).unwrap_or_else(|| "none".into())),
                    ("TURBOEDGE_CPU2_RING", c2.ring_ratio.map(|r| r.to_string()).unwrap_or_else(|| "none".into())),
                    ("TURBOEDGE_CPU2_BINS", bins_env(c2.bins)),
                ]);
            }
        }
        let beep = match self.beep {
            Some(BeepTone::Low) => "low",
            Some(BeepTone::Medium) => "med",
            Some(BeepTone::High) => "high",
            None => "off",
        };
        e.extend([
            ("TURBOEDGE_TURBO", onoff(self.turbo_unlock)),
            (
                "TURBOEDGE_TURBO2",
                match self.turbo2 {
                    Some(v) => onoff(v),
                    None => "all".into(),
                },
            ),
            ("TURBOEDGE_OC_LOCK", onoff(self.oc_lock)),
            (
                "TURBOEDGE_OC_LOCK2",
                match self.lock2 {
                    Some(v) => onoff(v),
                    None => "all".into(),
                },
            ),
            ("TURBOEDGE_BEEP", beep.into()),
        ]);
        e
    }

    /// Apply a parameter list (`core -50`, `vccin2 none`, `cpu2 off`, ...).
    fn apply(&mut self, toks: &[String]) -> Result<(), String> {
        let num = |what: &str, v: &str| v.parse::<i32>().map_err(|_| format!("{what}: {v:?} is not a number"));
        let switch = |what: &str, v: &str| match v {
            "on" => Ok(true),
            "off" => Ok(false),
            _ => Err(format!("{what}: {v:?} (want on|off)")),
        };
        let vccin = |what: &str, v: &str| -> Result<Option<u16>, String> {
            if v == "none" {
                Ok(None)
            } else if let Ok(n) = num(what, v) {
                Ok(Some(n as u16))
            } else {
                Err(format!("{what}: {v:?} (want mV or none)"))
            }
        };
        let (mut own, mut cpu2_given) = (false, false);
        let mut vccin_given = [false; 2];
        let mut svid_given = false;
        let mut i = 0;
        while i < toks.len() {
            let t = toks[i].as_str();
            let (name, s): (Option<&str>, usize) = match t {
                "core" | "cache" | "sa" | "vccin" | "uncore" | "ratio" | "ring" | "svid" | "bins" => (Some(t), 0),
                "core2" | "cache2" | "sa2" | "vccin2" | "uncore2" | "ratio2" | "ring2" | "svid2" | "bins2" => (Some(&t[..t.len() - 1]), 1),
                _ => (None, 0),
            };
            if let Some(name) = name {
                let c = &mut self.cpu[s];
                match name {
                    "core" => c.core_mv = num("core", take(toks, &mut i, "core")?)?,
                    "cache" => c.cache_mv = num("cache", take(toks, &mut i, "cache")?)?,
                    "sa" => c.sa_mv = num("sa", take(toks, &mut i, "sa")?)?,
                    "vccin" => {
                        vccin_given[s] = true;
                        c.vccin_mv = vccin("vccin", take(toks, &mut i, "vccin")?)?;
                    }
                    "svid" => {} // handled after the match, with self.svid / self.svid2
                    "bins" => {
                        let word = take(toks, &mut i, "bins")?;
                        c.bins = parse_bins(word)?;
                    }
                    "ratio" | "ring" => {
                        let word = take(toks, &mut i, name)?;
                        let r = if word == "none" { None } else { Some(num(name, word)? as u8) };
                        if name == "ratio" {
                            c.core_ratio = r;
                        } else {
                            c.ring_ratio = r;
                        }
                    }
                    _ => {
                        let min = take(toks, &mut i, "uncore min")?;
                        c.uncore = if min == "none" {
                            None
                        } else {
                            let max = take(toks, &mut i, "uncore max")?;
                            Some((num("uncore min", min)? as u8, num("uncore max", max)? as u8))
                        };
                    }
                }
                if name == "svid" {
                    let on = switch("svid", take(toks, &mut i, "svid")?)?;
                    svid_given = true;
                    if s == 0 {
                        self.svid = on;
                    } else {
                        self.svid2 = Some(on);
                    }
                }
                // a knob addressed to the second socket
                if s == 1 {
                    own = true;
                }
            } else {
                match t {
                    "turbo" | "turbo1" | "turbo2" => {
                        let on = switch("turbo", take(toks, &mut i, "turbo")?)?;
                        if t.ends_with('2') {
                            self.turbo2 = Some(on);
                            own = true;
                        } else {
                            self.turbo_unlock = on;
                        }
                    }
                    "lock" | "lock1" | "lock2" => {
                        let on = switch("lock", take(toks, &mut i, "lock")?)?;
                        if t.ends_with('2') {
                            self.lock2 = Some(on);
                            own = true;
                        } else {
                            self.oc_lock = on;
                        }
                    }
                    "beep" => {
                        self.beep = match take(toks, &mut i, "beep")? {
                            "off" => None,
                            "low" => Some(BeepTone::Low),
                            "med" => Some(BeepTone::Medium),
                            "high" => Some(BeepTone::High),
                            v => return Err(format!("beep: {v:?} (want off|low|med|high)")),
                        };
                    }
                    "cpu2" => {
                        cpu2_given = true;
                        self.second = match take(toks, &mut i, "cpu2")? {
                            "same" => Second::Follow,
                            "off" => Second::Off,
                            "custom" => Second::Own,
                            v => return Err(format!("cpu2: {v:?} (want same|off|custom)")),
                        };
                    }
                    "--" => {}
                    _ => return Err(format!("unknown parameter {t:?}")),
                }
            }
            i += 1;
        }
        // A knob addressed to the second socket makes it its own, unless
        // `cpu2 same|off|custom` was said explicitly.
        if own && self.second == Second::Follow && !cpu2_given {
            self.second = Second::Own;
        }
        // `svid on` rides on a VCCIN: a socket left without one gets the
        // validated 1800 mV, unless its VCCIN was named explicitly.
        if svid_given {
            for (s, c) in self.cpu.iter_mut().enumerate() {
                let on = if s == 0 { self.svid } else { self.svid2.unwrap_or(self.svid) };
                if on && c.vccin_mv.is_none() && !vccin_given[s] && (s == 0 || self.second != Second::Off) {
                    c.vccin_mv = Some(DEFAULT_VCCIN_MV);
                }
            }
        }
        match self.second {
            Second::Follow => self.cpu[1] = self.cpu[0],
            Second::Off => self.cpu[1] = CpuConfig::IDENTITY,
            Second::Own => {}
        }
        Ok(())
    }
}

/// A comma-separated bin list (1C..): 1..=18 values, each 0 or 8..=120;
/// trailing bins inherit the last value given. `none` clears.
fn parse_bins(word: &str) -> Result<Option<[u8; turboedge_core::TURBO_BINS]>, String> {
    if word == "none" {
        return Ok(None);
    }
    let parts: Vec<&str> = word.split(',').collect();
    if parts.is_empty() || parts.len() > turboedge_core::TURBO_BINS {
        return Err(format!("bins: {word:?} (want 1..=18 comma-separated values)"));
    }
    let mut t = [0u8; turboedge_core::TURBO_BINS];
    let mut last = 0u8;
    for (i, p) in parts.iter().enumerate() {
        let n: i32 = p.trim().parse().map_err(|_| format!("bins: {p:?} is not a number"))?;
        if !(n == 0 || (8..=120).contains(&n)) {
            return Err(format!("bins: {n} outside 8..=120 (or 0 = default)"));
        }
        last = n as u8;
        t[i] = last;
    }
    for b in t.iter_mut().skip(parts.len()) {
        *b = last;
    }
    Ok(Some(t))
}

/// The next token, as the value of `what`.
fn take<'a>(toks: &'a [String], i: &mut usize, what: &str) -> Result<&'a str, String> {
    *i += 1;
    toks.get(*i).map(String::as_str).ok_or_else(|| format!("{what}: missing value"))
}

fn bins_env(b: Option<[u8; turboedge_core::TURBO_BINS]>) -> String {
    match b {
        None => "none".into(),
        Some(t) => t.iter().map(|r| r.to_string()).collect::<Vec<_>>().join(","),
    }
}

fn onoff(v: bool) -> String {
    if v { "on".into() } else { "off".into() }
}

/// The 48 on-image bytes of a block (`repr(C)`, no padding).
pub fn block_bytes(b: &ParamBlock) -> [u8; PARAM_SIZE] {
    unsafe { core::ptr::read(b as *const ParamBlock as *const [u8; PARAM_SIZE]) }
}

fn print_block(b: &ParamBlock) {
    for line in b.to_string().lines() {
        println!("    {line}");
    }
}

/// What `bake` / `tune` were given besides the parameters.
struct Split<'a> {
    paths: Vec<&'a str>,
    repo: Option<&'a str>,
    toks: Vec<String>,
}

/// Split `bake`/`tune` arguments: `--repo <dir>`, the positional paths,
/// then everything from `--` on (or every token after the paths) as parameters.
fn split<'a>(av: &'a [String], paths: usize) -> Result<Split<'a>, String> {
    let (mut pos, mut repo, mut toks, mut all_params) = (Vec::new(), None, Vec::new(), false);
    let mut i = 0;
    while i < av.len() {
        let a = av[i].as_str();
        if all_params {
            toks.push(a.to_owned());
        } else if a == "--" {
            all_params = true;
        } else if a == "--repo" {
            i += 1;
            repo = Some(av.get(i).ok_or("--repo: missing directory")?.as_str());
        } else if a.starts_with("--") {
            return Err(format!("unknown option {a:?}"));
        } else if pos.len() < paths {
            pos.push(a);
        } else {
            toks.push(a.to_owned());
        }
        i += 1;
    }
    if pos.len() < paths {
        return Err(format!("{} path argument(s) expected, {} given", paths, pos.len()));
    }
    Ok(Split { paths: pos, repo, toks })
}

/// The first directory up from here (or from the tool) that is this repository.
fn find_repo(explicit: Option<&str>) -> PathBuf {
    if let Some(r) = explicit {
        return PathBuf::from(r);
    }
    let is_repo = |d: &Path| {
        let t = std::fs::read_to_string(d.join("Cargo.toml")).unwrap_or_default();
        t.contains("[workspace]") && d.join("src/turboedge-dxe").is_dir()
    };
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Ok(cwd) = std::env::current_dir() {
        roots.extend(cwd.ancestors().map(Path::to_path_buf));
    }
    if let Ok(exe) = std::env::current_exe() {
        roots.extend(exe.ancestors().skip(1).map(Path::to_path_buf));
    }
    roots.into_iter().find(|d| is_repo(d)).unwrap_or_else(|| die("cannot find the repository (no --repo, and no workspace above the current directory or the tool)"))
}

/// `dellimg bake <out.ffs> [--repo <dir>] [--] <params...>`
pub fn cmd_bake(av: &[String], pack: impl Fn(&Path, &Path)) -> i32 {
    let Split { paths: pos, repo, toks } = split(av, 1).unwrap_or_else(|e| die(format!("bake: {e}")));
    let mut t = Tune::build_defaults();
    t.apply(&toks).unwrap_or_else(|e| die(format!("bake: {e}")));
    let want = t.block().unwrap_or_else(|e| die(format!("bake: {e}")));
    let repo = find_repo(repo);
    let vars = t.env();
    let env: Vec<(&str, &str)> = vars.iter().map(|(k, v)| (*k, v.as_str())).collect();
    println!("building turboedge-dxe in {}", repo.display());
    let status = Command::new("cargo")
        .current_dir(&repo)
        .args(["build", "--release", "-p", "turboedge-dxe", "--target", "x86_64-unknown-uefi", "--target-dir", "target/bake"])
        .envs(env)
        .status()
        .unwrap_or_else(|e| die(format!("bake: cannot run cargo: {e}")));
    if !status.success() {
        die("bake: the build failed");
    }
    let pe = repo.join("target/bake/x86_64-unknown-uefi/release/turboedge-dxe.efi");
    let out = Path::new(pos[0]);
    pack(&pe, out);
    let ffs = crate::fw::read(out);
    let got = tecf_in_ffs(&ffs)
        .unwrap_or_else(|e| die(format!("bake: {e}")))
        .unwrap_or_else(|| die("bake: the built driver carries no parameter block"))
        .1;
    if got != want {
        die("bake: the built driver does not carry the requested parameters (stale build output?)");
    }
    println!("baked {} ({} bytes):", out.display(), ffs.len());
    print_block(&got);
    println!("    env: {}", got.knobs());
    0
}

/// The parameter block of an FFS driver: (offset of its first byte in the
/// file, block). `None` when the driver has none; an error for a driver whose
/// block predates the block being the source of truth.
fn tecf_in_ffs(ffs: &[u8]) -> Result<Option<(usize, ParamBlock)>, String> {
    let mut found = Vec::new();
    let mut old = None;
    for s in sections(ffs) {
        if !matches!(s.typ, SEC_TYPE_PE32 | SEC_TYPE_PIC) {
            continue;
        }
        let pe = &ffs[s.off..s.off + s.len];
        let mut at = find_bytes(pe, b"TECF");
        while let Some(i) = at {
            match ParamBlock::decode(&pe[i..]) {
                Ok(b) => found.push((s.off + i, b)),
                Err(e) => old = Some(e.to_string()),
            }
            at = find_bytes(&pe[i + 1..], b"TECF").map(|n| n + i + 1);
        }
    }
    let old = old.unwrap_or_default();
    match found.as_slice() {
        [(at, b)] => Ok(Some((*at, *b))),
        [] if !old.is_empty() => Err(format!(
            "{old} - this driver was built before its parameter block became the configuration; \
             bake the template again with the current sources"
        )),
        [] => Ok(None),
        many => Err(format!("{} parameter blocks in one driver", many.len())),
    }
}

/// `dellimg tune <template.ffs> <out.ffs> [--] <params...>`
pub fn cmd_tune(av: &[String]) -> i32 {
    let Split { paths: pos, toks, .. } = split(av, 2).unwrap_or_else(|e| die(format!("tune: {e}")));
    let mut ffs = crate::fw::read(Path::new(pos[0]));
    if !ffs_looks_complete(&ffs) {
        die(format!("tune: {} is not a complete FFS file", pos[0]));
    }
    let Some((at, old)) = tecf_in_ffs(&ffs).unwrap_or_else(|e| die(format!("tune: {}: {e}", pos[0]))) else {
        die(format!("tune: {} carries no TurboEdge parameter block", pos[0]))
    };
    println!("template {} ({} bytes):", pos[0], ffs.len());
    print_block(&old);
    let mut t = Tune::from_block(old);
    t.apply(&toks).unwrap_or_else(|e| die(format!("tune: {e}")));
    let new = t.block().unwrap_or_else(|e| die(format!("tune: {e}")));
    if new == old {
        println!("nothing to change - the template already carries these parameters");
    }
    ffs[at..at + PARAM_SIZE].copy_from_slice(&block_bytes(&new));
    if ffs[19] & 0x40 != 0 {
        // FFS_ATTRIB_CHECKSUM: the body is covered, the fixed 0xAA otherwise
        let sum: u64 = ffs[24..].iter().map(|&b| b as u64).sum();
        ffs[17] = (0u64.wrapping_sub(sum) & 0xFF) as u8;
    }
    fix_ffs_header_checksum(&mut ffs[..24]);
    let out = Path::new(pos[1]);
    std::fs::write(out, &ffs).unwrap_or_else(|e| die(format!("cannot write {}: {e}", out.display())));
    println!("tuned {} ({:#x} byte(s) of the parameter block at {:#x} rewritten; checksum {:06x} -> {:#06x}):", out.display(), PARAM_SIZE, at, old.checksum, new.checksum);
    print_block(&new);
    println!("    env: {}", new.knobs());
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toks(s: &str) -> Vec<String> {
        s.split_whitespace().map(str::to_owned).collect()
    }

    fn tuned(base: &ParamBlock, s: &str) -> ParamBlock {
        let mut t = Tune::from_block(*base);
        t.apply(&toks(s)).unwrap();
        t.block().unwrap()
    }

    #[test]
    fn the_defaults_are_the_validated_preset() {
        let t = Tune::build_defaults();
        let b = t.block().unwrap();
        assert!(b.is_valid());
        assert_eq!(b.to_config().cpu1.core_mv, -25);
        assert_eq!(b.to_config().cpu1.vccin_mv, Some(1800));
        assert!(format!("{b}").contains("CPU2: same as CPU1"));
        // the environment bakes the same block again
        assert_eq!(t.env().iter().find(|(k, _)| *k == "TURBOEDGE_CPU2").map(|(_, v)| v.as_str()), Some("same"));
    }

    #[test]
    fn a_knob_without_a_2_goes_to_both_sockets_until_cpu2_is_addressed() {
        let base = Tune::build_defaults().block().unwrap();
        let b = tuned(&base, "core -50");
        assert_eq!((b.cpu1.core_mv, b.cpu2.core_mv), (-50, -50));
        assert_eq!(b.flags & flags::CPU2_SAME, flags::CPU2_SAME);
        let b = tuned(&base, "core -50 core2 -40 vccin2 none");
        assert_eq!((b.cpu1.core_mv, b.cpu2.core_mv, b.cpu2.vccin_mv), (-50, -40, 0));
        assert_eq!(b.flags & flags::CPU2_SAME, 0);
        let b = tuned(&base, "ratio 33 ring 30");
        assert_eq!((b.cpu1.core_ratio, b.cpu2.core_ratio, b.cpu1.ring_ratio, b.cpu2.ring_ratio), (33, 33, 30, 30));
        assert!(format!("{b}").contains("; ratio 33 fixed"));
        let b = tuned(&base, "ratio2 31 ring2 none");
        assert_eq!((b.cpu2.core_ratio, b.cpu2.ring_ratio), (31, 0));
        let b = tuned(&base, "bins 36,35,34,32");
        let t = b.cpu1.bins;
        assert_eq!((t[0], t[1], t[2], t[3], t[17]), (36, 35, 34, 32, 32));
        assert_eq!(b.cpu2.bins, b.cpu1.bins);
        assert!(format!("{b}").contains("; per-bin turbo ratios"));
        let b = tuned(&base, "bins2 30 bins none");
        assert!(b.cpu1.bins == [0; 18] && b.cpu2.bins[0] == 30);
        let err = |p: &str| {
            let mut t = Tune::from_block(base);
            t.apply(&toks(p)).is_err()
        };
        assert!(err("bins 36,7"));
        assert!(err("bins"));
        let b = tuned(&base, "core -50 cpu2 off");
        assert!(b.cpu2.is_identity());
        let b = tuned(&base, "cpu2 custom core2 -30 cache2 -10 uncore2 12 30");
        assert_eq!((b.cpu2.core_mv, b.cpu2.cache_mv, b.cpu2.uncore_min, b.cpu2.uncore_max), (-30, -10, 12, 30));
        assert_eq!(b.cpu1.core_mv, -25);
        assert_eq!((b.svid(), b.svid2()), (true, true));
        let b = tuned(&base, "svid2 off");
        assert_eq!((b.svid(), b.svid2()), (true, false));
        assert!(format!("{}", b.knobs()).contains("TURBOEDGE_SVID=on TURBOEDGE_SVID2=off"));
        let b = tuned(&base, "svid off svid2 on");
        assert_eq!((b.svid(), b.svid2()), (false, true));
        // cpu2 off: no VCCIN, so the second socket's SVID bit cannot ride
        let b = tuned(&base, "cpu2 off svid2 on");
        assert_eq!((b.svid(), b.svid2()), (true, false));
        // `cpu2 same` after a `*2` knob is the last word
        let b = tuned(&base, "core2 -40 cpu2 same");
        assert_eq!(b.flags & flags::CPU2_SAME, flags::CPU2_SAME);
    }

    #[test]
    fn svid_on_gives_a_vccinless_socket_the_default_vccin() {
        let base = tuned(&Tune::build_defaults().block().unwrap(), "vccin none vccin2 none");
        assert_eq!((base.cpu1.vccin_mv, base.flags & flags::SVID_DISABLE), (0, 0));
        let b = tuned(&base, "svid on");
        assert_eq!((b.cpu1.vccin_mv, b.cpu2.vccin_mv, b.flags & flags::SVID_DISABLE), (1800, 1800, flags::SVID_DISABLE));
        // an explicitly named VCCIN is the user's
        let b = tuned(&base, "svid on vccin 1850 vccin2 none");
        assert_eq!((b.cpu1.vccin_mv, b.cpu2.vccin_mv), (1850, 0));
        let b = tuned(&base, "cpu2 off svid on");
        assert_eq!((b.cpu1.vccin_mv, b.cpu2.is_identity()), (1800, true));
        // and the word alone was not there: nothing changes
        let b = tuned(&base, "core -40");
        assert_eq!((b.cpu1.vccin_mv, b.flags & flags::SVID_DISABLE), (0, 0));
    }

    #[test]
    fn turbo_and_lock_per_socket() {
        let base = Tune::build_defaults().block().unwrap();
        // bare = both sockets
        let b = tuned(&base, "turbo off");
        assert_eq!(b.flags & flags::TURBO_UNLOCK, 0);
        assert_eq!(b.flags & flags::TURBO_UNLOCK_CPU2, 0);
        let b = tuned(&base, "lock off lock2 off");
        assert_eq!(b.flags & flags::OC_LOCK, 0);
        assert_eq!(b.flags & flags::OC_LOCK_CPU2, 0);
        // `2` alone splits the sockets while CPU1 keeps its switch
        let b = tuned(&base, "turbo2 off lock2 off");
        assert_eq!(b.flags & flags::TURBO_UNLOCK, flags::TURBO_UNLOCK);
        assert_eq!(b.flags & flags::TURBO_UNLOCK_CPU2, 0);
        assert_eq!(b.flags & flags::OC_LOCK, flags::OC_LOCK);
        assert_eq!(b.flags & flags::OC_LOCK_CPU2, 0);
        assert!(format!("{b}").contains("beep off; CPU2 turbo off; CPU2 lock off"));
        // the baked environment reproduces the same block
        let env = Tune::from_block(b).env();
        let get = |k: &str| env.iter().find(|(key, _)| *key == k).map(|(_, v)| v.clone()).unwrap();
        assert_eq!(get("TURBOEDGE_TURBO"), "on");
        assert_eq!(get("TURBOEDGE_TURBO2"), "off");
        assert_eq!(get("TURBOEDGE_OC_LOCK"), "on");
        assert_eq!(get("TURBOEDGE_OC_LOCK2"), "off");
    }

    #[test]
    fn tuning_from_a_tuned_block_moves_on_from_there() {
        let base = Tune::build_defaults().block().unwrap();
        let once = tuned(&base, "core -40 vccin 1850 beep low");
        let twice = tuned(&once, "core -60");
        assert_eq!((twice.cpu1.core_mv, twice.cpu2.core_mv, twice.cpu1.vccin_mv, twice.beep_divisor), (-60, -60, 1850, 4000));
        assert_ne!(once.checksum, twice.checksum);
    }

    #[test]
    fn out_of_range_and_unknown_words_are_refused() {
        let base = Tune::build_defaults().block().unwrap();
        let refused = |p: &str| {
            let mut t = Tune::from_block(base);
            t.apply(&toks(p)).and_then(|_| t.block()).is_err()
        };
        for p in ["core -1500", "vccin 999", "uncore 40 33", "uncore2 33 12", "vccin2", "beep loud", "frequency 4300", "cpu2 maybe", "ratio 200", "ring 7", "ratio2"] {
            assert!(refused(p), "{p}");
        }
        for p in ["cache 0", "vccin none svid on", "uncore none", "cpu2 off", "core2 -70 sa2 -5", "svid off"] {
            assert!(!refused(p), "{p}");
        }
    }

    #[test]
    fn the_block_of_an_ffs_is_found_and_rewritten_in_place() {
        let pe = vec![0x4D, 0x5A, 0, 0, 0, 0];
        let mut ffs = crate::fw::test_data::ffs_file(TURBOEDGE_DXE_GUID, FFS_TYPE_DRIVER, "TurboEdgeDxe", &pe);
        assert!(tecf_in_ffs(&ffs).unwrap().is_none());
        let mut with = pe.clone();
        with.extend(std::iter::repeat_n(0x90, 8));
        with.extend(block_bytes(&Tune::build_defaults().block().unwrap()));
        ffs = crate::fw::test_data::ffs_file(TURBOEDGE_DXE_GUID, FFS_TYPE_DRIVER, "TurboEdgeDxe", &with);
        let (at, b) = tecf_in_ffs(&ffs).unwrap().unwrap();
        assert_eq!(&ffs[at..at + 4], b"TECF");
        assert_eq!(b.to_config().cpu1.core_mv, -25);
        // a version-1 block (a driver built before the block was the configuration) is refused
        let mut v1 = ffs.clone();
        v1[at + 4] = 1;
        assert!(tecf_in_ffs(&v1).unwrap_err().contains("bake the template again"));
        // a changed block still makes a complete FFS file
        ffs[at..at + PARAM_SIZE].copy_from_slice(&block_bytes(&tuned(&b, "core -33")));
        fix_ffs_header_checksum(&mut ffs[..24]);
        assert!(ffs_looks_complete(&ffs));
        assert_eq!(tecf_in_ffs(&ffs).unwrap().unwrap().1.cpu1.core_mv, -33);
    }
}
