#!/bin/sh
# Install amuse-widget.service for the current user, pointing at this checkout,
# wherever it is. Run it again after moving the repository.
set -eu

repo=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd -P)
case $(uname -m) in
    x86_64) arch=x86-64 ;;
    aarch64) arch=arm64 ;;
    *) echo "No Amuse server for $(uname -m)" >&2; exit 1 ;;
esac
if [ ! -x "$repo/bin/$arch/amuse-widget" ]; then
    echo "Missing Amuse server: $repo/bin/$arch/amuse-widget" >&2
    exit 1
fi

unitdir=${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user
mkdir -p "$unitdir/amuse-widget.service.d"
cp -- "$repo/systemd/amuse-widget.service" "$unitdir/amuse-widget.service"

# % is a specifier in unit files. A quoted ExecStart also expands \, " and $.
directory=$(printf '%s' "$repo" | sed 's/%/%%/g')
executable=$(printf '%s' "$directory/bin/%a/amuse-widget" | sed -e 's/\\/\\\\/g' -e 's/"/\\"/g' -e 's/\$/$$/g')
printf '[Service]\nWorkingDirectory=%s\nExecStart=\nExecStart="%s"\n' "$directory" "$executable" \
    > "$unitdir/amuse-widget.service.d/location.conf"

systemctl --user daemon-reload
systemctl --user enable amuse-widget.service
systemctl --user restart amuse-widget.service
printf 'Amuse service uses: %s\nOBS Browser Source: http://127.0.0.1:8765\n' "$repo"
