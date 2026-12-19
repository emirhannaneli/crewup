# Facade

## Signal

Callers drive a subsystem piece by piece and must know the order of its operations. Both a hotel's desk and its kiosk assign a room, activate a key and mark the booking as checked in.

## When not

If only one caller drives the subsystem, keep the sequence of calls in that caller.

## Cost

The check-in facade holds the booking, room and key services. To trace a key activation from the desk, follow the call into the facade.

## Example

```text
Before
  desk(b): room = rooms.assign(b); keys.activate(room); bookings.checkIn(b)
  kiosk(b): room = rooms.assign(b); keys.activate(room); bookings.checkIn(b)

After
  arrivals.checkIn(booking):
    room = rooms.assign(booking)
    keys.activate(room)
    bookings.checkIn(booking)
  desk(b): arrivals.checkIn(b)
  kiosk(b): arrivals.checkIn(b)
```
