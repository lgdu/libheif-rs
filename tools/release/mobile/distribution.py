#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Create the mobile source and example downloads from a clean, prepared checkout."""
import argparse
import gzip
import hashlib
import io
import json
from pathlib import Path
import subprocess
import tarfile
import tomllib
import zipfile

HERE = Path(__file__).resolve().parent


def git(*args):
    return subprocess.check_output(["git", "-C", HERE, *args], text=True).strip()


def checked_files(manifest, folder):
    for line in manifest.read_text().splitlines():
        expected, name = line.split()
        data = (folder / name).read_bytes()
        if hashlib.sha256(data).hexdigest() != expected:
            raise ValueError(f"Bad digest for {name}")
        yield name, data


def bundle(work, download, out, candidate=False):
    if git("status", "--porcelain", "--", "."):
        raise ValueError("Commit the mobile SDK changes before archiving")
    checkout = Path(git("rev-parse", "--show-toplevel"))
    rev = git("rev-parse", "HEAD")
    core = (work / "COMMIT").read_text().strip()
    version = (work / "VERSION").read_text().strip()
    if candidate:
        manifest = tomllib.loads(git("show", "HEAD:Cargo.toml"))
        if core != rev or version != manifest["workspace"]["package"]["version"]:
            raise ValueError("Candidate must match the build checkout")
    elif (version != "0.2.0" or core != git("rev-parse", "v0.2.0^{commit}")
          or core != "01c85ceff4198390a5a6677d9bde9c36bb3ab548"):
        raise ValueError("Unexpected core revision")
    sdk = f"libheif-rs-{version}"
    paths = git("ls-files", "--", ".").splitlines()
    if not {"prepare.sh", "README.md", "android/example/build.gradle", "ios/HeifReader.swift"} <= set(paths):
        raise ValueError("Missing SDK source files")
    files = {name: (HERE / name).read_bytes() for name in paths}
    for name in ("COPYING", "LICENSE"):
        files[name] = (checkout / name).read_bytes()
    files["COMMIT"] = (core+"\n").encode()
    files["VERSION"] = (version+"\n").encode()
    if candidate:
        # Recreate the exact core input, without a tag or a published source URL.
        body = subprocess.check_output(["git", "-C", checkout, "archive", "--format=tar",
                                        f"--prefix={sdk}/", core])
        source = f"{sdk}-source.tar.gz"
        packed = (download / source).read_bytes()
        if gzip.decompress(packed) != body:
            raise ValueError("Source archive differs from git archive")
        files["core.sha256"] = f"{hashlib.sha256(packed).hexdigest()}  {source}\n".encode()
        files["NOTICE.txt"] = (work / "notices/NOTICE.txt").read_bytes()
    files["BUILD_REVISION"] = (rev+"\n").encode()
    for platform in ("ios", "android"):
        path = checkout / ".github/workflows" / f"mobile-{platform}.yml"
        files["workflows/"+path.name] = path.read_bytes()
    out.mkdir(parents=True, exist_ok=True)
    prefix = sdk + "-mobile-examples"
    with zipfile.ZipFile(out / (prefix+".zip"), "w") as z:
        for name, data in sorted(files.items()):
            if name.startswith("android/example/") or name in (
                "ios/HeifReader.swift", "ios/Smoke.swift", "NOTICE.txt", "README.md", "README.zh-CN.md",
                "COMMIT", "BUILD_REVISION", "VERSION", "LICENSE", "COPYING", "roundtrip.c"):
                info = zipfile.ZipInfo(f"{prefix}/{name}")
                info.external_attr = 0o100644 << 16
                z.writestr(info, data, compress_type=zipfile.ZIP_DEFLATED)
    inputs = {source: packed} if candidate else dict(checked_files(HERE / "core.sha256", download))
    for name, data in checked_files(HERE / "inputs.sha256", work / "cache"):
        inputs["cache/"+name] = data
    vendor = work / "vendor"
    lock = tomllib.loads((work / sdk / "Cargo.lock").read_text())
    expected = {p["name"]+"-"+p["version"]: p for p in lock["package"] if "source" in p}
    if set(expected) != {p.name for p in vendor.iterdir()}:
        raise ValueError("Mismatched Cargo vendor tree")
    for name, meta in expected.items():
        folder = vendor / name
        checks = json.loads((folder / ".cargo-checksum.json").read_text())
        if checks["package"] != meta.get("checksum"):
            raise ValueError("Package checksum mismatch")
        for path in folder.rglob("*"):
            if path.is_symlink():
                raise ValueError("Unexpected symlink")
            if path.is_file():
                data = path.read_bytes()
                rel = path.relative_to(folder).as_posix()
                if rel != ".cargo-checksum.json" and checks["files"].get(rel) != hashlib.sha256(data).hexdigest():
                    raise ValueError(f"Untracked or modified source {name}/{rel}")
                inputs["vendor/"+name+"/"+rel] = data
        if not all((folder / f).is_file() for f in checks["files"]):
            raise ValueError("Incomplete Cargo sources")
    config = (work / "wrapper/.cargo/config.toml").read_text().replace(str(vendor), "../vendor")
    if tomllib.loads(config)["source"]["vendored-sources"]["directory"] != "../vendor":
        raise ValueError("Cargo configuration is not relocatable")
    inputs["config.toml"] = config.encode()
    inputs["SHA256SUMS"] = "".join(
        f"{hashlib.sha256(data).hexdigest()}  {name}\n" for name, data in sorted(inputs.items())
    ).encode()
    files.update({"offline/"+name: data for name, data in inputs.items()})
    prefix = sdk + "-mobile-source"
    with (out / (prefix + ".tar.gz")).open("wb") as raw, gzip.GzipFile(
        fileobj=raw, filename="", mode="wb", mtime=0
    ) as gz, tarfile.open(fileobj=gz, mode="w") as tar:
        for name, data in sorted(files.items()):
            info = tarfile.TarInfo(f"{prefix}/{name}")
            info.mode = 0o755 if name.endswith(".sh") else 0o644
            info.size = len(data)
            tar.addfile(info, io.BytesIO(data))
    print(f"Mobile sources for {core}, build {rev}, {len(files)} files")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--candidate", action="store_true", help="require one committed checkout for core and scripts")
    for name in ("work", "download", "out"):
        parser.add_argument(name, type=Path)
    args = parser.parse_args()
    bundle(args.work.resolve(), args.download.resolve(), args.out.resolve(), args.candidate)
