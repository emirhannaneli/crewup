# TypeScript

Verified against TypeScript 5 and Node 22+. Let strict static types enforce domain invariants and validate untrusted data once at the boundary.

## Strict types, unions, and boundary validation

Enable `"strict": true` (and consider `noUncheckedIndexedAccess`) in `tsconfig.json`. Never use `any`; accept `unknown` for untyped input and narrow with type guards or schema parsing. Model domain states with discriminated unions and `readonly` properties so illegal states cannot be constructed, ending `switch` statements with a `never` exhaustiveness check. Prefer string literal unions (or `as const` objects) over TypeScript `enum`, and use `satisfies` to check a value against a type without widening its literal keys or values.

Treat `as` casts and non-null assertions (`!`) as red flags that silence the compiler without checking runtime values. Validate external data at the boundary with a schema library such as `zod` or `valibot` (unlisted validators follow the same boundary rule).

```ts
export type OrderState =
  | { readonly kind: "draft" }
  | { readonly kind: "paid"; readonly receiptId: string }
  | { readonly kind: "cancelled"; readonly reason: string };

export const STATUS_RANK = {
  draft: 0,
  paid: 1,
  cancelled: 2,
} as const satisfies Record<OrderState["kind"], number>;

export class OrderParseError extends Error {
  constructor(message: string, options?: ErrorOptions) {
    super(message, options);
    this.name = "OrderParseError";
  }
}

export function describeOrder(state: OrderState): string {
  switch (state.kind) {
    case "draft":
      return "draft";
    case "paid":
      return `paid:${state.receiptId}`;
    case "cancelled":
      return `cancelled:${state.reason}`;
    default: {
      const exhaustive: never = state;
      return exhaustive;
    }
  }
}
```

```ts
import { z } from "zod";

const OrderInputSchema = z
  .object({
    orderId: z.string().min(1),
    totalCents: z.number().int().nonnegative(),
  })
  .strict();

export type OrderInput = z.infer<typeof OrderInputSchema>;

export type ParseResult<T> =
  | { readonly ok: true; readonly value: T }
  | { readonly ok: false; readonly error: string };

export function parseOrderInput(raw: unknown): ParseResult<OrderInput> {
  const parsed = OrderInputSchema.safeParse(raw);
  if (!parsed.success) {
    return { ok: false, error: "invalid order payload" };
  }
  return { ok: true, value: parsed.data };
}
```

## Async, errors, nullability, and modules

Always `await`, return, or attach rejection handling to every promise; never leave floating promises running unobserved. Use `Promise.all` (or `Promise.allSettled`) for independent concurrent work rather than sequential `await` inside a loop. Throw `Error` subclasses with `{ cause: err }` for unexpected failures so root causes survive translation, and return Result-style discriminated unions where failure is an expected outcome callers must branch on.

Pick one convention for `null` versus `undefined` at each boundary: use `undefined` for optional parameters and omitted fields, and reserve `null` for explicit empty values in JSON or SQL. Prefer ES modules (`"type": "module"`), use `import type` for type-only imports, include explicit extensions where Node ESM requires them, and keep module dependencies acyclic.

## Checks and tests

Run `tsc --noEmit` and `eslint` (with type-aware rules such as `no-floating-promises` and `no-explicit-any`) as standard gates; other linters and formatters such as Biome follow the same rule. Write tests with `vitest` or Node's built-in `node:test` (unlisted runners follow the same structure), keeping arrange, act, and assert distinct and avoiding live network calls (see [../tests.md](../tests.md)).

```ts
import assert from "node:assert/strict";
import { test } from "node:test";

async function loadTotals(
  ids: readonly string[],
  fetchTotal: (id: string) => Promise<number>,
): Promise<number> {
  const totals = await Promise.all(ids.map((id) => fetchTotal(id)));
  return totals.reduce((sum, n) => sum + n, 0);
}

test("sums independent totals concurrently", async () => {
  const stub = async (id: string): Promise<number> => (id === "a" ? 100 : 250);

  const total = await loadTotals(["a", "b"], stub);

  assert.equal(total, 350);
});
```

## Comments and doc comments

Use TSDoc (`/** ... */`) on exported types, functions, and constants so editors and doc generators surface the contract directly. Start with a concise summary sentence describing what callers can rely on, then add `@param`, `@returns`, `@throws`, or `@example` only when they specify units, bounds, failure modes, or non-obvious usage. Omit JSDoc `{type}` annotations because TypeScript already encodes the types in the signature, and keep inline comments focused on why.

```ts
/**
 * Computes the net total in minor currency units after a percentage discount.
 *
 * @param amountCents - Non-negative base amount in cents.
 * @param percent - Whole-number discount from 0 to 100 inclusive.
 * @returns Net amount in cents, rounded half-up to the nearest cent.
 * @throws RangeError if amountCents is negative or percent is outside 0..100.
 */
export function applyDiscount(amountCents: number, percent: number): number {
  if (amountCents < 0 || percent < 0 || percent > 100) {
    throw new RangeError("invalid discount inputs");
  }
  // Integer arithmetic avoids IEEE-754 drift on exact half-cent boundaries.
  return Math.floor((amountCents * (100 - percent) + 50) / 100);
}
```
