<h1 align="center">Gander</h1>

<p align="center">
  <img src="webui/static/icon.svg" alt="Gander icon" width="128" height="128">
</p>

<p align="center">
  <a href="https://github.com/Smiley-McSmiles/Gander/releases"><img src="https://img.shields.io/badge/version-0.2.0-blue.svg?style=flat-square" alt="Version 0.2.0"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-green.svg?style=flat-square" alt="MIT License"></a>
  <a href="https://www.rust-lang.org"><img src="https://img.shields.io/badge/rust-1.80%2B-orange.svg?style=flat-square&logo=rust&logoColor=white" alt="Rust 1.80+"></a>
  <a href="https://github.com/Smiley-McSmiles/Gander/releases"><img src="https://img.shields.io/badge/arch-x86__64%20%7C%20ARM64%20%7C%20ARMv7-informational.svg?style=flat-square" alt="x86_64 | ARM64 | ARMv7"></a>
  <a href="#web-interface"><img src="https://img.shields.io/badge/UI-Libadwaita%20Web%20App-3584e4.svg?style=flat-square" alt="Libadwaita Web UI"></a>
  <a href="#ward-xmpp--matrix-e2ee-delivery"><img src="https://img.shields.io/badge/delivery-Ward%20XMPP%20%7C%20Matrix%20E2EE-26a269.svg?style=flat-square" alt="Ward XMPP | Matrix E2EE"></a>
</p>

<p align="center">
  An autonomous, privacy-first trail-cam and multi-node security camera system for Linux and Raspberry Pi.<br>
  Single native <b>Rust</b> binary with zero Python dependencies, local-only SQLite storage,<br>
  an embedded <b>Libadwaita GTK4-style Web UI</b>, and encrypted XMPP/Matrix delivery via <b>Ward</b>.
</p>

## Developers & Attribution

Gander is developed and maintained by:
- **WOOSAH** (Lead Architect & Maintainer)

Project GitHub: [https://github.com/Smiley-McSmiles/Gander](https://github.com/Smiley-McSmiles/Gander)

---

## Architecture

```text
  Browser / Phone ── HTTP(S) + /api/rpc ──► ┌───────────────────────────────────────────┐
                                            │  gander (Host)                            │
  USB Webcam (V4L2) ── ffmpeg ─────────────►│   ├─ Exposure-normalized motion & masks   │
  Pi CSI Camera     ── rpicam-still/vid ───►│   ├─ Continuous MPEG-TS ring buffer       │
                                            │   ├─ Embedded Libadwaita Web UI (:8420)   │
  Satellite Nodes   ── HTTPS / Bearer ─────►│   ├─ SQLite WAL store (data/gander.db)    │
  (Pi Zero / ARM)      heartbeats & uploads │   └─ Ward JSON-RPC ──► XMPP/Matrix E2EE   │
                                            └───────────────────────────────────────────┘
```

---

## Capabilities

- **Dual Camera Backends**
  - **USB UVC Webcams (`v4l2`)**: Uses `ffmpeg` V4L2 input (`mjpeg` / `yuyv422`), configurable resolution/framerate, AE warmup frames, and software image adjustments (`brightness`, `contrast`, `saturation`, `sharpness`, rotation, horizontal/vertical flips).
  - **Raspberry Pi CSI Cameras (`rpicam`)**: Uses `rpicam-still` / `rpicam-vid` with automatic `libcamera-still` / `libcamera-vid` fallback, supporting camera index selection, autofocus mode, HDR, AWB presets, EV, denoise, rotation, and flips.
- **Two Capture Modes**
  - **Interval Poll Mode (`poll`)**: Captures AE-warmed snapshots every `poll_interval` seconds and releases the camera between polls (webcam indicator LED stays off). On motion, records H.264 MP4 clips until stillness (`no_motion_timeout`) or `max_record_seconds`.
  - **Continuous Sliding-Window Ring Buffer (`continuous`)**: Maintains a rolling MPEG-TS micro-segment buffer (`pre_buffer_seconds`, default `30s`) with instant lossless `-c copy` MP4 extraction, pre-roll motion clips, continuous chunk rotation, live preview JPEG, and one-click **Save Last 30s**.
- **Exposure-Normalized Motion Detection**
  - Compares grayscale frames with Gaussian blur, per-pixel threshold, changed-area ratio, brightness-jump detection, and **interactive rectangular exclusion masks** (`[[motion.masks]]`) drawn directly on the camera preview.
- **Per-Camera Audio**
  - Auto-detects PulseAudio/PipeWire (`pactl`) and ALSA (`arecord`) capture devices, or lets you pick a specific source per camera.
  - Records synchronized H.264 + AAC MP4 clips (`audio_bitrate`, `audio_sample_rate`, `audio_gain`) and streams live MP3 audio (`/api/cameras/<id>/audio`) with in-video mute & volume controls.
- **Host & Satellite Clustering**
  - **Host mode**: Serves the Web UI, stores local & satellite recordings/stills, manages Ward XMPP/Matrix delivery, and pushes remote camera settings.
  - **Satellite mode (`mode = "dumb"`)**: Lightweight nodes (e.g. Raspberry Pi Zero 2 W / Pi 4 / Pi 5) register with a Host, heartbeat live thumbnails (fast-tracking frames when viewed live), forward immediate motion-start notifications, pull remote settings (AWB, rotation, flips, audio, masks, arming, capture mode) edited in the Host Web UI, and upload clips/stills with offline retry spooling.
- **Libadwaita GTK4-Style Web UI**
  - Zero-dependency vanilla HTML/CSS/JS SPA embedded directly inside the `gander` binary, with Light / Dark / Auto themes.
  - **Cameras** view: Expandable camera cards, per-camera **Enable/Disable Feed** toggle, Arm/Disarm, Snapshot, Record, Save Buffer, Ignore Area mask canvas, and Camera Settings.
  - **Tile View**: Toggle any subset of cameras into a multi-camera live wall.
  - **Fullscreen**: Distraction-free live stream with floating HUD, audio controls, snapshot, record, save buffer, and quick settings.
  - **Recordings & Stills**: HTTP Range `<video>` playback modal, stills gallery, download, delete, and one-click **Send via Ward**.
  - **QR Triggers & Activity**: Live rule editor, HiDPI motion graph, 7×24 drag-paint weekly arming schedule, and searchable 8-tab **Preferences** dialog.
- **QR Code Trigger Engine**
  - Decodes QR codes via `zbarimg` matching `key=value`, `key:value`, JSON objects, or exact strings.
  - Supports built-in actions (`arm`, `disarm`, `toggle_arm`, `record_clip`, `save_buffer`, `send_snapshot`, `notify_xmpp`) and custom shell commands (`action_type = "command"`) with per-rule cooldowns, timeouts, and environment variables (`GANDER_QR_RAW`, `GANDER_QR_KEY`, `GANDER_QR_VALUE`, `GANDER_CAMERA_ID`, `GANDER_RULE_NAME`, `GANDER_TIMESTAMP`).
- **Ward XMPP / Matrix E2EE Delivery**
  - Manages a headless `ward` daemon (or attaches to an existing socket), sending motion clips, immediate initial movement-detected alerts (`notify_on_motion_start`), trigger snapshots, and QR alerts to one or more comma-separated recipients (`recipient_jid`), with live account/password management from the Web UI.

---

## Dependencies

Gander ships as a single native Rust binary (`x86_64`, `aarch64`, `armv7`) with **zero Python dependencies**.

### Required
| Dependency | Minimum / Notes |
| --- | --- |
| **FFmpeg** | Snapshot capture, H.264/AAC recording, ring buffer, live MJPEG & MP3 streaming |

### Optional / Recommended
| Dependency | Purpose |
| --- | --- |
| **`zbarimg`** (`zbar-tools` / `zbar`) | QR code trigger decoding |
| **`rpicam-apps`** (or `libcamera-apps`) | Raspberry Pi CSI camera modules (`rpicam-still`, `rpicam-vid`) |
| **`alsa-utils` & `pulseaudio-utils`** (`arecord`, `pactl`) | Audio source auto-detection & capture |
| **`v4l-utils`** (`v4l2-ctl`) | USB webcam capability inspection |
| **`ward`** | Encrypted XMPP / Matrix delivery (required on **Host** nodes if Ward is enabled; not needed on **Satellite** nodes) |

### Install Dependencies by Distribution
- **Debian / Ubuntu / Raspberry Pi OS**:
  ```sh
  sudo apt update
  sudo apt install ffmpeg zbar-tools alsa-utils pulseaudio-utils v4l-utils
  # On Raspberry Pi OS (for CSI cameras):
  sudo apt install rpicam-apps
  ```
- **Fedora / RHEL**:
  ```sh
  sudo dnf install ffmpeg-free zbar alsa-utils pulseaudio-utils v4l-utils
  ```
- **Arch Linux / Arch Linux ARM**:
  ```sh
  sudo pacman -S ffmpeg zbar alsa-utils libpulse v4l-utils
  ```
- **Void Linux**:
  ```sh
  sudo xbps-install -S ffmpeg zbar alsa-utils pulseaudio-utils v4l-utils
  ```
- **openSUSE**:
  ```sh
  sudo zypper install ffmpeg zbar alsa-utils pulseaudio-utils v4l-utils
  ```
- **Alpine Linux**:
  ```sh
  sudo apk add ffmpeg zbar alsa-utils v4l-utils
  ```

---

## Installation

### 1. Pre-built Packages (Recommended)
Download a package from the [Releases](https://github.com/Smiley-McSmiles/Gander/releases) page, or build them yourself with `./package.sh`:

| Distribution | Command |
| --- | --- |
| **Debian / Ubuntu (`amd64`)** | `sudo apt install ./gander_*_amd64.deb` |
| **Raspberry Pi OS 64-bit (`arm64`)** | `sudo apt install ./gander_*_arm64.deb` |
| **Raspberry Pi OS 32-bit (`armhf`)** | `sudo apt install ./gander_*_armhf.deb` |
| **Fedora / RHEL / openSUSE** | `sudo dnf install ./gander-*.rpm` |
| **Arch Linux / Arch ARM** | `sudo pacman -U ./gander-*.pkg.tar.xz` |

### 2. Portable Tarball (`install.sh` with `systemd` / `runit` Auto-Detection)
For any Linux distribution (or the Raspberry Pi bundles `gander-*-rpi-arm64.tar.gz` / `gander-*-rpi-armhf.tar.gz`):
```sh
tar -xzf gander-0.2.0-x86_64.tar.gz
cd gander-0.2.0-x86_64

# Check machine dependencies and detected init system:
./install.sh --check

# System-wide install + install distro dependencies (auto-detects systemd or runit):
sudo ./install.sh --install-deps

# Or rootless install for the current user only (~/.local):
./install.sh --prefix ~/.local
```
Useful `install.sh` flags:
- `--init auto|systemd|runit|all-linux|none` — override automatic init detection
- `--rpi` — include Raspberry Pi `rpicam-apps` during `--install-deps`
- `--uninstall` — remove installed binary/units while keeping recordings, stills, and `config.toml`

After installation, read the full manual with:
```sh
man gander
```

### 3. Build & Run from Source
```sh
git clone https://github.com/Smiley-McSmiles/Gander.git
cd Gander
cargo build --release
./target/release/gander run
# Or build and install the user systemd unit pointing directly at this checkout:
./install-service.sh --build --enable
```

---

## Quick Start

### Step 1: Prepare Working Directory & `config.toml`
When running as an installed service, the working directory defaults to `~/.local/share/gander` (or `/var/lib/gander` if running as root under runit). You can also point explicitly to any config file with `--config /path/to/config.toml` or `GANDER_CONFIG=/path/to/config.toml`.

```sh
mkdir -p ~/.local/share/gander
cp /usr/share/gander/config.example.toml ~/.local/share/gander/config.toml
# On Raspberry Pi:
# cp /usr/share/gander/config.rpi.toml ~/.local/share/gander/config.toml
```

### Step 2: Configure Ward XMPP / Matrix Delivery (Host Node)
1. Set your sender and recipient accounts (`sender_jid` and `recipient_jid`) under `[ward]` in `config.toml` (for example `camera@example.org` → `you@example.org`).
2. Save your sender account password in `ward.secret` inside your working directory (or any file configured via `ward.secret_file`), with mode `0600`:
   ```sh
   printf '%s\n' 'YOUR_ACCOUNT_PASSWORD' > ~/.local/share/gander/ward.secret
   chmod 600 ~/.local/share/gander/ward.secret
   ```
   *(Alternatively, start Gander and configure **Sender JID**, **Recipients**, and **Account Password** directly in the Web UI under **Preferences → Ward**, which writes the `0600` secret file automatically.)*
3. Bootstrap Ward and verify the connection:
   ```sh
   cd ~/.local/share/gander
   gander setup
   gander status
   ```

### Step 3: Enable & Start the Background Service
Ensure your user belongs to the `video` and `audio` groups (`sudo usermod -aG video,audio "$USER"`).

- **systemd (user service)**:
  ```sh
  systemctl --user enable --now gander
  # Keep running after logout on headless machines:
  sudo loginctl enable-linger "$USER"
  ```
- **systemd (system service at boot for a specific user, e.g. Raspberry Pi)**:
  ```sh
  sudo systemctl enable --now gander@"$USER"
  ```
- **runit (Void Linux, etc.)**:
  ```sh
  # Optional: create /etc/sv/gander/conf with GANDER_USER=youruser
  sudo ln -s /etc/sv/gander /var/service/
  ```

### Step 4: Open & Secure the Web UI
- Open `http://localhost:8420/` (or `http://<HOST_IP>:8420/` on your LAN).
- By default `webui.local_no_auth = true` allows password-free access from loopback (`127.0.0.1` / `::1`).
- **Before exposing on a LAN**, set a Web UI login password:
  ```sh
  gander webui-password --config ~/.local/share/gander/config.toml
  ```
  (Use `webui-password --clear` to remove it, or enable `webui.https = true` with `cert_file` and `key_file` for TLS.)

---

## Host + Satellite Setup (e.g., Raspberry Pi)

1. On the **Host** node, open the Web UI → **Preferences → General** and copy the **Cluster Token** (`node.cluster_token`).
2. On the **Raspberry Pi / Satellite** node:
   - Verify the CSI camera (if using a Pi Camera Module): `rpicam-still --list-cameras`
   - Edit `config.toml`:
     ```toml
     [node]
     mode = "dumb"
     camera_name = "Porch Pi"
     host_url = "http://192.168.1.50:8420"
     cluster_token = "<PASTE_HOST_TOKEN>"

     [camera]
     backend = "auto"   # uses rpicam on Pi CSI, or v4l2 for USB webcams

     [ward]
     enabled = false    # Host handles Ward delivery & central storage
     ```
3. Start `gander` on the satellite. It will register with the Host, appear in the Host Web UI, stream live snapshots/audio, upload recordings/stills automatically, and accept remote config updates (AWB, rotation, flips, masks, audio, arming, capture mode) from the Host UI.

---

## QR Code Trigger Setup

1. Ensure `zbarimg` (`zbar-tools` / `zbar`) is installed.
2. Enable QR scanning in **Preferences → QR Rules** (or `[qr] enabled = true` in `config.toml`) and add a rule, e.g.:
   ```toml
   [[qr.rules]]
   id = "rule-disarm"
   name = "Disarm badge"
   enabled = true
   key = "action"
   value = "disarm"
   action_type = "disarm"
   cooldown_seconds = 30.0
   notify_xmpp = true
   ```
3. Supported payloads: `action=disarm`, `action:disarm`, `{"action":"disarm"}`, or exact value match when `key` is blank.
4. Test offline against an image:
   ```sh
   gander test-qr /path/to/qr.jpg --execute
   ```

---

## CLI Reference

```text
gander [run] [--config PATH] [--dry-run] [--mode host|dumb]
             [--backend auto|v4l2|rpicam] [--capture-mode poll|continuous]
             [--poll-interval SEC] [--no-motion-timeout SEC]
             [--max-record-seconds SEC] [--motion-threshold FLOAT]
             [--device /dev/video0] [--webui-port 8420] [--no-webui] [-v]

gander setup [--config PATH]
gander status [--config PATH]
gander webui-password [--clear] [--config PATH]
gander test-camera [--backend auto|v4l2|rpicam] [--device PATH] [--duration 3.0] [--output PATH] [--continuous]
gander test-qr <IMAGE> [--execute] [--config PATH]
gander test-send <FILE> [--caption "..."] [--config PATH]
```

See `man gander` (or `man -l packaging/gander.1`) for full documentation of all TOML keys, environment variables, and init integration.

---

## Building Packages & Cross-Compilation (`./package.sh`)

```sh
./package.sh              # Build all supported packages into dist/ + dist/SHA256SUMS
./package.sh --tar        # Portable Linux tarball (.tar.gz)
./package.sh --deb        # Debian / Ubuntu (.deb, arch-specific)
./package.sh --rpi        # Raspberry Pi / ARM (arm64.deb, armhf.deb, rpi-arm*.tar.gz)
./package.sh --rpm        # Fedora / RHEL / openSUSE (.rpm) + .spec
./package.sh --arch       # Arch Linux / Arch ARM (.pkg.tar.xz) + PKGBUILD
./package.sh --void       # Void Linux runit (.xbps) + template
./package.sh --alpine     # Alpine APKBUILD recipe
./package.sh --target aarch64-unknown-linux-gnu --deb   # Cross-compile for a specific Rust target
./package.sh --container  # Build inside a Fedora podman/docker container
./package.sh --clean      # Remove dist/ and build/
```

---

## Troubleshooting

- **Permission denied on `/dev/video0` or audio device**: Add your user to `video` and `audio` (`sudo usermod -aG video,audio "$USER"`) and re-login / restart the service.
- **Webcam LED stays on**: Switch `[recording] capture_mode = "poll"` (continuous mode keeps the camera open for the sliding-window ring buffer).
- **Raspberry Pi CSI camera not detected**: Run `rpicam-still --list-cameras` and ensure `rpicam-apps` is installed and the ribbon cable is seated.
- **Secrets & config safety**: Keep `ward.secret` (or `*.secret`) and `config.toml` at mode `0600`. `./package.sh` uses an explicit allowlist and never packages `*.secret`, `config.toml`, `recordings/`, `stills/`, or `data/`.
