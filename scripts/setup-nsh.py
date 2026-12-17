"""Prepare project-local overrides for the pinned NSH 0.10.0 debug runtime.

The roving focus patch comes from longbridge/nsh@d71223dd1eb33e6971ecbdad321a1f7b1ad05f13.
Other patches keep control registration and native invalidations out of tracked
renders. No source under Cargo's or Native Shell's shared cache is edited.
"""
from hashlib import sha256
import json
import os
from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory
from urllib.request import urlopen

ROOT = Path(__file__).resolve().parents[1]
FIXES = ROOT / ".nsh/fixes"
CONFIG = ROOT / ".cargo/config.toml"
SETTING = 'paths = [".nsh/fixes/nsh-base", ".nsh/fixes/nsh-longbridge"]\n'
REV = "4b5e446fa9901750c9c475d2860ede3a1d526951"
CRATE = "nsh-base-0.10.0.crate"
FILES = {
    "nsh-base": {
        "src/roving.rs": "1995d31230e0faa42653972a8e79ec9d63799061beb9e9ad99240f6402c4eca4",
        "src/diff/controller.rs": "7575618063944c5e28cfd552b3d2fa50681791e72661332a786bcb9a6d2eb7fc",
        "src/editor/hooks.rs": "36e9ce36436ef54d600ca6d55baf1d17881324b540d652c1d5ba1863e1ca4c5b",
        "src/editor/controller.rs": "6994cebca2f67fa5c2b7add538023cfe77f1a2e9b7cdc5347cdcb656963faeac",
    },
    "nsh-longbridge": {
        "src/components/input_group.rs": "a09117226c1472741264e38bb82f7d2dab338ffb4e4ea46d7c7213aac910291b",
        "src/components/select.rs": "9ad58ac70dc4b57e2b0de567793453dcec744de2f836afee7e54f516b59ad523",
    },
}


def extract(stage, url, digest, cache=None):
    if cache:
        payload = cache.read_bytes()
    else:
        with urlopen(url, timeout=60) as response:
            payload = response.read()
    if sha256(payload).hexdigest() != digest:
        raise SystemExit("Unexpected archive checksum for " + url)
    subprocess.run(["tar", "-xzf", "-", "--strip-components=1"], cwd=stage,
                   input=payload, check=True)


def patch(stage, name, strip=1):
    path = ROOT / "scripts/patches" / (name + ".patch")
    subprocess.run(["patch", "-p" + str(strip), "-i", str(path)], cwd=stage, check=True)


def install(stage, name):
    if name == "nsh-base":
        cargo = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo"))
        extract(stage, "https://static.crates.io/crates/nsh-base/" + CRATE,
                "d5e582977347326a1ef67b09d8311a6fe4473e10c4163370d74d6add97eb5867",
                next((cargo / "registry/cache").glob("*/" + CRATE), None))
        patch(stage, "nsh-base-0.10.0-roving", 3)
    else:
        cache = Path.home() / ".nsh/nshms/github.com/longbridge/nsh-longbridge" / REV[:12]
        if cache.is_dir():
            for folder in ("src", "themes"):
                shutil.copytree(cache / folder, stage / folder)
            for file in ("Cargo.toml", "LICENSE"):
                shutil.copyfile(cache / file, stage / file)
        else:
            extract(stage, "https://codeload.github.com/longbridge/nsh-longbridge/tar.gz/" + REV,
                    "a40a40e29723ff74e83587d5e272a22505d0a63d0ff39dfbdad6475586d94a56")
    patch(stage, name + "-controls")


def verify(folder, name):
    for file, digest in FILES[name].items():
        if not (folder / file).is_file() or sha256((folder / file).read_bytes()).hexdigest() != digest:
            raise SystemExit("Check generated override at " + str(folder / file))


def prepare():
    packages = json.loads((ROOT / "nsh.lock").read_text())["packages"]
    if not any(p["name"] == "nsh-longbridge" and p.get("commit") == REV for p in packages):
        raise SystemExit("Recheck the Longbridge patches after changing nsh.lock")
    if CONFIG.with_suffix("").exists() or (CONFIG.exists() and CONFIG.read_text() != SETTING):
        raise SystemExit("Existing local Cargo config, refusing to overwrite " + str(CONFIG))
    FIXES.mkdir(parents=True, exist_ok=True)
    changed = not CONFIG.exists()
    for name in FILES:
        folder = FIXES / name
        if not folder.exists():
            with TemporaryDirectory(dir=FIXES) as tmp:
                stage = Path(tmp)
                install(stage, name)
                verify(stage, name)
                stage.rename(folder)
                changed = True
        verify(folder, name)
    if not CONFIG.exists():
        CONFIG.parent.mkdir(exist_ok=True)
        with CONFIG.open("x") as stream:
            stream.write(SETTING)
    if changed:
        # NSH memoizes runner builds separately from Cargo's dependency graph.
        for marker in (ROOT / ".nsh/rust/.built").glob("*-test.json"):
            marker.unlink()


if __name__ == "__main__":
    prepare()
