use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=src");

    /*
     * Timestamp
     */

    let build_time = Command::new("date")
        .args(["-u", "+%Y-%m-%d %H:%M:%S UTC"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".to_string());

    println!("cargo:rustc-env=BUILD_TIMESTAMP={build_time}");

    /*
     * Arch-specific
     */

    let target_arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap();
    println!("cargo:rustc-env=TARGET_ARCH={target_arch}");

    println!("cargo:rustc-link-arg=-Tlinker/{target_arch}.ld");
    println!("cargo:rerun-if-changed=linker/{target_arch}.ld");

    println!("cargo:rustc-check-cfg=cfg(has_cmpxchg_double)");

    if target_arch == "x86_64" {
        println!("cargo:rustc-cfg=has_cmpxchg_double");
    }
}
