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
SETTING = 'paths = [".nsh/fixes/nsh-base", ".nsh/fixes/nsh-testing", ".nsh/fixes/nsh-longbridge"]\n'
PREVIOUS_SETTINGS = {
    'paths = [".nsh/fixes/nsh-base", ".nsh/fixes/nsh-longbridge"]\n',
}
REV = "4b5e446fa9901750c9c475d2860ede3a1d526951"
CRATES = {
    "nsh-base": (
        "nsh-base-0.10.0.crate",
        "d5e582977347326a1ef67b09d8311a6fe4473e10c4163370d74d6add97eb5867",
    ),
    # nsh-dev 0.10.1 added TestStep::PressButton, which breaks exhaustive
    # matching in nsh-testing =0.10.0 when Cargo resolves 0.10.x.
    "nsh-testing": (
        "nsh-testing-0.10.0.crate",
        "e93c640a505f83cb7af6afeee7329da714c4e863763924937fe7eecba587e811",
    ),
}
FILES = {
    "nsh-base": {
        "src/roving.rs": "1995d31230e0faa42653972a8e79ec9d63799061beb9e9ad99240f6402c4eca4",
        "src/diff/controller.rs": "7575618063944c5e28cfd552b3d2fa50681791e72661332a786bcb9a6d2eb7fc",
        "src/editor/hooks.rs": "36e9ce36436ef54d600ca6d55baf1d17881324b540d652c1d5ba1863e1ca4c5b",
        "src/editor/controller.rs": "6994cebca2f67fa5c2b7add538023cfe77f1a2e9b7cdc5347cdcb656963faeac",
    },
    "nsh-testing": {
        "src/agent.rs": "61906ecf9f5af2ce2b206d7e0d02986c6a7bb30aad9a436a9f7908ecd1417d54",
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
    if name in CRATES:
        crate, digest = CRATES[name]
        cargo = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo"))
        extract(stage, f"https://static.crates.io/crates/{name}/{crate}",
                digest,
                next((cargo / "registry/cache").glob("*/" + crate), None))
        if name == "nsh-base":
            patch(stage, "nsh-base-0.10.0-roving", 3)
            patch(stage, "nsh-base-controls")
        elif name == "nsh-testing":
            patch(stage, "nsh-testing-0.10.0-compat")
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
    import sys

    force = "--force" in sys.argv[1:]
    packages = json.loads((ROOT / "nsh.lock").read_text())["packages"]
    if not any(p["name"] == "nsh-longbridge" and p.get("commit") == REV for p in packages):
        raise SystemExit("Recheck the Longbridge patches after changing nsh.lock")
    current = CONFIG.read_text() if CONFIG.exists() else None
    if CONFIG.with_suffix("").exists() or (
        not force and current is not None and current != SETTING and current not in PREVIOUS_SETTINGS
    ):
        raise SystemExit(
            f"Existing local Cargo config at {CONFIG}. Re-run with --force to replace, "
            f"or manually add:\n  {SETTING.strip()}"
        )
    FIXES.mkdir(parents=True, exist_ok=True)
    changed = current != SETTING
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
    if current != SETTING:
        CONFIG.parent.mkdir(exist_ok=True)
        CONFIG.write_text(SETTING)
    if changed:
        # NSH memoizes runner builds separately from Cargo's dependency graph.
        for marker in (ROOT / ".nsh/rust/.built").glob("*-test.json"):
            marker.unlink()


if __name__ == "__main__":
    prepare()
