#!/usr/bin/env python3
"""Install the Takt CLI and companion Codex skill for the current user."""

import fcntl
import json
import os
from pathlib import Path
import plistlib
import sys
import tempfile

CHECKOUT = (Path("scripts/takt"), Path("skills/takt-cli"))
BUNDLED = (Path("Contents/Resources/cli/takt"), Path("Contents/Resources/skills/takt-cli"))
BUNDLE_ID = "dev.takt.desktop"


def assets(root):
    # A release bundle is self-contained; a source checkout also works before packaging.
    if root.parts[-2:] == ("Contents", "Resources"):
        base = root.parents[1]
        return tuple(base / path for path in BUNDLED)
    for bundle in (root / "src-tauri/target/release/bundle/macos/Takt.app",
                   Path.home() / "Applications/Takt.app", Path("/Applications/Takt.app")):
        cli, skill = (bundle / path for path in BUNDLED)
        if (takt_bundle(bundle) and os.access(bundle / "Contents/MacOS/takt", os.X_OK)
                and cli.is_file() and os.access(cli, os.X_OK) and (skill / "SKILL.md").is_file()):
            return cli, skill
    return tuple(root / path for path in CHECKOUT)


def takt_project(path):
    try:
        config = json.loads((path / "src-tauri/tauri.conf.json").read_text())
        return isinstance(config, dict) and config.get("identifier") == BUNDLE_ID
    except (OSError, ValueError):
        return False


def takt_bundle(path):
    try:
        with (path / "Contents/Info.plist").open("rb") as info:
            config = plistlib.load(info)
        return isinstance(config, dict) and config.get("CFBundleIdentifier") == BUNDLE_ID
    except (OSError, ValueError, plistlib.InvalidFileException):
        return False


def managed_link(index, previous, root):
    old = previous[index]
    for layout in (BUNDLED, CHECKOUT):
        suffix = layout[index].parts
        if old.parts[-len(suffix):] != suffix:
            continue
        base = old.parents[len(suffix) - 1]
        if layout == CHECKOUT:
            if base == root or takt_project(base):
                return True
            # The original installer linked this exact pair before smartScheduler was renamed.
            legacy = Path.home() / "Documents/Git/smartScheduler"
            return not base.exists() and (base == legacy or
                    (root.parts[-2:] != ("Contents", "Resources") and base == root.with_name("smartScheduler")))
        if takt_bundle(base):
            return True
        # After moving an app, both dangling links still identify its old resource layout.
        return (not base.exists() and base.suffix == ".app" and
                previous == tuple(base / path for path in BUNDLED))
    return False


def install(root, bin_dir, skills_dir):
    sources = assets(root)
    cli, skill = sources
    if not cli.is_file() or not os.access(cli, os.X_OK):
        raise OSError(f"Missing executable: {cli}")
    if not (skill / "SKILL.md").is_file():
        raise OSError(f"Missing skill: {skill}")

    targets = (bin_dir / "takt", skills_dir / "takt-cli")
    bin_dir.mkdir(parents=True, exist_ok=True)
    # Serialize installers and validate both destinations before changing either link.
    lock = os.open(bin_dir, os.O_RDONLY)
    try:
        fcntl.flock(lock, fcntl.LOCK_EX)
        previous = tuple(Path(os.path.abspath(target.parent / target.readlink())) if target.is_symlink() else None
                         for target in targets)
        for i, target in enumerate(targets):
            if previous[i] is None:
                if target.exists():
                    raise FileExistsError(f"Path already in use: {target}")
            elif previous[i] != sources[i] and not managed_link(i, previous, root):
                raise FileExistsError(f"Path already in use: {target}")

        for source, target, old in zip(sources, targets, previous):
            if old == source:
                continue
            target.parent.mkdir(parents=True, exist_ok=True)
            if old is None:
                target.symlink_to(source)
                continue
            # Atomically replace an earlier Takt link so concurrent CLI calls stay usable.
            with tempfile.TemporaryDirectory(dir=target.parent) as stage:
                new_link = Path(stage) / "link"
                new_link.symlink_to(source)
                new_link.replace(target)
    finally:
        os.close(lock)

    for target in targets:
        print(target)


if __name__ == "__main__":
    try:
        root = Path(__file__).resolve().parents[1]
        codex_dir = Path(os.environ.get("CODEX_HOME") or Path.home() / ".codex")
        install(root, Path.home() / ".local/bin", codex_dir / "skills")
    except (OSError, RuntimeError) as error:
        sys.exit(f"Install failed: {error}")
