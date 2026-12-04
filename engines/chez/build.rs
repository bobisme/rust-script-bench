use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-env-changed=CHEZ_SCHEME_DIR");
    println!("cargo:rerun-if-env-changed=CHEZ_LINK_LIBS");
    println!("cargo:rerun-if-changed=shim.c");
    println!("cargo:rerun-if-changed=../native-scheme.h");

    let dir = env::var_os("CHEZ_SCHEME_DIR")
        .map(PathBuf::from)
        .expect("set CHEZ_SCHEME_DIR to the Chez machine directory with scheme.h, libkernel.a, and boot files")
        .canonicalize()
        .expect("resolve CHEZ_SCHEME_DIR");
    for file in ["scheme.h", "libkernel.a", "petite.boot", "scheme.boot"] {
        let path = dir.join(file);
        assert!(path.is_file(), "missing {}", path.display());
        println!("cargo:rerun-if-changed={}", path.display());
    }
    let header = fs::read_to_string(dir.join("scheme.h")).expect("read Chez scheme.h");
    let version = header
        .lines()
        .find_map(|line| line.strip_prefix("#define VERSION "))
        .expect("Chez version in scheme.h")
        .trim_matches('"');
    println!("cargo:rustc-env=SCHEME_RUNTIME=Chez Scheme {version}");

    let petite_boot = format!(
        "{:?}",
        dir.join("petite.boot").to_str().expect("UTF-8 Chez path")
    );
    let scheme_boot = format!(
        "{:?}",
        dir.join("scheme.boot").to_str().expect("UTF-8 Chez path")
    );
    cc::Build::new()
        .include(&dir)
        .define("SCHEME_STATIC", None)
        .define("SB_PETITE_BOOT", petite_boot.as_str())
        .define("SB_SCHEME_BOOT", scheme_boot.as_str())
        .file("shim.c")
        .compile("script_bench_chez");
    println!("cargo:rustc-link-search=native={}", dir.display());
    println!("cargo:rustc-link-lib=static=kernel");
    let libs = env::var("CHEZ_LINK_LIBS").unwrap_or_else(|_| "lz4 z m dl pthread".into());
    for library in libs.split_whitespace() {
        println!("cargo:rustc-link-lib={library}");
    }
}
