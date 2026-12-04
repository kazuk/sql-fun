#!/usr/bin/env python3
"""Internal CI runner: one shared-server suite using optional priority hints."""
import argparse
import os
from pathlib import Path
import signal
import sys
import tempfile

import parallel_runner
import scheduling


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--priorities", type=Path)
    parser.add_argument("--refresh-priorities", type=Path)
    parser.add_argument("--output", required=True, type=Path)
    args = parser.parse_args(argv)
    groups = sorted(parallel_runner.inventory(), key=lambda group: group["id"])
    priorities = scheduling.resolve(args.priorities, groups)
    parallel_runner.validate_environment(parser, groups)
    args.output.mkdir(parents=True, exist_ok=True)
    # Each invocation retains fresh evidence even when the report root is reused.
    reports = Path(tempfile.mkdtemp(prefix="run-", dir=args.output))
    parallel_runner.record_environment(reports, groups)
    scheduling.write_priorities(reports / "priorities.tsv", priorities)
    # Values are tier preferences, not duration estimates. Stable ties use names.
    result = parallel_runner.run_suite(groups, 2, priorities, reports / "workers-2", os.environ)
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
