# Go

Verified against Go 1.22+. Prefer explicit control flow, small interfaces, and standard-library primitives over abstractions ported from other languages.

## Errors as values

Return `error` for every expected failure; reserve `panic` for unrecoverable programmer bugs, and never ignore a returned error. Wrap errors with `fmt.Errorf("operation %s: %w", id, err)` to add context while preserving the chain. Inspect errors with `errors.Is` and `errors.As`, never string matching or `==`. Use sentinel errors (`var ErrNotFound = errors.New(...)`) when callers only branch on the cause, and typed error structs when callers need structured fields.

## Small interfaces and `context.Context`

Define interfaces in the consuming package, not beside the implementation, and keep them to one to three methods. Accept interfaces as parameters and return concrete structs. Pass `context.Context` as the first parameter (`ctx`) to any function doing I/O or cancellable work; honor cancellation by checking `ctx.Err()` or selecting on `ctx.Done()`, and never store a context inside a struct.

```go
package billing

import (
	"context"
	"errors"
	"fmt"
)

var ErrOrderNotFound = errors.New("order not found")

type Order struct {
	ID    string
	Total int64
}

type OrderReader interface {
	FindByID(ctx context.Context, id string) (Order, error)
}

func LoadOrder(ctx context.Context, orders OrderReader, id string) (Order, error) {
	if err := ctx.Err(); err != nil {
		return Order{}, err
	}
	order, err := orders.FindByID(ctx, id)
	if err != nil {
		return Order{}, fmt.Errorf("load order %s: %w", id, err)
	}
	return order, nil
}
```

## Goroutine lifecycle and concurrency

Before launching a goroutine, decide who stops it and how the caller waits for exit; an unbounded goroutine is a leak. Propagate a cancellable `ctx`, and coordinate concurrent work with `sync.WaitGroup` or a group helper such as `golang.org/x/sync/errgroup` (other concurrency helpers follow the same rule: bounded lifetime and cancellation on failure). Only the sender closes a channel, never a receiver, and protect shared mutable state with a mutex or channel ownership to prevent data races.

```go
package worker

import (
	"context"
	"sync"
)

func RunAll(ctx context.Context, ids []string, work func(context.Context, string) error) error {
	ctx, cancel := context.WithCancel(ctx)
	defer cancel()

	var (
		wg       sync.WaitGroup
		firstErr error
		once     sync.Once
	)
	for _, id := range ids {
		wg.Add(1)
		go func() {
			defer wg.Done()
			if err := work(ctx, id); err != nil {
				once.Do(func() {
					firstErr = err
					cancel()
				})
			}
		}()
	}
	wg.Wait()
	return firstErr
}
```

## Zero values, slices, maps, and `defer`

Design structs so their zero value is usable without a constructor where practical. A `nil` slice works with `len`, `range`, and `append`, whereas writing to a `nil` map panics; initialize maps with `make` or a literal before writing. `defer` runs in LIFO order when the enclosing function returns and evaluates its arguments immediately; avoid `defer` inside loops that hold files or connections, or resources stay open until the function returns.

## Composition, generics, and JSON tags

Prefer a named field over struct embedding for behavior; embedding promotes every exported method and leaks internals into the outer API. Use generics only where they remove real duplication across types, not to replace a small interface or one concrete type. On JSON structs, declare explicit `json:"field_name"` tags, remember unexported fields are silently skipped by `encoding/json`, and separate wire DTOs from domain structs when field visibility differs.

## Testing, injected time, and checks

Inject clocks (`func() time.Time`) and randomness (`*rand.Rand`) instead of calling `time.Now` or global random functions inside logic under test. Write table-driven tests with `t.Run` so each case reads clearly (see [../tests.md](../tests.md)), and call `t.Helper()` in shared assertion helpers so failures report the caller's line.

```go
package expiry

import (
	"testing"
	"time"
)

func IsExpired(now func() time.Time, deadline time.Time) bool {
	return !now().Before(deadline)
}

func assertBool(t *testing.T, got, want bool) {
	t.Helper()
	if got != want {
		t.Fatalf("got %v, want %v", got, want)
	}
}

func TestIsExpired(t *testing.T) {
	fixed := time.Date(2026, time.January, 10, 12, 0, 0, 0, time.UTC)
	clock := func() time.Time { return fixed }

	cases := []struct {
		name     string
		deadline time.Time
		want     bool
	}{
		{name: "before deadline", deadline: fixed.Add(time.Minute), want: false},
		{name: "at deadline", deadline: fixed, want: true},
		{name: "after deadline", deadline: fixed.Add(-time.Minute), want: true},
	}

	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			assertBool(t, IsExpired(clock, tc.deadline), tc.want)
		})
	}
}
```

Format with `gofmt`, run `go vet ./...`, run `go test -race ./...` to catch data races, and run a static analyzer such as `staticcheck` (or an aggregator like `golangci-lint`, chosen by the project's existing CI setup; other linters follow the same gate).

## Comments and doc comments

Write doc comments as contiguous `//` lines placed immediately above exported declarations with no blank line between comment and symbol. Start the first sentence with the exact symbol name ("Name does ..."), because `go doc` and `pkg.go.dev` extract that sentence as the summary. Separate paragraphs with an empty `//` line, indent code examples with a tab, and document concurrency safety, context cancellation, and sentinel errors callers check with `errors.Is`. Add one package comment per package.

```go
package pricing

import "errors"

// ErrInvalidPercent reports a discount outside the 0..100 range.
var ErrInvalidPercent = errors.New("percent must be between 0 and 100")

// ApplyDiscount returns amountCents reduced by percent, rounded half-up.
// It returns ErrInvalidPercent when percent is outside 0..100.
func ApplyDiscount(amountCents int64, percent int) (int64, error) {
	if percent < 0 || percent > 100 {
		return 0, ErrInvalidPercent
	}
	// Integer arithmetic avoids float drift on exact half-cent boundaries.
	return (amountCents*int64(100-percent) + 50) / 100, nil
}
```
