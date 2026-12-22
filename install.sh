#!/usr/bin/env bash
# Claudia installer: installs system deps (+ Rust if missing), builds,
# installs the binary + app-menu entry, then launches the GUI.
set -euo pipefail

cd "$(dirname "$(readlink -f "$0")")"
BIN_DIR="$HOME/.local/bin"
APP_DIR="$HOME/.local/share/applications"

say() { printf '\033[1;38;5;173m==>\033[0m %s\n' "$*"; }
die() { printf '\033[1;31merror:\033[0m %s\n' "$*" >&2; exit 1; }

# --- 1. System packages -------------------------------------------------------
if command -v apt-get >/dev/null; then
    PKGS=(build-essential pkg-config curl libgtk-4-dev libadwaita-1-dev libvte-2.91-gtk4-dev)
    MISSING=()
    for p in "${PKGS[@]}"; do dpkg -s "$p" >/dev/null 2>&1 || MISSING+=("$p"); done
    if ((${#MISSING[@]})); then
        say "Installing system packages: ${MISSING[*]}"
        sudo apt-get update -qq
        sudo apt-get install -y "${MISSING[@]}"
    else
        say "System packages already installed"
    fi
elif command -v dnf >/dev/null; then
    say "Installing system packages (dnf)"
    sudo dnf install -y gcc pkgconf-pkg-config curl gtk4-devel libadwaita-devel vte291-gtk4-devel
elif command -v pacman >/dev/null; then
    say "Installing system packages (pacman)"
    sudo pacman -S --needed --noconfirm base-devel pkgconf curl gtk4 libadwaita vte4
else
    die "Unsupported package manager. Install GTK4, libadwaita and VTE (GTK4) dev packages manually."
fi

# --- 2. Rust toolchain --------------------------------------------------------
if ! command -v cargo >/dev/null; then
    [ -x "$HOME/.cargo/bin/cargo" ] || {
        say "Installing Rust (rustup)"
        curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
    }
    # shellcheck disable=SC1091
    source "$HOME/.cargo/env"
fi

# --- 3. Build -----------------------------------------------------------------
say "Building (release)…"
cargo build --release

# --- 4. Install ---------------------------------------------------------------
mkdir -p "$BIN_DIR" "$APP_DIR"
install -m755 target/release/claudia "$BIN_DIR/claudia"

ICON_DIR="$HOME/.local/share/icons/hicolor"
for n in 48 64 128 256 512; do
    [ -f "assets/claudia-$n.png" ] || continue
    install -Dm644 "assets/claudia-$n.png" "$ICON_DIR/${n}x$n/apps/dev.local.Claudia.png"
done
gtk-update-icon-cache -qtf "$ICON_DIR" 2>/dev/null || true

# Remove the app's old name.
rm -f "$BIN_DIR/claude-sessions" "$APP_DIR/claude-sessions.desktop"

cat > "$APP_DIR/dev.local.Claudia.desktop" <<EOF
[Desktop Entry]
Name=Claudia
Comment=Browse and resume Claude Code sessions
Exec=$BIN_DIR/claudia
Icon=dev.local.Claudia
Terminal=false
Type=Application
Categories=Development;
StartupWMClass=dev.local.Claudia
EOF
update-desktop-database "$APP_DIR" 2>/dev/null || true
say "Installed to $BIN_DIR/claudia"

command -v claude >/dev/null || printf '\033[1;33mnote:\033[0m `claude` CLI not found on PATH — install Claude Code so sessions can be resumed.\n'

# --- 5. Launch ----------------------------------------------------------------
if [ "${1:-}" != "--no-launch" ]; then
    say "Launching Claudia"
    setsid -f "$BIN_DIR/claudia" >/dev/null 2>&1 < /dev/null
fi
