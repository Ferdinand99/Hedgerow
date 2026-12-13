# Hedgerow

Hedgerow is the official desktop launcher for the Hedgerow apps. It shows a signed catalog of the official apps and installs, opens, updates and uninstalls them, using only files that are verified against the Hedgerow keys. It also updates itself the same way.

It runs on Windows (x64) and macOS (universal, macOS 11 or newer) and is written in Rust with [gpui](https://www.gpui.rs).

> **Status: early development.** This repository currently holds the project skeleton: a window that opens and draws, packaging, and CI. The catalog, installing and updating arrive in later versions.

## Download

Releases are published on the [GitHub Releases](https://github.com/Ferdinand99/Hedgerow/releases) page: an installer for Windows and a disk image for macOS.

Move Hedgerow to the Applications folder before you start it for the first time, so that it can update itself there.

### Installing an unsigned build

The first versions are not code-signed. Your system will warn you once.

- **Windows:** SmartScreen shows "Windows protected your PC". Choose **More info**, then **Run anyway**.
- **macOS:** Open the disk image, drag Hedgerow to Applications, then right-click Hedgerow and choose **Open**. Or open **System Settings → Privacy & Security** and choose **Open Anyway**. If macOS says the app is "damaged", remove the quarantine flag and try again:

  ```sh
  xattr -dr com.apple.quarantine "/Applications/Hedgerow.app"
  ```

## Privacy

Hedgerow has no telemetry and no account. It makes network requests only to `hedgerow.tools` (the catalog, icons and screenshots) and to GitHub (the app releases), over HTTPS.

## Building

Hedgerow is built with the Rust toolchain in `rust-toolchain.toml`.

```sh
cargo build --release -p hedgerow
```

The crates without a window (`hedgerow-ui-model`, `hedgerow-catalog`, `hedgerow-core`, `hedgerow-platform` and `hedgerow-backend`) test on any system:

```sh
cargo test --workspace --exclude hedgerow
```

## License

Hedgerow is **source available, not open source**. The code is licensed under the [PolyForm Strict License 1.0.0](LICENSE): you may read it and use it for noncommercial purposes, but you may not change it, make derivative works or distribute it. Contributions are not accepted. The licenses of the third-party software in Hedgerow are in [THIRD-PARTY-NOTICES](THIRD-PARTY-NOTICES).

"Hedgerow", the names of the Hedgerow apps and their logos are trademarks of Opland Tech & Nettverk and are not covered by the code licence.
