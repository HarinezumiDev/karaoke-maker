# karaoke-maker
_Create karaoke .zip packages locally — for [auto-karaoke](https://github.com/HarinezumiDev/auto-karaoke)._

## Functionality
- Single static binary — web UI is embedded, no server setup needed
- Ingest songs from YouTube or audio/video/.zip files
- Automatic audio separation to vocals and instrumental (4 quality presets)
- Auto-subtitles via Whisper (speaker diarization, SRT/VTT/ASS/LRC export)
- Find lyrics online or generate timed lyrics from ASR
- Auto-theme based on song cover + per-speaker colors
- Export the project as a .zip ready to upload into auto-karaoke's library

## Installation

### Linux or MacOS
1. Clone the repository and enter it
```bash
git clone https://github.com/HarinezumiDev/karaoke-maker && cd karaoke-maker
```
2. Build it from source (rust required)
```bash
cargo build --release
```
3. Run it…

  - directly:
  ```bash
  cargo run --release
  # or the binary itself:
  ./target/release/karaoke-maker
  ```
  - or as a service on the server (systemd, runit, etc.)

Then open `http://127.0.0.1:8790` in your browser.

### Configuration
Optional — edit `config.toml` or use environment variables:
- `KM_HOST` / `KM_PORT` — listen address (default `127.0.0.1:8790`)
- `KM_DATA_DIR` — where projects, jobs and the Python venv live (default `./data`)
- `KM_CONFIG` — path to a different config file

Projects, generated audio and subtitles are stored under `data/`. The first separation/ASR run creates a Python venv inside `data/venv` and downloads the required models — subsequent runs reuse them.

## License 
The software is published under **Apache 2.0** license. You may use it for any purpose and edit it but you need to store LICENSE file. For more information read `LICENSE.txt`
