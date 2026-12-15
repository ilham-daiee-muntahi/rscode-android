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

# 1. Generate merged product.json, copy package.json, and export RSCode feature ledger.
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

node "$ROOT/port/tools/gen-android-feature-list.mjs" "$OUT/feature-ledger.json"

cp "$VSCODE_SRC/package.json" "$OUT/package.json"
cp "$VSCODE_SRC/src/vs/workbench/browser/media/code-icon.svg" "$OUT/src/vs/workbench/browser/media/code-icon.svg"

if [[ -d "$VSCODE_SRC/src/vs/editor/common/languages/highlights" ]]; then
  mkdir -p "$OUT/src/vs/editor/common/languages/highlights"
  cp -r "$VSCODE_SRC/src/vs/editor/common/languages/highlights/." "$OUT/src/vs/editor/common/languages/highlights/"
fi

# 2. Bundle Extension Host JS (runs natively on bundled Termux Node 24 LTS with full ICU).
if [[ -f "$ROOT/out-exthost/bootstrap-exthost.js" ]]; then
  mkdir -p "$OUT/out-exthost"
  cp "$ROOT/out-exthost/bootstrap-exthost.js" "$OUT/out-exthost/bootstrap-exthost.js"
  cp "$ROOT/port/tools/android-platform-fix.cjs" "$OUT/out-exthost/android-platform-fix.cjs"
  echo "Copied bootstrap-exthost.js for Node 24 ($(wc -c < "$OUT/out-exthost/bootstrap-exthost.js") bytes)"
fi

# 3. Copy declarative built-in extensions (themes, icons, grammars, snippets), skipping JS/TS sources and tests.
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

# 4. Copy port/extensions.
if [[ -d "$ROOT/port/extensions" ]]; then
  for ext_dir in "$ROOT/port/extensions"/*; do
    [[ -d "$ext_dir" && -f "$ext_dir/package.json" ]] || continue
    name="$(basename "$ext_dir")"
    cp -r "$ext_dir" "$OUT/extensions/$name"
  done
fi

# 4b. Sanitize built-in extension manifests whose JS entrypoint (out/ or dist/) is not bundled,
# so bootstrap-exthost.js does not fail or stall activating missing built-in JS bundles while
# keeping all declarative contributions (themes, icons, grammars, snippets, schemas).
node -e '
const fs = require("fs");
const path = require("path");
const extsDir = process.argv[1];
let stripped = 0;
for (const entry of fs.readdirSync(extsDir, { withFileTypes: true })) {
  if (!entry.isDirectory()) continue;
  const dir = path.join(extsDir, entry.name);
  const pkgPath = path.join(dir, "package.json");
  if (!fs.existsSync(pkgPath)) continue;
  const pkg = JSON.parse(fs.readFileSync(pkgPath, "utf8"));
  let changed = false;
  const checkEntry = (rel) => {
    if (typeof rel !== "string" || !rel.trim()) return false;
    const base = path.resolve(dir, rel);
    return fs.existsSync(base) || fs.existsSync(base + ".js") || fs.existsSync(base + ".cjs") || fs.existsSync(base + ".mjs");
  };
  if (pkg.main && !checkEntry(pkg.main)) {
    delete pkg.main;
    changed = true;
  }
  if (pkg.browser && !checkEntry(pkg.browser)) {
    delete pkg.browser;
    changed = true;
  }
  if (changed && !pkg.main && !pkg.browser) {
    delete pkg.activationEvents;
    fs.writeFileSync(pkgPath, JSON.stringify(pkg, null, "\t") + "\n", "utf8");
    stripped += 1;
  } else if (changed) {
    fs.writeFileSync(pkgPath, JSON.stringify(pkg, null, "\t") + "\n", "utf8");
    stripped += 1;
  }
}
console.log(`Sanitized ${stripped} built-in extension manifests without JS entrypoints`);
' "$OUT/extensions"

# 5. Install @vscode/codicons, @vscode/tree-sitter-wasm, and pure-JS extension host runtime packages.
PKG_SPECS="$(node -e '
const pkg = JSON.parse(require("fs").readFileSync(process.argv[1], "utf8"));
const deps = { ...(pkg.dependencies || {}), ...(pkg.optionalDependencies || {}) };
const names = [
  "@vscode/codicons",
  "@vscode/tree-sitter-wasm",
  "@vscode/proxy-agent",
  "minimist",
  "vscode-regexpp",
  "jschardet",
  "@vscode/iconv-lite-umd",
  "http-proxy-agent",
  "https-proxy-agent",
];
const specs = names.map((n) => `${n}@${deps[n] || "latest"}`);
process.stdout.write(specs.join("\n"));
' "$VSCODE_SRC/package.json")"

TMP_PKGS="$(mktemp -d)"
trap 'rm -rf "$TMP_PKGS"' EXIT
cat <<'EOF' > "$TMP_PKGS/package.json"
{
  "name": "rscode-android-runtime-deps",
  "private": true
}
EOF
mapfile -t SPEC_ARR <<< "$PKG_SPECS"
npm install --prefix "$TMP_PKGS" --no-save --omit=optional --ignore-scripts --silent "${SPEC_ARR[@]}"

# Codicons SVGs + mapping.json
cp -rL "$TMP_PKGS/node_modules/@vscode/codicons/src/icons" "$OUT/node_modules/@vscode/codicons/src/"
mkdir -p "$OUT/node_modules/@vscode/codicons/src/template"
cp -L "$TMP_PKGS/node_modules/@vscode/codicons/src/template/mapping.json" "$OUT/node_modules/@vscode/codicons/src/template/mapping.json"

# Tree-sitter language WASM grammars
if [[ -d "$TMP_PKGS/node_modules/@vscode/tree-sitter-wasm/wasm" ]]; then
  mkdir -p "$OUT/node_modules/@vscode/tree-sitter-wasm/wasm"
  for wasm in "$TMP_PKGS/node_modules/@vscode/tree-sitter-wasm/wasm"/tree-sitter-*.wasm; do
    [[ -f "$wasm" ]] || continue
    cp -L "$wasm" "$OUT/node_modules/@vscode/tree-sitter-wasm/wasm/"
  done
fi

# Pure-JS runtime packages for bootstrap-exthost.js and encoding_guess
for mod in "$TMP_PKGS/node_modules"/*; do
  base="$(basename "$mod")"
  [[ "$base" == ".package-lock.json" || "$base" == ".bin" ]] && continue
  if [[ "$base" == "@vscode" ]]; then
    for sub in "$mod"/*; do
      sub_base="$(basename "$sub")"
      [[ "$sub_base" == "codicons" || "$sub_base" == "tree-sitter-wasm" ]] && continue
      mkdir -p "$OUT/node_modules/@vscode"
      cp -rL "$sub" "$OUT/node_modules/@vscode/$sub_base"
    done
  else
    cp -rL "$mod" "$OUT/node_modules/$base"
  fi
done
# Strip native binaries, TypeScript declarations, and source maps from bundled node_modules.
find "$OUT/node_modules" -type f \( -name '*.node' -o -name '*.d.ts' -o -name '*.map' \) -delete || true

# 6. Write version stamp so MainActivity extracts assets cleanly on upgrades.
STAMP="$(git -C "$ROOT" rev-parse --short HEAD 2>/dev/null || echo dev)-$(date -u +%Y%m%d%H%M%S)"
echo "$STAMP" > "$OUT/rscode-asset-version.txt"

echo "Packaged Android assets into $OUT ($STAMP)"
du -sh "$OUT"
