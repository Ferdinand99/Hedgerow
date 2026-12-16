# Hedgerow

Hedgerow is the official desktop launcher for the Hedgerow apps. It shows a signed catalog of the official apps and installs, opens, updates and uninstalls them, using only files that are verified against the Hedgerow keys. It also updates itself the same way.

It runs on Windows and macOS and is written in Rust with [gpui](https://www.gpui.rs).

![The main window of Hedgerow in the dark theme: the side menu with Home, All apps and Updates, and the library as a list with Open and Update buttons. The apps shown are demo data.](docs/images/main-window-dark.png)

_The main window (dark theme, with demo data)._

> **Status: early development.** The window shows the signed catalog, and it installs, updates, opens and removes the official apps. Expect rough edges.

## Download

Download the latest version from the [Releases page](https://github.com/Ferdinand99/Hedgerow/releases/latest): an installer for Windows and a disk image for macOS. Hedgerow then updates itself.

### System requirements

- **Windows:** Windows 10 or Windows 11, 64-bit (x64).
- **macOS:** macOS 11 (Big Sur) or newer, on Apple silicon and Intel Macs (one universal app).
- An internet connection: the catalog and the apps are downloaded over HTTPS.

Move Hedgerow to the Applications folder before you start it for the first time, so that it can update itself there.

### The first start: SmartScreen and Gatekeeper

- **Windows:** the installer is not code-signed yet, so SmartScreen shows "Windows protected your PC" the first time. Choose **More info**, then **Run anyway**.
- **macOS:** the app is signed with a Developer ID certificate and notarized by Apple, so Gatekeeper opens it without a warning.

How the signing works, and what is checked, is in [docs/signing.md](docs/signing.md); how the launcher updates itself is in [docs/updates.md](docs/updates.md).

## Finding and installing apps

Home brings together recently opened apps, ordered favorites, unread news for installed apps, and
suggestions available for your device. Successful app launches, including launches from the system
status menu, update the local recent list. Viewing an app's details marks its news read. Use the
earlier and later buttons on Home to reorder favorites.

Enable **Quick launcher** in Settings to use **Ctrl+Alt+K** on Windows or **Command+Option+K** on
macOS while Hedgerow is running. The shortcut is off by default. It opens a compact search view
even when background mode has hidden the window. Use the arrow keys to select an installed app,
Enter to open it, or Escape to go back. The view links to Details and Updates. If the system rejects
the shortcut, turn it off or retry after the other registration is removed.

Under **All apps**, select apps to install together and review the versions before confirming.
Total download size is shown only when every selection has a matching measured size. Hedgerow
installs these versions in order and stops the sequence after a trust, storage, or disk-space failure.
**Stop after this app** keeps the current installation running. Retry uses the remaining approved
versions. A changed offer needs a new confirmation.

The app menu opens the app, checks for updates, shows its installation in Finder or File Explorer,
or removes a launcher-managed copy with confirmation. Repair uses the same signed release and
requires the app and its helpers to be closed. macOS checks the replacement bundle before and after
the exchange. Windows repair supports per-user Nimble Newt and Patient Partridge releases that
provide a separate signed repair payload. It replaces the listed app files without running setup
or uninstall, and preserves the existing file permissions. Older releases without the package
remain unavailable for repair. App data stays in place.

If Windows repair is interrupted, choose **Check for and recover an interrupted repair** from the app menu.
Hedgerow verifies the saved signed payload and journal for the original release before settling
the operation. Recovery can work offline and after the catalog offers a newer app version, when
the locally verified catalog can still authenticate the original app key and installation. It retains recovery
files if the original or the replacement cannot be identified. On macOS the repair confirmation explains the extra storage. Hedgerow checks space for the
unpacked archive on the app volume and retains one full copy per app. Open the app details to see
whether the saved copy is the original or the staged candidate, whether the original was restored,
or whether the result is uncertain. The Finder button selects the checked recovery folder, including
after reopening Hedgerow. To make another repair possible after reviewing a confirmed result, move
the entire recovery folder to a safe location, including the bundle and repair records. Moving the
bundle alone leaves the repair blocked. Leave uncertain recovery files in place.

Windows app details show when the repaired files were verified but an active transaction still
blocks using the app. Run interrupted repair recovery to settle it. A retired folder records an
earlier repair and does not verify the current installation. A blocked staging folder is reported
before downloading another repair. If Windows interrupted preparation, keep unidentified files in
place. Hedgerow leaves unrelated lookalike folders untouched.

## Updating apps

Open **Updates**, choose **Check now**, and review the offered versions. Choose **Update** for one app or **Update all** to install the listed updates one at a time. Hedgerow checks each app again before installing its approved version. If the version offered has changed, review the new offer before updating.

The Updates page shows the result for each app. **Stop after this app** lets the current operation finish and leaves the waiting apps for later. If an app is open, close it yourself and choose **Try remaining updates again**. Other eligible updates can continue after an app-specific failure. A catalog, signature, or disk-space failure stops the sequence so you can resolve the problem before retrying. Closing Hedgerow clears the sequence. Restarting Hedgerow for its own update is a separate action.


### Background mode

Turn on Background mode in Settings to keep Hedgerow running when you close its window. The
setting starts off. When enabled, use the Windows notification area or the macOS menu bar to
open Hedgerow, view available updates, check now, open Settings or quit. Closing the window keeps
any active app update running. Quit is
available once active installation or restart work has settled. With background mode on or off,
starting Hedgerow again asks the running copy to show its window. The second launch waits up to
two seconds for confirmation and warns you if it cannot confirm. The restart after a Hedgerow
self-update waits separately for the old copy to exit.

Background mode uses the launcher's existing periodic catalog check. Settings can change the
interval or turn periodic checks off while keeping **Check now** available. The default is every
six hours. Installing an update requires an explicit choice.

Settings also offer a system, light or dark appearance and a system, English or Norwegian Bokmål
language. Starting at sign-in and starting hidden at sign-in are separate options, both off by
default. Starting hidden requires a working status icon. On macOS, login changes take effect at the
next sign-in. If the icon cannot be created, closing the window quits normally.

Update notifications are off by default. When enabled, Hedgerow requests a notification for each
app and version named by a confirmed catalog. Once the operating system accepts the request,
Hedgerow remembers the app ID and version locally to avoid repeats. A rejected or failed request
can be retried on the next successful check. Pending offers must still be current when the
launcher submits them. macOS asks for permission only when it has no saved choice. Hedgerow
saves replies it has already received at shutdown and lets the process exit without waiting for
the operating system. Presentation is controlled by the operating system, including Focus and
other quiet modes. Selecting a notification opens Updates in the running launcher.

Settings shows the latest 100 update results, with version information and the local time.
Recent results and favorite app IDs are stored on this device. Add favorites on an app's details
page, then open installed favorites from the library or the system status menu.

## Privacy

Hedgerow has no telemetry and no account. External requests use HTTPS to `hedgerow.tools` (the catalog, signature, and artwork) and GitHub
(app and launcher releases). The running copy uses a connection within your computer to receive
show-window requests from a second launch, using the local `reopen-endpoint` profile file.
See [The network](docs/security.md#the-network).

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
