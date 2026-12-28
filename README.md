<p align="center">
  <img src="https://raw.githubusercontent.com/ajsem1337/ajsem1337/main/assets/projects/amuse-local-widget.svg" alt="Amuse local widget" width="100%" />
</p>

![Made with AI](https://raw.githubusercontent.com/ajsem1337/ajsem1337/main/assets/made-with-ai.svg)
[![CI](https://img.shields.io/github/actions/workflow/status/ajsem1337/amuse-local-widget/ci.yml?branch=main&style=for-the-badge&logo=githubactions&logoColor=F2C9DC&label=CI&labelColor=161B22)](https://github.com/ajsem1337/amuse-local-widget/actions/workflows/ci.yml)

“Now Playing” widget for OBS on Linux, inspired by Amuse. Works with Spotify,
YouTube Music Desktop, VLC and most other MPRIS players.

## Installation

Requires Linux on x86-64 or arm64 and OBS Studio. The server binary is in the repository.

```sh
git clone https://github.com/ajsem1337/amuse-local-widget.git
cd amuse-local-widget
./bin/x86-64/amuse-widget   # or ./bin/arm64/amuse-widget
```

In OBS, add a Browser Source (840 × 240):

```text
http://127.0.0.1:8765
```

To start it with your session, run this as your desktop user, without `sudo`:

```sh
sh systemd/install-service.sh
```

## Usage

The widget follows the player that is playing. To pick one yourself:

```sh
PLAYER=spotify ./bin/x86-64/amuse-widget
```

Change the look in the `<style>` section of `index.html`.
Service, moving the folder and troubleshooting: [usage](docs/usage.md). Local API and building: [development](docs/development.md).

## License

MIT: [LICENSE](LICENSE). Dependency licenses: [`bin/THIRD-PARTY-LICENSES.txt`](bin/THIRD-PARTY-LICENSES.txt).

---

<p align="center"><sub>Built by <a href="https://github.com/ajsem1337">ajsem</a> with AI assistance.</sub></p>
