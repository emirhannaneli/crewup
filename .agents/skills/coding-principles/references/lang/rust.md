# Rust

Verified against stable Rust, `serde 1`, `thiserror 2`, and `tokio 1`. Let the type system enforce invariants at compile time instead of relying on runtime checks or defensive cloning.

## Errors and avoiding panics

Propagate recoverable failures with `Result<T, E>` and `?`. In libraries and domain modules, define structured error enums (commonly with `thiserror`) so callers can match on causes; in application entry points and CLIs, an erased context error crate such as `anyhow` fits better (other error crates follow the same typed-versus-erased split). Never call `unwrap()` or `expect()` outside tests and proven startup invariants; prefer `?`, `ok_or`, or `let ... else`.

```rust
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderId(String);

impl OrderId {
    pub fn parse(raw: &str) -> Result<Self, OrderError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(OrderError::EmptyId);
        }
        Ok(Self(trimmed.to_owned()))
    }
}

#[derive(Debug, Error)]
pub enum OrderError {
    #[error("order id must not be empty")]
    EmptyId,
    #[error("order {0} not found")]
    NotFound(String),
}

pub fn total_cents(prices: &[i64]) -> i64 {
    prices.iter().copied().sum()
}
```

## Borrowing, newtypes, and illegal states

Borrow rather than clone: accept `&str` and `&[T]` in function parameters instead of `&String` or `&Vec<T>`. Call `.clone()` only with a clear reason, such as storing an owned copy or moving data across a task boundary, never merely to silence the borrow checker. Model domain states with enums and wrap primitives in newtypes so invalid combinations fail to compile; keep `match` exhaustive on enums you own rather than hiding new variants behind a `_` wildcard.

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OrderState {
    Draft,
    Paid { receipt: String },
    Cancelled { reason: String },
}

pub fn status_label(state: &OrderState) -> &'static str {
    match state {
        OrderState::Draft => "draft",
        OrderState::Paid { .. } => "paid",
        OrderState::Cancelled { .. } => "cancelled",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_each_order_state_to_its_label() {
        assert_eq!(status_label(&OrderState::Draft), "draft");
        assert_eq!(
            status_label(&OrderState::Paid {
                receipt: "rcpt-1".to_owned(),
            }),
            "paid"
        );
    }
}
```

## Traits, iterators, defaults, and modules

Default to generics (`impl Trait` or bounded type parameters) for static dispatch; switch to `dyn Trait` when you need heterogeneous collections, runtime strategy selection, or reduced monomorphization bloat. Prefer `Option` and iterator combinators over manual index loops (`items[i]`) that panic on out-of-bounds access, while keeping chains short enough to read easily. Implement `Default` only when a sensible default value genuinely exists, and use a builder or options struct when construction takes several optional settings. Keep items private by default, use `pub(crate)` for internal cross-module sharing, and expose `pub` items deliberately from `lib.rs`.

## Serialization with `serde`

Separate wire DTOs from domain structs so serialization tags never dictate internal state. Mark request inputs with `#[serde(deny_unknown_fields)]` to reject unexpected fields, and use `#[serde(rename_all = "...")]` when external casing differs. Other serialization crates follow the same DTO boundary rule.

```rust
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateNoteRequest {
    pub note: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct OrderView {
    pub order_id: String,
    pub total_cents: i64,
}
```

## Async and concurrency

On an async runtime such as `tokio` (other async runtimes follow the same rules), never block a worker thread with synchronous I/O or heavy CPU work; offload it with `tokio::task::spawn_blocking`. Design async operations for cancellation safety because a future can be dropped at any `.await` (for example inside `tokio::select!`). Watch `Send + Sync` bounds across `.await` points: never hold a `std::sync::MutexGuard` across an `.await`. Reach for `Arc<Mutex<_>>` only when shared mutation is truly necessary; prefer owned state or message passing via channels.

## Formatting, lints, and tests

Run `cargo fmt` and `cargo clippy -- -D warnings` as standard checks. Place focused unit tests in an in-module `#[cfg(test)] mod tests` block, black-box integration tests under `tests/`, and short usage examples as doc tests in `///` comments (see [../tests.md](../tests.md) for test structure and naming).

## Comments and doc comments

Use `///` doc comments on public items and `//!` for module or crate headers; `rustdoc` renders them as Markdown. Keep the first line a crisp summary sentence because index pages display it alone. Add standard `# Errors` sections on `Result`-returning functions, `# Panics` whenever a function can panic, `# Safety` on `unsafe` items, and short `# Examples` blocks that `cargo test --doc` compiles and runs.

```rust
/// Returns `amount_cents` reduced by `percent`, rounded half-up.
///
/// # Errors
///
/// Returns an error if `percent` is greater than `100`.
pub fn apply_discount(amount_cents: u64, percent: u64) -> Result<u64, &'static str> {
    if percent > 100 {
        return Err("percent must be 0..=100");
    }
    // Integer arithmetic avoids float drift on exact half-cent boundaries.
    Ok((amount_cents * (100 - percent) + 50) / 100)
}
```
