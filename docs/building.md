# Building

Needs [Rust](https://rustup.rs) on Windows.

```
cargo build --release -p cs2-accounts-app --features custom-protocol
```

The app is then at `target\release\cs2-accounts-app.exe`.

There is also a command line version:

```
cargo run -- login
cargo run -- check
cargo run -- list
cargo run -- remove <name>
```

Tests:

```
cargo test --lib
cargo build --workspace --all-targets
python tests/window/run.py OUTDIR
```

The window test needs `pip install websockets` and uses made-up accounts. To retake the README picture, run `python tests/window/readme_shot.py docs`. That one also needs `pip install pillow`.

`vendor/steam-vent` is a patched copy of [steam-vent](https://crates.io/crates/steam-vent) (MIT), so that saved logins keep working.

To build the file for a release, without personal folder names in it:

```
powershell -ExecutionPolicy Bypass -File tools/release.ps1
```

To test that file, set `CS2_TEST_APP` to its full path and run the window test.
