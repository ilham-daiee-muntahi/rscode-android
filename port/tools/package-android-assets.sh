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

# 2. Bundle Extension Host JS (patched for Node.js 18 compatibility on Android nodejs-mobile).
if [[ -f "$ROOT/out-exthost/bootstrap-exthost.js" ]]; then
  mkdir -p "$OUT/out-exthost"
  node -e '
const fs = require("fs");
const src = process.argv[1];
const dst = process.argv[2];
let code = fs.readFileSync(src, "utf8");
const shim = `// RSCode Android Node 18 compatibility shim (polyfills ES2023/2024 + Node 19-22 APIs for nodejs-mobile v18)
import { fileURLToPath as __rscode_ftpu } from "node:url";
import { dirname as __rscode_dn } from "node:path";
import { webcrypto as __rscode_webcrypto } from "node:crypto";
const __rscode_filename = __rscode_ftpu(import.meta.url);
const __rscode_dirname = __rscode_dn(__rscode_filename);
if (typeof globalThis.crypto === "undefined") {
  Object.defineProperty(globalThis, "crypto", { value: __rscode_webcrypto, configurable: true, writable: true });
}
// nodejs-mobile v18 builds V8 with --with-intl=none (no Unicode property escapes); patch dynamic RegExp("\\p{...}")
(() => {
  const OrigRegExp = globalThis.RegExp;
  const rewritePattern = (pattern) => {
    if (typeof pattern !== "string" || !pattern.includes("\\\\p{") && !pattern.includes("\\p{")) return pattern;
    return pattern
      .replace(/\\\\p\\{sc=Han\\}|\\p\\{sc=Han\\}/g, "\\u4E00-\\u9FFF")
      .replace(/\\\\p\\{Cc\\}|\\p\\{Cc\\}/g, "\\x00-\\x1F\\x7F-\\x9F")
      .replace(/\\\\p\\{Co\\}|\\p\\{Co\\}/g, "\\uE000-\\uF8FF")
      .replace(/\\\\p\\{L\\}|\\p\\{L\\}/g, "A-Za-z\\u00C0-\\u024F\\u0370-\\u03FF\\u0400-\\u04FF\\u4E00-\\u9FFF")
      .replace(/\\\\p\\{N\\}|\\p\\{N\\}/g, "0-9")
      .replace(/\\\\p\\{M\\}|\\p\\{M\\}/g, "\\u0300-\\u036F")
      .replace(/\\\\p\\{P\\}|\\p\\{P\\}/g, "\\x21-\\x2F\\x3A-\\x40\\x5B-\\x60\\x7B-\\x7E")
      .replace(/\\\\p\\{S\\}|\\p\\{S\\}/g, "\\x24\\x2B\\x3C-\\x3E\\x5E\\x60\\x7C\\x7E");
  };
  function PatchedRegExp(pattern, flags) {
    try {
      return new OrigRegExp(pattern, flags);
    } catch (err) {
      if (typeof pattern === "string" && pattern.includes("\\p{")) {
        return new OrigRegExp(rewritePattern(pattern), flags);
      }
      throw err;
    }
  }
  PatchedRegExp.prototype = OrigRegExp.prototype;
  Object.setPrototypeOf(PatchedRegExp, OrigRegExp);
  globalThis.RegExp = PatchedRegExp;
})();
if (typeof Promise.withResolvers !== "function") {
  Promise.withResolvers = function withResolvers() {
    let resolve, reject;
    const promise = new Promise((res, rej) => { resolve = res; reject = rej; });
    return { promise, resolve, reject };
  };
}
if (typeof Object.groupBy !== "function") {
  Object.groupBy = function groupBy(items, cb) {
    const out = Object.create(null);
    let i = 0;
    for (const item of items) {
      const k = cb(item, i++);
      (out[k] ??= []).push(item);
    }
    return out;
  };
}
if (typeof Map.groupBy !== "function") {
  Map.groupBy = function groupBy(items, cb) {
    const out = new Map();
    let i = 0;
    for (const item of items) {
      const k = cb(item, i++);
      let list = out.get(k);
      if (!list) { list = []; out.set(k, list); }
      list.push(item);
    }
    return out;
  };
}
if (!Array.prototype.toSorted) {
  Object.defineProperty(Array.prototype, "toSorted", { value(cmp) { return [...this].sort(cmp); }, configurable: true, writable: true });
}
if (!Array.prototype.toReversed) {
  Object.defineProperty(Array.prototype, "toReversed", { value() { return [...this].reverse(); }, configurable: true, writable: true });
}
if (!Array.prototype.toSpliced) {
  Object.defineProperty(Array.prototype, "toSpliced", { value(...args) { const a = [...this]; a.splice(...args); return a; }, configurable: true, writable: true });
}
if (!Array.prototype.with) {
  Object.defineProperty(Array.prototype, "with", { value(idx, val) { const a = [...this]; const i = idx < 0 ? a.length + idx : idx; if (i < 0 || i >= a.length) throw new RangeError("Invalid index"); a[i] = val; return a; }, configurable: true, writable: true });
}
if (!Array.prototype.findLast) {
  Object.defineProperty(Array.prototype, "findLast", { value(fn, thisArg) { for (let i = this.length - 1; i >= 0; i--) { if (fn.call(thisArg, this[i], i, this)) return this[i]; } return undefined; }, configurable: true, writable: true });
}
if (!Array.prototype.findLastIndex) {
  Object.defineProperty(Array.prototype, "findLastIndex", { value(fn, thisArg) { for (let i = this.length - 1; i >= 0; i--) { if (fn.call(thisArg, this[i], i, this)) return i; } return -1; }, configurable: true, writable: true });
}
if (typeof Set.prototype.union !== "function") {
  Object.defineProperty(Set.prototype, "union", { value(other) { const s = new Set(this); for (const v of other) s.add(v); return s; }, configurable: true, writable: true });
  Object.defineProperty(Set.prototype, "intersection", { value(other) { const s = new Set(); for (const v of this) if (other.has(v)) s.add(v); return s; }, configurable: true, writable: true });
  Object.defineProperty(Set.prototype, "difference", { value(other) { const s = new Set(this); for (const v of other) s.delete(v); return s; }, configurable: true, writable: true });
  Object.defineProperty(Set.prototype, "symmetricDifference", { value(other) { const s = new Set(this); for (const v of other) { if (s.has(v)) s.delete(v); else s.add(v); } return s; }, configurable: true, writable: true });
  Object.defineProperty(Set.prototype, "isSubsetOf", { value(other) { for (const v of this) if (!other.has(v)) return false; return true; }, configurable: true, writable: true });
  Object.defineProperty(Set.prototype, "isSupersetOf", { value(other) { for (const v of other) if (!this.has(v)) return false; return true; }, configurable: true, writable: true });
  Object.defineProperty(Set.prototype, "isDisjointFrom", { value(other) { for (const v of this) if (other.has(v)) return false; return true; }, configurable: true, writable: true });
}
if (typeof AbortSignal !== "undefined" && typeof AbortSignal.any !== "function") {
  AbortSignal.any = function any(signals) {
    const ctrl = new AbortController();
    for (const s of signals) {
      if (s.aborted) { ctrl.abort(s.reason); return ctrl.signal; }
      s.addEventListener("abort", () => ctrl.abort(s.reason), { once: true });
    }
    return ctrl.signal;
  };
}
// nodejs-mobile v18 builds V8 with --with-intl=none; provide minimal Intl fallback for safeIntl helpers
if (typeof globalThis.Intl === "undefined") {
  globalThis.Intl = {
    Collator: class Collator {
      constructor(_locales, options) { this._numeric = Boolean(options && options.numeric); }
      compare(a, b) {
        const sa = String(a), sb = String(b);
        return sa < sb ? -1 : sa > sb ? 1 : 0;
      }
      resolvedOptions() { return { locale: "en-US", numeric: this._numeric }; }
    },
    DateTimeFormat: class DateTimeFormat {
      format(d) { return new Date(d).toISOString(); }
      resolvedOptions() { return { locale: "en-US", timeZone: "UTC" }; }
    },
    NumberFormat: class NumberFormat {
      format(n) { return String(n); }
      resolvedOptions() { return { locale: "en-US" }; }
    },
    Segmenter: class Segmenter {
      static supportedLocalesOf() { return []; }
      segment(s) {
        const str = String(s);
        return Array.from(str, (segment, index) => ({ segment, index, input: str }));
      }
    },
    Locale: class Locale {
      constructor(tag) {
        this.baseName = String(tag || "en");
        this.language = this.baseName.split("-")[0];
      }
      toString() { return this.baseName; }
    },
  };
}
`;
// 1. Replace Node 20.11+ import.meta.dirname / filename
code = code.replace(/\bimport\.meta\.dirname\b/g, "__rscode_dirname");
code = code.replace(/\bimport\.meta\.filename\b/g, "__rscode_filename");
// 2. Replace Unicode property escapes for nodejs-mobile --with-intl=none V8 build
const unicodeMap = [
  ["\\p{sc=Han}", "\\u4E00-\\u9FFF"],
  ["\\p{Cc}", "\\x00-\\x1F\\x7F-\\x9F"],
  ["\\p{Co}", "\\uE000-\\uF8FF"],
  ["\\p{L}", "A-Za-z\\u00C0-\\u024F\\u0370-\\u03FF\\u0400-\\u04FF\\u4E00-\\u9FFF"],
  ["\\p{N}", "0-9"],
  ["\\p{M}", "\\u0300-\\u036F"],
  ["\\p{P}", "\\x21-\\x2F\\x3A-\\x40\\x5B-\\x60\\x7B-\\x7E"],
  ["\\p{S}", "\\x24\\x2B\\x3C-\\x3E\\x5E\\x60\\x7C\\x7E"],
];
code = code.replace(/\/\\p\{Cc\}\/u/g, "/[\\x00-\\x1F\\x7F-\\x9F]/u");
code = code.replace(/\|\\p\{sc=Han\}\|/g, "|[\\u4E00-\\u9FFF]|");
for (const [k, v] of unicodeMap) {
  const ek = "\\" + k;
  const ev = v.replace(/\\/g, "\\\\");
  code = code.split(ek).join(ev);
  code = code.split(k).join(v);
}
// 3. Stub Node 22.8+ compile cache exports from node:module
code = code.replace(
  /import\s*\{([^}]*enableCompileCache[^}]*)\}\s*from\s*["\x27](?:node:)?module["\x27];?/g,
  (_m, spec) => {
    const bindings = spec.split(",").map((s) => s.trim()).filter(Boolean).map((s) => {
      const parts = s.split(/\s+as\s+/);
      return [parts[0].trim(), (parts[1] || parts[0]).trim()];
    });
    return bindings.map(([orig, local]) => {
      if (orig === "constants") return `const ${local} = { compileCacheStatus: { FAILED: 0, ENABLED: 1, ALREADY_ENABLED: 2, DISABLED: 3 } };`;
      if (orig === "enableCompileCache") return `const ${local} = () => ({ status: 3, message: "compile cache disabled on Node 18" });`;
      if (orig === "flushCompileCache") return `const ${local} = () => {};`;
      if (orig === "getCompileCacheDir") return `const ${local} = () => undefined;`;
      return `const ${local} = undefined;`;
    }).join("\n");
  }
);
// 4. Guard Node 22.15+ module.registerHooks (ESM loader hook) on Node 18; CJS require("vscode") hook stays active.
const beforeRegisterHooks = code;
code = code.replace(
  /\b(\w+)\.registerHooks\s*\(/g,
  "(typeof $1.registerHooks === \"function\" ? $1.registerHooks.bind($1) : () => ({ deregister() {} }))("
);
if (code === beforeRegisterHooks) {
  console.warn("Warning: module.registerHooks call site not found in bootstrap-exthost.js");
}
// 5. Guard Node 21+ globalThis.WebSocket patching when WebSocket is absent on Node 18.
const beforeWsPatch = code;
code = code.replace(
  /if\s*\(\s*!globalThis\.__vscodeOriginalWebSocket\s*\)/g,
  "if (!globalThis.__vscodeOriginalWebSocket && typeof globalThis.WebSocket === \"function\")"
);
if (code === beforeWsPatch) {
  console.warn("Warning: patchGlobalWebSocket guard target not found in bootstrap-exthost.js");
}
// 6. Skip native-only @vscode/native-watchdog on Android (the 1s process.kill(parentPid, 0) interval above still monitors parentPid).
code = code.replace(
  /if\s*\(\s*!process\.versions\.bun\s*\)\s*\{\s*try\s*\{\s*watchdog\s*=\s*\w+\(["\x27]@vscode\/native-watchdog["\x27]\)/,
  (m) => m.replace("!process.versions.bun", "!process.versions.bun && process.platform !== \"android\"")
);
fs.writeFileSync(dst, shim + "\n" + code, "utf8");
console.log(`Patched bootstrap-exthost.js for Node 18 (${fs.statSync(dst).size} bytes)`);
' "$ROOT/out-exthost/bootstrap-exthost.js" "$OUT/out-exthost/bootstrap-exthost.js"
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
// undici 6.x is Node 18 compatible (undici 7.x requires Node 20+).
specs.push("undici@^6.21.1");
process.stdout.write(specs.join("\n"));
' "$VSCODE_SRC/package.json")"

TMP_PKGS="$(mktemp -d)"
trap 'rm -rf "$TMP_PKGS"' EXIT
cat <<'EOF' > "$TMP_PKGS/package.json"
{
  "name": "rscode-android-runtime-deps",
  "private": true,
  "overrides": {
    "undici": "^6.21.1"
  }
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
