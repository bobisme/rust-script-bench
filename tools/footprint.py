#!/usr/bin/env python3
"""Report the build graph and release footprint of one or more adapters."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys


HARNESS = {"anyhow", "script-bench"}
NON_DEV = {None, "build"}


def command(*args):
    return subprocess.check_output(args, text=True).strip()


def dependencies(metadata):
    packages = {package["id"]: package for package in metadata["packages"]}
    nodes = {node["id"]: node for node in metadata["resolve"]["nodes"]}
    adapter = metadata["resolve"]["root"]
    direct = nodes[adapter]["deps"]

    def kinds(dep):
        return {item["kind"] for item in dep["dep_kinds"]}

    def closure(roots, allowed):
        seen = set()
        pending = list(roots)
        while pending:
            package = pending.pop()
            if package not in seen:
                seen.add(package)
                pending.extend(dep["pkg"] for dep in nodes[package]["deps"] if kinds(dep) & allowed)
        return seen

    common = [dep["pkg"] for dep in direct if packages[dep["pkg"]]["name"] in HARNESS]
    extra = [dep for dep in direct if packages[dep["pkg"]]["name"] not in HARNESS]
    normal = closure((dep["pkg"] for dep in extra if None in kinds(dep)), {None})
    normal -= closure(common, {None})
    full = closure((dep["pkg"] for dep in extra if NON_DEV & kinds(dep)), NON_DEV)
    full -= closure(common, NON_DEV)
    build_only = full - normal

    def label(package):
        data = packages[package]
        return f"{data['name']}@{data['version']}"

    def crate_archive(package):
        data = packages[package]
        if not (data["source"] or "").startswith("registry+"):
            return None
        directory = Path(data["manifest_path"]).parent
        name = f"{data['name']}-{data['version']}.crate"
        return directory.parents[2] / "cache" / directory.parent.name / name

    archives = {}
    missing = []
    for package in sorted(normal | build_only, key=label):
        archive = crate_archive(package)
        if archive is None or not archive.is_file():
            missing.append(label(package))
        else:
            archives[label(package)] = archive.stat().st_size

    return {
        "direct_normal": sorted(label(dep["pkg"]) for dep in extra if None in kinds(dep)),
        "direct_build": sorted(label(dep["pkg"]) for dep in extra if "build" in kinds(dep)),
        "normal": sorted(map(label, normal)),
        "build_only": sorted(map(label, build_only)),
        "crate_archive_bytes": sum(archives.values()),
        "missing_crate_archives": missing,
    }


def release_binary(manifest, package):
    output = command("cargo", "build", "--quiet", "--release", "--locked", "--manifest-path", str(manifest),
                     "--message-format=json-render-diagnostics")
    for line in output.splitlines():
        message = json.loads(line)
        if message.get("package_id") == package and message.get("executable"):
            return Path(message["executable"])
    raise ValueError(f"no release executable found for {manifest}")


def shared_libraries(binary):
    result = subprocess.run(
        ["ldd", str(binary)], capture_output=True, text=True, check=False,
        env={**os.environ, "LC_ALL": "C"},
    )
    if result.returncode:
        diagnostics = f"{result.stdout}\n{result.stderr}"
        if "not a dynamic executable" in diagnostics or "statically linked" in diagnostics:
            return []
        raise ValueError(diagnostics.strip())

    resolved = set()
    for line in result.stdout.splitlines():
        candidate = line.split("=>", 1)[-1].split(" (", 1)[0].strip()
        if candidate == "not found":
            raise ValueError(f"unresolved shared library: {line.strip()}")
        if candidate.startswith("/"):
            resolved.add(Path(candidate).resolve())
    return [file_size(path) for path in sorted(resolved)]


def file_size(path):
    return {"path": str(path), "bytes": path.stat().st_size}


def file_tree(path):
    if not path.is_dir():
        raise ValueError(f"missing native dependency directory: {path}")
    files = {file.resolve() for file in path.rglob("*") if file.is_file()}
    return {"path": str(path), "bytes": sum(file.stat().st_size for file in files), "files": len(files)}


def native_assets(engine):
    if engine == "chez":
        directory = Path(os.environ["CHEZ_SCHEME_DIR"]).resolve()
        runtime = [file_size(directory / name) for name in ("petite.boot", "scheme.boot")]
        build = [file_size(directory / name) for name in ("scheme.h", "libkernel.a")]
        return runtime, build
    if engine == "guile":
        data = Path(command("pkg-config", "--variable=pkgdatadir", "guile-3.0"))
        lib = Path(command("pkg-config", "--variable=libdir", "guile-3.0"))
        include = Path(command("pkg-config", "--variable=pkgincludedir", "guile-3.0"))
        runtime = [file_tree(data / "3.0")]
        compiled = lib / "guile/3.0/ccache"
        if compiled.is_dir():
            runtime.append(file_tree(compiled))
        return runtime, [file_tree(include)]
    return [], []


def adapter_source(root, manifest, engine):
    directory = manifest.parent
    paths = list((directory / "src").rglob("*.rs"))
    paths.extend(path for path in directory.iterdir() if path.suffix in {".rs", ".c", ".h"})
    if engine == "luajit":
        paths.append(root / "engines/lua/src/adapter.rs")
    if engine in {"guile", "chez"}:
        paths.extend(root / "engines" / f"native-scheme.{ext}" for ext in ("rs", "h"))
    return {
        str(path.relative_to(root)): sum(bool(line.strip()) for line in path.read_text().splitlines())
        for path in sorted(paths)
    }


def measure(root, host, rustc, engine):
    directory = "scheme" if engine == "steel" else engine
    manifest = root / "engines" / directory / "Cargo.toml"
    lockfile = manifest.with_name("Cargo.lock")
    metadata = json.loads(command("cargo", "metadata", "--locked", "--format-version", "1",
                                  "--filter-platform", host, "--manifest-path", str(manifest)))
    binary = release_binary(manifest, metadata["resolve"]["root"])
    runtime_files, build_files = native_assets(engine)
    return {
        "adapter": engine,
        "target": host,
        "rustc": rustc,
        "profile": "release",
        "lockfile": str(lockfile.relative_to(root)),
        "lockfile_sha256": hashlib.sha256(lockfile.read_bytes()).hexdigest(),
        "cargo": dependencies(metadata),
        "release_binary": file_size(binary),
        "shared_libraries": shared_libraries(binary),
        "runtime_support": runtime_files,
        "external_build_files": build_files,
        "adapter_source_nonblank_lines": adapter_source(root, manifest, engine),
    }


def mib(size):
    return f"{size / 2**20:.2f}"


def print_row(report):
    cargo = report["cargo"]
    archives = mib(cargo["crate_archive_bytes"])
    if cargo["missing_crate_archives"]:
        archives += "*"
    print(
        f"{report['adapter']:10} {len(cargo['normal']):7} {len(cargo['build_only']):7}"
        f" {archives:>11} {mib(report['release_binary']['bytes']):>11}"
        f" {mib(sum(f['bytes'] for f in report['runtime_support'])):>11}"
        f" {mib(sum(f['bytes'] for f in report['shared_libraries'])):>11}"
        f" {sum(report['adapter_source_nonblank_lines'].values()):9}"
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, required=True, help=argparse.SUPPRESS)
    parser.add_argument("--json", action="store_true", help="emit one JSON object per adapter")
    parser.add_argument("engines", nargs="+", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if not sys.platform.startswith("linux"):
        parser.error("footprint currently needs the Linux dynamic linker report from ldd")

    version = command("rustc", "-vV").splitlines()
    host = next(line.removeprefix("host: ") for line in version if line.startswith("host: "))
    if not args.json:
        print("Adapter     Normal   Build  Crates MiB     Exe MiB    Data MiB    Libs MiB     Lines")
    failed = missing = False
    for engine in args.engines:
        try:
            report = measure(args.root, host, version[0], engine)
        except (OSError, KeyError, ValueError, subprocess.CalledProcessError) as error:
            print(f"Footprint failed for {engine}: {error}", file=sys.stderr)
            failed = True
            continue
        missing |= bool(report["cargo"]["missing_crate_archives"])
        if args.json:
            print(json.dumps(report))
        else:
            print_row(report)
    if missing and not args.json:
        print("* Archive total is partial. See --json for the missing archives.")
    return int(failed)


if __name__ == "__main__":
    sys.exit(main())
