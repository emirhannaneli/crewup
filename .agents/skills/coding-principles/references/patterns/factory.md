# Factory

## Signal

The concrete type to construct is chosen at runtime, and several callers repeat the same choice. A bike rental desk and a kiosk both build a rental from the rider's selected bike type.

## When not

If a desk offers only city bikes, construct its city rental directly.

## Cost

The factory owns the mapping from bike type to rental class. Callers see the rental operations, so locating a constructor requires opening the factory.

## Example

```text
Before
  deskStart(kind): (if kind is electric then ElectricRental() else CityRental()).start()
  kioskQuote(kind): (if kind is electric then ElectricRental() else CityRental()).quote()

After
  Rental supports start() and quote()
  makeRental(kind) returns Rental:
    if kind is electric then return ElectricRental()
    return CityRental()
  deskStart(kind): makeRental(kind).start()
  kioskQuote(kind): makeRental(kind).quote()
```

See [../lang/](../lang/) for the language form.
