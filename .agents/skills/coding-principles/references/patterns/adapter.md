# Adapter

## Signal

A direct call to an external service prevents a rule from being tested in isolation. A parking garage's entry rule reads the live occupancy feed to learn whether a space is free.

## When not

If the caller already knows whether a space is free, pass that value directly to the entry rule.

## Cost

The rule depends on a space reader. Garage setup must supply an adapter that interprets the feed's occupied and total counts.

## Example

```text
Before
  canEnter(ticket):
    counts = occupancyFeed.fetch()
    return ticket.valid and counts.occupied < counts.total

After
  canEnter(ticket, reader) = ticket.valid and reader.hasVacancy()
  GarageReader.hasVacancy():
    counts = occupancyFeed.fetch()
    return counts.occupied < counts.total
  fullGarageReader.hasVacancy() = false
```
