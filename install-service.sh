#!/usr/bin/env bash
set -euo pipefail

PROJECT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BIN_PATH="${PROJECT_DIR}/target/release/gander"
UNIT_DIR="${HOME}/.config/systemd/user"
UNIT_PATH="${UNIT_DIR}/gander.service"

BUILD=0
ENABLE=0
for arg in "$@"; do
  case "${arg}" in
    --build) BUILD=1 ;;
    --enable) ENABLE=1 ;;
    -h|--help)
      cat <<EOF
Usage: $0 [--build] [--enable]
  --build   Build target/release/gander with cargo build --release
  --enable  Enable and start the user systemd service
EOF
      exit 0
      ;;
    *)
      echo "Unknown option: ${arg}" >&2
      exit 2
      ;;
  esac
done

if [[ "${BUILD}" -eq 1 || ! -x "${BIN_PATH}" ]]; then
  echo "Building release binary..."
  (cd "${PROJECT_DIR}" && cargo build --release)
fi

mkdir -p "${UNIT_DIR}"

# Ensure config.toml exists if user hasn't created one yet
if [[ ! -f "${PROJECT_DIR}/config.toml" ]]; then
  cp "${PROJECT_DIR}/config.example.toml" "${PROJECT_DIR}/config.toml"
  echo "Created ${PROJECT_DIR}/config.toml from config.example.toml"
fi

sed \
  -e "s|@PROJECT_DIR@|${PROJECT_DIR}|g" \
  "${PROJECT_DIR}/systemd/gander.service" > "${UNIT_PATH}"

systemctl --user daemon-reload
echo "Installed systemd user unit at ${UNIT_PATH}"

if [[ "${ENABLE}" -eq 1 ]]; then
  systemctl --user enable --now gander.service
  systemctl --user status gander.service --no-pager || true
else
  echo "To enable and start:"
  echo "  systemctl --user enable --now gander.service"
fi
