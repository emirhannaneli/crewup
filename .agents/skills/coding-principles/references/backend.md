# Backend changes

## Transactions

- Put one transaction boundary per use case in the service layer (in Spring: `@Transactional` on the service method), not in the controller or split across repository calls.
- In a rollback test, force a failure after the first write (a failing second step or a constraint violation) and read the stored state back outside that transaction. In Spring, see [lang/spring-boot.md](lang/spring-boot.md).
- A guard that rejects a request before any write does not prove rollback.

## Calls to other services

- Set explicit connect and read timeouts on every outbound call on a request path.
- Decide and state the failure path: return a defined fallback value, or map the failure to an error the caller understands rather than letting a raw exception escape or returning a silent null.
- Retry only idempotent calls, bounded to a small attempt count, with backoff.
- Keep the client behind a boundary a test can replace (see [patterns/adapter.md](patterns/adapter.md)), and test the failure path.

## Logging failures

- Log a failure once, where it is handled; never log and rethrow.
- Include the identifiers needed to find it (such as request or order id, and provider status or error code).
- Log chosen fields only; never log raw request or response bodies or provider exception messages that can carry personal or secret data.

## Security-relevant changes

- Test access and field-update rules through the endpoint as an attacker would (in Spring: through the HTTP test layer), not only at the service level.
- Submit a field the user must not change and read the stored value back to confirm it did not change.
- Act as one user on another user's record and expect a refusal that does not reveal whether the record exists.
