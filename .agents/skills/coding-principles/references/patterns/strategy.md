# Strategy

## Signal

The same type check appears in separate callers that need the same behavior. At a library loan desk, checkout and renewal both inspect the item type to choose a loan period.

## When not

If checkout is the only caller choosing a period, keep the conditional there.

## Cost

Each item type now supplies its loan period. To trace a due date, follow the call from the desk to the item's type.

## Example

```text
Before
  checkout(item, day): lend(item, day + (if item is Film then filmPeriod else bookPeriod))
  renew(item, day): extend(item, day + (if item is Film then filmPeriod else bookPeriod))

After
  Film.loanPeriod() = filmPeriod
  Book.loanPeriod() = bookPeriod
  checkout(item, day): lend(item, day + item.loanPeriod())
  renew(item, day): extend(item, day + item.loanPeriod())
```

See [../lang/](../lang/) for the language form.
