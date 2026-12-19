//! PE header settings for the Shell application: the uefi target's default
//! subsystem is already EFI_APPLICATION (10), but the entry symbol must be
//! our efi_main (there is no C runtime startup to call a default main).

fn main() {
    println!("cargo::rustc-link-arg=/subsystem:efi_application");
    println!("cargo::rustc-link-arg=/entry:efi_main");
    // Identical sources must give identical bytes: lld stamps a content hash
    // instead of the wall-clock time into the PE header.
    println!("cargo::rustc-link-arg=/Brepro");
}
