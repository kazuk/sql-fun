#!/usr/bin/env python3
"""Internal generation and reconciliation of regression priority tiers."""
import math
from pathlib import Path
import subprocess
import tempfile

TIERS = ("heavy", "medium", "light")


def tier_sizes(count):
    heavy = min(10, count)
    remaining = count - heavy
    return heavy, (remaining + 1) // 2, remaining // 2


def classify(groups, durations):
    expected = {group["id"] for group in groups}
    if not expected or len(expected) != len(groups) or set(durations) != expected:
        raise ValueError("Timings must cover the exact nonempty group inventory")
    if any(not math.isfinite(value) or value < 0 for value in durations.values()):
        raise ValueError("Invalid group duration")
    ranked = sorted(expected, key=lambda name: (-durations[name], name))
    result, offset = [], 0
    for tier, size in zip(TIERS, tier_sizes(len(groups))):
        result.extend((tier, name) for name in sorted(ranked[offset:offset + size]))
        offset += size
    return result


def read_priorities(path):
    priorities = {}
    for line in path.read_text().splitlines():
        if line and not line.startswith("#"):
            tier, name = line.split("\t")
            if tier not in TIERS or not name or name in priorities:
                raise ValueError(f"Invalid priority row: {line!r}")
            priorities[name] = len(TIERS) - TIERS.index(tier)
    if not priorities:
        raise ValueError("Empty priority file")
    return priorities


def resolve(path, groups):
    hints = {}
    if path is not None:
        try:
            hints = read_priorities(path)
        except (OSError, ValueError) as error:
            print(f"Using default regression priorities: {error}")
        else:
            print(f"Using regression priority hints from {path}")
    return {group["id"]: hints.get(group["id"], 2) for group in groups}


def restore(repository, groups):
    helper = Path(__file__).resolve().parents[2] / ".local/sbin/restore-sqlast-priorities"
    with tempfile.TemporaryDirectory(prefix="sqlast-priorities-") as directory:
        try:
            subprocess.run([helper, repository, directory], check=True)
        except (OSError, subprocess.CalledProcessError) as error:
            print(f"Could not restore SQLAST regression priorities ({error}). Using default scheduling.")
            return resolve(None, groups)
        path = Path(directory) / "priorities.tsv"
        return resolve(path if path.is_file() else None, groups)


def write_priorities(output, priorities):
    rows = sorted(priorities.items(), key=lambda item: (-item[1], item[0]))
    content = "# priority\tgroup\n" + "".join(
        f"{TIERS[len(TIERS) - weight]}\t{name}\n" for name, weight in rows
    )
    with tempfile.TemporaryDirectory(dir=output.parent) as temporary:
        path = Path(temporary) / output.name
        path.write_text(content)
        path.replace(output)


def generate(completions, output, groups):
    durations = {}
    for completion in completions:
        name = completion["id"]
        if name in durations:
            raise ValueError(f"Duplicate group timing: {name}")
        durations[name] = completion["seconds"]
    rows = classify(groups, durations)
    write_priorities(output, {name: len(TIERS) - TIERS.index(tier) for tier, name in rows})
