#!/usr/bin/env python3
"""Internal regression runner: one shared-server suite using optional priority hints."""
import argparse
import os
from pathlib import Path
import signal
import sys
import tempfile

import parallel_runner
import scheduling


def worker_count(value):
    count = int(value)
    if count < 1:
        raise argparse.ArgumentTypeError("worker count must be positive")
    return count


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    hints = parser.add_mutually_exclusive_group()
    hints.add_argument("--priorities", type=Path)
    hints.add_argument("--restore-priorities", metavar="OWNER/REPO")
    parser.add_argument("--refresh-priorities", type=Path)
    parser.add_argument("--workers", type=worker_count, default=2)
    parser.add_argument("--output", required=True, type=Path)
    args = parser.parse_args(argv)
    groups = sorted(parallel_runner.inventory(), key=lambda group: group["id"])
    parallel_runner.validate_environment(parser, groups)
    if args.restore_priorities:
        priorities = scheduling.restore(args.restore_priorities, groups)
    else:
        priorities = scheduling.resolve(args.priorities, groups)
    args.output.mkdir(parents=True, exist_ok=True)
    # Each invocation retains fresh evidence even when the report root is reused.
    reports = Path(tempfile.mkdtemp(prefix="run-", dir=args.output))
    parallel_runner.record_environment(reports, groups)
    scheduling.write_priorities(reports / "priorities.tsv", priorities)
    # Values are tier preferences, not duration estimates. Stable ties use names.
    result = parallel_runner.run_suite(
        groups, args.workers, priorities, reports / f"workers-{args.workers}", os.environ
    )
    print(f"Regression evidence: {reports}", flush=True)
    for problem in result.get("problems", []):
        print(f"Regression failure: {problem}", file=sys.stderr)
    if not result["ok"]:
        return 1
    if args.refresh_priorities is not None:
        completions = (completion for worker in result["worker_results"]
                       for completion in worker["completions"])
        scheduling.generate(completions, args.refresh_priorities, groups)
    return 0


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, parallel_runner.interrupted)
    raise SystemExit(main())
