//! Bake the boot-time tuning configuration into the PEI module at compile time.
//!
//! All knobs are environment variables, validated here; unset knobs fall back
//! to the hardware-validated Dell R630 preset (see docs/ser8989-re.md):
//! Core −25 mV, VCCIN 1800 mV + SVID/FIVR bug, turbo unlock, OC lock, no beep.
//!
//!   TURBOEDGE_CORE_MV=-30 TURBOEDGE_UNCORE_MIN=12 TURBOEDGE_UNCORE_MAX=33 \
//!   cargo build --release
//!
//! Sockets 2..=8 mirror socket 1 until addressed (`TURBOEDGE_CPUk same|off|
//! custom` with its own `TURBOEDGE_CPUk_*` values; `TURBOEDGE_SVIDk`,
//! `TURBOEDGE_TURBOk` and `TURBOEDGE_OC_LOCKk` default to `all` = follow
//! socket 1). Slots 3.. simply stay absent on a 2-socket machine.
//!
//! The finished configuration is also what the driver exports as its `TECF`
//! parameter block (`turboedge_core::params`), so `dellimg params` can read a
//! driver back and print exactly the knobs shown here.

use std::env;
use std::process;

fn env_or(key: &str, default: &str) -> String {
    match env::var(key) {
        Ok(v) => v,
        Err(_) => default.to_string(),
    }
}

fn checked(key: &str, value: String, lo: i64, hi: i64) -> String {
    let n: i64 = match value.parse() {
        Ok(n) => n,
        Err(_) => {
            eprintln!("cargo:error={key}={value:?} is not an integer");
            process::exit(1);
        }
    };
    if n < lo || n > hi {
        eprintln!("cargo:error={key}={n} outside {lo}..={hi}");
        process::exit(1);
    }
    n.to_string()
}

fn checked_opt(key: &str, default: &str, lo: i64, hi: i64) -> String {
    match env::var(key) {
        Ok(v) if v == "none" => "none".to_string(),
        Ok(v) => checked(key, v, lo, hi),
        Err(_) => default.to_string(),
    }
}

fn choice(key: &str, default: &str, options: &[(&str, &str)]) -> String {
    let name = env::var(key).unwrap_or_else(|_| default.to_string());
    match options.iter().find(|(option, _)| *option == name.as_str()) {
        Some((_, value)) => value.to_string(),
        None => {
            let names: Vec<&str> = options.iter().map(|(option, _)| *option).collect();
            eprintln!("cargo:error={key}={name:?} must be one of {}", names.join("|"));
            process::exit(1);
        }
    }
}

/// Validate a comma-separated bin list: 1..=18 values, each 0 or 8..=120.
fn checked_bins(key: &str) -> String {
    match env::var(key) {
        Ok(v) if v == "none" => "none".to_string(),
        Ok(v) => {
            let parts: Vec<&str> = v.split(',').collect();
            if parts.is_empty() || parts.len() > 18 {
                eprintln!("cargo:error={key}={v:?}: want 1..=18 comma-separated values");
                process::exit(1);
            }
            for p in &parts {
                let n: i64 = match p.trim().parse() {
                    Ok(n) => n,
                    Err(_) => {
                        eprintln!("cargo:error={key}={v:?}: {p:?} is not a number");
                        process::exit(1);
                    }
                };
                if !(n == 0 || (8..=120).contains(&n)) {
                    eprintln!("cargo:error={key}={v:?}: {n} outside 8..=120 (or 0 = default)");
                    process::exit(1);
                }
            }
            v
        }
        Err(_) => "none".to_string(),
    }
}

fn main() {
    // PE header settings a flash volume dispatch needs (per-crate, so plain
    // `cargo build --release --target i686-unknown-uefi` works from the
    // workspace root; the application default subsystem is 10, a PEIM's
    // must be EFI_BOOT_SERVICE_DRIVER — ser8989's PEI module ships with the
    // same subsystem, docs/ser8989-re.md §10.2).
    println!("cargo::rustc-link-arg=/subsystem:efi_boot_service_driver");
    println!("cargo::rustc-link-arg=/entry:pei_main");
    // Identical sources must give identical bytes: lld stamps a content hash
    // instead of the wall-clock time into the PE header.
    println!("cargo::rustc-link-arg=/Brepro");
    // No debug directory (the PDB name and its content-keyed GUID): nothing
    // in firmware reads it, and without it a driver whose parameter block was
    // rewritten after the build (`dellimg tune`) is byte-identical to one
    // compiled with those parameters (`dellimg bake`).
    println!("cargo::rustc-link-arg=/DEBUG:NONE");

    for key in [
        "TURBOEDGE_CORE_MV",
        "TURBOEDGE_CACHE_MV",
        "TURBOEDGE_SA_MV",
        "TURBOEDGE_VCCIN_MV",
        "TURBOEDGE_SVID",
        "TURBOEDGE_UNCORE_MIN",
        "TURBOEDGE_UNCORE_MAX",
        "TURBOEDGE_RATIO",
        "TURBOEDGE_RING",
        "TURBOEDGE_BINS",
        "TURBOEDGE_TURBO",
        "TURBOEDGE_OC_LOCK",
        "TURBOEDGE_BEEP",
    ] {
        println!("cargo::rerun-if-env-changed={key}");
    }
    for k in 2..=8 {
        for key in [
            "",
            "_CORE_MV",
            "_CACHE_MV",
            "_SA_MV",
            "_VCCIN_MV",
            "_UNCORE_MIN",
            "_UNCORE_MAX",
            "_RATIO",
            "_RING",
            "_BINS",
        ] {
            println!("cargo::rerun-if-env-changed=TURBOEDGE_CPU{k}{key}");
        }
        println!("cargo::rerun-if-env-changed=TURBOEDGE_SVID{k}");
        println!("cargo::rerun-if-env-changed=TURBOEDGE_TURBO{k}");
        println!("cargo::rerun-if-env-changed=TURBOEDGE_OC_LOCK{k}");
    }

    println!("cargo::rustc-env=TURBOEDGE_CORE_MV={}", checked("TURBOEDGE_CORE_MV", env_or("TURBOEDGE_CORE_MV", "-25"), -1000, 1000));
    println!("cargo::rustc-env=TURBOEDGE_CACHE_MV={}", checked("TURBOEDGE_CACHE_MV", env_or("TURBOEDGE_CACHE_MV", "0"), -1000, 1000));
    println!("cargo::rustc-env=TURBOEDGE_SA_MV={}", checked("TURBOEDGE_SA_MV", env_or("TURBOEDGE_SA_MV", "0"), -1000, 1000));
    let vccin = checked_opt("TURBOEDGE_VCCIN_MV", "1800", 1000, 2500);
    println!("cargo::rustc-env=TURBOEDGE_VCCIN_MV={vccin}");
    // The SVID flag rides on the VCCIN command: without a VCCIN there is nothing to ride on.
    let svid = if vccin == "none" { "0".to_string() } else { choice("TURBOEDGE_SVID", "on", &[("on", "1"), ("off", "0")]) };
    println!("cargo::rustc-env=TURBOEDGE_SVID={svid}");
    println!("cargo::rustc-env=TURBOEDGE_UNCORE_MIN={}", checked_opt("TURBOEDGE_UNCORE_MIN", "none", 8, 63));
    println!("cargo::rustc-env=TURBOEDGE_UNCORE_MAX={}", checked_opt("TURBOEDGE_UNCORE_MAX", "none", 8, 63));
    // All-core / ring ratio requests; none = the fused maximum (the unlock).
    println!("cargo::rustc-env=TURBOEDGE_RATIO={}", checked_opt("TURBOEDGE_RATIO", "none", 8, 120));
    println!("cargo::rustc-env=TURBOEDGE_RING={}", checked_opt("TURBOEDGE_RING", "none", 8, 120));
    // Per-bin turbo ratios, up to 18 comma-separated values (1C.., trailing
    // bins inherit the last value given; 0 in between = the default).
    println!("cargo::rustc-env=TURBOEDGE_BINS={}", checked_bins("TURBOEDGE_BINS"));
    let turbo = choice("TURBOEDGE_TURBO", "on", &[("on", "1"), ("off", "0")]);
    println!("cargo::rustc-env=TURBOEDGE_TURBO={turbo}");
    let lock = choice("TURBOEDGE_OC_LOCK", "on", &[("on", "1"), ("off", "0")]);
    println!("cargo::rustc-env=TURBOEDGE_OC_LOCK={lock}");

    // Sockets 2..=8. `all` on SVIDk/TURBOk/LOCKk resolves to socket 1's value.
    for k in 2..=8 {
        let key = |suffix: &str| format!("TURBOEDGE_CPU{k}{suffix}");
        let mode = choice(&key(""), "same", &[("same", "same"), ("off", "off"), ("custom", "custom")]);
        println!("cargo::rustc-env=TURBOEDGE_CPU{k}={mode}");
        println!(
            "cargo::rustc-env=TURBOEDGE_CPU{k}_CORE_MV={}",
            checked(&key("_CORE_MV"), env_or(&key("_CORE_MV"), "0"), -1000, 1000)
        );
        println!(
            "cargo::rustc-env=TURBOEDGE_CPU{k}_CACHE_MV={}",
            checked(&key("_CACHE_MV"), env_or(&key("_CACHE_MV"), "0"), -1000, 1000)
        );
        println!(
            "cargo::rustc-env=TURBOEDGE_CPU{k}_SA_MV={}",
            checked(&key("_SA_MV"), env_or(&key("_SA_MV"), "0"), -1000, 1000)
        );
        println!(
            "cargo::rustc-env=TURBOEDGE_CPU{k}_VCCIN_MV={}",
            checked_opt(&key("_VCCIN_MV"), "none", 1000, 2500)
        );
        println!(
            "cargo::rustc-env=TURBOEDGE_CPU{k}_UNCORE_MIN={}",
            checked_opt(&key("_UNCORE_MIN"), "none", 8, 63)
        );
        println!(
            "cargo::rustc-env=TURBOEDGE_CPU{k}_UNCORE_MAX={}",
            checked_opt(&key("_UNCORE_MAX"), "none", 8, 63)
        );
        println!("cargo::rustc-env=TURBOEDGE_CPU{k}_RATIO={}", checked_opt(&key("_RATIO"), "none", 8, 120));
        println!("cargo::rustc-env=TURBOEDGE_CPU{k}_RING={}", checked_opt(&key("_RING"), "none", 8, 120));
        println!("cargo::rustc-env=TURBOEDGE_CPU{k}_BINS={}", checked_bins(&key("_BINS")));
        let svid_k = match env_or(&format!("TURBOEDGE_SVID{k}"), "all").as_str() {
            "all" => svid.clone(),
            v => choice(&format!("TURBOEDGE_SVID{k}"), v, &[("on", "1"), ("off", "0")]),
        };
        println!("cargo::rustc-env=TURBOEDGE_SVID{k}={svid_k}");
        let turbo_k = match env_or(&format!("TURBOEDGE_TURBO{k}"), "all").as_str() {
            "all" => turbo.clone(),
            v => choice(&format!("TURBOEDGE_TURBO{k}"), v, &[("on", "1"), ("off", "0")]),
        };
        println!("cargo::rustc-env=TURBOEDGE_TURBO{k}={turbo_k}");
        let lock_k = match env_or(&format!("TURBOEDGE_OC_LOCK{k}"), "all").as_str() {
            "all" => lock.clone(),
            v => choice(&format!("TURBOEDGE_OC_LOCK{k}"), v, &[("on", "1"), ("off", "0")]),
        };
        println!("cargo::rustc-env=TURBOEDGE_OC_LOCK{k}={lock_k}");
    }
    println!("cargo::rustc-env=TURBOEDGE_BEEP={}", choice("TURBOEDGE_BEEP", "off", &[("low", "4000"), ("med", "1000"), ("high", "256"), ("off", "0")]));
}
