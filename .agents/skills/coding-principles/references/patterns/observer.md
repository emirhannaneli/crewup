# Observer

## Signal

One event triggers several independent reactions, and adding a reaction requires editing the event source. A school timetable change updates a hallway display and sends a teacher a notice.

## When not

If sending the notice depends on the display update succeeding, keep the calls in an explicit sequence.

## Cost

The timetable publishes changes through an event channel. Finding all the reactions now requires looking up the handlers registered with that channel.

## Example

```text
Before
  onReschedule(change): updateDisplay(change); notifyTeacher(change)

After
  at setup: rescheduled.subscribe(updateDisplay)
  at setup: rescheduled.subscribe(notifyTeacher)
  onReschedule(change): rescheduled.publish(change)
```
