#!/usr/bin/env bash
# Maple Launcher — dock/launcher nativo en Rust para Hyprland (Wayland layer-shell)
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BIN_DIR="$HOME/.local/bin"
BIN_PATH="$BIN_DIR/maple-launcher"
UNIT="$HOME/.config/systemd/user/maple-launcher.service"

cd "$SCRIPT_DIR"
cargo build --release

mkdir -p "$BIN_DIR" "$(dirname "$UNIT")"
install -Dm755 "$SCRIPT_DIR/target/release/maple-launcher" "$BIN_PATH"

cat > "$UNIT" <<EOF
[Unit]
Description=Maple Launcher (native Rust Wayland launcher)
After=graphical-session.target
PartOf=graphical-session.target

[Service]
KillMode=process
ExecStart=${BIN_PATH} daemon
Restart=on-failure
RestartSec=2

[Install]
WantedBy=graphical-session.target
EOF

systemctl --user daemon-reload
systemctl --user enable maple-launcher.service

echo "Instalado con éxito en $BIN_PATH"
echo "  - Abrir/Alternar: $BIN_PATH toggle"
