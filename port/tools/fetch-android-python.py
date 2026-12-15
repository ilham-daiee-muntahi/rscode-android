#!/usr/bin/env python3
"""Fetch Termux ARM64 Bionic Python 3 + pip + ensurepip wheels and shared libs for Android.

Modeled on port/tools/fetch-android-node.py and VSCodroid's download-python.sh:
- Fetches Termux aarch64 Packages index and verifies each .deb SHA256.
- Installs bin/python<X.Y> as jniLibs/arm64-v8a/libpython.so (standalone PIE ELF).
- Installs libpython<X.Y>.so into assets/app/usr/lib/libpython<X.Y>.so.
- Installs stdlib python<X.Y> + site-packages (pip) + ensurepip/_bundled into
  assets/app/usr/lib/python<X.Y>/, stripping tests/pycache/idle/turtle.
- Patches subprocess.py default shell from /data/data/com.termux/files/usr/bin/sh
  to /system/bin/sh (fail-closed if any Termux shell path remains).
- Computes exact transitive DT_NEEDED closure across libpython.so, libpython<X.Y>.so,
  and stdlib/lib-dynload *.so, copying missing non-Bionic libs into assets/app/usr/lib/
  without wiping Node 24's libs already there.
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

DEP_PACKAGES = (
    "libffi",
    "libbz2",
    "liblzma",
    "libsqlite",
    "libcrypt",
    "libexpat",
    "gdbm",
    "ncurses",
    "ncurses-ui-libs",
    "readline",
    "zstd",
    "zlib",
    "openssl",
    "openssl3",
    "libandroid-posix-semaphore",
    "libandroid-support",
    "libc++",
)

BIONIC_LIBS = frozenset({
    "libc.so",
    "libm.so",
    "libdl.so",
    "liblog.so",
    "libandroid.so",
    "libz.so",
})

TERMUX_SH = "/data/data/com.termux/files/usr/bin/sh"
SUBPROCESS_OLD = f"unix_shell = ('{TERMUX_SH}')"
SUBPROCESS_NEW = "unix_shell = ('/system/bin/sh')"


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


def strip_stdlib(stdlib_dir: pathlib.Path) -> None:
    for root, dirs, files in os.walk(stdlib_dir, topdown=True):
        root_path = pathlib.Path(root)
        keep_dirs = []
        for d in dirs:
            if d in ("test", "tests", "__pycache__", "idlelib", "turtledemo"):
                shutil.rmtree(root_path / d, ignore_errors=True)
            else:
                keep_dirs.append(d)
        dirs[:] = keep_dirs
        for f in files:
            if f.endswith(".pyc"):
                (root_path / f).unlink(missing_ok=True)
    turtle = stdlib_dir / "turtle.py"
    if turtle.exists():
        turtle.unlink()


def patch_subprocess_shell(stdlib_dir: pathlib.Path) -> None:
    subproc = stdlib_dir / "subprocess.py"
    if not subproc.is_file():
        raise RuntimeError(f"Missing {subproc}")
    text = subproc.read_text(encoding="utf-8")
    if SUBPROCESS_OLD in text:
        text = text.replace(SUBPROCESS_OLD, SUBPROCESS_NEW)
        subproc.write_text(text, encoding="utf-8")
    elif SUBPROCESS_NEW not in text:
        raise RuntimeError(f"Expected shell assignment not found in {subproc}")
    if TERMUX_SH in subproc.read_text(encoding="utf-8"):
        raise RuntimeError(f"Termux shell path still present in {subproc}")
    print("  subprocess.py: patched default shell -> /system/bin/sh")


def main() -> int:
    root = pathlib.Path(__file__).resolve().parents[2]
    jnilibs_dir = root / "android/app/src/main/jniLibs/arm64-v8a"
    assets_app = root / "android/app/src/main/assets/app"
    usr_lib_dir = assets_app / "usr/lib"

    readelf = find_readelf()
    jnilibs_dir.mkdir(parents=True, exist_ok=True)
    usr_lib_dir.mkdir(parents=True, exist_ok=True)

    print("=== Fetching Termux python + pip + ensurepip (aarch64 Bionic) ===")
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

    with tempfile.TemporaryDirectory(prefix="rscode-android-python-") as tmp_str:
        work_dir = pathlib.Path(tmp_str)
        py_ver, py_dir = fetch_and_extract("python", pkgs, work_dir)
        m = re.match(r"^(\d+\.\d+)", py_ver)
        if not m:
            raise RuntimeError(f"Cannot parse major.minor from python version '{py_ver}'")
        py_mm = m.group(1)

        _, pip_dir = fetch_and_extract("python-pip", pkgs, work_dir)
        ensurepip_dir = None
        if "python-ensurepip-wheels" in pkgs:
            _, ensurepip_dir = fetch_and_extract("python-ensurepip-wheels", pkgs, work_dir)

        termux_usr = py_dir / "data/data/com.termux/files/usr"
        py_bin_src = termux_usr / f"bin/python{py_mm}"
        if not py_bin_src.is_file():
            raise RuntimeError(f"bin/python{py_mm} missing inside python package")

        libpython_dst = jnilibs_dir / "libpython.so"
        shutil.copy2(py_bin_src, libpython_dst)
        libpython_dst.chmod(0o755)
        verify_aarch64_elf(libpython_dst)

        # Place runtime shared library libpython<X.Y>.so into assets/app/usr/lib/
        for stale in usr_lib_dir.glob("libpython3.*.so"):
            if stale.name != f"libpython{py_mm}.so":
                stale.unlink()
        py_rt_unver = termux_usr / f"lib/libpython{py_mm}.so"
        py_rt_ver = termux_usr / f"lib/libpython{py_mm}.so.1.0"
        py_rt_src = py_rt_unver if py_rt_unver.exists() else py_rt_ver
        if not py_rt_src.exists():
            raise RuntimeError(f"libpython{py_mm}.so(.1.0) missing in python package")
        py_rt_dst = usr_lib_dir / f"libpython{py_mm}.so"
        shutil.copy2(py_rt_src.resolve(), py_rt_dst)
        py_rt_dst.chmod(0o644)
        verify_aarch64_elf(py_rt_dst)

        # Place stdlib python<X.Y>
        for stale_dir in usr_lib_dir.glob("python3.*"):
            if stale_dir.is_dir() and stale_dir.name != f"python{py_mm}":
                shutil.rmtree(stale_dir)
        stdlib_src = termux_usr / f"lib/python{py_mm}"
        if not stdlib_src.is_dir():
            raise RuntimeError(f"Stdlib directory missing: {stdlib_src}")
        stdlib_dst = usr_lib_dir / f"python{py_mm}"
        if stdlib_dst.exists():
            shutil.rmtree(stdlib_dst)
        shutil.copytree(stdlib_src, stdlib_dst, symlinks=False, ignore_dangling_symlinks=True)

        # Merge python-pip site-packages
        pip_site = pip_dir / f"data/data/com.termux/files/usr/lib/python{py_mm}/site-packages"
        if pip_site.is_dir():
            dst_site = stdlib_dst / "site-packages"
            dst_site.mkdir(parents=True, exist_ok=True)
            shutil.copytree(pip_site, dst_site, dirs_exist_ok=True, symlinks=False, ignore_dangling_symlinks=True)
            # Termux python-pip symlinks certifi/cacert.pem to /data/data/com.termux/.../cert.pem;
            # replace with our bundled cert.pem so pip HTTPS works offline/in-sandbox.
            bundled_cert = assets_app / "usr/etc/tls/cert.pem"
            certifi_pem = dst_site / "pip/_vendor/certifi/cacert.pem"
            if bundled_cert.is_file() and certifi_pem.parent.is_dir():
                if certifi_pem.exists() or certifi_pem.is_symlink():
                    certifi_pem.unlink()
                shutil.copy2(bundled_cert, certifi_pem)
            print("  Merged python-pip site-packages")

        # Merge python-ensurepip-wheels (*.whl into ensurepip/_bundled)
        if ensurepip_dir is not None:
            wheels = list(ensurepip_dir.rglob("*.whl"))
            if wheels:
                bundled_dst = stdlib_dst / "ensurepip/_bundled"
                bundled_dst.mkdir(parents=True, exist_ok=True)
                for whl in wheels:
                    shutil.copy2(whl, bundled_dst / whl.name)
                print(f"  Merged {len(wheels)} ensurepip wheel(s)")

        strip_stdlib(stdlib_dst)
        patch_subprocess_shell(stdlib_dst)

        # Pool all candidate shared libraries from Termux dependency packages.
        pool_dir = work_dir / "lib_pool"
        pool_dir.mkdir(parents=True, exist_ok=True)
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

        # Compute exact transitive DT_NEEDED closure across libpython.so, libpython<X.Y>.so, and stdlib *.so.
        roots: list[pathlib.Path] = [libpython_dst, py_rt_dst]
        for so in sorted(stdlib_dst.rglob("*.so")):
            verify_aarch64_elf(so)
            roots.append(so)

        needed_libs: set[str] = set()
        queue: list[pathlib.Path] = list(roots)
        visited: set[pathlib.Path] = set()
        already_in_usr_lib = {p.name for p in usr_lib_dir.iterdir() if p.is_file()}

        while queue:
            cur = queue.pop(0)
            if cur in visited:
                continue
            visited.add(cur)
            for soname in read_needed(readelf, cur):
                if soname in BIONIC_LIBS or soname == py_rt_dst.name:
                    continue
                needed_libs.add(soname)
                existing = usr_lib_dir / soname
                if existing.is_file():
                    queue.append(existing)
                    continue
                pooled = pool_dir / soname
                if not pooled.is_file():
                    raise RuntimeError(f"Unresolved DT_NEEDED library '{soname}' required by {cur.name}")
                queue.append(pooled)

        copied_count = 0
        for soname in sorted(needed_libs):
            dst = usr_lib_dir / soname
            if soname in already_in_usr_lib and dst.is_file():
                continue
            src = pool_dir / soname
            verify_aarch64_elf(src)
            shutil.copy2(src, dst)
            dst.chmod(0o644)
            copied_count += 1
            print(f"  + usr/lib/{soname} ({dst.stat().st_size // 1024} KB)")

        print(f"=== Python {py_ver} packaged: {len(roots)} ELF roots, {copied_count} new shared libs ===")

        version_file = assets_app / "rscode-asset-version.txt"
        if version_file.is_file():
            stamp = version_file.read_text(encoding="utf-8").strip()
            version_file.write_text(f"{stamp}-py{py_ver}\n", encoding="utf-8")

    return 0


if __name__ == "__main__":
    sys.exit(main())
