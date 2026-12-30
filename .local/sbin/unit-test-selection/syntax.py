"""Extract Rust syntax needed by the unit-test selector."""
import json
import re
import subprocess

KINDS = {
    'function': 'function_item', 'impl': 'impl_item', 'module': 'mod_item',
    'attribute': 'attribute_item', 'body': 'declaration_list',
}
RULES = '\n---\n'.join(
    f'id: {name}\nlanguage: Rust\nseverity: info\nmessage: {name}\nrule:\n  kind: {kind}'
    for name, kind in KINDS.items()
)
for name, kind in (('cfg_tree', 'token_tree'), ('cfg_string', 'string_literal'),
                   ('cfg_raw_string', 'raw_string_literal')):
    RULES += (f'\n---\nid: {name}\nlanguage: Rust\nseverity: info\nmessage: {name}'
              f'\nrule:\n  kind: {kind}\n  inside:\n    kind: attribute_item\n    stopBy: end')


def bounds(node):
    offset = node['range']['byteOffset']
    return offset['start'], offset['end']


def lines(node):
    start, end = node['range']['start'], node['range']['end']
    return [start['line'] + 1, end['line'] + (1 if end['column'] else 0)]


def contains(parent, child):
    a, b = bounds(parent)
    c, d = bounds(child)
    return a <= c and d <= b and (a, b) != (c, d)


def attributes(node, nodes, source):
    start, _ = bounds(node)
    preceding = sorted((n for n in nodes if n['ruleId'] == 'attribute' and
                        bounds(n)[1] <= start), key=lambda n: bounds(n)[1], reverse=True)
    result = []
    for attr in preceding:
        left, right = bounds(attr)
        if source[right:start].strip():
            break
        result.append(attr)
        start = left
    return list(reversed(result))


def item_name(node):
    text = node['text']
    kind = node['ruleId']
    if kind == 'function':
        match = re.search(r'\bfn\s+(r#\w+|\w+)', text)
    elif kind == 'module':
        match = re.search(r'\bmod\s+(r#\w+|\w+)', text)
    elif kind == 'impl':
        return text.split('{', 1)[0].strip()
    else:
        return None
    return match.group(1) if match else None


def test_attribute(node, nodes, source):
    return any(re.search(r'#\s*\[\s*(?:\w+::)*(?:test|rstest|test_case)\b', a['text'])
               for a in attributes(node, nodes, source))


def cfg_values(tree, nodes, source):
    """Evaluate a cfg token tree with test=false and other predicates unknown."""
    start, end = bounds(tree)
    protected = [n for n in nodes if n['ruleId'] in ('cfg_tree', 'cfg_string', 'cfg_raw_string')
                 and contains(tree, n)]
    protected = [n for n in protected if not any(contains(other, n) for other in protected)]
    pieces = []
    cursor = start + 1
    pos = cursor
    while pos < end - 1:
        covering = next((n for n in protected if bounds(n)[0] == pos), None)
        if covering:
            pos = bounds(covering)[1]
        elif source[pos:pos + 1] == b',':
            pieces.append((cursor, pos))
            pos += 1
            cursor = pos
        else:
            pos += 1
    if source[cursor:end - 1].strip():
        pieces.append((cursor, end - 1))

    def value(piece):
        left, right = piece
        text = source[left:right].strip()
        if text == b'test':
            return False
        match = re.match(rb'^(all|any|not)\s*', text)
        if not match:
            return None
        nested = [n for n in protected if n['ruleId'] == 'cfg_tree' and
                  left <= bounds(n)[0] and bounds(n)[1] <= right]
        if len(nested) != 1:
            return None
        node = nested[0]
        leading = source[left:bounds(node)[0]].strip()
        trailing = source[bounds(node)[1]:right].strip()
        if leading != match.group(1) or trailing:
            return None
        values = cfg_values(node, nodes, source)
        name = match.group(1)
        if name == b'all':
            return False if False in values else (True if all(v is True for v in values) else None)
        if name == b'any':
            return True if True in values else (False if all(v is False for v in values) else None)
        if len(values) == 1:
            return None if values[0] is None else not values[0]
        return None

    return [value(piece) for piece in pieces]


def test_only(node, nodes, source):
    for attr in attributes(node, nodes, source):
        if not re.match(r'^\s*#\s*\[\s*cfg\s*\(', attr['text']):
            continue
        trees = sorted((n for n in nodes if n['ruleId'] == 'cfg_tree' and contains(attr, n)),
                       key=lambda n: bounds(n)[0])
        if trees and cfg_values(trees[0], nodes, source) == [False]:
            return True
    return False


def test_module(node, nodes, source):
    return test_only(node, nodes, source)


class Syntax:
    def __init__(self, source):
        self.source = source
        result = subprocess.run(['ast-grep', 'scan', '--inline-rules', RULES,
                                 '--json=compact', '--stdin'], input=source,
                                stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=True)
        self.nodes = json.loads(result.stdout)

    def of_kind(self, kind):
        return [n for n in self.nodes if n['ruleId'] == kind]

    def envelope(self, node):
        attrs = attributes(node, self.nodes, self.source)
        return (bounds(attrs[0])[0] if attrs else bounds(node)[0], bounds(node)[1])

    def changed(self, node, ranges):
        start, end = self.envelope(node)
        first = self.source[:start].count(b'\n') + 1
        last = self.source[:end].count(b'\n') + (0 if self.source[end-1:end] == b'\n' else 1)
        return any(a <= last and first <= b for a, b in ranges)

    def impl_header_changed(self, node, ranges):
        bodies = [body for body in self.of_kind('body') if contains(node, body)]
        if not bodies:
            return self.changed(node, ranges)
        body = min(bodies, key=lambda item: bounds(item)[0])
        start, _ = self.envelope(node)
        end = bounds(body)[0]
        first = self.source[:start].count(b'\n') + 1
        last = self.source[:end].count(b'\n') + 1
        return any(a <= last and first <= b for a, b in ranges)

    def modules_for(self, node):
        return sorted((m for m in self.of_kind('module') if contains(m, node)),
                      key=lambda n: bounds(n)[0])

    def is_test(self, node):
        return test_attribute(node, self.nodes, self.source)

    def enclosing(self, node):
        return self.modules_for(node) + [item for kind in ('impl', 'function')
                                         for item in self.of_kind(kind) if contains(item, node)]

    def is_test_code(self, node):
        return (self.is_test(node) or test_only(node, self.nodes, self.source) or
                any(test_only(item, self.nodes, self.source) for item in self.enclosing(node)))

    def ambiguous_test_cfg(self, node):
        for item in [node, *self.enclosing(node)]:
            for attr in attributes(item, self.nodes, self.source):
                if (re.match(r'^\s*#\s*\[\s*cfg_attr\b', attr['text']) and
                        re.search(r',\s*(?:[A-Za-z_]\w*::)*(?:test|rstest|cfg)\b', attr['text'])):
                    return True
        return False

    def impl_for(self, node):
        impls = [i for i in self.of_kind('impl') if contains(i, node)]
        return min(impls, key=lambda n: bounds(n)[1] - bounds(n)[0], default=None)

    def adjacent_module(self, owner):
        end = bounds(owner)[1]
        siblings = [m for m in self.of_kind('module') if bounds(m)[0] >= end and
                    self.modules_for(m) == self.modules_for(owner) and
                    test_module(m, self.nodes, self.source)]
        for module in sorted(siblings, key=lambda n: bounds(n)[0]):
            start = self.envelope(module)[0]
            gap = self.source[end:start]
            gap = re.sub(rb'//[^\n]*|/\*[\s\S]*?\*/', b'', gap)
            if not gap.strip():
                return module
            break
        return None

    def preceding_owner(self, module):
        owners = self.of_kind('impl') + [f for f in self.of_kind('function')
                                         if self.impl_for(f) is None and not self.is_test_code(f)]
        matches = [owner for owner in owners if self.adjacent_module(owner) == module]
        return matches[0] if len(matches) == 1 else None

    def record(self, node, path):
        return {'path': path, 'kind': node['ruleId'], 'name': item_name(node),
                'lines': lines(node), 'modules': [item_name(m) for m in self.modules_for(node)]}
