fn main() {
    let library = pkg_config::Config::new()
        .probe("guile-3.0")
        .expect("Guile 3.0 headers and libguile are required (pkg-config guile-3.0)");
    println!(
        "cargo:rustc-env=SCHEME_RUNTIME=GNU Guile {}",
        library.version
    );
    println!("cargo:rerun-if-changed=shim.c");
    println!("cargo:rerun-if-changed=../native-scheme.h");
    cc::Build::new()
        .includes(library.include_paths)
        .file("shim.c")
        .compile("script_bench_guile");
}
