#!/usr/bin/env python3
"""Summarize one LCOV report, excluding syntactically test-only Rust code."""
import json
import pathlib
import re
import subprocess
import sys


def cfg_value(node):
    """Evaluate cfg with test=false and every other predicate unknown."""
    kind = node['kind']
    children = node.get('children', [])
    if kind == 'CFG_ATOM':
        tokens = [c.get('text') for c in children if c.get('type') == 'Token']
        return False if tokens == ['test'] else None
    if kind == 'CFG_COMPOSITE':
        name = next((c.get('text') for c in children if c.get('kind') == 'IDENT'), None)
        values = [cfg_value(c) for c in children if c.get('kind') in ('CFG_ATOM', 'CFG_COMPOSITE')]
        if name == 'all':
            return False if False in values else (True if all(v is True for v in values) else None)
        if name == 'any':
            return True if True in values else (False if all(v is False for v in values) else None)
        if name == 'not' and len(values) == 1:
            return None if values[0] is None else not values[0]
    return None


def test_lines(path):
    source = path.read_bytes()
    result = subprocess.run(['rust-analyzer', 'parse', '--json'], input=source,
                            stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=True)
    tree = json.loads(result.stdout)
    excluded = set()
    ambiguous = set()
    source_lines = source.splitlines()

    def walk(node):
        if node.get('kind') == 'ERROR':
            raise ValueError(f'Rust syntax could not be classified: {path}')
        attrs = [c for c in node.get('children', []) if c.get('kind') == 'ATTR']
        for attr in attrs:
            text = source[attr['start'][0]:attr['end'][0]].decode('utf-8')
            compact = re.sub(r'\s+', '', text)
            if 'cfg_attr' in compact and re.search(r',\s*(?:[A-Za-z_][A-Za-z_0-9]*::)*(?:test|rstest|cfg)\b', text):
                raise ValueError(f'unsupported test-dependent cfg_attr in {path}:{attr["start"][1] + 1}')
            cfg = next((c for c in attr.get('children', []) if c.get('kind') == 'CFG_META'), None)
            expr = next((c for c in cfg.get('children', []) if c.get('kind') in ('CFG_ATOM', 'CFG_COMPOSITE')), None) if cfg else None
            is_test = bool(re.match(r'#\[([A-Za-z_][A-Za-z_0-9]*::)*(test|rstest|test_case)\b', compact))
            if is_test or (expr is not None and cfg_value(expr) is False):
                start = node['start'][1] + 1
                end = node['end'][1] + (node['end'][2] > 0)
                excluded.update(range(start, end + 1))
                start_col, end_col = node['start'][2], node['end'][2]
                if source_lines[start - 1][:start_col].strip():
                    ambiguous.add(start)
                if end_col and source_lines[end - 1][end_col:].strip().strip(b',;').strip():
                    ambiguous.add(end)
                return
        for child in node.get('children', []):
            if child.get('type') == 'Node' and child.get('kind') != 'ATTR':
                walk(child)

    walk(tree)
    return excluded, ambiguous


def summarize(root, module, lcov):
    files = {}
    current = None
    for line in lcov.read_text().splitlines():
        if line.startswith('SF:'):
            current = pathlib.Path(line[3:]).resolve()
        elif line.startswith('DA:') and current is not None:
            number, count, *_ = line[3:].split(',')
            rows = files.setdefault(current, {})
            number = int(number)
            rows[number] = rows.get(number, False) or int(count) > 0
        elif line == 'end_of_record':
            current = None
    if module not in files:
        raise ValueError(f'target module has no instrumented lines in report: {module}')

    target_covered = target_total = outside_covered = 0
    excluded_test = excluded_helper = unknown_covered = unknown_executable = 0
    target_unknown = 0
    outside = []
    unknown = []
    for path, rows in files.items():
        if not path.is_relative_to(root) or path.suffix != '.rs':
            continue
        rel = path.relative_to(root)
        parts = rel.parts
        helper = any(parts[i] == 'src' and i + 1 < len(parts) and
                     (parts[i + 1] == 'test_helpers.rs' or parts[i + 1] == 'test_helpers')
                     for i in range(len(parts)))
        if helper:
            excluded, ambiguous = set(rows), set()
        elif path == module or any(rows.values()):
            excluded, ambiguous = test_lines(path)
        else:
            continue
        prod = {n: hit for n, hit in rows.items() if n not in excluded and n not in ambiguous}
        removed = sum(hit for n, hit in rows.items() if n in excluded and n not in ambiguous)
        if helper:
            excluded_helper += removed
        else:
            excluded_test += removed
        unknown_executable += sum(n in ambiguous for n in rows)
        unknown_covered += sum(hit for n, hit in rows.items() if n in ambiguous)
        unknown.extend({'file': str(rel), 'line': n} for n, hit in rows.items()
                       if hit and n in ambiguous)
        covered = sum(prod.values())
        if path == module:
            target_total, target_covered = len(prod), covered
            target_unknown = sum(n in ambiguous for n in rows)
        elif covered:
            outside_covered += covered
            outside.append({'file': str(rel), 'covered_lines': covered})
    total = target_covered + outside_covered
    outside.sort(key=lambda x: (-x['covered_lines'], x['file']))
    return {
        'module': str(module.relative_to(root)),
        'counting': 'unique executable LCOV source lines; covered means count > 0',
        'limitations': ['instrumented workspace code only',
                        'macro expansions and external test modules may not be classified'],
        'production_covered_lines': total,
        'module_covered_lines': target_covered,
        'module_executable_lines': target_total,
        'module_coverage_ratio': target_covered / target_total if target_total and not target_unknown else None,
        'inside_ratio': target_covered / total if total and not unknown_covered else None,
        'outside_covered_lines': outside_covered,
        'outside_ratio': outside_covered / total if total and not unknown_covered else None,
        'excluded_test_covered_lines': excluded_test,
        'excluded_helper_covered_lines': excluded_helper,
        'unclassified_executable_lines': unknown_executable,
        'unclassified_covered_lines': unknown_covered,
        'unclassified_lines': unknown[:10],
        'outside_files': outside[:10],
        'outside_files_omitted': max(0, len(outside) - 10),
        'status': ('no_executable_target_lines' if not target_total else
                   'no_production_footprint' if not total else
                   'partial' if unknown_executable else 'measured'),
    }


if __name__ == '__main__':
    try:
        root = pathlib.Path(sys.argv[1]).resolve(strict=True)
        module = (root / sys.argv[2]).resolve(strict=True)
        if not module.is_relative_to(root) or module.suffix != '.rs' or not module.is_file():
            raise ValueError('module must be a Rust source file within the selected worktree')
        print(json.dumps(summarize(root, module, pathlib.Path(sys.argv[3])), indent=2))
    except (OSError, ValueError, subprocess.CalledProcessError, json.JSONDecodeError) as error:
        print(f'Error summarizing coverage: {error}', file=sys.stderr)
        sys.exit(1)
