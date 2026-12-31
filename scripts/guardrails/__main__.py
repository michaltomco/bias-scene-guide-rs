"""CLI entrypoint for `python3 -m guardrails`."""

from __future__ import annotations

import pathlib
import sys

from . import PURE_DOMAIN_MODULES, run_all_checks


def main(argv: list[str] | None = None) -> int:
    args = sys.argv[1:] if argv is None else argv
    if args and args[0] == "--list-pure-domain-modules":
        for module in PURE_DOMAIN_MODULES:
            print(module)
        return 0

    default_root = pathlib.Path(__file__).resolve().parent.parent.parent
    target_root = pathlib.Path(args[0]) if args else default_root
    if not target_root.is_dir():
        print(f"error: target root does not exist: {target_root}", file=sys.stderr)
        return 1

    errors = run_all_checks(target_root)
    if errors:
        for err in errors:
            print(err, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
