#!/usr/bin/env python3
"""Fetch Termux ARM64 Bionic nodejs-lts (Node 24 LTS) and its exact shared libs for Android.

Modeled on VSCodroid's download-node.sh + patch-default-shell.py:
- Downloads signed Termux aarch64 Packages index and verifies each .deb SHA256.
- Installs bin/node directly as jniLibs/arm64-v8a/libnode.so (standalone PIE ELF).
- Patches Termux's embedded default shell (/data/data/com.termux/files/usr/bin/sh)
  in libnode.so to /system/bin/sh (length-preserving spaces in JS source).
- Computes transitive DT_NEEDED closure via readelf/llvm-readelf and copies ONLY
  required non-Bionic .so files into assets/app/usr/lib/.
- Copies ca-certificates cert.pem into assets/app/usr/etc/tls/cert.pem.
- Verifies AArch64 ELF headers and zero missing DT_NEEDED dependencies.
"""

from __future__ import annotations

import hashlib
import os
import pathlib
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import urllib.request

TERMUX_MIRROR = os.environ.get("TERMUX_MIRROR", "https://mirror.mwt.me/termux/main").rstrip("/")
TERMUX_FALLBACK = "https://packages-cf.termux.dev/apt/termux-main"
NODE_PACKAGE = os.environ.get("NODE_PACKAGE", "nodejs-lts")

# Candidate dependency packages that provide DT_NEEDED libraries for Termux nodejs-lts.
DEP_PACKAGES = (
    "libc++",
    "openssl",
    "openssl3",
    "c-ares",
    "libicu",
    "libsqlite",
    "zlib",
    "libffi",
    "ca-certificates",
)

BIONIC_LIBS = frozenset({
    "libc.so",
    "libm.so",
    "libdl.so",
    "liblog.so",
    "libandroid.so",
    "libz.so",
})

TERMUX_SH = b"/data/data/com.termux/files/usr/bin/sh"
ANDROID_SH = b"/system/bin/sh"
JS_SHELL_OLD = b"file = '" + TERMUX_SH + b"';"
JS_SHELL_MARKER = b"file = '" + ANDROID_SH + b"';"
JS_SHELL_NEW = JS_SHELL_MARKER + b" " * (len(JS_SHELL_OLD) - len(JS_SHELL_MARKER))
assert len(JS_SHELL_NEW) == len(JS_SHELL_OLD)


def find_readelf() -> str:
    for candidate in (os.environ.get("READELF"), "llvm-readelf", "readelf"):
        if candidate and shutil.which(candidate):
            return candidate
    raise RuntimeError("Neither llvm-readelf nor readelf found on PATH")


def read_needed(readelf: str, elf_path: pathlib.Path) -> list[str]:
    out = subprocess.check_output([readelf, "-d", str(elf_path)], text=True)
    return re.findall(r"Shared library:\s*\[([^\]]+)\]", out)


def verify_aarch64_elf(elf_path: pathlib.Path) -> None:
    header = elf_path.read_bytes()[:20]
    if len(header) < 20 or header[:4] != b"\x7fELF":
        raise RuntimeError(f"{elf_path} is not an ELF file")
    elf_class = header[4]
    e_machine = struct.unpack("<H", header[18:20])[0]
    if elf_class != 2 or e_machine != 183:
        raise RuntimeError(f"{elf_path} is not ELF64 AArch64 (class={elf_class}, machine={e_machine})")


def download_bytes(url: str, timeout: int = 60) -> bytes:
    req = urllib.request.Request(url, headers={"User-Agent": "rscode-android-ci/1.0"})
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        return resp.read()


def download_file(urls: list[str], dest: pathlib.Path) -> None:
    last_err: Exception | None = None
    for url in urls:
        try:
            req = urllib.request.Request(url, headers={"User-Agent": "rscode-android-ci/1.0"})
            with urllib.request.urlopen(req, timeout=120) as resp, dest.open("wb") as f:
                shutil.copyfileobj(resp, f)
            return
        except Exception as err:
            last_err = err
            print(f"  WARN: {url} failed ({err}); trying fallback", file=sys.stderr)
    raise RuntimeError(f"Failed downloading {dest.name}: {last_err}")


def parse_packages(index_text: str) -> dict[str, tuple[str, str, str]]:
    pkgs: dict[str, tuple[str, str, str]] = {}
    for stanza in index_text.split("\n\n"):
        pkg = fn = ver = sha = ""
        for line in stanza.splitlines():
            if line.startswith("Package: "):
                pkg = line[9:].strip()
            elif line.startswith("Filename: "):
                fn = line[10:].strip()
            elif line.startswith("Version: "):
                ver = line[9:].strip()
            elif line.startswith("SHA256: "):
                sha = line[8:].strip()
        if pkg and fn and sha and pkg not in pkgs:
            pkgs[pkg] = (fn, ver, sha)
    return pkgs


def fetch_and_extract(
    name: str,
    pkgs: dict[str, tuple[str, str, str]],
    work_dir: pathlib.Path,
) -> tuple[str, pathlib.Path]:
    if name not in pkgs:
        raise RuntimeError(f"Package '{name}' not found in Termux aarch64 Packages index")
    filename, version, expected_sha = pkgs[name]
    deb_path = work_dir / pathlib.Path(filename).name
    download_file([f"{TERMUX_MIRROR}/{filename}", f"{TERMUX_FALLBACK}/{filename}"], deb_path)
    actual_sha = hashlib.sha256(deb_path.read_bytes()).hexdigest()
    if actual_sha != expected_sha:
        raise RuntimeError(f"SHA256 mismatch for {name}: expected {expected_sha}, got {actual_sha}")
    extract_dir = work_dir / "extracted" / name
    extract_dir.mkdir(parents=True, exist_ok=True)
    subprocess.check_call(["dpkg-deb", "-x", str(deb_path), str(extract_dir)])
    print(f"  {name} {version} ({deb_path.stat().st_size // 1024} KB .deb, sha256 verified)")
    return version, extract_dir


def patch_node_default_shell(node_path: pathlib.Path) -> None:
    raw = node_path.read_bytes()
    total_termux = raw.count(TERMUX_SH)
    if total_termux == 0 and JS_SHELL_MARKER in raw:
        print(f"  {node_path.name}: default shell already /system/bin/sh")
        return
    js_hits = raw.count(JS_SHELL_OLD)
    if total_termux != 1 or js_hits != 1:
        raise RuntimeError(
            f"Unexpected Termux shell count in {node_path.name}: "
            f"total={total_termux}, js_form={js_hits} (refusing partial rewrite)"
        )
    patched = raw.replace(JS_SHELL_OLD, JS_SHELL_NEW)
    if len(patched) != len(raw) or TERMUX_SH in patched or JS_SHELL_MARKER not in patched:
        raise RuntimeError(f"Default shell rewrite verification failed for {node_path.name}")
    node_path.write_bytes(patched)
    print(f"  {node_path.name}: patched default shell -> /system/bin/sh (0 Termux shell paths left)")


def main() -> int:
    root = pathlib.Path(__file__).resolve().parents[2]
    jnilibs_dir = root / "android/app/src/main/jniLibs/arm64-v8a"
    assets_app = root / "android/app/src/main/assets/app"
    usr_lib_dir = assets_app / "usr/lib"
    tls_dir = assets_app / "usr/etc/tls"

    readelf = find_readelf()
    jnilibs_dir.mkdir(parents=True, exist_ok=True)
    if usr_lib_dir.exists():
        shutil.rmtree(usr_lib_dir)
    usr_lib_dir.mkdir(parents=True, exist_ok=True)
    tls_dir.mkdir(parents=True, exist_ok=True)

    print(f"=== Fetching Termux {NODE_PACKAGE} (aarch64 Bionic) ===")
    index_urls = [
        f"{TERMUX_MIRROR}/dists/stable/main/binary-aarch64/Packages",
        f"{TERMUX_FALLBACK}/dists/stable/main/binary-aarch64/Packages",
    ]
    index_bytes = None
    for url in index_urls:
        try:
            index_bytes = download_bytes(url, timeout=60)
            print(f"  Index: {url} ({len(index_bytes) // 1024} KB)")
            break
        except Exception as err:
            print(f"  WARN: {url} failed ({err})", file=sys.stderr)
    if index_bytes is None:
        raise RuntimeError("Could not download Termux aarch64 Packages index")
    pkgs = parse_packages(index_bytes.decode("utf-8", errors="replace"))

    with tempfile.TemporaryDirectory(prefix="rscode-android-node-") as tmp_str:
        work_dir = pathlib.Path(tmp_str)
        node_ver, node_dir = fetch_and_extract(NODE_PACKAGE, pkgs, work_dir)
        node_src = node_dir / "data/data/com.termux/files/usr/bin/node"
        if not node_src.is_file():
            raise RuntimeError(f"bin/node missing inside {NODE_PACKAGE}")

        libnode_dst = jnilibs_dir / "libnode.so"
        shutil.copy2(node_src, libnode_dst)
        libnode_dst.chmod(0o755)
        verify_aarch64_elf(libnode_dst)
        patch_node_default_shell(libnode_dst)

        # Remove legacy nodejs-mobile wrapper if present in local checkout.
        legacy_runner = jnilibs_dir / "libnode_runner.so"
        if legacy_runner.exists():
            legacy_runner.unlink()

        # Pool all candidate shared libraries from Termux dependency packages.
        pool_dir = work_dir / "lib_pool"
        pool_dir.mkdir(parents=True, exist_ok=True)
        cert_pem_src: pathlib.Path | None = None
        for dep in DEP_PACKAGES:
            if dep not in pkgs:
                continue
            _, dep_dir = fetch_and_extract(dep, pkgs, work_dir)
            dep_lib = dep_dir / "data/data/com.termux/files/usr/lib"
            if dep_lib.is_dir():
                for entry in dep_lib.iterdir():
                    if entry.is_dir() and not entry.is_symlink():
                        continue
                    if not (entry.name.endswith(".so") or ".so." in entry.name):
                        continue
                    real = entry.resolve()
                    if real.is_file():
                        dst = pool_dir / entry.name
                        if not dst.exists():
                            shutil.copy2(real, dst)
            candidate_cert = dep_dir / "data/data/com.termux/files/usr/etc/tls/cert.pem"
            if candidate_cert.is_file():
                cert_pem_src = candidate_cert

        # Compute exact transitive DT_NEEDED closure starting from libnode.so.
        needed_libs: set[str] = set()
        queue: list[pathlib.Path] = [libnode_dst]
        visited: set[pathlib.Path] = set()
        while queue:
            cur = queue.pop(0)
            if cur in visited:
                continue
            visited.add(cur)
            for soname in read_needed(readelf, cur):
                if soname in BIONIC_LIBS:
                    continue
                needed_libs.add(soname)
                pooled = pool_dir / soname
                if not pooled.is_file():
                    raise RuntimeError(f"Unresolved DT_NEEDED library '{soname}' required by {cur.name}")
                queue.append(pooled)

        total_lib_bytes = 0
        print(f"=== Packaging {len(needed_libs)} transitive Node shared libraries ===")
        for soname in sorted(needed_libs):
            src = pool_dir / soname
            verify_aarch64_elf(src)
            dst = usr_lib_dir / soname
            shutil.copy2(src, dst)
            dst.chmod(0o644)
            sz = dst.stat().st_size
            total_lib_bytes += sz
            print(f"  usr/lib/{soname} ({sz // 1024} KB)")

        if cert_pem_src is not None:
            cert_dst = tls_dir / "cert.pem"
            shutil.copy2(cert_pem_src, cert_dst)
            print(f"  usr/etc/tls/cert.pem ({cert_dst.stat().st_size // 1024} KB)")
        else:
            print("  WARN: cert.pem not found in ca-certificates package", file=sys.stderr)

        # Record Node version in asset version stamp so upgrades always re-extract usr/lib.
        version_file = assets_app / "rscode-asset-version.txt"
        if version_file.is_file():
            stamp = version_file.read_text(encoding="utf-8").strip()
            version_file.write_text(f"{stamp}-node{node_ver}\n", encoding="utf-8")

        node_mb = libnode_dst.stat().st_size / (1024 * 1024)
        libs_mb = total_lib_bytes / (1024 * 1024)
        print(f"Done: libnode.so v{node_ver} ({node_mb:.1f} MB) + usr/lib ({libs_mb:.1f} MB)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
