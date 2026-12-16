fn main() {
    // Finder sidebar favourites (src/fav.m, used by src/fav.rs): must run inside the signed app, so it is compiled in
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rerun-if-changed=src/fav.m");
        cc::Build::new().file("src/fav.m").flag("-fobjc-arc").flag("-fmodules").compile("jmfav");
        println!("cargo:rustc-link-lib=framework=Foundation");
        println!("cargo:rustc-link-lib=framework=CoreServices");
    }
    tauri_build::build()
}
