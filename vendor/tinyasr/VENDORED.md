Copied from https://github.com/dkaraush/tinyasr at revision
c2e03f26442ab2e4b9e14c3919a85eede2f86d84 (Apache License 2.0, see LICENSE).

Only the Rust library is kept (`src/`, `Cargo.toml`, `LICENSE`), unmodified. It is
vendored because the upstream repository also holds about 2 GB of model history.
`scripts/fetch-tinyasr.sh` downloads the model files from the same revision.
