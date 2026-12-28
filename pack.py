"""Build the installable YaJarvis package and a clean source archive."""
from pathlib import Path
import hashlib
import json
import os
import subprocess
import zipfile
import xml.etree.ElementTree as ET

ROOT = Path(__file__).resolve().parent
os.chdir(ROOT)
TARGET = "aarch64-unknown-linux-musl"
OUT = ROOT / "dist"
OUT.mkdir(exist_ok=True)
env = os.environ.copy()
env.setdefault("CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER", "rust-lld")
# Rust panic locations can embed the absolute path to the Cargo registry.
prefixes = [(ROOT, "/src/plum-lights"),
            (Path(env.get("CARGO_HOME", Path.home() / ".cargo")).resolve(), "/cargo"),
            (Path.home(), "/home/build")]
env["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join(
    f"--remap-path-prefix={src}={dest}" for src, dest in prefixes
)
subprocess.run(["cargo", "build", "--release", "--locked", "--target", TARGET, "--bin", "plum-lights"], env=env, check=True)
meta = json.loads(subprocess.check_output(["cargo", "metadata", "--locked", "--format-version", "1",
                                           "--filter-platform", TARGET], env=env))
manifest = json.loads(Path("plugin.json").read_bytes())
main = manifest["main"]
binary = (Path(meta["target_directory"]) / TARGET / "release" / main).read_bytes()
assert binary.startswith(b"\x7fELF\x02\x01") and int.from_bytes(binary[18:20], "little") == 183
assert manifest["version"] == next(p["version"] for p in meta["packages"] if p["id"] == meta["resolve"]["root"])
assert manifest["id"] == "plum-lights" and manifest["arch"] == "arm64"
assert ET.parse(manifest["icon"]).getroot().tag.endswith("svg")
notices = []
for p in sorted(meta["packages"], key=lambda p: p["name"]):
    if p["source"] is None:
        continue
    license_text = (Path(p["manifest_path"]).parent / "LICENSE-MIT").read_text(encoding="utf-8")
    notices.append(f'{p["name"]} {p["version"]}\n{license_text}')
runtime = {name: Path(name).read_bytes() for name in ("plugin.json", "icon.svg", "palette.html")}
runtime[main] = binary
runtime["THIRD-PARTY.txt"] = "\n\n".join(notices).encode("utf-8")
source = {k: v for k, v in runtime.items() if k != main}
for f in [Path(n) for n in ("Cargo.toml", "Cargo.lock", "README.md", "CHANGELOG.md", "pack.py")] + sorted(Path("src").glob("*.rs")):
    source[f.as_posix()] = f.read_bytes()

def make(name, items):
    path = OUT / name
    with zipfile.ZipFile(path, "w") as z:
        for key, data in items.items():
            entry = zipfile.ZipInfo(key)
            entry.create_system = 3
            entry.external_attr = (0o100755 if key == main else 0o100644) << 16
            z.writestr(entry, data, compress_type=zipfile.ZIP_DEFLATED, compresslevel=9)
    with zipfile.ZipFile(path) as z:
        assert z.testzip() is None and set(z.namelist()) == set(items)
        assert all(z.read(k) == v for k, v in items.items())
        for src, _ in prefixes:
            for value in (str(src), src.as_posix()):
                assert not any(value.encode() in data for data in items.values()), "Local path in archive"
    print(name, path.stat().st_size, "bytes")
    return hashlib.sha256(path.read_bytes()).hexdigest() + "  " + name

installer = f"{main}-v{manifest['version']}-arm64.zip"
hashes = [make(installer, runtime), make("plum-lights-source.zip", source)]
(OUT / "SHA256SUMS.txt").write_text("\n".join(hashes) + "\n", encoding="ascii")
print("ELF SHA256", hashlib.sha256(binary).hexdigest())
