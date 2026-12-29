#!/usr/bin/env bash
# Packs Claudia into a Linux AppImage: release/Claudia-<arch>.AppImage
#
#   ./appimage.sh             # release build, then package
#   ./appimage.sh --no-build  # package the existing target/release/claudia as-is
#
# Uses appimagetool from $APPIMAGETOOL or PATH if present, otherwise downloads
# it once into .cache/tools/ (gitignored). Set RUNTIME to a type2 runtime file
# to build without network access.
#
# GTK 4, libadwaita (1.5+), VTE for GTK 4 and the claude CLI are not bundled: they
# come from the host, like the GPU drivers that must match it anyway.
set -euo pipefail

if [ "$(uname -s)" != Linux ]; then
    echo "AppImage packaging is only supported on Linux." >&2
    exit 1
fi

case "$(uname -m)" in
    aarch64 | arm64) arch=aarch64 ;;
    *) arch=x86_64 ;;
esac
root="$(cd "$(dirname "$0")" && pwd)"
cd "$root"
app_id=dev.local.Claudia
appdir="$root/release/Claudia.AppDir"
# No version in the name: updates replace the file in place, so it would go stale.
output="$root/release/Claudia-$arch.AppImage"

if [[ " $* " != *" --no-build "* ]]; then
    cargo build --release --locked
fi
if [ ! -x target/release/claudia ]; then
    echo "No binary at target/release/claudia. Run without --no-build." >&2
    exit 1
fi

echo "› Assembling AppDir…"
rm -rf "$appdir"
install -Dm755 target/release/claudia "$appdir/usr/bin/claudia"
install -Dm644 "assets/$app_id.desktop" "$appdir/usr/share/applications/$app_id.desktop"
cp "assets/$app_id.desktop" "$appdir/"
if [ -f assets/claudia-512.png ]; then
    install -Dm644 assets/claudia-512.png "$appdir/usr/share/icons/hicolor/512x512/apps/$app_id.png"
    cp assets/claudia-512.png "$appdir/$app_id.png"
    cp assets/claudia-512.png "$appdir/.DirIcon"
else
    # appimagetool refuses to build without an icon, so draw a plain one.
    echo "› assets/claudia-512.png not found, using a placeholder icon" >&2
    cat > "$appdir/$app_id.svg" <<'EOF'
<svg xmlns="http://www.w3.org/2000/svg" width="512" height="512" viewBox="0 0 512 512">
  <rect x="32" y="32" width="448" height="448" rx="96" fill="#d97757"/>
  <path d="M152 176l80 80-80 80M264 344h104" fill="none" stroke="#fff" stroke-width="40" stroke-linecap="round" stroke-linejoin="round"/>
</svg>
EOF
    install -Dm644 "$appdir/$app_id.svg" "$appdir/usr/share/icons/hicolor/scalable/apps/$app_id.svg"
    cp "$appdir/$app_id.svg" "$appdir/.DirIcon"
fi

cat > "$appdir/AppRun" <<'EOF'
#!/bin/sh
HERE="$(dirname "$(readlink -f "$0")")"
# Claudia's terminals inherit this environment. zsh in particular applies ARGV0
# to every command it runs, so don't let the AppImage runtime's variables leak.
# Claudia takes CLAUDIA_APPIMAGE, which it needs to update itself, out at startup.
export CLAUDIA_APPIMAGE="${APPIMAGE:-}"
unset ARGV0 APPDIR APPIMAGE OWD
exec "$HERE/usr/bin/claudia" "$@"
EOF
chmod 755 "$appdir/AppRun"

find_appimagetool() {
    if [ -n "${APPIMAGETOOL:-}" ]; then
        echo "$APPIMAGETOOL"
        return
    fi
    if command -v appimagetool >/dev/null; then
        command -v appimagetool
        return
    fi
    local cached="$root/.cache/tools/appimagetool-$arch.AppImage"
    if [ ! -x "$cached" ]; then
        local url="https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-$arch.AppImage"
        echo "› Downloading appimagetool from $url…" >&2
        mkdir -p "$(dirname "$cached")"
        curl -fL --progress-bar -o "$cached.part" "$url"
        mv "$cached.part" "$cached"
        chmod 755 "$cached"
    fi
    echo "$cached"
}

# AppImages must be readable by every user.
chmod -R a+rX "$appdir"

tool="$(find_appimagetool)"
echo "› Building AppImage…"
rm -f "$output"
# Extract-and-run avoids needing FUSE to execute appimagetool itself.
ARCH="$arch" APPIMAGE_EXTRACT_AND_RUN=1 \
    "$tool" ${RUNTIME:+--runtime-file "$RUNTIME"} --no-appstream "$appdir" "$output"

rm -rf "$appdir"
echo "✓ AppImage ready: $output"
