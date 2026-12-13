#!/usr/bin/env python3
"""Lock-order scanner for the app engine (see README.md).

Usage:  python3 -I locks.py <crate src dir> [--edges]

Reads the `.rs` files below the directory (it writes nothing and runs nothing) and reports
  * a same-lock re-entry: a function takes an Engine lock and, while its guard is alive, calls
    (directly or through other Engine methods) something that takes the same lock again. A
    `std::sync::Mutex` is not re-entrant, so this deadlocks;
  * an order inversion: some code holds lock A while taking B, and other code holds B while
    taking A.
Exit status: 0 nothing found, 1 something found, 2 bad usage.
"""

import collections
import os
import re
import sys

# `Engine` fields that are locks but not a plain `Mutex<..>`/`RwLock<..>` field.
EXTRA_FIELDS = {"cal"}  # `cal::CalState` has its own `lock()`
# Engine methods that return a guard: `self.direct()` locks `direct_calls.inner`, ...
ACCESSORS = {"direct", "calls_state"}
# Names a receiver of an Engine method call may have.
RECEIVERS = r"(?:self|e|engine|eng|this|en)"
GUARD_END = (
    r"\)\s*(\.\s*unwrap\(\)|\.\s*expect\([^)]*\)|\.\s*unwrap_or_else\([^;]*\)|\?)?\s*"
)


def strip(src):
    """The source with comments blanked and string contents emptied (same length and lines)."""
    out = []
    i = 0
    n = len(src)
    while i < n:
        c = src[i]
        if src.startswith("//", i):
            j = src.find("\n", i)
            if j < 0:
                j = n
            out.append(" " * (j - i))
            i = j
            continue
        if src.startswith("/*", i):
            j = src.find("*/", i + 2)
            j = n if j < 0 else j + 2
            out.append("".join("\n" if ch == "\n" else " " for ch in src[i:j]))
            i = j
            continue
        m = re.match(r'r(#*)"', src[i : i + 10])
        if m and (i == 0 or not (src[i - 1].isalnum() or src[i - 1] == "_")):
            end = '"' + m.group(1)
            j = src.find(end, i + len(m.group(0)))
            j = n if j < 0 else j + len(end)
            out.append('""' + "".join("\n" if ch == "\n" else " " for ch in src[i + 2 : j]))
            i = j
            continue
        if c == '"':
            j = i + 1
            while j < n and src[j] != '"':
                if src[j] == "\\":
                    j += 1
                j += 1
            j += 1
            out.append('"' + "".join("\n" if ch == "\n" else " " for ch in src[i + 1 : j - 1]) + '"')
            i = j
            continue
        if c == "'":
            m2 = re.match(r"'(\\.|[^\\'])'", src[i : i + 6]) or re.match(
                r"'\\u\{[0-9a-fA-F]+\}'", src[i : i + 12]
            )
            if m2:
                out.append("' '" + " " * (len(m2.group(0)) - 3))
                i += len(m2.group(0))
                continue
        out.append(c)
        i += 1
    return "".join(out)


def match_brace(s, i, limit=None):
    """Index of the `}` closing the `{` at `i`."""
    limit = len(s) if limit is None else limit
    d = 0
    k = i
    while k < limit:
        if s[k] == "{":
            d += 1
        elif s[k] == "}":
            d -= 1
            if d == 0:
                break
        k += 1
    return k


def source_files(root):
    """`.rs` files below `root`, test files left out (their locks never run in the app)."""
    for d, _, fs in os.walk(root):
        for f in sorted(fs):
            if f.endswith(".rs") and "test" not in f:
                yield os.path.join(d, f)


def lock_fields(files):
    """The Engine's lock fields: its `Mutex<..>`/`RwLock<..>` fields plus EXTRA_FIELDS."""
    fields = set(EXTRA_FIELDS)
    for path in files:
        with open(path, encoding="utf-8") as fh:
            s = strip(fh.read())
        m = re.search(r"\bstruct\s+Engine\s*\{", s)
        if not m:
            continue
        body = s[m.end() : match_brace(s, m.end() - 1)]
        for f in re.finditer(r"\b([a-z_][a-z0-9_]*)\s*:\s*(?:std::sync::)?(?:Mutex|RwLock)\s*<", body):
            fields.add(f.group(1))
    return fields


def parse_functions(files):
    """(name, path, body start, body end, stripped source, raw source) of every fn, plus the
    names of the fns in `impl Engine` blocks. Code after `#[cfg(test)] mod x {` is left out."""
    funcs = []
    engine_fn = set()
    for path in files:
        with open(path, encoding="utf-8") as fh:
            raw = fh.read()
        s = strip(raw)
        impls = []
        for im in re.finditer(r"\bimpl\b[^{;]*\bEngine\b[^{;]*\{", s):
            if " for " in im.group(0):
                continue
            impls.append((im.end(), match_brace(s, im.end() - 1)))
        m = re.search(r"#\[cfg\(test\)\]\s*mod\s+\w+\s*\{", s)
        limit = m.start() if m else len(s)
        for fm in re.finditer(r"\bfn\s+([a-zA-Z_][a-zA-Z0-9_]*)", s[:limit]):
            # The body's `{`: skip the signature; a `;` first means a declaration without body.
            j = fm.end()
            depth = 0
            while j < limit:
                ch = s[j]
                if ch in "(<[":
                    depth += 1
                elif ch in ")>]":
                    depth -= 1
                elif ch == ";" and depth <= 0:
                    j = -1
                    break
                elif ch == "{" and depth <= 0:
                    break
                j += 1
            if j < 0 or j >= limit:
                continue
            if any(x <= fm.start() < y for x, y in impls):
                engine_fn.add(fm.group(1))
            funcs.append((fm.group(1), path, j, match_brace(s, j), s, raw))
    return funcs, engine_fn


def line_of(raw, off):
    return raw.count("\n", 0, off) + 1


def stmt_end(s, i, end):
    """End of the statement that contains `i`: the next `;` or `,`-free closing bracket."""
    d = 0
    j = i
    while j < end:
        ch = s[j]
        if ch in "({[":
            d += 1
        elif ch in ")}]":
            d -= 1
            if d < 0:
                return j
        elif ch == ";" and d == 0:
            return j
        j += 1
    return end


def arm_end(s, i, end):
    """End of a match arm's expression: the next `,` outside brackets, else as `stmt_end`."""
    d = 0
    j = i
    while j < end:
        ch = s[j]
        if ch in "({[":
            d += 1
        elif ch in ")}]":
            d -= 1
            if d < 0:
                return j
        elif ch in ",;" and d == 0:
            return j
        j += 1
    return end


def block_end(s, i, end):
    """The `}` that closes the block `i` is in."""
    d = 0
    j = i
    while j < end:
        if s[j] == "{":
            d += 1
        elif s[j] == "}":
            d -= 1
            if d < 0:
                return j
        j += 1
    return end


def scan(root):
    """(edges, funcs): edges[(held, taken)] lists the places that take `taken` while holding
    `held`, as (path, line of the first lock, line of the second, fn, how held, how taken)."""
    files = list(source_files(root))
    fields = lock_fields(files)
    lock_re = re.compile(
        r"\.(?:(?P<f>"
        + "|".join(sorted(fields))
        + r")\s*\.\s*(?:lock|try_lock|read|write)\s*\(|(?P<a>"
        + "|".join(sorted(ACCESSORS))
        + r")\s*\()"
    )
    call_re = re.compile(r"\b" + RECEIVERS + r"\s*\.\s*([a-z_][a-z0-9_]*)\s*(?:::<[^>]*>)?\s*\(")

    def lock_name(m):
        return m.group("f") or m.group("a")

    funcs, engine_fn = parse_functions(files)

    # The locks each Engine method takes, directly and through the Engine methods it calls.
    direct = collections.defaultdict(set)
    calls = collections.defaultdict(set)
    for name, path, a, b, s, raw in funcs:
        if name not in engine_fn:
            continue
        body = s[a:b]
        for m in lock_re.finditer(body):
            direct[name].add(lock_name(m))
        for m in call_re.finditer(body):
            if m.group(1) not in ("lock", "unwrap", "clone"):
                calls[name].add(m.group(1))
    closure = {n: set(v) for n, v in direct.items()}
    changed = True
    while changed:
        changed = False
        for n in list(calls):
            cur = closure.setdefault(n, set())
            for c in calls[n]:
                add = closure.get(c, set()) - cur
                if add:
                    cur |= add
                    changed = True

    # For every lock taken, the region of the function where its guard is alive.
    edges = collections.defaultdict(list)
    for name, path, a, b, s, raw in funcs:
        for m in lock_re.finditer(s, a, b):
            field = lock_name(m)
            st = max(s.rfind(";", a, m.start()), s.rfind("{", a, m.start()), s.rfind("}", a, m.start())) + 1
            head = s[st : m.start()]
            # In a match arm only what follows the arm's `=>` belongs to this statement.
            arm = "=>" in head
            head = head.rsplit("=>", 1)[-1]
            rend = stmt_end(s, m.end() - 1, b)
            tail = s[m.end() : rend]
            bound = re.match(
                r"\s*let\s+(mut\s+)?([a-z_][a-z0-9_]*)\s*(:[^=]*)?=\s*(self|e|engine|eng|this|en|me|ctx|inner|h\.e|self\.e)?\s*$",
                head,
            )
            if bound and re.fullmatch(GUARD_END, tail):
                # `let g = self.x.lock().unwrap();`: alive until `drop(g)` or the block's end.
                var = bound.group(2)
                blk_end = block_end(s, rend, b)
                dm = re.search(r"\bdrop\(\s*" + var + r"\s*\)", s[rend:blk_end])
                reg = (rend, rend + dm.start() if dm else blk_end)
                kind = "guard " + var
            elif re.match(r"\s*let\s+(mut\s+)?\w+\s*(:[^=]*)?=\s*&", head):
                # `let x = &self.x.lock().unwrap().y;`: the temporary lives to the block's end.
                reg = (rend, block_end(s, rend, b))
                kind = "extended"
            elif (
                re.match(r"\s*(else\s+)?match\b|\s*(else\s+)?(if|while)\b[^;{}]*\blet\b|\s*for\b", head)
                or re.match(r"\s*let\s[^;]*=\s*match\b", head)
            ):
                # `match`, `if let`, `while let`, `for`: the temporary lives through the block.
                ob = s.find("{", m.end())
                reg = (m.end(), match_brace(s, ob, b) if ob >= 0 else m.end())
                kind = "scrutinee"
            elif re.match(r"\s*(else\s+)?(if|while)\b", head):
                # A plain `if cond`: the temporary is dropped before the block.
                reg = (m.end(), m.end())
                kind = "cond"
            elif arm:
                # A match arm without a block: the temporary lives to the arm's end.
                reg = (m.end(), arm_end(s, m.end() - 1, b))
                kind = "arm"
            else:
                reg = (m.end(), rend)
                kind = "temp"
            text = s[reg[0] : reg[1]]
            where = (path, line_of(raw, m.start()))
            for m2 in lock_re.finditer(text):
                edges[(field, lock_name(m2))].append(
                    where + (line_of(raw, reg[0] + m2.start()), name, kind, "direct")
                )
            for m2 in call_re.finditer(text):
                c = m2.group(1)
                for f2 in closure.get(c, ()):
                    edges[(field, f2)].append(
                        where + (line_of(raw, reg[0] + m2.start()), name, kind, "via " + c)
                    )
    return edges, len(funcs)


def report(edges, root, show_edges):
    """Prints the findings and returns how many there are."""
    if show_edges:
        print("EDGES (held -> taken: places)")
        for (x, y), locs in sorted(edges.items()):
            print(f"  {x} -> {y}: {len(locs)}")
    found = 0

    def places(locs):
        for l in locs[:40]:
            print("   ", os.path.relpath(l[0], root), *l[1:])

    for (x, y), locs in sorted(edges.items()):
        if x == y:
            found += 1
            print(f"SAME-LOCK RE-ENTRY: {x} is taken again while its guard is alive")
            print("    file, line of 1st lock, line of 2nd lock, fn, how held, how taken")
            places(locs)
        elif (y, x) in edges and x < y:
            found += 1
            print(f"ORDER INVERSION: {x} -> {y} and {y} -> {x}")
            print(f"  {x} held while taking {y}:")
            places(locs)
            print(f"  {y} held while taking {x}:")
            places(edges[(y, x)])
    return found


def main(argv):
    args = [a for a in argv[1:] if not a.startswith("--")]
    if len(args) != 1 or not os.path.isdir(args[0]):
        print(__doc__, file=sys.stderr)
        return 2
    root = args[0]
    edges, nfuncs = scan(root)
    found = report(edges, root, "--edges" in argv)
    if found:
        print(f"lock-order: {found} finding(s) in {root}")
        return 1
    print(f"lock-order: no re-entry or inversion found ({nfuncs} fns, {len(edges)} lock-order edges)")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
