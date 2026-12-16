#!/bin/sh
# Copies the board editor (runtime files only) into ui/editor, from a checkout of its
# open-source project (Apache-2.0; credited in Settings → About).
# Usage: scripts/vendor-editor.sh /path/to/editor-checkout
# The pinned version is recorded in ui/editor/VERSION.
set -eu
SRC="${1:?path to the editor checkout}"
HERE="$(cd "$(dirname "$0")/.." && pwd)"
DEST="$HERE/ui/editor"
rm -rf "$DEST"
mkdir -p "$DEST"
rsync -a \
  --exclude 'js/diagramly/' --exclude 'js/grapheditor/' \
  --exclude 'WEB-INF/' --exclude 'META-INF/' --exclude 'connect/' \
  --exclude 'templates/' --exclude '*.map' \
  --exclude 'service-worker.js' --exclude 'workbox-*.js' \
  "$SRC/src/main/webapp/" "$DEST/"
cp "$SRC/VERSION" "$DEST/VERSION"
cp "$SRC/LICENSE" "$DEST/LICENSE"
# No splash screen with the editor's logo while it loads.
python3 - "$DEST/index.html" <<'PY'
import re, sys
p = sys.argv[1]; s = open(p).read()
s = re.sub(r'\t<svg class="geSplashLogo".*?</svg>\n', '', s, count=1, flags=re.S)
s = s.replace('<div id="geInfo">', '<div id="geInfo" style="display:none">', 1)
s = re.sub(r'<title>.*?</title>', '<title>Patoboard</title>', s, count=1)
s = s.replace('<!DOCTYPE html>\n', '<!DOCTYPE html>\n<!-- Modified for Patoboard (see scripts/vendor-editor.sh): splash logo removed, loading screen hidden, title changed. -->\n', 1)
open(p, 'w').write(s)
PY
echo "Editor $(cat "$DEST/VERSION") copied to $DEST ($(du -sh "$DEST" | cut -f1))"
