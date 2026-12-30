# GPROXY application

This package is the application for desktops, [Android](#android) and
[OpenHarmony](#openharmony). `gproxy-desktop` runs the same gateway as the `gproxy`
command and shows the console in a native window. The gateway keeps running in the
tray when the window is closed. Quitting waits for requests in progress, for at most
30 seconds.

## Tray menu

The native menu follows the system language and supports English, Russian,
Simplified Chinese and Traditional Chinese. It shows the version and listener
address. Use **Open GPROXY** to restore the window or **Quit GPROXY** to stop
the gateway.

- **Start at login** is off by default. Enabling it registers a hidden launch
  for the current user.
- **Keep running when the window is closed** is on by default. Turn it off to
  quit when closing the window.
- Select **Update channel** and **Check for updates** to read a signed
  manifest. The application asks before downloading the package and restarting.
  The [channels and verification rules](../../distribution/README.md#update-channels)
  are shared with the CLI.

The preferences file is `desktop.json` in the configuration directory. Login
registration is stored by the OS. Only the native menu starts an update.
The desktop updater supports AppImage, DEB, RPM and the Alpine package on Linux, the
installed application bundle on macOS, and the NSIS installer on Windows. For DEB, RPM
and Alpine it uses the system authorization prompt through `pkexec`. An executable
that no installer placed is replaced where it is.

Some Linux desktops have no tray, such as GNOME without an AppIndicator
extension. There the window has the same menu, and closing minimizes it.

## Build

```sh
pnpm --dir console install
pnpm --dir console build:app
cargo build --release -p app --features desktop
```

The console is embedded from `console/dist-app`. Without the `desktop` feature
the package builds nothing and needs neither the console nor Tauri.

Linux needs the development packages of WebKitGTK 4.1 and GTK 3, and
`libayatana-appindicator3` for the tray icon. Windows needs
the WebView2 runtime, which Windows 11 includes. macOS needs the Xcode command
line tools.

For installers, run `cargo tauri build` in this directory after `build:app`.
Each system builds its own formats. They are not signed. MSI is left out because
it does not accept versions such as `5.0.0-alpha.0`.

## Files

Configuration and data are in the configuration directory of the user:

| System | Directory |
| --- | --- |
| Linux | `~/.config/com.aetherhan.gproxy.desktop` |
| macOS | `~/Library/Application Support/com.aetherhan.gproxy.desktop` |
| Windows | `%APPDATA%\com.aetherhan.gproxy.desktop` |

An optional `gproxy.toml` there takes the same settings as the command, and the
`GPROXY_*` variables apply. The data directory is `data`. It holds the
gateway key for clients in `api.key`. The settings of the tray menu are in
`desktop.json`. Start at login is an entry of the system instead.

The first start takes over the data of the gproxy 4 application, see
[the migration guide](../cli/migration.md#the-desktop-application).

The gateway listens on `127.0.0.1:8787`. If the port is taken, it uses the first
free one of the next nine. The window title shows the address. With a
`public_base_url` the port never changes, and a taken port is an error.

Starting the program again brings its window to the front. On Linux this needs a
D-Bus session. An error at startup is shown in a dialog and ends the program.

## Window permissions

- The page reaches the gateway through one command, `desktop_console_request`,
  which accepts paths under `/admin/api/` only. The host adds the administrator
  token. The page never receives it, and the login route is refused.
- `capabilities/console.json` allows this command and page zoom in the main
  window. Other Tauri commands are denied.
- The window stays on the embedded page. HTTP links that open a new window, such
  as vendor sign-in, go to the system browser.

## Android

The application needs Android 9 and a WebView of version 108 or later. A foreground
service starts the gateway and keeps it running after the window is closed. Its
notification shows the address and has a **Stop** button, which ends the process.
Other applications on the device use the gateway at that address.

The settings open from the notification, from a long press on the icon, or from the
page of the application in the system settings. They contain the start with the device,
the exemption from battery restrictions, the update channel and the update check. The
application downloads and verifies the package, and Android asks before installing it.

The files are in the private directory of the application, which other applications
cannot read. The first start takes over the data of the gproxy 4 application.

`src/android.rs` has the native functions, and `android` the Gradle project. Tauri
writes some of its files during the build.

## OpenHarmony

The application needs HarmonyOS 6.0 (API 20) on arm64, and runs on phones, tablets and
computers. It asks the system for a continuous task, so that the gateway runs in the
background. The system decides whether to allow it. On a computer it has an icon in the
status bar, and closing the window keeps the gateway running. The menu of the icon opens
the page of the system settings that allows the start at login.

There is no update check. Install the new package over the old one. The data is taken
over from gproxy 4 as on Android.

`src/ohos.rs` has the native functions, and `ohos` the ArkTS project. The published
Tauri does not support this system, so the build uses a branch.

## Icon

The files in `icons`, `logo.xml` of Android and the background of the OpenHarmony icon
are drawn from `console/public/icon.svg`.
