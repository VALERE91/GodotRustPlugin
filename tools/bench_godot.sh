#!/usr/bin/env bash
# GDScript-side benchmark of gameplay_tags (macOS): release build, scratch copy of godot/ with a
# 1110-tag table, runs godot/bench/bench.gd. Usage: tools/bench_godot.sh [godot binary]
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
godot="${1:-$HOME/.gdvm/installs/4.8-stable/Godot.app/Contents/MacOS/Godot}"
scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT

cargo build -p gameplay_tags --release --manifest-path "$root/Cargo.toml"
rsync -aL --exclude .godot --exclude reports "$root/godot/" "$scratch/"
# The editor binary loads the debug library slot: put the release build there.
fw="$scratch/addons/gameplay_tags/bin/libgameplay_tags.macos.template_debug.framework"
cp "$root/target/release/libgameplay_tags.dylib" "$fw/libgameplay_tags.macos.template_debug"
install_name_tool -id "@rpath/libgameplay_tags.macos.template_debug" "$fw/libgameplay_tags.macos.template_debug"
codesign --force --sign - "$fw" >/dev/null
for a in 0 1 2 3 4 5 6 7 8 9; do for b in 0 1 2 3 4 5 6 7 8 9; do for c in 0 1 2 3 4 5 6 7 8 9; do
	echo "A$a.B$b.C$c"
done; done; done > "$scratch/gameplay_tags.txt"

"$godot" --headless --path "$scratch" --import >/dev/null 2>&1 || true
"$godot" --headless --path "$scratch" -s res://bench/bench.gd 2>&1 | grep -v "^Godot Engine"
