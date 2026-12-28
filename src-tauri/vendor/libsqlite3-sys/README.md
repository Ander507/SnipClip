# libsqlite3-sys, patched

This is `libsqlite3-sys` 0.30.1 with one change: it compiles
[SQLite3 Multiple Ciphers](https://github.com/utelle/SQLite3MultipleCiphers) instead of plain
SQLite. SnipClip needs it to keep a password-protected library encrypted on disk at all times,
including the write-ahead log. It needs no OpenSSL or Perl.

- `src/` and `sqlite3/bindgen_bundled_version.rs` are unchanged copies from the published crate.
- `build.rs` and `Cargo.toml` are ours.
- The C source comes from the `sqlite3mc-src` crate, pinned to an exact version. Version 2.8.0
  was compared with the official release archive and is byte-identical:
  `c4da88e0004855f7c081dd59c2fbbed4bfa8feadb4363339e5b6c58b78dbac19` (SHA-256 of
  `sqlite3mc_amalgamation.c`).

When you change the `sqlite3mc-src` version, make that comparison again.
