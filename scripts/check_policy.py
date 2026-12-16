#!/usr/bin/env python3
"""Verify ARCcode Phase 0+ workspace invariants against DECISIONS.md (ADR-003).

Checks:
1. Root Cargo.toml declares MSRV >= 1.91.
2. Root [workspace.dependencies] contains only internal crates and the closed
   ADR-003 external dependency allowlist with exact approved versions.
3. `cargo metadata --format-version 1 --locked` confirms workspace crate
   dependencies stay within the allowlist and `arccode-core` depends solely on
   `serde` and `serde_json`.
4. `cargo tree -e normal -p arccode-core --locked` contains 0 forbidden crates.
5. `crates/arccode-core/src/**/*.rs` contains 0 references to `std::fs`,
   `std::net`, `std::process`, or `std::env`.
"""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

INTERNAL_CRATES = {
    "arccode-core",
    "arccode-runtime",
    "arccode-storage",
    "arccode-voice",
    "arccode-ui",
    "arccode-daemon",
}

ALLOWED_EXTERNAL_CRATES: dict[str, str] = {
    "iced": "0.14.0",
    "tokio": "1.54.2",
    "reqwest": "0.13.5",
    "axum": "0.8.9",
    "serde": "1.0.230",
    "serde_json": "1.0.157",
    "rusqlite": "0.44.0",
    "rmcp": "3.15.0",
    "portable-pty": "0.9.0",
    "alacritty_terminal": "0.26.0",
    "notify": "9.0.0",
    "gix": "0.70.0",
    "tiktoken-rs": "0.12.1",
    "keyring": "4.2.0",
    "notify-rust": "4.19.0",
    "directories": "6.0.0",
    "windows-sys": "0.101.0",
    "libc": "0.2.191",
    "cpal": "0.18.2",
    "nnnoiseless": "0.5.2",
}

FORBIDDEN_IN_CORE = sorted(set(ALLOWED_EXTERNAL_CRATES) - {"serde", "serde_json"})
FORBIDDEN_STD_IO_MODULES = ("std::fs", "std::net", "std::process", "std::env")


def parse_semver_tuple(raw: str) -> tuple[int, ...]:
    parts = [int(p) for p in raw.strip().split(".")]
    while len(parts) < 2:
        parts.append(0)
    return tuple(parts)


def load_root_toml() -> dict:
    cargo_toml = ROOT / "Cargo.toml"
    text = cargo_toml.read_text(encoding="utf-8")
    try:
        import tomllib  # Python 3.11+

        return tomllib.loads(text)
    except ModuleNotFoundError:
        return parse_root_cargo_toml_fallback(text)


def parse_root_cargo_toml_fallback(text: str) -> dict:
    """Minimal fallback parser for environments running Python < 3.11."""
    section = ""
    rust_version = ""
    ws_deps: dict[str, object] = {}

    for raw_line in text.splitlines():
        line = raw_line.split("#", 1)[0].strip()
        if not line:
            continue
        if line.startswith("[") and line.endswith("]"):
            section = line[1:-1].strip()
            continue
        if "=" not in line:
            continue
        key, val = [part.strip() for part in line.split("=", 1)]
        if section == "workspace.package" and key == "rust-version":
            rust_version = val.strip('"').strip("'")
        elif section == "workspace.dependencies":
            if val.startswith("{"):
                ver_match = re.search(r'version\s*=\s*"([^"]+)"', val)
                path_match = re.search(r'path\s*=\s*"([^"]+)"', val)
                entry: dict[str, str] = {}
                if ver_match:
                    entry["version"] = ver_match.group(1)
                if path_match:
                    entry["path"] = path_match.group(1)
                ws_deps[key] = entry
            else:
                ws_deps[key] = val.strip('"').strip("'")

    return {
        "workspace": {
            "package": {"rust-version": rust_version},
            "dependencies": ws_deps,
        }
    }


def check_root_cargo_toml() -> None:
    data = load_root_toml()
    ws = data.get("workspace", {})
    pkg = ws.get("package", {})
    rust_version = str(pkg.get("rust-version", ""))
    if not rust_version:
        raise AssertionError("Cargo.toml must set workspace.package.rust-version")

    if parse_semver_tuple(rust_version) < (1, 91):
        raise AssertionError(
            f"MSRV rust-version must be >= 1.91, found {rust_version!r}"
        )

    ws_deps: dict[str, object] = ws.get("dependencies", {})
    for name, spec in ws_deps.items():
        if name in INTERNAL_CRATES:
            continue
        if name not in ALLOWED_EXTERNAL_CRATES:
            raise AssertionError(
                f"Dependency {name!r} in [workspace.dependencies] is NOT in DECISIONS.md ADR-003"
            )
        expected_version = ALLOWED_EXTERNAL_CRATES[name]
        if isinstance(spec, str):
            actual_version = spec
        elif isinstance(spec, dict):
            actual_version = str(spec.get("version", ""))
        else:
            actual_version = ""

        if actual_version != expected_version:
            raise AssertionError(
                f"Version mismatch for {name!r}: expected {expected_version!r}, found {actual_version!r}"
            )

    missing = set(ALLOWED_EXTERNAL_CRATES) - set(ws_deps)
    if missing:
        raise AssertionError(
            f"Missing ADR-003 dependencies in [workspace.dependencies]: {sorted(missing)}"
        )


def run_cargo(args: list[str], toolchain: str | None) -> str:
    cmd = ["cargo"]
    if toolchain:
        cmd.append(toolchain)
    cmd.extend(args)

    proc = subprocess.run(
        cmd,
        cwd=ROOT,
        capture_output=True,
        text=True,
        encoding="utf-8",
        check=False,
    )
    if proc.returncode != 0:
        raise RuntimeError(
            f"Command failed ({proc.returncode}): {' '.join(cmd)}\n"
            f"stdout:\n{proc.stdout}\nstderr:\n{proc.stderr}"
        )
    return proc.stdout


def check_cargo_metadata(toolchain: str | None) -> None:
    raw = run_cargo(["metadata", "--format-version", "1", "--locked"], toolchain)
    meta = json.loads(raw)

    packages_by_id = {pkg["id"]: pkg for pkg in meta["packages"]}
    resolve_nodes = {
        node["id"]: node for node in meta.get("resolve", {}).get("nodes", [])
    }

    for pkg_id in meta.get("workspace_members", []):
        pkg = packages_by_id[pkg_id]
        pkg_name = pkg["name"]
        if pkg_name not in INTERNAL_CRATES:
            raise AssertionError(f"Unexpected workspace member: {pkg_name!r}")

        normal_deps: set[str] = set()
        for dep in pkg.get("dependencies", []):
            kind = dep.get("kind")  # None means normal dependency
            if kind is not None:
                continue
            dep_name = dep["name"]
            normal_deps.add(dep_name)
            if dep_name not in INTERNAL_CRATES and dep_name not in ALLOWED_EXTERNAL_CRATES:
                raise AssertionError(
                    f"Crate {pkg_name!r} depends on unapproved crate {dep_name!r}"
                )

        if pkg_name == "arccode-core" and normal_deps != {"serde", "serde_json"}:
            raise AssertionError(
                f"arccode-core normal dependencies must be strictly {{serde, serde_json}}, found {sorted(normal_deps)}"
            )

        node = resolve_nodes.get(pkg_id, {})
        for dep_edge in node.get("deps", []):
            target_pkg = packages_by_id[dep_edge["pkg"]]
            target_name = target_pkg["name"]
            if target_name in ALLOWED_EXTERNAL_CRATES:
                expected_ver = ALLOWED_EXTERNAL_CRATES[target_name]
                actual_ver = target_pkg["version"]
                if actual_ver != expected_ver:
                    raise AssertionError(
                        f"Resolved version mismatch for {target_name!r} in {pkg_name!r}: "
                        f"expected {expected_ver!r}, got {actual_ver!r}"
                    )


def check_arccode_core_tree(toolchain: str | None) -> None:
    tree_out = run_cargo(
        ["tree", "-e", "normal", "-p", "arccode-core", "--locked"],
        toolchain,
    )
    for forbidden in FORBIDDEN_IN_CORE:
        pattern = re.compile(rf"(?:^|\s){re.escape(forbidden)}\s+v\d")
        if pattern.search(tree_out):
            raise AssertionError(
                f"Forbidden crate {forbidden!r} appeared in `cargo tree -e normal -p arccode-core`:\n{tree_out}"
            )


def check_arccode_core_source() -> None:
    core_src = ROOT / "crates" / "arccode-core" / "src"
    for rs_file in sorted(core_src.rglob("*.rs")):
        content = rs_file.read_text(encoding="utf-8")
        for mod_name in FORBIDDEN_STD_IO_MODULES:
            if mod_name in content:
                raise AssertionError(
                    f"Forbidden I/O or OS reference {mod_name!r} found in {rs_file.relative_to(ROOT)}"
                )


def check_no_forbidden_cc_by_sa_assets() -> None:
    """Ensure optional Herdr win98 CC-BY-SA-3.0 font assets are never staged/bundled."""
    forbidden_rel_dirs = (
        Path("defaults") / "mods" / "win98" / "fonts",
        Path("mods") / "win98" / "fonts",
    )
    scan_roots = [ROOT]
    vendor_root = ROOT / ".local-vendor" / "herdr"
    if vendor_root.exists():
        scan_roots.append(vendor_root)
    for base in scan_roots:
        for rel in forbidden_rel_dirs:
            for match in base.rglob(str(rel)):
                if match.exists():
                    raise AssertionError(
                        f"Forbidden CC-BY-SA-3.0 win98 font directory present: {match.relative_to(ROOT)}"
                    )


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--toolchain",
        default=None,
        help="Optional rustup toolchain selector (e.g. +stable-x86_64-pc-windows-gnu)",
    )
    args = parser.parse_args()

    check_root_cargo_toml()
    print("[OK] Cargo.toml MSRV >= 1.91 and closed ADR-003 dependency allowlist")

    check_cargo_metadata(args.toolchain)
    print("[OK] cargo metadata --locked conforms to ADR-003 and arccode-core isolation")

    check_arccode_core_tree(args.toolchain)
    print("[OK] cargo tree -e normal -p arccode-core contains 0 forbidden dependencies")

    check_arccode_core_source()
    print("[OK] crates/arccode-core/src contains 0 std::fs/net/process/env references")

    check_no_forbidden_cc_by_sa_assets()
    print("[OK] 0 forbidden CC-BY-SA-3.0 win98 font assets in repo or .local-vendor/herdr")
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except Exception as exc:
        print(f"[FAIL] {exc}", file=sys.stderr)
        raise SystemExit(1)
