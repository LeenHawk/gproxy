# gpmux desktop

`gpmux-desktop` runs the same gateway as the `gpmux` command and shows the
console in a native window. Closing the window stops the gateway after requests
in progress have finished, for at most 30 seconds.

## Build

```sh
pnpm --dir console install
pnpm --dir console build:app
cargo build --release -p app --features desktop
```

The console is embedded from `console/dist-app`. Without the `desktop` feature
the package builds nothing and needs neither the console nor Tauri.

Linux needs the development packages of WebKitGTK 4.1 and GTK 3. Windows needs
the WebView2 runtime, which Windows 11 includes. macOS needs the Xcode command
line tools.

For installers, run `cargo tauri build` in this directory after `build:app`.
Each system builds its own formats. They are not signed. MSI is left out because
it does not accept versions such as `5.0.0-alpha.0`.

## Files

Configuration and data are in the configuration directory of the user:

| System | Directory |
| --- | --- |
| Linux | `~/.config/com.leenhawk.gpmux.desktop` |
| macOS | `~/Library/Application Support/com.leenhawk.gpmux.desktop` |
| Windows | `%APPDATA%\com.leenhawk.gpmux.desktop` |

An optional `gpmux.toml` there takes the same settings as the command, and the
`GPMUX_*` variables apply. The data directory is `gpmux-data`. It holds the
gateway key for clients in `api.key`.

The gateway listens on `127.0.0.1:8787`. If the port is taken, it uses the first
free one of the next nine. The window title shows the address. With a
`public_url` the port never changes, and a taken port is an error.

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

## Icon

The files in `icons` are drawn from `console/public/icon.svg`.
