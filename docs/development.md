# Development

## Files

* `src/` — local HTTP server providing track metadata (Rust)
* `bin/<arch>/amuse-widget` — the server, built from `src/` by CI
* `index.html` — OBS overlay/widget UI
* `systemd/amuse-widget.service`, `systemd/install-service.sh` — optional background autostart service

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

## Tests and bundled binaries

The MPRIS test starts a private `dbus-daemon`. Frontend tests require Node.js 24
or newer for development, but Node.js is not needed to run the widget.

```sh
cargo test
node --test tests/widget.test.cjs
```

The binaries in `bin/` are built by CI in the pinned container from
[`ci/build.Dockerfile`](../ci/build.Dockerfile). After changing `src/`, `Cargo.lock`
or that image, commit the `amuse-widget-*` and `THIRD-PARTY-LICENSES` artifacts
from the Tests workflow; CI fails until the bundled files match.
The previous Python server is on the `legacy-python` branch.
