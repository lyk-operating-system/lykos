fn main() {
    let arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap();

    println!("cargo:rustc-link-arg=-Tlinker/{arch}.ld");
    println!("cargo:rerun-if-changed=linker/{arch}.ld");

    println!("cargo:rustc-check-cfg=cfg(has_cmpxchg_double)");

    if arch == "x86_64" {
        println!("cargo:rustc-cfg=has_cmpxchg_double");
    }
}
