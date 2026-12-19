# Builder

## Signal

A constructor takes four or more optional parameters, leaving callers to identify options by position. A bakery can add cake decorations as the customer chooses them.

## When not

When the choices are already available together, pass named constructor arguments with defaults for omitted decorations.

## Cost

The order builder stores unfinished choices. The bakery has to call build to validate the combination and produce the order.

## Example

```text
Before
  # Optional decorations: icing, filling, topper, message
  note = if gift then greeting else empty
  order = CakeOrder(size, icing, empty, empty, note)

After
  draft = CakeOrderBuilder(size)
  draft.setIcing(icing)
  if gift then draft.setMessage(greeting)
  order = draft.build()
```

See [../lang/](../lang/) for the language form.
