# Go HTTP services

Verified against Go 1.22+ standard library (`net/http`, `database/sql`). Language idioms live in [go.md](go.md); general transaction, logging, and security rules live in [../backend.md](../backend.md).

## Standard-library handlers and routing

Start with `net/http` and Go 1.22 method-and-path patterns (`GET /orders/{id}`, read via `r.PathValue("id")`). Keep each handler a thin adapter: parse inputs, pass `r.Context()` to the service or repository, and translate the result to HTTP. Cap request body size with `http.MaxBytesReader`, decode JSON with `dec.DisallowUnknownFields()`, and reject trailing tokens after the first value. Map domain errors to HTTP status codes in one helper using `errors.Is` and `errors.As` so internal details never leak and authorization failures do not reveal whether a record exists.

```go
package orderhttp

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"net/http"
)

var (
	ErrNotFound  = errors.New("not found")
	ErrForbidden = errors.New("forbidden")
)

type Order struct {
	ID     string `json:"id"`
	Owner  string `json:"owner"`
	Amount int64  `json:"amount"`
}

type OrderService interface {
	Get(ctx context.Context, actor, id string) (Order, error)
	UpdateNote(ctx context.Context, actor, id, note string) error
}

type updateNoteRequest struct {
	Note string `json:"note"`
}

func NewMux(svc OrderService, actorOf func(*http.Request) string) http.Handler {
	mux := http.NewServeMux()
	mux.HandleFunc("GET /orders/{id}", func(w http.ResponseWriter, r *http.Request) {
		order, err := svc.Get(r.Context(), actorOf(r), r.PathValue("id"))
		if err != nil {
			writeError(w, err)
			return
		}
		writeJSON(w, http.StatusOK, order)
	})
	mux.HandleFunc("PATCH /orders/{id}/note", func(w http.ResponseWriter, r *http.Request) {
		var req updateNoteRequest
		if err := decodeJSON(w, r, &req); err != nil {
			writeJSON(w, http.StatusBadRequest, map[string]string{"error": "invalid body"})
			return
		}
		if err := svc.UpdateNote(r.Context(), actorOf(r), r.PathValue("id"), req.Note); err != nil {
			writeError(w, err)
			return
		}
		w.WriteHeader(http.StatusNoContent)
	})
	return mux
}

func decodeJSON(w http.ResponseWriter, r *http.Request, dst any) error {
	r.Body = http.MaxBytesReader(w, r.Body, 1<<20)
	dec := json.NewDecoder(r.Body)
	dec.DisallowUnknownFields()
	if err := dec.Decode(dst); err != nil {
		return err
	}
	if err := dec.Decode(&struct{}{}); !errors.Is(err, io.EOF) {
		return errors.New("trailing data")
	}
	return nil
}

func writeError(w http.ResponseWriter, err error) {
	switch {
	case errors.Is(err, ErrNotFound), errors.Is(err, ErrForbidden):
		writeJSON(w, http.StatusNotFound, map[string]string{"error": "order not found"})
	default:
		writeJSON(w, http.StatusInternalServerError, map[string]string{"error": "internal error"})
	}
}

func writeJSON(w http.ResponseWriter, status int, body any) {
	data, err := json.Marshal(body)
	if err != nil {
		http.Error(w, "internal error", http.StatusInternalServerError)
		return
	}
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	_, _ = w.Write(data)
}
```

## Middleware, timeouts, and graceful shutdown

Write middleware as `func(http.Handler) http.Handler` so it composes cleanly across the standard ecosystem. Never log raw request bodies, cookies, or bearer tokens in logging middleware; log method, route pattern, status, latency, and a request identifier only (see [../backend.md](../backend.md)). Always construct an explicit `http.Server` with `ReadHeaderTimeout`, `ReadTimeout`, `WriteTimeout`, and `IdleTimeout` instead of calling `http.ListenAndServe`, which leaves timeouts unbounded. On shutdown, listen for termination signals with `signal.NotifyContext`, stop accepting new connections, and call `srv.Shutdown(shutdownCtx)` with a bounded deadline so in-flight requests finish cleanly.

## Routers and web frameworks

Stick with `net/http` until routing groups or team convention justify a library. Popular examples illustrate the trade-off:

- **`chi`**: thin router that stays 100% compatible with `http.Handler` and standard `func(http.Handler) http.Handler` middleware; fits services wanting route groups and sub-routers without lock-in.
- **`gin` and `echo`**: fuller frameworks with a custom request context, built-in JSON binding/validation, and central error-handling hooks; fit teams already standardized on their context API.
- **`fiber`**: built on `fasthttp` rather than `net/http`, trading standard-library middleware compatibility for its own handler/context model; choose only when that ecosystem is already adopted.

These are examples, not a closed list; any other Go router or framework follows the same five-part mapping: router, middleware, request binding and validation, centralized error handler, and HTTP test client. Verify exact middleware and binder signatures in the chosen framework's documentation (see [../understand.md](../understand.md)).

## Persistence, transactions, and migrations

With `database/sql`, put one transaction boundary per use case in the service layer via `db.BeginTx(ctx, nil)` and a small helper that rolls back on any error or panic before returning.

```go
package store

import (
	"context"
	"database/sql"
	"fmt"
)

func WithTx(ctx context.Context, db *sql.DB, fn func(*sql.Tx) error) (err error) {
	tx, err := db.BeginTx(ctx, nil)
	if err != nil {
		return fmt.Errorf("begin tx: %w", err)
	}
	defer func() {
		if p := recover(); p != nil {
			_ = tx.Rollback()
			panic(p)
		}
		if err != nil {
			_ = tx.Rollback()
		}
	}()
	if err = fn(tx); err != nil {
		return err
	}
	return tx.Commit()
}
```

Higher-level database libraries are examples along a spectrum of SQL control versus boilerplate: `sqlx` adds struct scanning over `database/sql`; `pgx` provides a native PostgreSQL driver and pool features (`pgxpool`); `sqlc` generates type-safe Go from SQL queries; `gorm` and `ent` provide full ORM or schema-graph layers when the team wants generated CRUD and model traversal. Unlisted libraries follow the same criterion: match the team's SQL-control preference and existing stack (see [../technology.md](../technology.md)). Apply schema changes with versioned migration files executed explicitly outside request handling, using tools such as `goose`, `golang-migrate`, `atlas`, or an equivalent tool supported by the team.

## Testing at the HTTP layer

Test endpoints through `net/http/httptest` against the real router and middleware chain, not only by calling service functions directly (see [../backend.md](../backend.md) and [../tests.md](../tests.md)). Include attacker-style tests: act as one user against another user's record and verify the refusal hides existence, and submit unknown or forbidden fields to confirm they are rejected and leave stored state unchanged.

```go
package orderhttp_test

import (
	"net/http"
	"net/http/httptest"
	"testing"
)

func TestOtherUserCannotReadOrder(t *testing.T) {
	mux := http.NewServeMux()
	mux.HandleFunc("GET /orders/{id}", func(w http.ResponseWriter, r *http.Request) {
		if r.Header.Get("X-User") != "alice" || r.PathValue("id") != "ord-1" {
			http.Error(w, "not found", http.StatusNotFound)
			return
		}
		w.WriteHeader(http.StatusOK)
	})

	req := httptest.NewRequest(http.MethodGet, "/orders/ord-1", http.NoBody)
	req.Header.Set("X-User", "bob")
	rec := httptest.NewRecorder()

	mux.ServeHTTP(rec, req)

	if rec.Code != http.StatusNotFound {
		t.Fatalf("got %d, want %d", rec.Code, http.StatusNotFound)
	}
}
```
