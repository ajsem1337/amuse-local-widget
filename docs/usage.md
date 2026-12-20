# Usage

## Systemd service

The `systemd/` directory contains the `amuse-widget.service` user unit and
`install-service.sh`, which installs it for the current user with a drop-in
pointing at this checkout, then enables and restarts it.

From the project directory:

```sh
sh systemd/install-service.sh
```

Do not use `sudo`: MPRIS requires the desktop user's D-Bus session.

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
`WorkingDirectory` and fails with `status=200/CHDIR`. Run
`sh systemd/install-service.sh` again from the new location. When
[obs-setup](https://github.com/ajsem1337/obs-setup) sits next to this
repository, its `games/setup-service.fish` does the same.

The progress bar uses the player's reported position and duration. It freezes
on pause. When timing is unavailable, it shows an indeterminate bar. Long track
names scroll without restarting on every refresh. Reduced motion follows the
browser's accessibility setting.

## Style

The appearance can be customized inside the `<style>` section in `index.html`.

Styled with GNOME/libadwaita + Catppuccin Mocha.

## Troubleshooting

* Missing metadata: check that the player is listed by `busctl --user list | grep mpris` in your desktop session.
* Service errors: run `journalctl --user -u amuse-widget.service -e`.
* After updating the unit: copy it again, run `systemctl --user daemon-reload`, then restart it.
* Port already in use: stop the existing widget process before starting another.
