#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
VSCODE_SRC="${VSCODE_SRC:-$ROOT/upstream}"
if [[ "$VSCODE_SRC" != /* ]]; then
  VSCODE_SRC="$ROOT/$VSCODE_SRC"
fi
OUT="$ROOT/android/app/src/main/assets/app"

rm -rf "$OUT"
mkdir -p "$OUT/extensions" "$OUT/node_modules/@vscode/codicons/src" "$OUT/src/vs/workbench/browser/media"

# 1. Generate merged product.json and copy package.json.
node -e '
const fs = require("fs");
const path = require("path");
const root = process.argv[1];
const vscodeSrc = process.argv[2];
const out = process.argv[3];
const commit = process.argv[4];
const upstreamProduct = JSON.parse(fs.readFileSync(path.join(vscodeSrc, "product.json"), "utf8"));
const portProduct = JSON.parse(fs.readFileSync(path.join(root, "port/product.json"), "utf8"));
const pkg = JSON.parse(fs.readFileSync(path.join(vscodeSrc, "package.json"), "utf8"));
const merged = {
  ...upstreamProduct,
  ...portProduct,
  version: pkg.version,
  quality: "stable",
  commit,
  date: new Date().toISOString(),
};
fs.writeFileSync(path.join(out, "product.json"), JSON.stringify(merged, null, "\t"));
' "$ROOT" "$VSCODE_SRC" "$OUT" "$(git -C "$ROOT" rev-parse HEAD 2>/dev/null || echo dev)"

cp "$VSCODE_SRC/package.json" "$OUT/package.json"
cp "$VSCODE_SRC/src/vs/workbench/browser/media/code-icon.svg" "$OUT/src/vs/workbench/browser/media/code-icon.svg"

if [[ -d "$VSCODE_SRC/src/vs/editor/common/languages/highlights" ]]; then
  mkdir -p "$OUT/src/vs/editor/common/languages/highlights"
  cp -r "$VSCODE_SRC/src/vs/editor/common/languages/highlights/." "$OUT/src/vs/editor/common/languages/highlights/"
fi

# 2. Copy declarative built-in extensions (themes, icons, grammars, snippets), skipping JS/TS sources and tests.
SKIPPED_EXTS="^(copilot|github-authentication|microsoft-authentication|prompt-basics|tunnel-forwarding|vscode-api-tests|vscode-colorize-tests|vscode-colorize-perf-tests|vscode-test-resolver)$"
for ext_dir in "$VSCODE_SRC"/extensions/*; do
  [[ -d "$ext_dir" && -f "$ext_dir/package.json" ]] || continue
  name="$(basename "$ext_dir")"
  if [[ "$name" =~ $SKIPPED_EXTS ]]; then
    continue
  fi
  mkdir -p "$OUT/extensions/$name"
  (
    cd "$ext_dir"
    find . -type f \
      ! -path '*/src/*' \
      ! -path '*/test/*' \
      ! -path '*/tests/*' \
      ! -path '*/__tests__/*' \
      ! -path '*/node_modules/*' \
      ! -path '*/.vscode/*' \
      ! -path '*/.github/*' \
      ! -path '*/out/*' \
      ! -name '*.ts' \
      ! -name '*.map' \
      -print0 | while IFS= read -r -d '' file; do
        dest="$OUT/extensions/$name/${file#./}"
        mkdir -p "$(dirname "$dest")"
        cp "$file" "$dest"
      done
  )
done

# 3. Copy port/extensions.
if [[ -d "$ROOT/port/extensions" ]]; then
  for ext_dir in "$ROOT/port/extensions"/*; do
    [[ -d "$ext_dir" && -f "$ext_dir/package.json" ]] || continue
    name="$(basename "$ext_dir")"
    cp -r "$ext_dir" "$OUT/extensions/$name"
  done
fi

# 4. Install @vscode/codicons SVG icons + mapping.json.
CODICONS_VER="$(node -e '
const pkg = JSON.parse(require("fs").readFileSync(process.argv[1], "utf8"));
const ver = (pkg.dependencies && pkg.dependencies["@vscode/codicons"]) || "latest";
process.stdout.write(ver);
' "$VSCODE_SRC/package.json")"

TMP_CODICONS="$(mktemp -d)"
trap 'rm -rf "$TMP_CODICONS"' EXIT
npm install --prefix "$TMP_CODICONS" --no-save --silent "@vscode/codicons@$CODICONS_VER"
cp -r "$TMP_CODICONS/node_modules/@vscode/codicons/src/icons" "$OUT/node_modules/@vscode/codicons/src/"
mkdir -p "$OUT/node_modules/@vscode/codicons/src/template"
cp "$TMP_CODICONS/node_modules/@vscode/codicons/src/template/mapping.json" "$OUT/node_modules/@vscode/codicons/src/template/mapping.json"

# 5. Write version stamp so MainActivity extracts assets cleanly on upgrades.
STAMP="$(git -C "$ROOT" rev-parse --short HEAD 2>/dev/null || echo dev)-$(date -u +%Y%m%d%H%M%S)"
echo "$STAMP" > "$OUT/rscode-asset-version.txt"

echo "Packaged Android assets into $OUT ($STAMP)"
du -sh "$OUT"
