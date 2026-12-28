//! Compiles SQLite3 Multiple Ciphers with the flags libsqlite3-sys uses for its bundled SQLite.

use std::path::PathBuf;
use std::{env, fs};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=sqlite3/bindgen_bundled_version.rs");
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    fs::copy("sqlite3/bindgen_bundled_version.rs", out.join("bindgen.rs"))
        .expect("could not copy the bindings");

    let source = sqlite3mc_src::source_dir();
    let mut build = cc::Build::new();
    build
        .file(source.join(sqlite3mc_src::SOURCE_FILE))
        .flag("-DSQLITE_CORE")
        .flag("-DSQLITE_DEFAULT_FOREIGN_KEYS=1")
        .flag("-DSQLITE_ENABLE_API_ARMOR")
        .flag("-DSQLITE_ENABLE_COLUMN_METADATA")
        .flag("-DSQLITE_ENABLE_DBSTAT_VTAB")
        .flag("-DSQLITE_ENABLE_FTS3")
        .flag("-DSQLITE_ENABLE_FTS3_PARENTHESIS")
        .flag("-DSQLITE_ENABLE_FTS5")
        .flag("-DSQLITE_ENABLE_JSON1")
        .flag("-DSQLITE_ENABLE_LOAD_EXTENSION=1")
        .flag("-DSQLITE_ENABLE_MEMORY_MANAGEMENT")
        .flag("-DSQLITE_ENABLE_RTREE")
        .flag("-DSQLITE_ENABLE_STAT4")
        .flag("-DSQLITE_SOUNDEX")
        .flag("-DSQLITE_THREADSAFE=1")
        .flag("-DSQLITE_USE_URI")
        .flag("-DHAVE_USLEEP=1")
        .flag("-DHAVE_ISNAN")
        // Temporary files are not encrypted, so sorting and VACUUM must stay in memory.
        .flag("-DSQLITE_TEMP_STORE=3")
        .warnings(false);
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        build.flag("-DHAVE_LOCALTIME_R");
    }
    build.compile("sqlite3");
    println!("cargo:include={}", source.display());
}
