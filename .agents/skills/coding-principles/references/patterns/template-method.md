# Template Method

## Signal

Implementations repeat a sequence of steps in the same order and differ at one step. A gym's monthly and prepaid memberships renew alike except for how they collect dues.

## When not

If the caller can supply the payment step directly, use a shared renewal function that takes that step as a parameter.

## Cost

The membership supplies the renewal sequence through an inherited method. Finding the payment behavior requires following its hook to the concrete membership type.

## Example

```text
Before
  Monthly.renew(): checkEligibility(); billCard(); extendAccess()
  Prepaid.renew(): checkEligibility(); debitBalance(); extendAccess()

After
  Membership.renew(): checkEligibility(); collectDues(); extendAccess()
  Monthly inherits Membership and defines collectDues() = billCard()
  Prepaid inherits Membership and defines collectDues() = debitBalance()
```

See [../lang/](../lang/) for the language form.
