# Gander on Raspberry Pi / ARM

## 1. Install

### Debian / Raspberry Pi OS (`.deb`)
For **64-bit Raspberry Pi OS** (Pi 5, Pi 4, Pi 3, Pi Zero 2 W):
```sh
sudo apt update
sudo apt install ./gander_*_arm64.deb
```
For **32-bit Raspberry Pi OS** (`armhf`):
```sh
sudo apt update
sudo apt install ./gander_*_armhf.deb
```
Optional tools (recommended for CSI cameras, QR triggers, and audio):
```sh
sudo apt install rpicam-apps zbar-tools alsa-utils v4l-utils
```

### Portable Raspberry Pi / ARM Tarball (Raspberry Pi OS, Armbian, Void ARM, Arch ARM)
```sh
tar -xzf gander-*-rpi-arm64.tar.gz   # or gander-*-rpi-armhf.tar.gz for 32-bit
cd gander-*
sudo ./install.sh --rpi --install-deps
```
`install.sh` installs the native Rust `gander` binary (zero Python dependencies; only `ffmpeg` is required), automatically detects **systemd** or **runit**, and installs the matching service files.

## 2. Verify CSI Camera & Permissions
Ensure your user is in `video` and `audio`:
```sh
sudo usermod -aG video,audio "$USER"
rpicam-still --list-cameras
```

## 3. Configure (Host vs. Dumb Satellite)
Copy the Pi template to your service working directory:
```sh
mkdir -p ~/.local/share/gander
cp /usr/share/gander/config.rpi.toml ~/.local/share/gander/config.toml
```
- **Standalone Host**: set `mode = "host"`, configure `[ward]` `sender_jid` and `recipient_jid` in `config.toml`, place your account password in `~/.local/share/gander/ward.secret` (`chmod 600`), and run `gander setup` (or set them in the Web UI under **Preferences → Ward**).
- **Dumb Satellite (e.g. Pi Zero 2 W)**: set `mode = "dumb"`, `host_url = "http://<HOST_IP>:8420"`, `cluster_token = "<TOKEN>"`, and `ward.enabled = false`. All settings, masks, AWB, rotation, and audio can then be managed from the Host Web UI.

## 4. Enable at Boot

### systemd (Raspberry Pi OS, Debian, Ubuntu, Arch ARM)
```sh
sudo systemctl enable --now gander@"$USER"
```

### runit (Void Linux ARM)
```sh
# Optional: set GANDER_USER=pi in /etc/sv/gander/conf
sudo ln -s /etc/sv/gander /var/service/
```

Open the Web UI at `http://<PI_IP>:8420/`.
