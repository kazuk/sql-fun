"""Extract Rust syntax needed by the unit-test selector."""
import json
import re
import subprocess

KINDS = {
    'function': 'function_item', 'impl': 'impl_item', 'module': 'mod_item',
    'attribute': 'attribute_item', 'import': 'use_declaration',
    'struct': 'struct_item', 'enum': 'enum_item', 'trait': 'trait_item',
    'macro': 'macro_invocation', 'constant': 'const_item', 'static': 'static_item',
}
RULES = '\n---\n'.join(
    f'id: {name}\nlanguage: Rust\nseverity: info\nmessage: {name}\nrule:\n  kind: {kind}'
    for name, kind in KINDS.items()
)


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
        match = re.search(r'\b(?:struct|enum|trait|const|static)\s+(r#\w+|\w+)', text)
    return match.group(1) if match else None


def test_attribute(node, nodes, source):
    return any(re.search(r'#\s*\[\s*(?:\w+::)*(?:test|rstest|test_case)\b', a['text'])
               for a in attributes(node, nodes, source))


def test_module(node, nodes, source):
    return any(re.search(r'\bcfg\s*\(\s*test\s*\)', a['text'])
               for a in attributes(node, nodes, source))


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

    def modules_for(self, node):
        return sorted((m for m in self.of_kind('module') if contains(m, node)),
                      key=lambda n: bounds(n)[0])

    def is_test(self, node):
        return test_attribute(node, self.nodes, self.source)

    def is_test_code(self, node):
        return self.is_test(node) or any(test_module(m, self.nodes, self.source)
                                         for m in self.modules_for(node))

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
