#!/usr/bin/env python3
"""Generate a self-contained interactive HTML diagram from docs/architecture/MAP.md."""

from __future__ import annotations

import argparse
import hashlib
import html
import json
import re
import sys
from dataclasses import dataclass, field
from pathlib import Path
from typing import Dict, List, NamedTuple, Optional, Sequence, Set, Tuple

KNOWN_SECTIONS = ("Extension points", "Patterns in use", "Shared helpers", "House style", "Known debt")
LAYERS_HEADING = "layers and dependency direction"
NONE_TOKENS = {"", "nothing", "none", "-", "n/a", "\u2014", "\u2013"}
FENCE_RE = re.compile(r"^\s{0,3}(`{3,}|~{3,})(.*)$")
ARROW_RE = re.compile(
    r"\s*(?:--+\s*[^-\n>]*\s*-->|-\.+\s*[^-\n>]*\s*\.->|==+\s*[^=\n>]*\s*==>|-->|-\.->|==>)(?:\s*\|[^|]*\|)?\s*"
)
MERMAID_NODE_RE = re.compile(
    r'^([A-Za-z0-9_./-]+)\s*(?:\[\("([^"]*)"\)\]|\[(?:"([^"]*)"|([^\]]*))\]'
    r'|\(\["([^"]*)"\]\)|\((?:"([^"]*)"|([^)]*))\)|\{(?:"([^"]*)"|([^}]*))\})?$'
)
MERMAID_SKIP = ("flowchart", "graph", "subgraph", "end", "direction", "classdef", "class ", "style ", "click ", "linkstyle")
BOX_H, GAP_X, ROW_STEP, PAD_X, PAD_Y = 48.0, 32.0, 112.0, 48.0, 44.0


@dataclass
class Module:
    name: str
    owns: str
    depends_on: List[str] = field(default_factory=list)
    external: bool = False


@dataclass
class Section:
    title: str
    items: List[str] = field(default_factory=list)
    recipes: List[str] = field(default_factory=list)


class NodeLayout(NamedTuple):
    name: str
    x: float
    y: float
    w: float
    h: float
    row: int
    in_cycle: bool
    external: bool

    @property
    def cx(self) -> float:
        return self.x + self.w / 2.0

    @property
    def cy(self) -> float:
        return self.y + self.h / 2.0


ParsedMap = NamedTuple("ParsedMap", [("title", str), ("modules", List[Module]), ("sections", List[Section]), ("warnings", List[str])])
EdgeLayout = NamedTuple("EdgeLayout", [("src", str), ("dst", str), ("path", str), ("is_back", bool)])
GraphLayout = NamedTuple("GraphLayout", [("nodes", Dict[str, NodeLayout]), ("edges", List[EdgeLayout]), ("width", float), ("height", float)])


def esc_html(text: str) -> str:
    """Escape untrusted text for HTML/SVG content and attributes."""
    return html.escape(text, quote=True).replace("=", "&#61;").replace("\u2028", "&#8232;").replace("\u2029", "&#8233;")


def safe_json(obj: object) -> str:
    """Serialize JSON safe for embedding inside a script element."""
    raw = json.dumps(obj, ensure_ascii=False, sort_keys=True, separators=(",", ":"))
    for ch, rep in (("&", "\\u0026"), ("<", "\\u003c"), (">", "\\u003e"), ("=", "\\u003d"), ("\u2028", "\\u2028"), ("\u2029", "\\u2029")):
        raw = raw.replace(ch, rep)
    return raw


def display_path(raw: str) -> str:
    """Return a relative POSIX path without leaking absolute paths or usernames."""
    if not raw:
        return "map-diagram.py"
    p = Path(raw)
    if not p.is_absolute():
        posix = raw.replace("\\", "/")
        return p.name if ".." in posix.split("/") else posix
    try:
        return p.resolve().relative_to(Path.cwd().resolve()).as_posix()
    except ValueError:
        return p.name


def normalize_name(name: str) -> str:
    return re.sub(r"[^a-z0-9]+", "", name.lower()) or name.strip().lower()


def _strip_wrap(token: str) -> str:
    s = token.strip()
    if len(s) >= 2 and s[0] == s[-1] == "`":
        return s[1:-1].strip()
    if len(s) >= 4 and s.startswith("**") and s.endswith("**"):
        return s[2:-2].strip()
    return s


def _step_fence(line: str, fence: str) -> Tuple[str, Optional[str], bool]:
    fm = FENCE_RE.match(line)
    if fence:
        if fm and fm.group(1)[0] == fence[0] and len(fm.group(1)) >= len(fence) and not fm.group(2).strip():
            return "", None, True
        return fence, None, False
    if fm and (fm.group(1)[0] == "~" or "`" not in fm.group(2)):
        return fm.group(1), fm.group(2).strip(), True
    return "", None, False


def _split_heading_sections(text: str) -> Tuple[str, List[Tuple[str, List[str]]]]:
    title, found_title, fence = "Architecture Map", False, ""
    sections: List[Tuple[str, List[str]]] = []
    cur_title: Optional[str] = None
    cur_lines: List[str] = []
    for line in text.replace("\r\n", "\n").replace("\r", "\n").split("\n"):
        fence, _, toggled = _step_fence(line, fence)
        if toggled or fence:
            if cur_title is not None:
                cur_lines.append(line)
            continue
        if not found_title and line.startswith("# ") and not line.startswith("## "):
            title, found_title = line[2:].strip() or title, True
        elif line.startswith("## ") and not line.startswith("### "):
            if cur_title is not None:
                sections.append((cur_title, cur_lines))
            cur_title, cur_lines = line[3:].strip(), []
        elif cur_title is not None:
            cur_lines.append(line)
    if cur_title is not None:
        sections.append((cur_title, cur_lines))
    return title, sections


def _parse_mermaid_edges(blocks: Sequence[Sequence[str]]) -> List[Tuple[str, str]]:
    aliases: Dict[str, str] = {}
    raw_edges: List[Tuple[str, str]] = []

    def tok(raw: str) -> Tuple[str, Optional[str]]:
        s = raw.strip()
        m = MERMAID_NODE_RE.match(s) if s else None
        if not s:
            return "", None
        if not m:
            return s.strip('"\' '), None
        lbl = next((g for g in m.groups()[1:] if g is not None), None)
        return m.group(1), lbl.strip() if lbl is not None else None

    for block in blocks:
        for line in block:
            body = line.split("%%", 1)[0].strip()
            if not body or body.lower().startswith(MERMAID_SKIP):
                continue
            for stmt in (s.strip() for s in body.split(";")):
                if not stmt or stmt.lower().startswith(MERMAID_SKIP):
                    continue
                parts = ARROW_RE.split(stmt)
                ids: List[str] = []
                for part in parts:
                    nid, lbl = tok(part)
                    if nid:
                        if lbl:
                            aliases[nid] = lbl
                        ids.append(nid)
                if len(parts) >= 2:
                    raw_edges.extend(zip(ids, ids[1:]))
    return [(aliases.get(u, u), aliases.get(v, v)) for u, v in raw_edges]


def _parse_module_bullet(line: str) -> Optional[Tuple[str, str, List[str]]]:
    m = re.match(r"^\s*[-*]\s+`([^`]+)`\s*:\s*(.*)$", line) or re.match(r"^\s*[-*]\s+([^:]+?)\s*:\s*(.*)$", line)
    if not m:
        return None
    name = _strip_wrap(m.group(1))
    if not name:
        return None
    rest = m.group(2).strip()
    dm = re.search(r"(?i)\bdepends\s+on\s*:\s*(.*)$", rest)
    owns, dep_raw = (rest[: dm.start()].strip(), dm.group(1).strip()) if dm else (rest, "")
    deps: List[str] = []
    if _strip_wrap(dep_raw.rstrip(".")).lower() not in NONE_TOKENS:
        for piece in dep_raw.split(","):
            t = _strip_wrap(piece.strip().rstrip("."))
            if t and t.lower() not in NONE_TOKENS and t not in deps:
                deps.append(t)
    return name, owns, deps


def _parse_layers_section(lines: Sequence[str]) -> Tuple[List[Module], List[str]]:
    mods: Dict[str, Module] = {}
    order: List[str] = []
    mermaid_blocks: List[List[str]] = []
    warnings: List[str] = []
    fence, in_m, cur_m = "", False, []

    for line in lines:
        new_fence, opened, toggled = _step_fence(line, fence)
        if toggled:
            if new_fence:
                in_m, cur_m = (opened or "").lower().startswith("mermaid"), []
            elif in_m:
                mermaid_blocks.append(cur_m)
                in_m, cur_m = False, []
            fence = new_fence
            continue
        if fence:
            if in_m:
                cur_m.append(line)
            continue
        parsed = _parse_module_bullet(line)
        if not parsed:
            continue
        name, owns, deps = parsed
        if name in mods:
            if owns and owns not in mods[name].owns:
                mods[name].owns = f"{mods[name].owns} {owns}".strip()
            mods[name].depends_on.extend(d for d in deps if d not in mods[name].depends_on)
        else:
            mods[name] = Module(name, owns, deps)
            order.append(name)

    missing: Dict[str, List[str]] = {}
    for mod_name in order:
        for dep in mods[mod_name].depends_on:
            if dep not in mods:
                missing.setdefault(dep, []).append(mod_name)
    for dep in sorted(missing):
        refs = ", ".join(sorted(set(missing[dep])))
        warnings.append(f'warning: unlisted dependency "{dep}" referenced by {refs} (shown as external node)')
        mods[dep] = Module(dep, "Unlisted external dependency.", external=True)
        order.append(dep)

    if mermaid_blocks:
        m_norm = {(normalize_name(u), normalize_name(v)): (u, v) for u, v in _parse_mermaid_edges(mermaid_blocks)}
        l_norm = {(normalize_name(u), normalize_name(v)): (u, v) for u in order for v in mods[u].depends_on}
        only_m = sorted(k for k in m_norm if k not in l_norm)
        only_l = sorted(k for k in l_norm if k not in m_norm)
        if only_m or only_l:
            diffs = []
            if only_m:
                diffs.append("only in mermaid: " + ", ".join(f"{m_norm[k][0]} -> {m_norm[k][1]}" for k in only_m))
            if only_l:
                diffs.append("only in list: " + ", ".join(f"{l_norm[k][0]} -> {l_norm[k][1]}" for k in only_l))
            warnings.append('warning: mermaid diagram and "Depends on" list disagree: ' + "; ".join(diffs))
    return [mods[n] for n in order], warnings


def _parse_section_items(lines: Sequence[str], is_ext: bool) -> Tuple[List[str], List[str]]:
    items, recipes, para, code_buf = [], [], [], []
    fence, last_recipe = "", False

    def flush() -> None:
        nonlocal last_recipe
        if para:
            items.append(" ".join(para).strip())
            para.clear()
            last_recipe = False

    for line in lines:
        new_fence, _, toggled = _step_fence(line, fence)
        if toggled:
            if new_fence:
                flush()
            elif code_buf:
                items.append("\n".join(code_buf))
                code_buf.clear()
            fence = new_fence
            continue
        if fence:
            code_buf.append(line)
            continue
        s = line.strip()
        if not s:
            flush()
            continue
        bm = re.match(r"^\s*(?:[-*]|\d+\.)\s+(.*)$", line)
        if bm and bm.group(1).strip():
            flush()
            txt = bm.group(1).strip()
            items.append(txt)
            if is_ext:
                recipes.append(txt)
                last_recipe = True
        elif is_ext and re.match(r"(?i)^to\s+add\b", s):
            flush()
            items.append(s)
            recipes.append(s)
            last_recipe = True
        elif items and re.match(r"^\s{2,}\S", line) and not para:
            items[-1] = f"{items[-1]} {s}"
            if last_recipe and recipes:
                recipes[-1] = items[-1]
        else:
            para.append(s)
    flush()
    return items, (recipes or list(items)) if is_ext else []


def parse_markdown(text: str) -> ParsedMap:
    """Parse an architecture map Markdown document into modules, sections, and warnings."""
    title, raw_sections = _split_heading_sections(text)
    modules, warnings, extras = [], [], []
    known: Dict[str, Section] = {}
    known_low = {k.lower(): k for k in KNOWN_SECTIONS}

    for heading, lines in raw_sections:
        low = heading.strip().lower()
        if low == LAYERS_HEADING:
            mods, warns = _parse_layers_section(lines)
            modules.extend(mods)
            warnings.extend(warns)
            continue
        items, recipes = _parse_section_items(lines, low == "extension points")
        if low in known_low:
            sec = known.setdefault(known_low[low], Section(known_low[low]))
            sec.items.extend(items)
            sec.recipes.extend(recipes)
        else:
            extras.append(Section(heading, items, recipes))
    return ParsedMap(title, modules, [known[k] for k in KNOWN_SECTIONS if k in known] + extras, warnings)


def _find_back_edges(names: Sequence[str], adj: Dict[str, List[str]]) -> Tuple[Set[Tuple[str, str]], Set[str]]:
    color = {n: 0 for n in names}
    back_edges: Set[Tuple[str, str]] = set()
    cycle_nodes: Set[str] = set()
    for start in names:
        if color[start]:
            continue
        color[start] = 1
        stack: List[Tuple[str, int]] = [(start, 0)]
        while stack:
            u, idx = stack[-1]
            if idx < len(adj[u]):
                stack[-1] = (u, idx + 1)
                v = adj[u][idx]
                if color[v] == 1:
                    back_edges.add((u, v))
                    cycle_nodes.update((u, v))
                elif color[v] == 0:
                    color[v] = 1
                    stack.append((v, 0))
            else:
                color[u] = 2
                stack.pop()
    return back_edges, cycle_nodes


def _assign_rows(names: Sequence[str], dag_adj: Dict[str, List[str]]) -> Dict[str, int]:
    heights: Dict[str, int] = {}
    for start in names:
        if start in heights:
            continue
        stack: List[Tuple[str, bool]] = [(start, False)]
        while stack:
            u, done = stack.pop()
            if u in heights:
                continue
            if done:
                heights[u] = 0 if not dag_adj[u] else 1 + max(heights[v] for v in dag_adj[u])
            else:
                stack.append((u, True))
                stack.extend((v, False) for v in dag_adj[u] if v not in heights)
    max_h = max(heights.values(), default=0)
    return {n: max_h - heights[n] for n in names}


def _order_layers(rows: List[List[str]], dag_adj: Dict[str, List[str]], rev_adj: Dict[str, List[str]]) -> List[List[str]]:
    ordered = [sorted(r) for r in rows]

    def sweep(indices: Sequence[int], nbrs: Dict[str, List[str]]) -> None:
        pos = {n: (i / max(1, len(r) - 1) if len(r) > 1 else 0.5) for r in ordered for i, n in enumerate(r)}
        for r_idx in indices:
            scored = [(sum(pos[p] for p in nbrs[n]) / len(nbrs[n]) if nbrs[n] else pos[n], i, n) for i, n in enumerate(ordered[r_idx])]
            scored.sort()
            ordered[r_idx] = [x[2] for x in scored]

    for _ in range(3):
        sweep(range(1, len(ordered)), rev_adj)
        sweep(range(len(ordered) - 2, -1, -1), dag_adj)
    return ordered


def _route_edges(
    names: Sequence[str],
    adj: Dict[str, List[str]],
    dag_adj: Dict[str, List[str]],
    rev_adj: Dict[str, List[str]],
    back_edges: Set[Tuple[str, str]],
    nodes: Dict[str, NodeLayout],
    max_x: float,
) -> Tuple[List[EdgeLayout], float]:
    out_p, in_p = {}, {}
    for u in names:
        kids = sorted(dag_adj[u], key=lambda v: (nodes[v].cx, v))
        for i, v in enumerate(kids):
            out_p[(u, v)] = nodes[u].x + nodes[u].w * (0.2 + 0.6 * (0.5 if len(kids) == 1 else i / (len(kids) - 1)))
    for v in names:
        parents = sorted(rev_adj[v], key=lambda u: (nodes[u].cx, u))
        for i, u in enumerate(parents):
            in_p[(u, v)] = nodes[v].x + nodes[v].w * (0.2 + 0.6 * (0.5 if len(parents) == 1 else i / (len(parents) - 1)))

    edges: List[EdgeLayout] = []
    b_idx = 0
    for u in names:
        for v in adj[u]:
            nu, nv = nodes[u], nodes[v]
            if (u, v) in back_edges:
                b_idx += 1
                if u == v:
                    sx, sy, ex, ey, ox = nu.x + nu.w, nu.cy - 9.0, nu.x + nu.w + 2.0, nu.cy + 9.0, nu.x + nu.w + 46.0
                    path = f"M{sx:.1f},{sy:.1f} C{ox:.1f},{sy - 28:.1f} {ox:.1f},{ey + 28:.1f} {ex:.1f},{ey:.1f}"
                    max_x = max(max_x, ox + 20.0)
                elif nu.row == nv.row:
                    cy = nu.y - 36.0 - (b_idx % 3) * 10.0
                    path = f"M{nu.cx:.1f},{nu.y - 1:.1f} C{nu.cx:.1f},{cy:.1f} {nv.cx:.1f},{cy:.1f} {nv.cx:.1f},{nv.y - 3:.1f}"
                else:
                    bow = max(nu.x + nu.w, nv.x + nv.w) + 42.0 + (b_idx % 4) * 14.0
                    path = f"M{nu.x + nu.w:.1f},{nu.cy:.1f} C{bow:.1f},{nu.cy:.1f} {bow:.1f},{nv.cy:.1f} {nv.x + nv.w + 3:.1f},{nv.cy:.1f}"
                    max_x = max(max_x, bow + 20.0)
                edges.append(EdgeLayout(u, v, path, True))
            else:
                sx, sy, ex, ey = out_p[(u, v)], nu.y + nu.h, in_p[(u, v)], nv.y - 2.0
                dy = (ey - sy) * 0.48
                bend = (28.0 if (nu.row + nv.row) % 2 == 0 else -28.0) if (nv.row - nu.row > 1 and abs(sx - ex) < 40.0) else 0.0
                path = f"M{sx:.1f},{sy:.1f} C{sx + bend:.1f},{sy + dy:.1f} {ex + bend:.1f},{ey - dy:.1f} {ex:.1f},{ey:.1f}"
                edges.append(EdgeLayout(u, v, path, False))
    return edges, max_x


def compute_layout(modules: Sequence[Module]) -> GraphLayout:
    """Compute layered DAG coordinates and smooth cubic Bezier edge paths."""
    if not modules:
        return GraphLayout({}, [], 0.0, 0.0)
    mod_map = {m.name: m for m in modules}
    names = sorted(mod_map)
    adj = {n: sorted(set(mod_map[n].depends_on)) for n in names}
    back_edges, cycle_nodes = _find_back_edges(names, adj)
    dag_adj = {n: [v for v in adj[n] if (n, v) not in back_edges] for n in names}
    rev_adj: Dict[str, List[str]] = {n: [] for n in names}
    for u in names:
        for v in dag_adj[u]:
            rev_adj[v].append(u)

    row_of = _assign_rows(names, dag_adj)
    num_rows = max(row_of.values(), default=0) + 1
    raw_rows: List[List[str]] = [[] for _ in range(num_rows)]
    for n in names:
        raw_rows[row_of[n]].append(n)
    ordered_rows = _order_layers(raw_rows, dag_adj, rev_adj)

    widths = {
        n: max(132.0, min(620.0, len(n) * 8.2 + 38.0 + (18.0 if n in cycle_nodes else 0.0) + (16.0 if mod_map[n].external else 0.0)))
        for n in names
    }
    row_widths = [sum(widths[n] for n in r) + GAP_X * max(0, len(r) - 1) for r in ordered_rows]
    content_w = max(row_widths, default=200.0)
    nodes: Dict[str, NodeLayout] = {}
    for r_idx, row in enumerate(ordered_rows):
        cur_x, y = PAD_X + (content_w - row_widths[r_idx]) / 2.0, PAD_Y + r_idx * ROW_STEP
        for n in row:
            nodes[n] = NodeLayout(n, cur_x, y, widths[n], BOX_H, r_idx, n in cycle_nodes, mod_map[n].external)
            cur_x += widths[n] + GAP_X

    edges, max_x = _route_edges(names, adj, dag_adj, rev_adj, back_edges, nodes, PAD_X * 2 + content_w)
    return GraphLayout(nodes, edges, max_x, PAD_Y * 2 + (num_rows - 1) * ROW_STEP + BOX_H)


def _render_svg(parsed: ParsedMap, layout: GraphLayout, used_by: Dict[str, List[str]]) -> str:
    if not parsed.modules:
        return '<div class="empty-diagram" role="status"><p>No modules are listed under <strong>Layers and dependency direction</strong>.</p></div>'
    markers = "".join(
        f'<marker id="arrow-{k}" viewBox="0 0 10 10" refX="8" refY="5" markerWidth="7" markerHeight="7" orient="auto">'
        f'<path class="arrow-{k}" d="M1,1.5 L9,5 L1,8.5 Z"/></marker>'
        for k in ("default", "out", "in", "cycle")
    )
    parts = [
        f'<svg id="diagram-svg" viewBox="0 0 {layout.width:.1f} {layout.height:.1f}" '
        f'preserveAspectRatio="xMidYMid meet" role="img" aria-label="Architecture dependency diagram">',
        f'<defs>{markers}</defs><g id="viewport"><g class="edges-layer">',
    ]
    for e in layout.edges:
        cls, mk = ("edge edge-cycle", "url(#arrow-cycle)") if e.is_back else ("edge", "url(#arrow-default)")
        parts.append(
            f'<path class="{cls}" data-src="{esc_html(e.src)}" data-dst="{esc_html(e.dst)}" '
            f'data-back="{1 if e.is_back else 0}" d="{e.path}" marker-end="{mk}"/>'
        )
    parts.append('</g><g class="nodes-layer">')
    mod_map = {m.name: m for m in parsed.modules}
    for name in sorted(layout.nodes, key=lambda n: (layout.nodes[n].row, layout.nodes[n].x, n)):
        nl, mod = layout.nodes[name], mod_map[name]
        cls = " ".join(["node"] + (["node-external"] if nl.external else []) + (["node-cycle"] if nl.in_cycle else []))
        aria = f"{name}, depends on {len(mod.depends_on)} modules, used by {len(used_by.get(name, []))}"
        tx = nl.cx - (7.0 if nl.in_cycle else 0.0)
        bx, by = nl.x + nl.w - 13.0, nl.y + 13.0
        badge = (
            f'<circle class="cycle-badge" cx="{bx:.1f}" cy="{by:.1f}" r="7.5"/>'
            f'<text class="cycle-badge-text" x="{bx:.1f}" y="{by + 3.5:.1f}" text-anchor="middle">!</text>'
            if nl.in_cycle else ""
        )
        parts.append(
            f'<g class="{cls}" data-id="{esc_html(name)}" tabindex="0" role="button" aria-pressed="false" aria-label="{esc_html(aria)}">'
            f"<title>{esc_html(name)}: {esc_html(mod.owns)}</title>"
            f'<rect class="node-box" x="{nl.x:.1f}" y="{nl.y:.1f}" width="{nl.w:.1f}" height="{nl.h:.1f}" rx="8" ry="8"/>'
            f'<text class="node-label" x="{tx:.1f}" y="{nl.cy + 4.5:.1f}" text-anchor="middle">{esc_html(name)}</text>{badge}</g>'
        )
    parts.append("</g></g></svg>")
    return "\n".join(parts)


def _render_sections(sections: Sequence[Section]) -> str:
    cards = []
    for sec in sections:
        if not sec.items:
            body = '<p class="muted">None listed.</p>'
        elif len(sec.items) == 1:
            body = f"<p>{esc_html(sec.items[0])}</p>"
        else:
            body = "<ul>" + "".join(f"<li>{esc_html(it)}</li>" for it in sec.items) + "</ul>"
        cards.append(f'<section class="card"><h2>{esc_html(sec.title)}</h2><div class="card-body">{body}</div></section>')
    return "\n".join(cards)


def render_html(raw_bytes: bytes, map_path_display: str, script_path_display: str) -> Tuple[str, ParsedMap, int]:
    """Render raw MAP.md bytes into a deterministic self-contained HTML page."""
    digest = hashlib.sha256(raw_bytes).hexdigest()
    parsed = parse_markdown(raw_bytes.decode("utf-8", errors="replace"))
    layout = compute_layout(parsed.modules)
    used_by: Dict[str, List[str]] = {m.name: [] for m in parsed.modules}
    for m in parsed.modules:
        for dep in m.depends_on:
            if dep in used_by:
                used_by[dep].append(m.name)
    used_by = {k: sorted(set(v)) for k, v in used_by.items()}

    data_obj = {
        "modules": {
            m.name: {
                "name": m.name, "owns": m.owns, "dependsOn": sorted(set(m.depends_on)),
                "usedBy": used_by.get(m.name, []), "external": m.external,
                "inCycle": bool(layout.nodes.get(m.name) and layout.nodes[m.name].in_cycle),
            }
            for m in sorted(parsed.modules, key=lambda x: x.name)
        },
        "extensionPoints": [r for s in parsed.sections if s.title.lower() == "extension points" for r in s.recipes],
        "knownDebt": [it for s in parsed.sections if s.title.lower() == "known debt" for it in s.items],
    }

    edge_count = len(layout.edges)
    ext_count = sum(1 for m in parsed.modules if m.external)
    cycle_count = sum(1 for nl in layout.nodes.values() if nl.in_cycle)
    pills = [f'<span class="pill">{len(parsed.modules)} modules</span>', f'<span class="pill">{edge_count} dependencies</span>']
    if ext_count:
        pills.append(f'<span class="pill pill-ext">{ext_count} external</span>')
    if cycle_count:
        pills.append(f'<span class="pill pill-cycle">{cycle_count} in cycle</span>')

    gen_line = f"Generated from {map_path_display} (sha256 {digest[:12]}). Regenerate: python3 {script_path_display} {map_path_display}"
    subs = {
        "__TITLE__": esc_html(parsed.title), "__SHA256__": digest, "__PILLS__": "".join(pills),
        "__GEN_LINE__": esc_html(gen_line), "__SVG__": _render_svg(parsed, layout, used_by),
        "__SECTIONS__": _render_sections(parsed.sections), "__JSON_DATA__": safe_json(data_obj),
    }
    page = HTML_TEMPLATE
    for k, v in subs.items():
        page = page.replace(k, v)
    return page.replace("\r\n", "\n").rstrip("\n") + "\n", parsed, edge_count


HTML_TEMPLATE = """<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src data:">
<meta name="map-sha256" content="__SHA256__">
<title>__TITLE__</title>
<style>
:root{--bg:#f8fafc;--surface:#fff;--alt:#f1f5f9;--text:#0f172a;--muted:#475569;--border:#cbd5e1;--nfill:#fff;--nstroke:#334155;--edge:#64748b;--accent:#2563eb;--out:#0f766e;--in:#7c3aed;--cycle:#b45309;--cbg:#fef3c7;--ebg:#f8fafc}
@media (prefers-color-scheme:dark){:root{--bg:#0b1120;--surface:#111827;--alt:#1e293b;--text:#f1f5f9;--muted:#94a3b8;--border:#334155;--nfill:#1e293b;--nstroke:#94a3b8;--edge:#64748b;--accent:#60a5fa;--out:#2dd4bf;--in:#c084fc;--cycle:#fbbf24;--cbg:#451a03;--ebg:#0f172a}}
*{box-sizing:border-box}
body{margin:0;background:var(--bg);color:var(--text);font:14px/1.55 ui-sans-serif,system-ui,-apple-system,"Segoe UI",Roboto,sans-serif}
.wrap{max-width:1440px;margin:0 auto;padding:20px 24px 40px}
header{margin-bottom:18px;border-bottom:1px solid var(--border);padding-bottom:14px}
.head-top{display:flex;flex-wrap:wrap;align-items:baseline;justify-content:space-between;gap:12px}
h1{margin:0;font-size:1.55rem}
.pills{display:flex;flex-wrap:wrap;gap:8px}
.pill{padding:2px 10px;border-radius:999px;background:var(--alt);border:1px solid var(--border);font-size:12px;font-weight:600}
.pill-ext{border-style:dashed}.pill-cycle{border-color:var(--cycle);color:var(--cycle);background:var(--cbg)}
.gen-line{margin:8px 0 0;color:var(--muted);font:12px/1.5 ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;overflow-wrap:anywhere}
.workspace{display:grid;grid-template-columns:minmax(0,1fr) 340px;gap:16px;align-items:start;margin-bottom:22px}
@media (max-width:960px){.workspace{grid-template-columns:1fr}}
.diagram-card,.inspector,.card{background:var(--surface);border:1px solid var(--border);border-radius:10px}
.toolbar{display:flex;flex-wrap:wrap;align-items:center;justify-content:space-between;gap:10px;padding:10px 12px;border-bottom:1px solid var(--border)}
.search-box{display:flex;align-items:center;gap:8px;flex:1;min-width:200px}
.search-box input{width:100%;max-width:300px;padding:6px 10px;border:1px solid var(--border);border-radius:6px;background:var(--bg);color:var(--text);font:inherit}
.search-count{font-size:12px;color:var(--muted);white-space:nowrap}.zoom-controls{display:flex;gap:6px;align-items:center}
button{padding:5px 10px;border:1px solid var(--border);border-radius:6px;background:var(--alt);color:var(--text);font:600 12px/1.2 inherit;cursor:pointer}
button:hover{border-color:var(--accent)}button:focus-visible,input:focus-visible{outline:2px solid var(--accent);outline-offset:2px}
.canvas-shell{position:relative;overflow:auto;height:clamp(320px,58vh,640px);background:var(--bg);cursor:grab;user-select:none}
.canvas-shell.dragging{cursor:grabbing}.canvas-shell svg{display:block;width:100%;height:100%}
.empty-diagram{padding:48px 24px;text-align:center;color:var(--muted)}
.legend{display:flex;flex-wrap:wrap;gap:14px;padding:9px 12px;border-top:1px solid var(--border);font-size:12px;color:var(--muted)}
.legend-item{display:inline-flex;align-items:center;gap:6px}
.swatch{display:inline-block;width:16px;height:10px;border-radius:3px;border:1.5px solid var(--nstroke);background:var(--nfill)}
.swatch-ext{border-style:dashed;background:var(--ebg)}.swatch-out{border-color:var(--out);background:var(--out)}.swatch-in{border-color:var(--in);background:var(--in)}
.swatch-cycle{width:14px;height:14px;border-radius:50%;border:none;background:var(--cycle);color:#fff;font:700 10px/14px inherit;text-align:center}
.edge{fill:none;stroke:var(--edge);stroke-width:1.6;transition:opacity .15s,stroke .15s,stroke-width .15s}.edge-cycle{stroke:var(--cycle);stroke-dasharray:6 4}
.arrow-default{fill:var(--edge)}.arrow-out{fill:var(--out)}.arrow-in{fill:var(--in)}.arrow-cycle{fill:var(--cycle)}
.node{cursor:pointer;transition:opacity .15s}.node:focus{outline:none}.node:focus-visible .node-box{stroke:var(--accent);stroke-width:2.8}
.node-box{fill:var(--nfill);stroke:var(--nstroke);stroke-width:1.6;transition:stroke .15s,stroke-width .15s}.node-external .node-box{stroke-dasharray:6 4;fill:var(--ebg)}
.node-label{fill:var(--text);font:600 13px/1 ui-sans-serif,system-ui,sans-serif;pointer-events:none}
.cycle-badge{fill:var(--cycle)}.cycle-badge-text{fill:#fff;font:700 10px/1 ui-sans-serif,system-ui,sans-serif;pointer-events:none}
.is-dimmed{opacity:.18}
.node.is-focal .node-box,.node.is-selected .node-box,.node.is-match .node-box{stroke:var(--accent);stroke-width:2.6}
.node.is-outgoing .node-box{stroke:var(--out);stroke-width:2.4}.node.is-incoming .node-box{stroke:var(--in);stroke-width:2.4}
.edge.is-outgoing{stroke:var(--out);stroke-width:2.4}.edge.is-incoming{stroke:var(--in);stroke-width:2.4}
.inspector{padding:16px;position:sticky;top:16px}.inspector-head{display:flex;align-items:flex-start;justify-content:space-between;gap:8px;margin-bottom:10px}
.inspector h2{margin:0;font-size:1.1rem;overflow-wrap:anywhere}.inspector h3{margin:14px 0 6px;font-size:12px;text-transform:uppercase;letter-spacing:.04em;color:var(--muted)}
.inspector p,.inspector li,.card-body p,.card-body li{margin:4px 0;overflow-wrap:anywhere;word-break:break-word}.inspector ul,.card-body ul{margin:0;padding-left:18px}
.chips{display:flex;flex-wrap:wrap;gap:6px}.chip{padding:3px 9px;border-radius:999px;font-size:12px;border:1px solid var(--border);background:var(--alt);color:var(--text)}
.chip:hover{border-color:var(--accent);color:var(--accent)}.muted{color:var(--muted)}
.sections-grid{display:grid;grid-template-columns:repeat(auto-fit,minmax(320px,1fr));gap:16px}
.card{padding:16px}.card h2{margin:0 0 10px;font-size:1.05rem;border-bottom:1px solid var(--border);padding-bottom:6px}
@media (prefers-reduced-motion:reduce){*{transition:none!important;animation:none!important}}
@media print{
:root{--bg:#fff;--surface:#fff;--alt:#f8fafc;--text:#000;--muted:#333;--border:#999;--nfill:#fff;--nstroke:#111;--edge:#444}
body{background:#fff;color:#000}.toolbar,.inspector{display:none}.workspace,.sections-grid{display:block}
.canvas-shell{height:auto;max-height:none;overflow:visible;background:#fff}.canvas-shell svg{width:100%!important;height:auto!important}
#viewport{transform:none!important}.card{break-inside:avoid;margin-bottom:12px}
}
</style>
</head>
<body>
<div class="wrap">
<header><div class="head-top"><h1>__TITLE__</h1><div class="pills">__PILLS__</div></div><p class="gen-line">__GEN_LINE__</p></header>
<main>
<div class="workspace">
<div class="diagram-card">
<div class="toolbar">
<div class="search-box"><input id="search-input" type="search" placeholder="Filter modules by name or responsibility..." aria-label="Filter modules"><span id="search-count" class="search-count"></span></div>
<div class="zoom-controls"><button type="button" id="zoom-out" aria-label="Zoom out">-</button><button type="button" id="zoom-reset" aria-label="Reset zoom">100%</button><button type="button" id="zoom-in" aria-label="Zoom in">+</button><button type="button" id="zoom-fit" aria-label="Fit diagram">Fit</button></div>
</div>
<div id="canvas-shell" class="canvas-shell">__SVG__</div>
<div class="legend" aria-label="Diagram legend">
<span class="legend-item">A &rarr; B means A depends on B</span>
<span class="legend-item"><span class="swatch swatch-out"></span>Depends on</span>
<span class="legend-item"><span class="swatch swatch-in"></span>Used by</span>
<span class="legend-item"><span class="swatch swatch-ext"></span>External / unlisted</span>
<span class="legend-item"><span class="swatch swatch-cycle">!</span>Cycle participant</span>
</div>
</div>
<aside id="inspector" class="inspector" aria-live="polite"></aside>
</div>
<div class="sections-grid">__SECTIONS__</div>
</main>
</div>
<script type="application/json" id="map-data">__JSON_DATA__</script>
<script>
(function(){
"use strict";
var byId=function(id){return document.getElementById(id);};
var data=byId("map-data")?JSON.parse(byId("map-data").textContent):{modules:{},extensionPoints:[],knownDebt:[]};
var mods=data.modules||{},svg=byId("diagram-svg"),vp=byId("viewport"),shell=byId("canvas-shell"),panel=byId("inspector");
var nodes=svg?Array.prototype.slice.call(svg.querySelectorAll(".node")):[];
var edges=svg?Array.prototype.slice.call(svg.querySelectorAll(".edge")):[];
var selected=null,hovered=null,query="",scale=1,tx=0,ty=0,dragging=false,moved=false,sx=0,sy=0;

function mentionsWord(text,word){
  if(!text||!word)return false;
  var low=text.toLowerCase(),w=word.toLowerCase(),idx=0;
  while((idx=low.indexOf(w,idx))!==-1){
    var b=idx>0?text.charAt(idx-1):"",a=idx+w.length<text.length?text.charAt(idx+w.length):"";
    if((!b||!/[A-Za-z0-9_]/.test(b))&&(!a||!/[A-Za-z0-9_]/.test(a)))return true;
    idx+=1;
  }
  return false;
}
function el(tag,cls,txt){var n=document.createElement(tag);if(cls)n.className=cls;if(txt!==undefined)n.textContent=txt;return n;}
function applyTransform(){
  if(vp)vp.setAttribute("transform","translate("+tx.toFixed(1)+" "+ty.toFixed(1)+") scale("+scale.toFixed(3)+")");
  if(byId("zoom-reset"))byId("zoom-reset").textContent=Math.round(scale*100)+"%";
}
function updateHighlights(){
  var focus=hovered||selected,q=query.trim().toLowerCase(),matches=Object.create(null),hit=0;
  if(q)Object.keys(mods).forEach(function(k){
    var m=mods[k];
    if(m.name.toLowerCase().indexOf(q)!==-1||(m.owns&&m.owns.toLowerCase().indexOf(q)!==-1)){matches[k]=true;hit+=1;}
  });
  if(byId("search-count"))byId("search-count").textContent=q?(hit+" / "+nodes.length+" matched"):"";
  var outS=Object.create(null),inS=Object.create(null);
  if(focus&&mods[focus]){mods[focus].dependsOn.forEach(function(d){outS[d]=true;});mods[focus].usedBy.forEach(function(u){inS[u]=true;});}
  nodes.forEach(function(g){
    var id=g.getAttribute("data-id");
    g.classList.remove("is-dimmed","is-focal","is-selected","is-outgoing","is-incoming","is-match");
    g.setAttribute("aria-pressed",id===selected?"true":"false");
    if(id===selected)g.classList.add("is-selected");
    if(focus)g.classList.add(id===focus?"is-focal":(outS[id]?"is-outgoing":(inS[id]?"is-incoming":"is-dimmed")));
    else if(q)g.classList.add(matches[id]?"is-match":"is-dimmed");
  });
  edges.forEach(function(p){
    var src=p.getAttribute("data-src"),dst=p.getAttribute("data-dst"),mk=p.getAttribute("data-back")==="1"?"url(#arrow-cycle)":"url(#arrow-default)";
    p.classList.remove("is-dimmed","is-outgoing","is-incoming");
    if(focus){
      if(src===focus){p.classList.add("is-outgoing");mk="url(#arrow-out)";}
      else if(dst===focus){p.classList.add("is-incoming");mk="url(#arrow-in)";}
      else p.classList.add("is-dimmed");
    }else if(q&&!matches[src]&&!matches[dst])p.classList.add("is-dimmed");
    p.setAttribute("marker-end",mk);
  });
}
function renderInspector(){
  while(panel.firstChild)panel.removeChild(panel.firstChild);
  if(!selected||!mods[selected]){
    panel.appendChild(el("h2","","Module details"));
    panel.appendChild(el("p","muted","Select a module to inspect what it owns, its dependencies, dependents, extension points, and known debt."));
    panel.appendChild(el("p","muted","Keyboard: Tab to move, Enter to select, Escape to clear. Ctrl+Wheel to zoom, drag to pan."));
    return;
  }
  var m=mods[selected],head=el("div","inspector-head"),clr=el("button","","Clear");
  head.appendChild(el("h2","",m.name));clr.type="button";clr.addEventListener("click",function(){selectNode(null);});
  head.appendChild(clr);panel.appendChild(head);
  if(m.external||m.inCycle){
    var tags=el("div","pills");
    if(m.external)tags.appendChild(el("span","pill pill-ext","External"));
    if(m.inCycle)tags.appendChild(el("span","pill pill-cycle","In cycle"));
    panel.appendChild(tags);
  }
  panel.appendChild(el("h3","","Owns"));panel.appendChild(el("p",m.owns?"":"muted",m.owns||"No description."));
  function addChips(title,list){
    panel.appendChild(el("h3","",title+" ("+list.length+")"));
    if(!list.length){panel.appendChild(el("p","muted","None"));return;}
    var box=el("div","chips");
    list.forEach(function(name){var b=el("button","chip",name);b.type="button";b.addEventListener("click",function(){selectNode(name);});box.appendChild(b);});
    panel.appendChild(box);
  }
  function addHits(title,src){
    var hits=(src||[]).filter(function(t){return mentionsWord(t,m.name);});
    panel.appendChild(el("h3","",title+" ("+hits.length+")"));
    if(!hits.length){panel.appendChild(el("p","muted","None mention this module."));return;}
    var ul=el("ul");hits.forEach(function(t){ul.appendChild(el("li","",t));});panel.appendChild(ul);
  }
  addChips("Depends on",m.dependsOn);addChips("Used by",m.usedBy);
  addHits("Extension points",data.extensionPoints);addHits("Known debt",data.knownDebt);
}
function selectNode(id){selected=id&&mods[id]?id:null;updateHighlights();renderInspector();}
nodes.forEach(function(g){
  var id=g.getAttribute("data-id");
  g.addEventListener("mouseenter",function(){hovered=id;updateHighlights();});
  g.addEventListener("mouseleave",function(){if(hovered===id)hovered=null;updateHighlights();});
  g.addEventListener("focus",function(){hovered=id;updateHighlights();});
  g.addEventListener("blur",function(){if(hovered===id)hovered=null;updateHighlights();});
  g.addEventListener("click",function(e){e.stopPropagation();selectNode(id);});
  g.addEventListener("keydown",function(e){if(e.key==="Enter"||e.key===" "){e.preventDefault();selectNode(id);}});
});
document.addEventListener("keydown",function(e){if(e.key==="Escape"&&selected)selectNode(null);});
if(byId("search-input"))byId("search-input").addEventListener("input",function(e){query=e.target.value;updateHighlights();});
function onId(id,fn){var b=byId(id);if(b)b.addEventListener("click",fn);}
onId("zoom-in",function(){scale=Math.min(4,scale*1.2);applyTransform();});
onId("zoom-out",function(){scale=Math.max(0.25,scale/1.2);applyTransform();});
onId("zoom-reset",function(){scale=1;tx=0;ty=0;applyTransform();});
onId("zoom-fit",function(){scale=1;tx=0;ty=0;applyTransform();});
if(shell){
  shell.addEventListener("wheel",function(e){if(!(e.ctrlKey||e.metaKey))return;e.preventDefault();scale=Math.max(0.25,Math.min(4,scale*(e.deltaY<0?1.12:1/1.12)));applyTransform();},{passive:false});
  shell.addEventListener("mousedown",function(e){if(e.button!==0||e.target.closest(".node"))return;dragging=true;moved=false;sx=e.clientX;sy=e.clientY;shell.classList.add("dragging");});
  window.addEventListener("mousemove",function(e){
    if(!dragging||!svg)return;
    var r=svg.getBoundingClientRect(),vb=svg.viewBox.baseVal;
    var k=(r.width&&r.height&&vb&&vb.width&&vb.height)?Math.max(vb.width/r.width,vb.height/r.height):1;
    var dx=e.clientX-sx,dy=e.clientY-sy;
    if(Math.abs(dx)>2||Math.abs(dy)>2)moved=true;
    sx=e.clientX;sy=e.clientY;tx+=dx*k;ty+=dy*k;applyTransform();
  });
  window.addEventListener("mouseup",function(){if(!dragging)return;dragging=false;shell.classList.remove("dragging");if(!moved&&selected)selectNode(null);});
}
renderInspector();updateHighlights();
})();
</script>
</body>
</html>
"""


def main(argv: Optional[Sequence[str]] = None) -> int:
    parser = argparse.ArgumentParser(description="Generate a self-contained interactive HTML diagram from MAP.md.")
    parser.add_argument("map_file", nargs="?", default="docs/architecture/MAP.md", help="Path to MAP.md")
    parser.add_argument("-o", "--output", default=None, help="Output HTML path")
    parser.add_argument("--check", action="store_true", help="Exit 0 if output matches, else 1")
    args = parser.parse_args(argv)

    map_path = Path(args.map_file)
    if not map_path.is_file():
        print(f"error: map file not found: {args.map_file}", file=sys.stderr)
        return 2

    out_path = Path(args.output) if args.output else map_path.with_suffix(".html")
    map_display, script_display = display_path(args.map_file), display_path(sys.argv[0])
    out_display = args.output if args.output else str(out_path)
    html_text, parsed, edge_count = render_html(map_path.read_bytes(), map_display, "<skill folder>/scripts/map-diagram.py")
    html_bytes = html_text.encode("utf-8")
    for warning in parsed.warnings:
        print(warning, file=sys.stderr)

    if args.check:
        if out_path.is_file() and out_path.read_bytes() == html_bytes:
            return 0
        print(f"stale: {out_display} does not match {args.map_file}; run: python3 {script_display} {args.map_file}", file=sys.stderr)
        return 1

    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_bytes(html_bytes)
    print(f"wrote {out_display} ({len(parsed.modules)} modules, {edge_count} dependencies)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
