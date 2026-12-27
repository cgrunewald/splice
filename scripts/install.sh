#!/bin/sh
# Builds and installs Splice from a checkout, and links its Claude Code skill.
#
#   sh scripts/install.sh            from a checkout
#   git clone https://github.com/ArchAstro/splice && sh splice/scripts/install.sh
#
# Puts the `splice` binary in ~/.cargo/bin and links the skill into
# ~/.claude/skills/splice, so it follows the checkout. On Linux it also adds
# Splice to your applications, and opens .splice files with it.
set -eu

repo="$(cd "$(dirname "$0")/.." && pwd)"

system="$(uname -s)"
case "$system" in
    Darwin | Linux) ;;
    *) echo "Splice runs on macOS and Linux only." >&2; exit 1 ;;
esac
if ! command -v cargo >/dev/null 2>&1; then
    echo "Splice needs Rust to build. Install it from https://rustup.rs and run this again." >&2
    exit 1
fi

if [ "$system" = "Linux" ] && command -v pkg-config >/dev/null 2>&1; then
    missing=""
    for library in alsa xkbcommon xkbcommon-x11; do
        pkg-config --exists "$library" || missing="$missing $library"
    done
    if [ -n "$missing" ]; then
        echo "Splice needs the development files of:$missing. The README has the packages to install." >&2
        exit 1
    fi
fi

echo "Building Splice (a few minutes the first time)..."
cargo install --path "$repo/crates/splice-app" --locked

skills="${CLAUDE_SKILLS_DIR:-$HOME/.claude/skills}"
mkdir -p "$skills"
if [ -e "$skills/splice" ] || [ -L "$skills/splice" ]; then
    echo "Skill already present at $skills/splice; leaving it as it is."
else
    # A link, so the skill follows the checkout when it is updated.
    ln -s "$repo/skill/splice" "$skills/splice"
    echo "Linked the skill into $skills/splice"
fi

if [ "$system" = "Linux" ]; then
    data="${XDG_DATA_HOME:-$HOME/.local/share}"
    icons="$data/icons/hicolor/512x512/apps"
    mkdir -p "$data/applications" "$data/mime/packages" "$icons"
    # The desktop may not have ~/.cargo/bin in its PATH, so in full.
    sed "s|^Exec=splice|Exec=\"${CARGO_HOME:-$HOME/.cargo}/bin/splice\"|" "$repo/assets/linux/splice.desktop" \
        >"$data/applications/splice.desktop"
    cp "$repo/assets/linux/splice.xml" "$data/mime/packages/splice.xml"
    ffmpeg -loglevel error -nostdin -y -i "$repo/assets/icon.png" -vf scale=512:512 "$icons/splice.png" 2>/dev/null ||
        cp "$repo/assets/icon.png" "$icons/splice.png"
    if command -v update-mime-database >/dev/null 2>&1; then update-mime-database "$data/mime" || true; fi
    if command -v update-desktop-database >/dev/null 2>&1; then update-desktop-database "$data/applications" || true; fi
    echo "Added Splice to your applications ($data/applications/splice.desktop)"
    if ! command -v ffmpeg >/dev/null 2>&1; then
        echo "Splice needs ffmpeg to import, play and export: install your distribution's ffmpeg package"
    fi
elif ! command -v ffmpeg >/dev/null 2>&1 && [ ! -x /opt/homebrew/bin/ffmpeg ] && [ ! -x /usr/local/bin/ffmpeg ]; then
    echo "Splice needs ffmpeg to import, play and export: brew install ffmpeg"
fi

case ":$PATH:" in
    *":$HOME/.cargo/bin:"*) ;;
    *) echo "Add ~/.cargo/bin to your PATH to run splice from anywhere." ;;
esac
echo "Done. Open Splice with: splice"
