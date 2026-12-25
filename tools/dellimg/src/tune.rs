//! `bake` and `tune`: two ways to the same FFS — compile the driver with the
//! parameters given on the command line, or rewrite the parameter block of an
//! already built driver. The block is the only place a driver keeps its
//! configuration (its entry point reads it back at boot), so the two give the
//! same block and differ only where a compiler would.
//!
//! Version 7 blocks carry up to 8 socket slots (the driver programs the
//! packages it finds at boot). Version 6 templates — drivers built before
//! the extension — are retuned as v6: their parameter section is physically
//! 96 bytes, so `tune` never grows it in place; use `bake` for 8-slot
//! parameters. The `cpu3`..`cpu8` knobs on a v6 template are refused.

use std::path::{Path, PathBuf};
use std::process::Command;

use turboedge_core::params::{flags, socket_count, ParamBlock, PARAM_SIZE};
use turboedge_core::{BeepTone, Config, CpuConfig, SocketError, SOCKETS};

use crate::fw::*;

pub const PARAMS_HELP: &str = "parameters (the words of the Shell application; a knob without a socket
  number goes to socket 1, whose values the unaddressed sockets mirror):
  core|cache|sa <mV>       core2..core8 <mV>            voltage offsets, -1000..999 (0 = leave alone)
  ratio <n|none>           ratio2..ratio8 <n|none>      all-core ratio instead of the fused maximum (8..120)
  ring <n|none>            ring2..ring8 <n|none>        ring / cache ratio instead of the fused maximum
  bins <list|none>         bins2..bins8 <list|none>     per-core-count ratios, 1..=18 comma-separated
                                                        values from 1C (e.g. bins 36,35,34,32); trailing
                                                        bins inherit the last value, 0 = the default
  vccin <mV|none>          vccin2..vccin8 <mV|none>     fixed VCCIN, 1000..2500 mV
  svid [1..8] on|off                                    SVID-telemetry \"FIVR bug\" bit per socket; rides on
                                                        a VCCIN, so a socket left without one gets 1800 mV
  uncore <min> <max>       uncore2..uncore8 <min> <max> uncore ratio window, 8..63; or uncore none
  cpu2..cpu8 same|off|custom                            each socket: same as the first / untouched / its own
  turbo [1..8] on|off      lock [1..8] on|off           turbo unlock / OC lock per socket (bare = socket 1)
  beep off|low|med|high";

/// What a parameter list adds up to, per socket.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Second {
    /// Follows the first socket (`cpuK same`, or a template that had it so).
    Follow,
    Off,
    Own,
}

struct Tune {
    /// How many slots this driver speaks: 8 for bake and v7 templates, 2 for
    /// v6 templates (whose cpu3.. knobs are refused).
    sockets: usize,
    cpu: [CpuConfig; SOCKETS],
    /// same / off / custom, resolved per socket (slot 0 is always its own).
    mode: [Second; SOCKETS],
    svid: [bool; SOCKETS],
    /// The socket's switch was named explicitly (else it follows socket 1).
    svid_set: [bool; SOCKETS],
    turbo: [bool; SOCKETS],
    turbo_set: [bool; SOCKETS],
    lock: [bool; SOCKETS],
    lock_set: [bool; SOCKETS],
    beep: Option<BeepTone>,
}

/// A finished parameter block: the bytes to write, and the view to print
/// (a v6 block decodes to a two-slot view).
#[allow(clippy::large_enum_variant)]
enum Block {
    V6([u8; 96]),
    V7(ParamBlock),
}

impl Block {
    fn bytes(&self) -> &[u8] {
        match self {
            Block::V6(b) => b,
            Block::V7(b) => unsafe { core::slice::from_raw_parts(b as *const _ as *const u8, PARAM_SIZE) },
        }
    }

    fn view(&self) -> ParamBlock {
        match self {
            Block::V6(b) => ParamBlock::decode(b).unwrap(),
            Block::V7(b) => *b,
        }
    }
}

impl Tune {
    /// The `build.rs` defaults: the hardware-validated R630 preset, mirrored
    /// to every slot.
    fn build_defaults() -> Tune {
        let cpu = CpuConfig { core_mv: -25, cache_mv: 0, sa_mv: 0, vccin_mv: Some(1800), svid_disable: true, uncore: None, core_ratio: None, ring_ratio: None, bins: None };
        Tune {
            sockets: SOCKETS,
            cpu: [cpu; SOCKETS],
            mode: [Second::Follow; SOCKETS],
            svid: [true; SOCKETS],
            svid_set: [false; SOCKETS],
            turbo: [true; SOCKETS],
            turbo_set: [false; SOCKETS],
            lock: [true; SOCKETS],
            lock_set: [false; SOCKETS],
            beep: None,
        }
    }

    /// The configuration a block describes; nothing is edited yet.
    fn from_block(b: &ParamBlock) -> Tune {
        let sockets = socket_count(b);
        let mut t = Tune {
            sockets,
            cpu: [b.cpu[0].to_config(b.svid(0) && b.cpu[0].vccin_mv != 0); SOCKETS],
            mode: [Second::Follow; SOCKETS],
            svid: [b.svid(0); SOCKETS],
            svid_set: [false; SOCKETS],
            turbo: [b.flags & flags::turbo(0) != 0; SOCKETS],
            turbo_set: [false; SOCKETS],
            lock: [b.flags & flags::lock(0) != 0; SOCKETS],
            lock_set: [false; SOCKETS],
            beep: match b.beep_divisor {
                4000 => Some(BeepTone::Low),
                1000 => Some(BeepTone::Medium),
                256 => Some(BeepTone::High),
                _ => None,
            },
        };
        for k in 0..sockets {
            t.cpu[k] = b.cpu[k].to_config(b.svid(k) && b.cpu[k].vccin_mv != 0);
            t.svid[k] = b.svid(k);
            t.svid_set[k] = b.svid(k) != b.svid(0);
            t.turbo[k] = b.flags & flags::turbo(k) != 0;
            t.turbo_set[k] = (b.flags & flags::turbo(k) != 0) != (b.flags & flags::turbo(0) != 0);
            t.lock[k] = b.flags & flags::lock(k) != 0;
            t.lock_set[k] = (b.flags & flags::lock(k) != 0) != (b.flags & flags::lock(0) != 0);
            if k > 0 {
                t.mode[k] = if b.flags & flags::same(k) != 0 {
                    Second::Follow
                } else if b.cpu[k].is_identity() {
                    Second::Off
                } else {
                    Second::Own
                };
            }
        }
        t
    }

    /// The block for everything said so far; out-of-range values are refused
    /// here, as `build.rs` refuses them at build time. A v6 template yields
    /// a v6 block (sockets 1-2 only); bake and v7 templates yield v7.
    fn block(&self) -> Result<Block, String> {
        let mut cfg = Config { cpus: self.cpu, turbo: self.turbo, lock: self.lock, beep: self.beep };
        // The SVID flag rides on the VCCIN command; nothing to ride on, no flag.
        for k in 0..SOCKETS {
            cfg.cpus[k].svid_disable = self.svid[k] && self.cpu[k].vccin_mv.is_some();
        }
        cfg.validate().map_err(|e: SocketError| e.to_string())?;
        match self.sockets {
            SOCKETS => Ok(Block::V7(ParamBlock::encode(&cfg))),
            _ => Ok(Block::V6(ParamBlock::encode_v6(&cfg))),
        }
    }

    /// The `TURBOEDGE_*` environment that bakes exactly this configuration.
    fn env(&self) -> Vec<(String, String)> {
        let opt = |v: Option<u16>| v.map(|v| v.to_string()).unwrap_or_else(|| "none".into());
        // The SVID bit rides on that socket's VCCIN command: a socket without
        // a VCCIN has an effective SVID bit of 0 regardless of the raw knob.
        let eff_svid = |k: usize| self.svid[k] && self.cpu[k].vccin_mv.is_some();
        let svid0 = eff_svid(0);
        let c1 = self.cpu[0];
        let mut e = vec![
            ("TURBOEDGE_CORE_MV".to_string(), c1.core_mv.to_string()),
            ("TURBOEDGE_CACHE_MV".to_string(), c1.cache_mv.to_string()),
            ("TURBOEDGE_SA_MV".to_string(), c1.sa_mv.to_string()),
            ("TURBOEDGE_VCCIN_MV".to_string(), opt(c1.vccin_mv)),
            ("TURBOEDGE_SVID".to_string(), onoff_str(svid0)),
            ("TURBOEDGE_UNCORE_MIN".to_string(), c1.uncore.map(|w| w.0.to_string()).unwrap_or_else(|| "none".into())),
            ("TURBOEDGE_UNCORE_MAX".to_string(), c1.uncore.map(|w| w.1.to_string()).unwrap_or_else(|| "none".into())),
            ("TURBOEDGE_RATIO".to_string(), c1.core_ratio.map(|r| r.to_string()).unwrap_or_else(|| "none".into())),
            ("TURBOEDGE_RING".to_string(), c1.ring_ratio.map(|r| r.to_string()).unwrap_or_else(|| "none".into())),
            ("TURBOEDGE_BINS".to_string(), bins_env(c1.bins)),
            ("TURBOEDGE_TURBO".to_string(), onoff_str(self.turbo[0])),
            ("TURBOEDGE_OC_LOCK".to_string(), onoff_str(self.lock[0])),
        ];
        // sockets 2..8: their mode, their follow-flags, and for a custom one
        // its own values (a v6 build ignores the slots it does not have)
        for k in 1..SOCKETS {
            e.push((CPU_MODE_KEYS[k].to_string(), mode_str(self.mode[k]).into()));
            if self.mode[k] == Second::Own {
                let c = self.cpu[k];
                e.extend([
                    (cpu_key(k, "_CORE_MV"), c.core_mv.to_string()),
                    (cpu_key(k, "_CACHE_MV"), c.cache_mv.to_string()),
                    (cpu_key(k, "_SA_MV"), c.sa_mv.to_string()),
                    (cpu_key(k, "_VCCIN_MV"), opt(c.vccin_mv)),
                    (cpu_key(k, "_UNCORE_MIN"), c.uncore.map(|w| w.0.to_string()).unwrap_or_else(|| "none".into())),
                    (cpu_key(k, "_UNCORE_MAX"), c.uncore.map(|w| w.1.to_string()).unwrap_or_else(|| "none".into())),
                    (cpu_key(k, "_RATIO"), c.core_ratio.map(|r| r.to_string()).unwrap_or_else(|| "none".into())),
                    (cpu_key(k, "_RING"), c.ring_ratio.map(|r| r.to_string()).unwrap_or_else(|| "none".into())),
                    (cpu_key(k, "_BINS"), bins_env(c.bins)),
                ]);
            }
            let off = self.mode[k] == Second::Off;
            let svid_k = if off {
                "off".into()
            } else if eff_svid(k) == svid0 {
                "all".into()
            } else {
                onoff_str(eff_svid(k))
            };
            e.push((svid_key(k), svid_k));
            e.push((turbo_key(k), if off { "off".into() } else if self.turbo_set[k] { onoff_str(self.turbo[k]) } else { "all".into() }));
            e.push((lock_key(k), if off { "off".into() } else if self.lock_set[k] { onoff_str(self.lock[k]) } else { "all".into() }));
        }
        let beep = match self.beep {
            Some(BeepTone::Low) => "low",
            Some(BeepTone::Medium) => "med",
            Some(BeepTone::High) => "high",
            None => "off",
        };
        e.push(("TURBOEDGE_BEEP".to_string(), beep.into()));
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
            } else {
                let n = num(what, v).map_err(|_| format!("{what}: {v:?} (want mV or none)"))?;
                if !(1000..=2500).contains(&n) {
                    return Err(format!("{what}: {n} mV outside 1000..=2500"));
                }
                Ok(Some(n as u16))
            }
        };
        // per-socket bookkeeping: a `*N` knob makes the socket its own unless
        // `cpuN same|off|custom` was said explicitly
        let mut own = [false; SOCKETS];
        let mut mode_given = [false; SOCKETS];
        let mut vccin_given = [false; SOCKETS];
        let mut i = 0;
        while i < toks.len() {
            let t = toks[i].as_str();
            // split a trailing socket number (2..=8; bare and `*1` = socket 1)
            let (base, s): (Option<&str>, usize) = {
                const BASES: [&str; 12] = ["core", "cache", "sa", "vccin", "uncore", "ratio", "ring", "svid", "bins", "turbo", "lock", "cpu"];
                if BASES.contains(&t) {
                    (Some(t), 0)
                } else {
                    let b = t.as_bytes();
                    let mut end = b.len();
                    while end > 0 && b[end - 1].is_ascii_digit() {
                        end -= 1;
                    }
                    let n: usize = t[end..].parse().unwrap_or(0);
                    let base = &t[..end];
                    if end > 0 && (1..=8).contains(&n) && BASES.contains(&base) {
                        (Some(base), n - 1)
                    } else {
                        (None, 0)
                    }
                }
            };
            if s >= self.sockets {
                return Err(format!(
                    "{t}: this template carries {} slots (a v6 driver) - bake a new driver for sockets 3..8",
                    self.sockets
                ));
            }
            match base {
                Some("cpu") => {
                    if s == 0 {
                        return Err("cpu1: the first socket has no mode (it is the one the others mirror)".into());
                    }
                    mode_given[s] = true;
                    self.mode[s] = match take(toks, &mut i, t)? {
                        "same" => Second::Follow,
                        "off" => Second::Off,
                        "custom" => Second::Own,
                        v => return Err(format!("{t}: {v:?} (want same|off|custom)")),
                    };
                }
                Some("svid") => {
                    let on = switch("svid", take(toks, &mut i, "svid")?)?;
                    self.svid_set[s] = true;
                    self.svid[s] = on;
                }
                Some("turbo") => {
                    let on = switch("turbo", take(toks, &mut i, "turbo")?)?;
                    self.turbo_set[s] = true;
                    self.turbo[s] = on;
                    own[s] = true;
                }
                Some("lock") => {
                    let on = switch("lock", take(toks, &mut i, "lock")?)?;
                    self.lock_set[s] = true;
                    self.lock[s] = on;
                    own[s] = true;
                }
                Some(name) => {
                    let c = &mut self.cpu[s];
                    match name {
                        "core" => c.core_mv = num("core", take(toks, &mut i, "core")?)?,
                        "cache" => c.cache_mv = num("cache", take(toks, &mut i, "cache")?)?,
                        "sa" => c.sa_mv = num("sa", take(toks, &mut i, "sa")?)?,
                        "vccin" => {
                            vccin_given[s] = true;
                            c.vccin_mv = vccin("vccin", take(toks, &mut i, "vccin")?)?;
                        }
                        "bins" => {
                            let word = take(toks, &mut i, "bins")?;
                            c.bins = parse_bins(word)?;
                        }
                        "ratio" | "ring" => {
                            let word = take(toks, &mut i, name)?;
                            let r = if word == "none" {
                                None
                            } else {
                                let n = num(name, word)?;
                                if !(8..=120).contains(&n) {
                                    return Err(format!("{name}: {n} outside 8..=120"));
                                }
                                Some(n as u8)
                            };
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
                                let min_n = num("uncore min", min)?;
                                let max = take(toks, &mut i, "uncore max")?;
                                let max_n = num("uncore max", max)?;
                                if !(8..=63).contains(&min_n) || !(8..=63).contains(&max_n) {
                                    return Err(format!("uncore: {min_n}..{max_n} outside 8..=63"));
                                }
                                if min_n > max_n {
                                    return Err(format!("uncore: min {min_n} above max {max_n}"));
                                }
                                Some((min_n as u8, max_n as u8))
                            };
                        }
                    }
                    if s > 0 {
                        own[s] = true;
                    }
                }
                None => match t {
                    "beep" => {
                        self.beep = match take(toks, &mut i, "beep")? {
                            "off" => None,
                            "low" => Some(BeepTone::Low),
                            "med" => Some(BeepTone::Medium),
                            "high" => Some(BeepTone::High),
                            v => return Err(format!("beep: {v:?} (want off|low|med|high)")),
                        };
                    }
                    "--" => {}
                    _ => return Err(format!("unknown parameter {t:?}")),
                },
            }
            i += 1;
        }
        // A knob addressed to socket k makes it its own, unless `cpuK` was
        // explicit; the unaddressed sockets keep following socket 1.
        for k in 1..SOCKETS {
            if own[k] && self.mode[k] == Second::Follow && !mode_given[k] {
                self.mode[k] = Second::Own;
            }
        }
        // `svid on` rides on a VCCIN: a socket left without one gets the
        // validated 1800 mV, unless its VCCIN was named explicitly.
        for k in 0..SOCKETS {
            let on = if self.svid_set[k] { self.svid[k] } else { self.svid[0] };
            if on && self.cpu[k].vccin_mv.is_none() && !vccin_given[k] && (k == 0 || self.mode[k] != Second::Off) {
                self.cpu[k].vccin_mv = Some(DEFAULT_VCCIN_MV);
            }
        }
        // resolve the mirrors last
        for k in 1..SOCKETS {
            if !self.svid_set[k] {
                self.svid[k] = self.svid[0];
            }
            if !self.turbo_set[k] {
                self.turbo[k] = self.turbo[0];
            }
            if !self.lock_set[k] {
                self.lock[k] = self.lock[0];
            }
            match self.mode[k] {
                Second::Follow => self.cpu[k] = self.cpu[0],
                Second::Off => {
                    // "off" means untouched: no tuning, turbo unlock or OC lock.
                    self.cpu[k] = CpuConfig::IDENTITY;
                    self.turbo[k] = false;
                    self.turbo_set[k] = true;
                    self.lock[k] = false;
                    self.lock_set[k] = true;
                }
                Second::Own => {}
            }
        }
        Ok(())
    }
}

fn mode_str(m: Second) -> &'static str {
    match m {
        Second::Follow => "same",
        Second::Off => "off",
        Second::Own => "custom",
    }
}

const CPU_MODE_KEYS: [&str; SOCKETS] = [
    "",
    "TURBOEDGE_CPU2",
    "TURBOEDGE_CPU3",
    "TURBOEDGE_CPU4",
    "TURBOEDGE_CPU5",
    "TURBOEDGE_CPU6",
    "TURBOEDGE_CPU7",
    "TURBOEDGE_CPU8",
];

fn cpu_key(k: usize, suffix: &'static str) -> String {
    format!("TURBOEDGE_CPU{}{suffix}", k + 1)
}

fn svid_key(k: usize) -> String {
    format!("TURBOEDGE_SVID{}", k + 1)
}

fn turbo_key(k: usize) -> String {
    format!("TURBOEDGE_TURBO{}", k + 1)
}

fn lock_key(k: usize) -> String {
    format!("TURBOEDGE_OC_LOCK{}", k + 1)
}

/// The VCCIN of the validated preset, assumed by `svid on`.
const DEFAULT_VCCIN_MV: u16 = 1800;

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

fn onoff_str(v: bool) -> String {
    if v { "on".into() } else { "off".into() }
}

/// The on-image bytes of a v7 block (`repr(C)`, no padding).
#[cfg(test)]
pub fn block_bytes(b: &ParamBlock) -> [u8; PARAM_SIZE] {
    unsafe { core::ptr::read(b as *const _ as *const [u8; PARAM_SIZE]) }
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

/// What `bake` builds: the DXE driver (default) or the PEI module (`--pei`).
/// Both read the same parameter block; only the crate, the target triple and
/// the FFS container differ.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BakeTarget {
    Dxe,
    Pei,
}

/// `dellimg bake [--pei] <out.ffs> [--repo <dir>] [--] <params...>`
pub fn cmd_bake(av: &[String], pack: impl Fn(BakeTarget, &Path, &Path)) -> i32 {
    // `--pei` switches the build target; accepted as the first argument.
    let (target, rest): (BakeTarget, &[String]) = match av.first().map(String::as_str) {
        Some("--pei") => (BakeTarget::Pei, &av[1..]),
        _ => (BakeTarget::Dxe, av),
    };
    let Split { paths: pos, repo, toks } = split(rest, 1).unwrap_or_else(|e| die(format!("bake: {e}")));
    let mut t = Tune::build_defaults();
    t.apply(&toks).unwrap_or_else(|e| die(format!("bake: {e}")));
    let want = match t.block().unwrap_or_else(|e| die(format!("bake: {e}"))) {
        Block::V7(b) => b,
        Block::V6(_) => unreachable!("bake speaks v7"),
    };
    let (pkg, triple, pe_name, what) = match target {
        BakeTarget::Dxe => ("turboedge-dxe", "x86_64-unknown-uefi", "turboedge-dxe.efi", "turboedge-dxe"),
        // IA32 on purpose: X99-era AMI PEI cores are 32-bit (docs/ser8989-re.md §10.2)
        BakeTarget::Pei => ("turboedge-pei", "i686-unknown-uefi", "turboedge-pei.efi", "turboedge-pei"),
    };
    let repo = find_repo(repo);
    let vars = t.env();
    let env: Vec<(&str, &str)> = vars.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    println!("building {what} in {}", repo.display());
    let status = Command::new("cargo")
        .current_dir(&repo)
        .args(["build", "--release", "-p", pkg, "--target", triple, "--target-dir", "target/bake"])
        .envs(env)
        .status()
        .unwrap_or_else(|e| die(format!("bake: cannot run cargo: {e}")));
    if !status.success() {
        die("bake: the build failed");
    }
    let pe = repo.join("target/bake").join(triple).join("release").join(pe_name);
    let out = Path::new(pos[0]);
    pack(target, &pe, out);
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
    let mut t = Tune::from_block(&old);
    t.apply(&toks).unwrap_or_else(|e| die(format!("tune: {e}")));
    let new = t.block().unwrap_or_else(|e| die(format!("tune: {e}")));
    if new.view() == old {
        println!("nothing to change - the template already carries these parameters");
    }
    let bytes = new.bytes();
    let len = bytes.len();
    ffs[at..at + len].copy_from_slice(bytes);
    if ffs[19] & 0x40 != 0 {
        // FFS_ATTRIB_CHECKSUM: the body is covered, the fixed 0xAA otherwise
        let sum: u64 = ffs[24..].iter().map(|&b| b as u64).sum();
        ffs[17] = (0u64.wrapping_sub(sum) & 0xFF) as u8;
    }
    fix_ffs_header_checksum(&mut ffs[..24]);
    let out = Path::new(pos[1]);
    std::fs::write(out, &ffs).unwrap_or_else(|e| die(format!("cannot write {}: {e}", out.display())));
    println!(
        "tuned {} ({:#x} byte(s) of the parameter block at {:#x} rewritten; checksum {:06x} -> {:#06x}):",
        out.display(),
        len,
        at,
        old.checksum,
        new.view().checksum
    );
    print_block(&new.view());
    println!("    env: {}", new.view().knobs());
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toks(s: &str) -> Vec<String> {
        s.split_whitespace().map(str::to_owned).collect()
    }

    fn tuned(base: &ParamBlock, s: &str) -> Block {
        let mut t = Tune::from_block(base);
        t.apply(&toks(s)).unwrap();
        t.block().unwrap()
    }

    fn tuned_v7(base: &ParamBlock, s: &str) -> ParamBlock {
        match tuned(base, s) {
            Block::V7(b) => b,
            Block::V6(_) => panic!("v7 template tuned into v6"),
        }
    }

    fn defaults_v7() -> ParamBlock {
        match Tune::build_defaults().block().unwrap() {
            Block::V7(b) => b,
            Block::V6(_) => unreachable!(),
        }
    }

    #[test]
    fn the_defaults_are_the_validated_preset() {
        let t = Tune::build_defaults();
        let b = defaults_v7();
        assert!(b.is_valid());
        assert_eq!(b.to_config().cpus[0].core_mv, -25);
        assert_eq!(b.to_config().cpus[0].vccin_mv, Some(1800));
        assert!(format!("{b}").contains("CPU2..CPU8: same as CPU1"));
        // the environment bakes the same block again
        assert_eq!(t.env().iter().find(|(k, _)| *k == "TURBOEDGE_CPU2").map(|(_, v)| v.as_str()), Some("same"));
        assert_eq!(t.env().iter().find(|(k, _)| *k == "TURBOEDGE_CPU5").map(|(_, v)| v.as_str()), Some("same"));
        assert_eq!(t.env().iter().find(|(k, _)| *k == "TURBOEDGE_TURBO8").map(|(_, v)| v.as_str()), Some("all"));
    }

    #[test]
    fn a_knob_without_a_number_goes_to_socket_1_until_a_socket_is_addressed() {
        let base = defaults_v7();
        let b = tuned_v7(&base, "core -50");
        assert_eq!((b.cpu[0].core_mv, b.cpu[1].core_mv, b.cpu[7].core_mv), (-50, -50, -50));
        assert_eq!(b.flags & flags::same(1), flags::same(1));
        let b = tuned_v7(&base, "core -50 core2 -40 vccin2 none");
        assert_eq!((b.cpu[0].core_mv, b.cpu[1].core_mv, b.cpu[1].vccin_mv), (-50, -40, 0));
        // socket 3 keeps mirroring socket 1
        assert_eq!(b.cpu[2].core_mv, -50);
        assert_eq!(b.flags & flags::same(1), 0);
        let b = tuned_v7(&base, "ratio 33 ring 30");
        assert_eq!(
            (b.cpu[0].core_ratio, b.cpu[1].core_ratio, b.cpu[0].ring_ratio, b.cpu[1].ring_ratio),
            (33, 33, 30, 30)
        );
        assert!(format!("{b}").contains("; ratio 33 fixed"));
        let b = tuned_v7(&base, "ratio2 31 ring2 none");
        assert_eq!((b.cpu[1].core_ratio, b.cpu[1].ring_ratio), (31, 0));
        let b = tuned_v7(&base, "bins 36,35,34,32");
        let t = b.cpu[0].bins;
        assert_eq!((t[0], t[1], t[2], t[3], t[17]), (36, 35, 34, 32, 32));
        assert_eq!(b.cpu[1].bins, b.cpu[0].bins);
        assert!(format!("{b}").contains("; per-bin turbo ratios"));
        let b = tuned_v7(&base, "bins2 30 bins none");
        assert!(b.cpu[0].bins == [0; 18] && b.cpu[1].bins[0] == 30);
        let err = |p: &str| {
            let mut t = Tune::from_block(&base);
            t.apply(&toks(p)).is_err()
        };
        assert!(err("bins 36,7"));
        assert!(err("bins"));
        let b = tuned_v7(&base, "core -50 cpu2 off");
        assert!(b.cpu[1].is_identity());
        let b = tuned_v7(&base, "cpu2 custom core2 -30 cache2 -10 uncore2 12 30");
        assert_eq!(
            (b.cpu[1].core_mv, b.cpu[1].cache_mv, b.cpu[1].uncore_min, b.cpu[1].uncore_max),
            (-30, -10, 12, 30)
        );
        assert_eq!(b.cpu[0].core_mv, -25);
        assert_eq!((b.svid(0), b.svid(1)), (true, true));
        let b = tuned_v7(&base, "svid2 off");
        assert_eq!((b.svid(0), b.svid(1)), (true, false));
        let k = format!("{}", b.knobs());
        assert!(k.contains("TURBOEDGE_SVID=on ") && k.contains(" TURBOEDGE_SVID2=off"));
        let b = tuned_v7(&base, "svid off svid2 on");
        assert_eq!((b.svid(0), b.svid(1)), (false, true));
        // cpu2 off: no VCCIN, so the second socket's SVID bit cannot ride
        let b = tuned_v7(&base, "cpu2 off svid2 on");
        assert_eq!((b.svid(0), b.cpu[1].is_identity()), (true, true));
        // `cpu2 same` after a `*2` knob is the last word
        let b = tuned_v7(&base, "core2 -40 cpu2 same");
        assert_eq!(b.flags & flags::same(1), flags::same(1));
        // sockets 3..8 on their own
        let b = tuned_v7(&base, "cpu4 custom core4 -35 turbo5 off lock6 off");
        assert_eq!(b.cpu[3].core_mv, -35);
        assert_eq!(b.flags & flags::turbo(4), 0);
        assert_eq!(b.flags & flags::lock(5), 0);
        assert!(format!("{b}").contains("; CPU5 turbo off"));
        assert!(format!("{b}").contains("; CPU6 lock off"));
        let err = |p: &str| {
            let mut t = Tune::from_block(&base);
            t.apply(&toks(p)).is_err()
        };
        assert!(err("cpu1 same"));
        assert!(err("core9 -10"));
    }

    #[test]
    fn svid_on_gives_a_vccinless_socket_the_default_vccin() {
        let base = tuned_v7(&defaults_v7(), "vccin none vccin2 none");
        assert_eq!((base.cpu[0].vccin_mv, base.flags & flags::svid(0)), (0, 0));
        let b = tuned_v7(&base, "svid on");
        assert_eq!(
            (b.cpu[0].vccin_mv, b.cpu[1].vccin_mv, b.flags & flags::svid(0)),
            (1800, 1800, flags::svid(0))
        );
        // an explicitly named VCCIN is the user's
        let b = tuned_v7(&base, "svid on vccin 1850 vccin2 none");
        assert_eq!((b.cpu[0].vccin_mv, b.cpu[1].vccin_mv), (1850, 0));
        let b = tuned_v7(&base, "cpu2 off svid on");
        assert_eq!((b.cpu[0].vccin_mv, b.cpu[1].is_identity()), (1800, true));
        // and the word alone was not there: nothing changes
        let b = tuned_v7(&base, "core -40");
        assert_eq!((b.cpu[0].vccin_mv, b.flags & flags::svid(0)), (0, 0));
    }

    #[test]
    fn turbo_and_lock_per_socket() {
        let base = defaults_v7();
        // bare = socket 1; the mirrors follow
        let b = tuned_v7(&base, "turbo off");
        assert_eq!(b.flags & flags::turbo(0), 0);
        assert_eq!(b.flags & flags::turbo(1), 0);
        assert_eq!(b.flags & flags::turbo(7), 0);
        let b = tuned_v7(&base, "lock off lock2 off");
        assert_eq!(b.flags & flags::lock(0), 0);
        assert_eq!(b.flags & flags::lock(1), 0);
        // `2` alone splits the sockets while socket 1 keeps its switch
        let b = tuned_v7(&base, "turbo2 off lock2 off");
        assert_eq!(b.flags & flags::turbo(0), flags::turbo(0));
        assert_eq!(b.flags & flags::turbo(1), 0);
        assert_eq!(b.flags & flags::lock(0), flags::lock(0));
        assert_eq!(b.flags & flags::lock(1), 0);
        assert!(format!("{b}").contains("beep off; CPU2 turbo off; CPU2 lock off"));
        // the baked environment reproduces the same block
        let env = Tune::from_block(&b).env();
        let get = |k: &str| env.iter().find(|(key, _)| *key == k).map(|(_, v)| v.clone()).unwrap();
        assert_eq!(get("TURBOEDGE_TURBO"), "on");
        assert_eq!(get("TURBOEDGE_TURBO2"), "off");
        assert_eq!(get("TURBOEDGE_OC_LOCK"), "on");
        assert_eq!(get("TURBOEDGE_OC_LOCK2"), "off");
        assert_eq!(get("TURBOEDGE_TURBO3"), "all");
    }

    #[test]
    fn tuning_from_a_tuned_block_moves_on_from_there() {
        let base = defaults_v7();
        let once = tuned_v7(&base, "core -40 vccin 1850 beep low");
        let twice = tuned_v7(&once, "core -60");
        assert_eq!(
            (twice.cpu[0].core_mv, twice.cpu[1].core_mv, twice.cpu[0].vccin_mv, twice.beep_divisor),
            (-60, -60, 1850, 4000)
        );
        assert_ne!(once.checksum, twice.checksum);
    }

    #[test]
    fn out_of_range_and_unknown_words_are_refused() {
        let base = defaults_v7();
        let refused = |p: &str| {
            let mut t = Tune::from_block(&base);
            t.apply(&toks(p)).and_then(|_| t.block()).is_err()
        };
        for p in ["core -1500", "vccin 999", "uncore 40 33", "uncore2 33 12", "vccin2", "beep loud", "frequency 4300", "cpu2 maybe", "ratio 200", "ring 7", "ratio2", "core8 -2000"] {
            assert!(refused(p), "{p}");
        }
        for p in ["cache 0", "vccin none svid on", "uncore none", "cpu2 off", "core2 -70 sa2 -5", "svid off", "core8 -70"] {
            assert!(!refused(p), "{p}");
        }
    }

    #[test]
    fn a_v6_template_stays_v6_and_refuses_the_new_sockets() {
        // the v6 preset: two sockets, the validated R630 values
        let mut cfg = Tune::build_defaults();
        cfg.sockets = 2;
        let v6bytes = match cfg.block().unwrap() {
            Block::V6(b) => b,
            Block::V7(_) => panic!("a 2-slot tune must produce v6"),
        };
        let old = ParamBlock::decode(&v6bytes).unwrap();
        assert_eq!(socket_count(&old), 2);
        // retune it: still v6, still 96 bytes
        let t = tuned(&old, "core -40");
        match &t {
            Block::V6(b) => {
                let nb = ParamBlock::decode(b).unwrap();
                assert_eq!(nb.cpu[0].core_mv, -40);
                assert_eq!(socket_count(&nb), 2);
                assert_eq!(b.len(), 96);
            }
            Block::V7(_) => panic!("a v6 template must stay v6"),
        }
        // the new sockets are refused on a v6 template
        let mut t = Tune::from_block(&old);
        assert!(t.apply(&toks("core3 -20")).is_err());
        assert!(t.apply(&toks("cpu5 off")).is_err());
        assert!(t.apply(&toks("turbo3 off")).is_err());
        // ... while the old two-socket knobs keep working
        let mut t = Tune::from_block(&old);
        assert!(t.apply(&toks("cpu2 off")).is_ok());
    }

    #[test]
    fn out_of_range_casts_do_not_wrap() {
        let base = defaults_v7();
        let refused = |p: &str| {
            let mut t = Tune::from_block(&base);
            t.apply(&toks(p)).and_then(|_| t.block()).is_err()
        };
        for p in [
            "core 1000", "core -1001", "vccin 67336", "vccin2 65536",
            "ratio 264", "ratio2 264", "ring 264", "ring2 -248",
            "uncore 268 12", "uncore 12 300", "uncore2 12 268",
        ] {
            assert!(refused(p), "{p}");
        }
        for p in ["core 999", "core -1000", "vccin 2500", "ratio 120", "ring 8", "uncore 8 63", "svid2 on vccin2 none"] {
            assert!(!refused(p), "{p}");
        }
    }

    #[test]
    fn cpu_off_clears_turbo_and_lock_and_env_reproduces_it() {
        let base = defaults_v7();
        let b = tuned_v7(&base, "cpu2 off");
        assert!(b.cpu[1].is_identity());
        assert_eq!(b.flags & flags::turbo(1), 0);
        assert_eq!(b.flags & flags::lock(1), 0);
        assert_eq!(b.flags & flags::svid(1), 0);
        let env = Tune::from_block(&b).env();
        let get = |k: &str| env.iter().find(|(key, _)| *key == k).map(|(_, v)| v.clone()).unwrap();
        assert_eq!(get("TURBOEDGE_CPU2"), "off");
        assert_eq!(get("TURBOEDGE_TURBO2"), "off");
        assert_eq!(get("TURBOEDGE_OC_LOCK2"), "off");
        assert_eq!(get("TURBOEDGE_SVID2"), "off");
        assert_eq!(get("TURBOEDGE_CPU3"), "same");
        assert_eq!(get("TURBOEDGE_TURBO3"), "all");
    }

    #[test]
    fn env_reproduces_masked_svid_when_top_has_no_vccin() {
        let base = defaults_v7();
        let b = tuned_v7(&base, "vccin none svid on core2 -30 vccin2 1850");
        assert_eq!(b.flags & flags::svid(0), 0);
        assert_ne!(b.flags & flags::svid(1), 0);
        let env = Tune::from_block(&b).env();
        let get = |k: &str| env.iter().find(|(key, _)| *key == k).map(|(_, v)| v.clone()).unwrap();
        assert_eq!(get("TURBOEDGE_VCCIN_MV"), "none");
        assert_eq!(get("TURBOEDGE_SVID"), "off");
        assert_eq!(get("TURBOEDGE_CPU2_VCCIN_MV"), "1850");
        assert_eq!(get("TURBOEDGE_SVID2"), "on");
    }

    #[test]
    fn custom_svid_survives_the_bake_environment() {
        let base = defaults_v7();
        let b = tuned_v7(&base, "core2 -30 cpu2 custom svid2 off");
        let env = Tune::from_block(&b).env();
        let get = |k: &str| env.iter().find(|(key, _)| *key == k).map(|(_, v)| v.clone()).unwrap();
        assert_eq!(get("TURBOEDGE_CPU2"), "custom");
        assert_eq!(get("TURBOEDGE_SVID2"), "off");
        assert_eq!(b.flags & flags::svid(1), 0);
        let b = tuned_v7(&base, "cpu2 custom vccin2 none svid2 on");
        assert_eq!(b.flags & flags::svid(1), 0);
        let env = Tune::from_block(&b).env();
        let get = |k: &str| env.iter().find(|(key, _)| *key == k).map(|(_, v)| v.clone()).unwrap();
        assert_eq!(get("TURBOEDGE_CPU2_VCCIN_MV"), "none");
        // the block masks the SVID bit without a VCCIN; the env reproduces that
        assert_eq!(get("TURBOEDGE_SVID2"), "off");
    }

    #[test]
    fn the_block_of_an_ffs_is_found_and_rewritten_in_place() {
        let pe = vec![0x4D, 0x5A, 0, 0, 0, 0];
        let mut ffs = crate::fw::test_data::ffs_file(TURBOEDGE_DXE_GUID, FFS_TYPE_DRIVER, "TurboEdgeDxe", &pe);
        assert!(tecf_in_ffs(&ffs).unwrap().is_none());
        let mut with = pe.clone();
        with.extend(std::iter::repeat_n(0x90, 8));
        with.extend(block_bytes(&defaults_v7()));
        ffs = crate::fw::test_data::ffs_file(TURBOEDGE_DXE_GUID, FFS_TYPE_DRIVER, "TurboEdgeDxe", &with);
        let (at, b) = tecf_in_ffs(&ffs).unwrap().unwrap();
        assert_eq!(&ffs[at..at + 4], b"TECF");
        assert_eq!(b.to_config().cpus[0].core_mv, -25);
        // a version-1 block (a driver built before the block was the configuration) is refused
        let mut v1 = ffs.clone();
        v1[at + 4] = 1;
        assert!(tecf_in_ffs(&v1).unwrap_err().contains("bake the template again"));
        // a changed block still makes a complete FFS file
        ffs[at..at + PARAM_SIZE].copy_from_slice(&block_bytes(&tuned_v7(&b, "core -33")));
        fix_ffs_header_checksum(&mut ffs[..24]);
        assert!(ffs_looks_complete(&ffs));
        assert_eq!(tecf_in_ffs(&ffs).unwrap().unwrap().1.to_config().cpus[0].core_mv, -33);
    }
}
