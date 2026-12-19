//! Bake the boot-time tuning configuration into the driver at compile time.
//!
//! All knobs are environment variables, validated here; unset knobs fall back
//! to the hardware-validated Dell R630 preset (see docs/ser8989-re.md):
//! Core −25 mV, VCCIN 1800 mV + SVID/FIVR bug, turbo unlock, OC lock, no beep.
//!
//!   TURBOEDGE_CORE_MV=-30 TURBOEDGE_UNCORE_MIN=12 TURBOEDGE_UNCORE_MAX=33 \
//!   cargo build --release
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
    // `cargo build --release --target x86_64-unknown-uefi` works from the
    // workspace root; the application default subsystem is 10, the driver's
    // must be EFI_BOOT_SERVICE_DRIVER).
    println!("cargo::rustc-link-arg=/subsystem:efi_boot_service_driver");
    println!("cargo::rustc-link-arg=/entry:efi_main");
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
        "TURBOEDGE_SVID2",
        "TURBOEDGE_UNCORE_MIN",
        "TURBOEDGE_UNCORE_MAX",
        "TURBOEDGE_RATIO",
        "TURBOEDGE_RING",
        "TURBOEDGE_BINS",
        "TURBOEDGE_CPU2",
        "TURBOEDGE_CPU2_CORE_MV",
        "TURBOEDGE_CPU2_CACHE_MV",
        "TURBOEDGE_CPU2_SA_MV",
        "TURBOEDGE_CPU2_VCCIN_MV",
        "TURBOEDGE_CPU2_UNCORE_MIN",
        "TURBOEDGE_CPU2_UNCORE_MAX",
        "TURBOEDGE_CPU2_RATIO",
        "TURBOEDGE_CPU2_RING",
        "TURBOEDGE_CPU2_BINS",
        "TURBOEDGE_TURBO",
        "TURBOEDGE_TURBO2",
        "TURBOEDGE_OC_LOCK",
        "TURBOEDGE_OC_LOCK2",
        "TURBOEDGE_BEEP",
    ] {
        println!("cargo::rerun-if-env-changed={key}");
    }

    println!("cargo::rustc-env=TURBOEDGE_CORE_MV={}", checked("TURBOEDGE_CORE_MV", env_or("TURBOEDGE_CORE_MV", "-25"), -1000, 1000));
    println!("cargo::rustc-env=TURBOEDGE_CACHE_MV={}", checked("TURBOEDGE_CACHE_MV", env_or("TURBOEDGE_CACHE_MV", "0"), -1000, 1000));
    println!("cargo::rustc-env=TURBOEDGE_SA_MV={}", checked("TURBOEDGE_SA_MV", env_or("TURBOEDGE_SA_MV", "0"), -1000, 1000));
    let vccin = checked_opt("TURBOEDGE_VCCIN_MV", "1800", 1000, 2500);
    println!("cargo::rustc-env=TURBOEDGE_VCCIN_MV={vccin}");
    // The SVID flag rides on the VCCIN command: without a VCCIN there is nothing to ride on.
    let svid = if vccin == "none" { "0".to_string() } else { choice("TURBOEDGE_SVID", "on", &[("on", "1"), ("off", "0")]) };
    println!("cargo::rustc-env=TURBOEDGE_SVID={svid}");
    // The second socket's own SVID bit; `all` follows TURBOEDGE_SVID.
    let svid2 = match env_or("TURBOEDGE_SVID2", "all").as_str() {
        "all" => svid.clone(),
        v => choice("TURBOEDGE_SVID2", v, &[("on", "1"), ("off", "0")]),
    };
    println!("cargo::rustc-env=TURBOEDGE_SVID2={svid2}");
    println!("cargo::rustc-env=TURBOEDGE_UNCORE_MIN={}", checked_opt("TURBOEDGE_UNCORE_MIN", "none", 8, 63));
    println!("cargo::rustc-env=TURBOEDGE_UNCORE_MAX={}", checked_opt("TURBOEDGE_UNCORE_MAX", "none", 8, 63));
    // All-core / ring ratio requests; none = the fused maximum (the unlock).
    println!("cargo::rustc-env=TURBOEDGE_RATIO={}", checked_opt("TURBOEDGE_RATIO", "none", 8, 120));
    println!("cargo::rustc-env=TURBOEDGE_RING={}", checked_opt("TURBOEDGE_RING", "none", 8, 120));
    // Per-bin turbo ratios, up to 18 comma-separated values (1C.., trailing
    // bins inherit the last value given; 0 in between = the default).
    println!("cargo::rustc-env=TURBOEDGE_BINS={}", checked_bins("TURBOEDGE_BINS"));
    let cpu2 = choice("TURBOEDGE_CPU2", "same", &[("same", "same"), ("off", "off"), ("custom", "custom")]);
    println!("cargo::rustc-env=TURBOEDGE_CPU2={cpu2}");
    // The second socket's own values, for TURBOEDGE_CPU2=custom (SVID is shared).
    println!("cargo::rustc-env=TURBOEDGE_CPU2_CORE_MV={}", checked("TURBOEDGE_CPU2_CORE_MV", env_or("TURBOEDGE_CPU2_CORE_MV", "0"), -1000, 1000));
    println!("cargo::rustc-env=TURBOEDGE_CPU2_CACHE_MV={}", checked("TURBOEDGE_CPU2_CACHE_MV", env_or("TURBOEDGE_CPU2_CACHE_MV", "0"), -1000, 1000));
    println!("cargo::rustc-env=TURBOEDGE_CPU2_SA_MV={}", checked("TURBOEDGE_CPU2_SA_MV", env_or("TURBOEDGE_CPU2_SA_MV", "0"), -1000, 1000));
    println!("cargo::rustc-env=TURBOEDGE_CPU2_VCCIN_MV={}", checked_opt("TURBOEDGE_CPU2_VCCIN_MV", "none", 1000, 2500));
    println!("cargo::rustc-env=TURBOEDGE_CPU2_UNCORE_MIN={}", checked_opt("TURBOEDGE_CPU2_UNCORE_MIN", "none", 8, 63));
    println!("cargo::rustc-env=TURBOEDGE_CPU2_UNCORE_MAX={}", checked_opt("TURBOEDGE_CPU2_UNCORE_MAX", "none", 8, 63));
    println!("cargo::rustc-env=TURBOEDGE_CPU2_RATIO={}", checked_opt("TURBOEDGE_CPU2_RATIO", "none", 8, 120));
    println!("cargo::rustc-env=TURBOEDGE_CPU2_RING={}", checked_opt("TURBOEDGE_CPU2_RING", "none", 8, 120));
    println!("cargo::rustc-env=TURBOEDGE_CPU2_BINS={}", checked_bins("TURBOEDGE_CPU2_BINS"));
    let turbo = choice("TURBOEDGE_TURBO", "on", &[("on", "1"), ("off", "0")]);
    println!("cargo::rustc-env=TURBOEDGE_TURBO={turbo}");
    // The second socket's own switches; `all` follows the first socket's.
    let turbo2 = match env_or("TURBOEDGE_TURBO2", "all").as_str() {
        "all" => turbo.clone(),
        v => choice("TURBOEDGE_TURBO2", v, &[("on", "1"), ("off", "0")]),
    };
    println!("cargo::rustc-env=TURBOEDGE_TURBO2={turbo2}");
    let lock = choice("TURBOEDGE_OC_LOCK", "on", &[("on", "1"), ("off", "0")]);
    println!("cargo::rustc-env=TURBOEDGE_OC_LOCK={lock}");
    let lock2 = match env_or("TURBOEDGE_OC_LOCK2", "all").as_str() {
        "all" => lock.clone(),
        v => choice("TURBOEDGE_OC_LOCK2", v, &[("on", "1"), ("off", "0")]),
    };
    println!("cargo::rustc-env=TURBOEDGE_OC_LOCK2={lock2}");
    println!("cargo::rustc-env=TURBOEDGE_BEEP={}", choice("TURBOEDGE_BEEP", "off", &[("low", "4000"), ("med", "1000"), ("high", "256"), ("off", "0")]));
}
