//! Links the sloth binary with full RELRO (`-z relro -z now`) and a non-executable stack on the
//! ELF systems it is packaged for. These are given here, not in `RUSTFLAGS` or
//! `.cargo/config.toml`'s `build.rustflags`: a packager's own `RUSTFLAGS` (Debian's rules, the
//! BSD ports' frameworks, makepkg) replace both, but not a build script's link arguments. PIE is
//! rustc's default on these targets. `packaging/check-hardening.sh` checks the result.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if matches!(os.as_str(), "linux" | "freebsd" | "openbsd" | "netbsd" | "dragonfly") {
        for arg in ["-Wl,-z,relro", "-Wl,-z,now", "-Wl,-z,noexecstack"] {
            println!("cargo:rustc-link-arg-bins={arg}");
        }
    }
}
