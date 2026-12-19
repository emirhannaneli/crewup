# Comments and doc comments

Comments explain what the code cannot express on its own: why a choice was made, a domain constraint, a trade-off, or a trap waiting for the next reader. Never write a comment that restates what the code already shows.

## Naming before commenting

When a block needs a comment to explain what it does, improve the code first. A clear variable name, a named constant, or a small extracted function communicates intent directly and stays checked by the compiler or linter (see [readability.md](readability.md)).

## Public API doc comments

Every public module, type, or function carries a doc comment stating what callers can rely on without reading the body: purpose, parameters with units and bounds, return value, errors or exceptions raised, side effects, thread or async safety, and a short example when usage is non-obvious.

Write doc comments in the ecosystem's standard form -- the format the project's doc tool and editor already parse. Examples include KDoc, Javadoc, godoc, rustdoc, Python docstrings, and TSDoc; unlisted ecosystems follow the same rule of matching the native doc tool and repository convention.

## Why and where it can grow

A deliberate choice with a known edge (a limit, a shortcut, a fixed set that may widen, a seam where a new variant would plug in) carries a comment with three parts: why this was chosen now, the signal that it has outgrown its place, and where the change would go. Examples are a size cap, an in-memory store, a single supported provider, or a strategy chosen by a switch; any decision with a foreseeable next form follows the same rule. The comment names the direction and builds nothing for it: the code stays as small as today's need (see [../SKILL.md](../SKILL.md)), so the next reader extends it in the right place instead of rediscovering the reason or working around it.

## Comment hygiene

- Delete commented-out code rather than leaving it behind; version control preserves history.
- Every `TODO` or `FIXME` names an owner or ticket and states the condition that resolves it; unowned notes become permanent noise.
- Update comments in the same change as the code they describe. A stale comment actively misleads and is worse than no comment at all.
- Never narrate the change ("added", "fixed", "now handles") or address the reader; state the invariant that holds in the current code.
- Comment a test with the scenario and expectation only when the test name cannot carry them (see [tests.md](tests.md)).
- Mark every workaround with both the underlying reason and the condition under which it can be removed.
- Match the repository's existing convention for license headers and generated-file banners.

## Review checklist

- Does every inline comment explain why, a constraint, a trade-off, or a trap instead of restating the code?
- Could any explanatory comment be replaced by a clearer name or an extracted function?
- Do public APIs document units, errors, side effects, and concurrency guarantees in the ecosystem's standard doc form?
- Is all commented-out code deleted, and does every remaining `TODO`/`FIXME` name an owner or ticket and a condition?
- Were nearby comments updated alongside behavior changes, with no change narration left behind?
- Does every workaround explain both why it exists and when it can be deleted?
- Does each deliberate limit or extension seam say why it is acceptable now, what signals it is outgrown, and where the change would go?
