//! Bake the boot-time tuning configuration into the driver at compile time.
//!
//! All knobs are environment variables, validated here; unset knobs fall back
//! to the hardware-validated Dell R630 preset (see docs/ser8989-re.md):
//! Core −25 mV, VCCIN 1800 mV + SVID/FIVR bug, turbo unlock, OC lock, no beep.
//!
//!   TURBOEDGE_CORE_MV=-30 TURBOEDGE_UNCORE_MIN=12 TURBOEDGE_UNCORE_MAX=33 \
//!   cargo build --release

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

fn checked_opt(key: &str, lo: i64, hi: i64) -> String {
    match env::var(key) {
        Ok(v) if v == "none" => "none".to_string(),
        Ok(v) => checked(key, v, lo, hi),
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

    println!("cargo::rerun-if-env-changed=TURBOEDGE_CORE_MV");
    println!("cargo::rerun-if-env-changed=TURBOEDGE_CACHE_MV");
    println!("cargo::rerun-if-env-changed=TURBOEDGE_SA_MV");
    println!("cargo::rerun-if-env-changed=TURBOEDGE_VCCIN_MV");
    println!("cargo::rerun-if-env-changed=TURBOEDGE_SVID");
    println!("cargo::rerun-if-env-changed=TURBOEDGE_UNCORE_MIN");
    println!("cargo::rerun-if-env-changed=TURBOEDGE_UNCORE_MAX");
    println!("cargo::rerun-if-env-changed=TURBOEDGE_CPU2");
    println!("cargo::rerun-if-env-changed=TURBOEDGE_TURBO");
    println!("cargo::rerun-if-env-changed=TURBOEDGE_OC_LOCK");
    println!("cargo::rerun-if-env-changed=TURBOEDGE_BEEP");

    println!("cargo::rustc-env=TURBOEDGE_CORE_MV={}", checked("TURBOEDGE_CORE_MV", env_or("TURBOEDGE_CORE_MV", "-25"), -1000, 1000));
    println!("cargo::rustc-env=TURBOEDGE_CACHE_MV={}", checked("TURBOEDGE_CACHE_MV", env_or("TURBOEDGE_CACHE_MV", "0"), -1000, 1000));
    println!("cargo::rustc-env=TURBOEDGE_SA_MV={}", checked("TURBOEDGE_SA_MV", env_or("TURBOEDGE_SA_MV", "0"), -1000, 1000));
    println!("cargo::rustc-env=TURBOEDGE_VCCIN_MV={}", checked_opt("TURBOEDGE_VCCIN_MV", 1000, 2500));
    println!("cargo::rustc-env=TURBOEDGE_SVID={}", match env_or("TURBOEDGE_SVID", "on") { ref v if v == "on" => "1", ref v if v == "off" => "0", ref v => { eprintln!("cargo:error=TURBOEDGE_SVID={v:?} must be on|off"); process::exit(1); } });
    println!("cargo::rustc-env=TURBOEDGE_UNCORE_MIN={}", checked_opt("TURBOEDGE_UNCORE_MIN", 10, 33));
    println!("cargo::rustc-env=TURBOEDGE_UNCORE_MAX={}", checked_opt("TURBOEDGE_UNCORE_MAX", 10, 33));
    println!("cargo::rustc-env=TURBOEDGE_CPU2={}", match env_or("TURBOEDGE_CPU2", "same") { ref v if v == "same" => "same", ref v if v == "off" => "off", ref v => { eprintln!("cargo:error=TURBOEDGE_CPU2={v:?} must be same|off"); process::exit(1); } });
    println!("cargo::rustc-env=TURBOEDGE_TURBO={}", match env_or("TURBOEDGE_TURBO", "on") { ref v if v == "on" => "1", ref v if v == "off" => "0", ref v => { eprintln!("cargo:error=TURBOEDGE_TURBO={v:?} must be on|off"); process::exit(1); } });
    println!("cargo::rustc-env=TURBOEDGE_OC_LOCK={}", match env_or("TURBOEDGE_OC_LOCK", "on") { ref v if v == "on" => "1", ref v if v == "off" => "0", ref v => { eprintln!("cargo:error=TURBOEDGE_OC_LOCK={v:?} must be on|off"); process::exit(1); } });
    println!("cargo::rustc-env=TURBOEDGE_BEEP={}", match env_or("TURBOEDGE_BEEP", "off") { ref v if v == "low" => "4000", ref v if v == "med" => "1000", ref v if v == "high" => "256", ref v if v == "off" => "0", ref v => { eprintln!("cargo:error=TURBOEDGE_BEEP={v:?} must be low|med|high|off"); process::exit(1); } });
}
