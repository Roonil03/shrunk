#!/usr/bin/env python3
"""Run the SELECT reference's CLI and SQL examples against its sample database."""

from pathlib import Path
import re
import shlex
import subprocess
import sys
import tempfile


def main():
    if len(sys.argv) != 2:
        sys.exit("usage: check-select-examples.py /path/to/shrunk")
    binary = Path(sys.argv[1]).resolve(strict=True)
    reference = Path(__file__).resolve().parents[1] / "docs" / "Select.md"
    blocks = re.findall(
        r"^```(\w+)\n(.*?)^```$", reference.read_text(encoding="utf-8"), re.M | re.S,
    )
    setup = next(source for language, source in blocks if language == "sh")
    commands = ['reference_cli=$1', 'shrunk() { "$reference_cli" "$@"; }', setup]
    expected = []
    for (language, source), (next_language, output) in zip(blocks, blocks[1:]):
        if language not in ("sh", "sql") or next_language != "csv":
            continue
        if language == "sql":
            source = 'shrunk select "$work/readings.db" ' + shlex.quote(source.strip()) + " --csv"
        filename = f"result-{len(expected)}.csv"
        commands.append(f"{{\n{source.rstrip()}\n}} > {filename}")
        expected.append((filename, source, output))

    if not expected:
        raise AssertionError("SELECT reference has no CSV examples")

    with tempfile.TemporaryDirectory() as directory:
        subprocess.run(
            ["sh", "-ec", "\n".join(commands), "sh", str(binary)],
            cwd=directory, check=True,
        )
        for filename, source, output in expected:
            actual = (Path(directory) / filename).read_text(encoding="utf-8")
            if actual != output:
                raise AssertionError(f"{source}\nExpected {output!r}, got {actual!r}")

    print(f"Checked {len(expected)} SELECT examples against the documented CSV output")


if __name__ == "__main__":
    main()
