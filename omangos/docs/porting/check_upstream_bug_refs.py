#!/usr/bin/env python3
"""Check every `U<n>` reference to docs/porting/UPSTREAM_BUGS.md against the entry it names.

Entries are renumbered at merge time (the `## U??` placeholder recipe), so a comment written
against one numbering can silently point at a different defect after another batch lands. This
audit finds every `U<n>` cited from a comment or an assertion message in `crates/` (Rust sources
and SQL migrations) and from the docs outside UPSTREAM_BUGS.md itself, takes the surrounding
comment block as context, and scores that context
against every entry's title and body vocabulary (IDF-weighted, so `quest` counts for less than
`HandleQuestComplete`). A reference is a MISMATCH when the context shares nothing distinctive with
the cited entry, or when another entry matches it clearly better.

Usage: python3 docs/porting/check_upstream_bug_refs.py [--verbose]
Exit status: 0 when there are no mismatches, 1 otherwise.
"""

from __future__ import annotations

import math
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
BUGS = ROOT / "docs" / "porting" / "UPSTREAM_BUGS.md"

ENTRY_RE = re.compile(r"^## U(\d+) — (.*)$")
REF_RE = re.compile(r"(?<![\w:])U(\d{1,3})(?![\w(])")
WORD_RE = re.compile(r"[A-Za-z_][A-Za-z0-9_]*")
CAMEL_RE = re.compile(r"[A-Z]+(?=[A-Z][a-z])|[A-Z]?[a-z]+|[A-Z]+|\d+")

# Words too common in this file's prose to say which defect a comment is about.
STOP = {
    "upstream", "upstream's", "here", "that", "this", "with", "from", "which", "when", "where",
    "into", "only", "never", "every", "also", "than", "then", "there", "their", "them", "they",
    "does", "done", "doing", "have", "having", "been", "being", "will", "would", "could", "should",
    "fixed", "fix", "fixes", "bug", "bugs", "defect", "defects", "port", "ported", "porting",
    "filed", "file", "docs", "upstream_bugs", "md", "see", "here's", "deliberate", "deviation",
    "reference", "oracle", "classic", "cmangos", "mangos", "game", "src", "cpp", "rust", "code",
    "comment", "line", "lines", "test", "tests", "case", "same", "other", "first", "second",
    "what", "whose", "even", "after", "before", "still", "just", "more", "most", "some", "each",
    "both", "because", "while", "true", "false", "none", "null", "self", "value", "values",
    "return", "returns", "call", "calls", "called", "time", "times", "make", "makes", "made",
    "mirror", "mirrored", "mirrors", "behaviour", "instead", "about", "these", "those",
}

COMMENT_PREFIX = re.compile(r"^\s*(//[!/]?|\*|#|--)")


def tokens(text: str) -> set[str]:
    """Lower-cased distinctive tokens: whole identifiers plus their CamelCase / snake parts."""
    out: set[str] = set()
    for word in WORD_RE.findall(text):
        parts = {word}
        for piece in word.split("_"):
            parts.add(piece)
            parts.update(CAMEL_RE.findall(piece))
        for p in parts:
            p = p.lower()
            if len(p) >= 4 and p not in STOP and not p.isdigit():
                out.add(p)
    return out


def parse_entries() -> dict[int, tuple[str, set[str], set[str]]]:
    """number -> (title, title tokens, body tokens)."""
    entries: dict[int, tuple[str, list[str]]] = {}
    current: int | None = None
    for line in BUGS.read_text(encoding="utf-8").splitlines():
        m = ENTRY_RE.match(line)
        if m:
            current = int(m.group(1))
            entries[current] = (m.group(2), [])
            continue
        if line.startswith("## "):
            current = None
            continue
        if current is not None:
            entries[current][1].append(line)
    return {
        n: (title, tokens(title), tokens(" ".join(body)))
        for n, (title, body) in entries.items()
    }


def is_comment(line: str, col: int, suffix: str) -> bool:
    if suffix == ".md":
        return True
    head = line[:col]
    return "//" in head or "--" in head or COMMENT_PREFIX.match(line) is not None


def in_string(line: str, col: int) -> bool:
    """True when column `col` sits inside a `"..."` literal (escapes honoured)."""
    inside = False
    i = 0
    while i < col:
        ch = line[i]
        if ch == "\\" and inside:
            i += 2
            continue
        if ch == '"':
            inside = not inside
        i += 1
    return inside


# `U8, U16, U32, U64` as a list of integer type names (the plugin IDL), not defect labels.
TYPE_LIST_RE = re.compile(r"\bU(8|16|32|64|128)\s*,\s*U(8|16|32|64|128)\b|^\s*U(8|16|32|64|128),\s*$")


def block(lines: list[str], idx: int, suffix: str) -> str:
    """The contiguous comment block (or markdown paragraph) around line `idx`."""
    def inside(line: str) -> bool:
        if suffix == ".md":
            return line.strip() != ""
        return COMMENT_PREFIX.match(line) is not None

    lo = idx
    while lo > 0 and idx - lo < 25 and inside(lines[lo - 1]):
        lo -= 1
    hi = idx
    while hi + 1 < len(lines) and hi - idx < 25 and inside(lines[hi + 1]):
        hi += 1
    # A trailing `// ...` comment also reads the code line it annotates.
    text = "\n".join(lines[lo : hi + 1])
    if not COMMENT_PREFIX.match(lines[idx]) and suffix != ".md":
        text += "\n" + lines[idx]
    return text


def sources() -> list[Path]:
    files = sorted((ROOT / "crates").rglob("*.rs"))
    files += sorted((ROOT / "crates").rglob("*.sql"))
    files += sorted(p for p in (ROOT / "docs").rglob("*.md") if p != BUGS)
    return [p for p in files if "/target/" not in str(p)]


def main() -> int:
    verbose = "--verbose" in sys.argv
    entries = parse_entries()
    n_entries = len(entries)
    df: dict[str, int] = {}
    for _, tt, bt in entries.values():
        for t in tt | bt:
            df[t] = df.get(t, 0) + 1

    def idf(t: str) -> float:
        return math.log((n_entries + 1) / (df.get(t, 0) + 0.5))

    def score(ctx: set[str], n: int) -> float:
        _, tt, bt = entries[n]
        # A title word is worth double: the title is the entry's name.
        return sum(idf(t) * (2.0 if t in tt else 1.0) for t in ctx & (tt | bt))

    refs = 0
    mismatches = []
    for path in sources():
        text = path.read_text(encoding="utf-8", errors="replace")
        if not REF_RE.search(text):
            continue
        lines = text.splitlines()
        for i, line in enumerate(lines):
            for m in REF_RE.finditer(line):
                n = int(m.group(1))
                if TYPE_LIST_RE.search(line):
                    continue
                if is_comment(line, m.start(), path.suffix):
                    ctx_text = block(lines, i, path.suffix)
                elif in_string(line, m.start()):
                    # An assertion message: read it with the test around it. A string is only a
                    # defect label when that test talks about upstream at all (the bot
                    # coordinator's "Skull on U101." call-outs name raid-marked units instead).
                    ctx_text = "\n".join(lines[max(0, i - 12) : i + 3])
                    if not re.search(r"upstream|UPSTREAM_BUGS", ctx_text, re.IGNORECASE):
                        continue
                else:
                    continue
                refs += 1
                rel = path.relative_to(ROOT)
                where = f"{rel}:{i + 1}"
                if n not in entries:
                    mismatches.append(f"{where}: U{n} does not exist")
                    continue
                # Score only the words the comment block itself says, minus other U-labels.
                ctx = tokens(REF_RE.sub(" ", ctx_text))
                mine = score(ctx, n)
                # Other entries this same block cites are expected to score: a comment that
                # names two defects matches both.
                cited = {int(x) for x in REF_RE.findall(ctx_text)}
                ranked = sorted(
                    ((score(ctx, k), k) for k in entries if k not in cited), reverse=True
                )
                best, best_n = ranked[0]
                bad = mine < 6.0 or best > mine * 1.6 + 4.0
                if verbose or bad:
                    status = "MISMATCH" if bad else "ok"
                    detail = (
                        f"{where}: U{n} [{status}] score {mine:.1f} "
                        f"(\"{entries[n][0][:70]}\"); best other U{best_n} {best:.1f} "
                        f"(\"{entries[best_n][0][:70]}\")"
                    )
                    if bad:
                        mismatches.append(detail)
                    else:
                        print(detail)
    for line in mismatches:
        print(line)
    print(f"{refs} references checked against {n_entries} entries: {len(mismatches)} mismatches")
    return 1 if mismatches else 0


if __name__ == "__main__":
    sys.exit(main())
