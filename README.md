# Hedgerow

Hedgerow is the official desktop launcher for the Hedgerow apps. It shows a signed catalog of the official apps and installs, opens, updates and uninstalls them, using only files that are verified against the Hedgerow keys. It also updates itself the same way.

It runs on Windows (x64) and macOS (universal, macOS 11 or newer) and is written in Rust with [gpui](https://www.gpui.rs).

> **Status: early development.** This repository currently holds the project skeleton: a window that opens and draws, packaging, and CI. The catalog, installing and updating arrive in later versions.

## Download

Releases are published on the [GitHub Releases](https://github.com/Ferdinand99/Hedgerow/releases) page: an installer for Windows and a disk image for macOS.

Move Hedgerow to the Applications folder before you start it for the first time, so that it can update itself there.

### The first start: SmartScreen and Gatekeeper

Your system may warn you once, because the downloaded program is new to it.

- **Windows:** The Windows builds are not code-signed, so SmartScreen shows "Windows protected your PC". Choose **More info**, then **Run anyway**.
- **macOS:** The macOS builds are signed and notarized, so Gatekeeper opens them as usual. If Gatekeeper still blocks Hedgerow (for example for a build that is not notarized), open the disk image, drag Hedgerow to Applications, then right-click Hedgerow and choose **Open**. Or open **System Settings → Privacy & Security** and choose **Open Anyway**. If macOS says the app is "damaged", remove the quarantine flag and try again:

  ```sh
  xattr -dr com.apple.quarantine "/Applications/Hedgerow.app"
  ```

After the first start, Hedgerow checks its own updates against a key that is built into the program.

## Privacy

Hedgerow has no telemetry and no account. It makes network requests only to `hedgerow.tools` (the catalog, icons and screenshots) and to GitHub (the app releases), over HTTPS.

## Documentation

- [Security model](docs/security.md): what Hedgerow trusts, how it checks it, and what it does not protect against.
- [The catalog](docs/catalog.md): the format, the tool, the keys and what to do when a key is lost.
- [Development guide](docs/development.md): the workspace, where tests run, demo scenarios and upgrading gpui.
- [Design system](docs/design-system.md): tokens, components and rules for the window.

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
