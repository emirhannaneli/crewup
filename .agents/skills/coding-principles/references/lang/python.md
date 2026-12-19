# Python

Verified against Python 3.12+, `pytest`, and `ruff`. Prefer explicit types, small data models, and standard-library primitives over untyped dictionaries and silent fallbacks.

## Types, models, and enums

Add type annotations to every public function, method, and module boundary, and run a static type checker such as `mypy` or `pyright` in the development loop (unlisted type checkers follow the same gate). Model structured data with `@dataclass` (or Pydantic models at untrusted boundaries) and `Enum`/`StrEnum` instead of loose `dict[str, Any]` payloads. Never use mutable default arguments (`def f(items: list[str] = [])` shares one list across calls); default to `None` in functions and `field(default_factory=list)` on dataclasses.

```python
from dataclasses import dataclass, field
from enum import StrEnum


class OrderStatus(StrEnum):
    DRAFT = "draft"
    PAID = "paid"


class OrderParseError(ValueError):
    """Raised when raw order input cannot be parsed."""


@dataclass
class Order:
    order_id: str
    status: OrderStatus = OrderStatus.DRAFT
    tags: list[str] = field(default_factory=list)


def parse_total_cents(raw: str) -> int:
    try:
        value = int(raw.strip())
    except ValueError as err:
        raise OrderParseError(f"invalid total: {raw!r}") from err
    if value < 0:
        raise OrderParseError("total must be non-negative")
    return value
```

## Exceptions, resources, and paths

Prefer EAFP (attempt the operation and handle a specific failure) over LBYL (check before acting, which invites check-then-use races), unless a cheap precondition prevents expensive or partial work. Catch specific exception classes; never write a bare `except:` or silently swallow `Exception`. Preserve root causes when translating failures with `raise DomainError(...) from err`.

Manage files, locks, and connections with context managers (`with`) so resources close on every exit path. Use `pathlib.Path` rather than manual path-string joining, and use generators or comprehensions where a single clear expression reads better than accumulator loops.

## Logging, async, imports, and environment

Never use `print` for diagnostics; use `logging.getLogger(__name__)` with lazy `%s` placeholders, and never log secrets, tokens, or raw credentials (see [../backend.md](../backend.md)). Inside `async def` code, never block the event loop with synchronous I/O or heavy CPU work; use async clients or offload blocking work with `asyncio.to_thread`. Keep imports directional to avoid circular imports, extracting shared types into leaf modules or guarding type-only imports under `if TYPE_CHECKING:`.

Isolate every project in a virtual environment and declare dependencies in `pyproject.toml` with pinned lockfiles using tools such as `uv`, `poetry`, or `pip` with a lockfile (unlisted managers follow the same reproducibility rule).

## Linting and tests

Run `ruff check` and `ruff format` alongside the type checker as standard checks (other linters and formatters follow the same gate). Write tests with `pytest` (or `unittest` when the repository standardizes on it; unlisted runners follow the same structure): use fixtures for shared setup, `@pytest.mark.parametrize` for table-driven cases, `tmp_path` for isolated files, and `monkeypatch` for environment or clock overrides (see [../tests.md](../tests.md)).

```python
from pathlib import Path

import pytest


def read_non_empty_lines(path: Path) -> list[str]:
    with path.open(encoding="utf-8") as handle:
        return [line.strip() for line in handle if line.strip()]


@pytest.mark.parametrize(
    ("raw", "expected"),
    [("a\n\nb\n", ["a", "b"]), ("  \n", [])],
)
def test_read_non_empty_lines(tmp_path: Path, raw: str, expected: list[str]) -> None:
    target = tmp_path / "items.txt"
    target.write_text(raw, encoding="utf-8")

    result = read_non_empty_lines(target)

    assert result == expected
```

## Comments and doc comments

Write PEP 257 docstrings (`"""..."""`) on public modules, classes, and functions using one consistent style across the project (Google, NumPy, or reStructuredText, matching existing files and the doc tool). Start with a single-line imperative summary ending in a period, followed by a blank line and sections such as `Args`, `Returns`, and `Raises` for units, bounds, and failure modes. Do not duplicate type annotations already declared in the signature.

```python
def apply_discount(amount_cents: int, percent: int) -> int:
    """Return the discounted total in minor currency units.

    Args:
        amount_cents: Non-negative base amount in cents.
        percent: Whole-number discount from 0 to 100 inclusive.

    Returns:
        Net amount in cents, rounded half-up to the nearest cent.

    Raises:
        ValueError: If amount_cents is negative or percent is outside 0..100.
    """
    if amount_cents < 0 or not 0 <= percent <= 100:
        raise ValueError("invalid discount inputs")
    # Integer rounding avoids float drift on exact half-cent boundaries.
    return (amount_cents * (100 - percent) + 50) // 100
```
