"""Fails when the Rust code holds code that nothing uses. Agents copy what the code holds,
so a dead part does not stay. Run in apps: python3 scripts/unused.py

Two checks, both without the tests: code that only its own tests use is code that nothing
uses.
1. The compiler: `cargo clippy` for the libraries and the programs (not the test targets),
   with the lints for dead code as errors.
2. The public names: the compiler holds each `pub` name of a library as used. This check
   reads the code: a `pub` function, type, constant or trait whose name stands only at its
   own definition, in no crate, has no use.
`--names-only` runs check 2 alone (no compiler)."""
import os, re, subprocess, sys

CRATES = ['dolton-core', 'dolton-agent', 'dolton-gateway']
DEAD = ['dead_code', 'unused_imports', 'unused_variables', 'unused_mut', 'unused_macros',
        'unused_assignments', 'unreachable_code', 'unused_must_use']


def production(text):
    """The text of a file without its test module (`#[cfg(test)]` to the end of its block)."""
    out, at = [], 0
    for m in re.finditer(r'^[ \t]*#\[cfg\(test\)\]\s*\n', text, re.M):
        if m.start() < at:
            continue
        out.append(text[at:m.start()])
        open_at = text.find('{', m.end())
        semi = text.find(';', m.end())
        if open_at < 0 or (0 <= semi < open_at):
            at = (semi + 1) if semi >= 0 else len(text)
            continue
        depth, i = 0, open_at
        while i < len(text):
            depth += (text[i] == '{') - (text[i] == '}')
            i += 1
            if depth == 0:
                break
        at = i
    out.append(text[at:])
    return ''.join(out)


def names():
    files = [os.path.join(d, f) for c in CRATES for d, _, fs in os.walk(f'crates/{c}/src')
             for f in fs if f.endswith('.rs')]
    prod = {f: production(open(f).read()) for f in files}
    whole = '\n'.join(prod.values())
    found = []
    for f, t in sorted(prod.items()):
        for m in re.finditer(r'^\s*pub(?:\(crate\))? (?:async )?(?:const )?(?:unsafe )?'
                             r'(fn|struct|enum|trait|type|const|static) (\w+)', t, re.M):
            kind, name = m.groups()
            if name == 'main' or len(name) < 4:
                continue
            if len(re.findall(r'\b' + re.escape(name) + r'\b', whole)) == 1:
                line = t[:m.start(2)].count('\n') + 1
                found.append(f'{f}: pub {kind} {name} has no use outside the tests (near line {line} without the tests)')
    return found


def compiler():
    cmd = ['cargo', 'clippy', '--locked', '--lib', '--bins']
    for c in CRATES:
        cmd += ['-p', c]
    cmd += ['--', *[x for lint in DEAD for x in ('-D', lint)]]
    print('$', ' '.join(cmd), flush=True)
    return subprocess.run(cmd).returncode


code = 0
if '--names-only' not in sys.argv:
    code = compiler()
    print('the compiler: ' + ('no dead code' if code == 0 else 'dead code (above)'), flush=True)
found = names()
print('\n'.join(found) if found else 'the public names: each one has a use')
sys.exit(1 if code != 0 or found else 0)
