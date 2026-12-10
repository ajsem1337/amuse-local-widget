# Amuse local widget

![Made with AI](https://raw.githubusercontent.com/ajsem1337/ajsem1337/main/assets/made-with-ai.svg)

Lightweight local “Now Playing” widget for OBS on Linux, inspired by Amuse.

## Requirements

* Linux on x86-64 or arm64
* OBS Studio

The server is a static binary in `bin/<arch>/`; no Python, `playerctl` or Rust
toolchain is needed to run it.

## Start

Runs locally through `bin/<arch>/amuse-widget`, while the included `amuse-widget.service` systemd unit allows automatic background startup.

```sh
cd ~/Documents/github/amuse-local-widget
./bin/x86-64/amuse-widget   # or ./bin/arm64/amuse-widget
```

Run the server as your desktop user, in the same D-Bus session as the player.

OBS Browser Source (suggested size: 840 × 240):

```text
http://127.0.0.1:8765
```

## Systemd service

The `systemd/` directory contains the `amuse-widget.service` user unit.
It expects the repository at `~/Documents/github/amuse-local-widget`; use the sibling-aware installer from `obs-setup/games/setup-service.fish` to generate a local systemd override automatically if your checkout is elsewhere.

```sh
mkdir -p ~/.config/systemd/user
cp ~/Documents/github/amuse-local-widget/systemd/amuse-widget.service ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user enable --now amuse-widget.service
```

## Files

* `src/` — local HTTP server providing track metadata (Rust)
* `bin/<arch>/amuse-widget` — the server, built from `src/` by CI
* `index.html` — OBS overlay/widget UI
* `systemd/amuse-widget.service` — optional background autostart service

## Uses

* MPRIS over D-Bus ([zbus](https://github.com/z-galaxy/zbus))
* Rust local server
* HTML/CSS OBS overlay

## Works with

* Spotify
* YouTube Music Desktop
* VLC
* most MPRIS-compatible Linux media players

## Style

The appearance can be customized inside the `<style>` section in `index.html`.

Styled with GNOME/libadwaita + Catppuccin Mocha.

## Player selection and progress

The widget selects a playing MPRIS player first, then a paused or stopped one.
Among players with the same state it prefers Chromium, Spotify, VLC, then
YouTube. Other MPRIS players work too.

To select a specific player, use its MPRIS name without `org.mpris.MediaPlayer2.`
(as `playerctl -l` lists it). As with `playerctl --player`, a prefix ending at a
dot also matches (`chromium` for `chromium.instance1234`), and a comma-separated
list picks the first running player:

```sh
PLAYER=spotify ./bin/x86-64/amuse-widget
```

For systemd, run `systemctl --user edit amuse-widget.service` and add:

```ini
[Service]
Environment=PLAYER=spotify
```

Then restart with `systemctl --user restart amuse-widget.service`.

### Moving the repository

If the repository is moved, an existing systemd service still points at the old
`WorkingDirectory` and fails with `status=200/CHDIR`. When both repositories
are next to each other in `~/Documents/github/`, the recommended fix is:

```fish
cd ~/Documents/github/obs-setup
fish ./games/setup-service.fish
```

The script resolves the sibling `amuse-local-widget` directory, installs a
`systemd --user` drop-in override (without replacing the existing service),
reloads and restarts it. Do not use `sudo`: MPRIS requires the desktop
user's D-Bus session. For a standalone checkout, adjust the user unit's paths
and run `systemctl --user daemon-reload` followed by a restart.

The progress bar uses the player's reported position and duration. It freezes
on pause. When timing is unavailable, it shows an indeterminate bar. Long track
names scroll without restarting on every refresh. Reduced motion follows the
browser's accessibility setting.

## Local API

* `GET /` or `/index.html` — widget interface
* `GET /metadata` — title, artist, album, artUrl, status, position, duration
* `GET /cover?id=...` — a recent local cover registered by the server

Position and duration are seconds, or `null` if unavailable. MPRIS track length
is converted from microseconds; see the [MPRIS specification](https://specifications.freedesktop.org/mpris-spec/latest/).
Concurrent metadata requests share a snapshot cached for 0.75 seconds. Players,
playback state and track metadata are updated from MPRIS signals; only the
position is read from the player when a snapshot is taken, because MPRIS does
not signal it. No processes are started.

The server listens on `127.0.0.1:8765` and accepts localhost hostnames only.
It rejects cross-site requests and does not provide CORS access. Only the
widget page, metadata and registered covers are served; filesystem paths and
source files are not public routes. Local PNG, JPEG, GIF and WebP covers are
limited to 4 MiB each. The eight most recent covers are held in memory. Remote
HTTP(S) cover URLs are loaded directly by the browser.

## Troubleshooting

* Missing metadata: check that the player is listed by `busctl --user list | grep mpris` in your desktop session.
* Service errors: run `journalctl --user -u amuse-widget.service -e`.
* After updating the unit: copy it again, run `systemctl --user daemon-reload`, then restart it.
* Port already in use: stop the existing widget process before starting another.

## Development

The MPRIS test starts a private `dbus-daemon`. Frontend tests require Node.js 24
or newer for development, but Node.js is not needed to run the widget.

```sh
cargo test
node --test tests/widget.test.cjs
```

The binaries in `bin/` are built by CI in the pinned container from
[`ci/build.Dockerfile`](ci/build.Dockerfile). After changing `src/`, `Cargo.lock`
or that image, commit the `amuse-widget-*` and `THIRD-PARTY-LICENSES` artifacts
from the Tests workflow; CI fails until the bundled files match. Dependency
licenses are in [`bin/THIRD-PARTY-LICENSES.txt`](bin/THIRD-PARTY-LICENSES.txt).
The previous Python server is on the `legacy-python` branch.

---

<p align="center"><sub>Built by <a href="https://github.com/ajsem1337">ajsem</a> with AI assistance.</sub></p>
