# Decorator

## Signal

Extra behavior needs to wrap an existing operation without changing its implementation or how callers invoke it. Tracked parcels use the usual dispatch operation and also record its receipt.

## When not

If only the postal counter needs a dispatch record, have the counter record the receipt after sending.

## Cost

A tracking dispatcher holds another dispatcher and forwards send calls to it. Setup determines which callers receive the wrapper.

## Example

```text
Before
  dispatch(parcel):
    receipt = sender.send(parcel)
    if tracked then log.record(receipt)
    return receipt

After
  TrackingDispatcher(inner).send(parcel):
    receipt = inner.send(parcel)
    log.record(receipt)
    return receipt
  sender = if tracked then TrackingDispatcher(plainSender) else plainSender
  dispatch(parcel) = sender.send(parcel)
```

See [../lang/](../lang/) for the language form.
