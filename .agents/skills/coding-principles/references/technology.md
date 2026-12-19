# Technology choices

Scope: choosing a data store, cache, queue or stream, search engine, object storage, identity, hosting, or any other service or infrastructure, and adding a third-party library with operational weight (it runs a process, holds credentials, stores data or calls the network). The default answer is what the project already runs. A new technology needs a concrete need the current stack cannot meet.

When the existing stack covers the need, say so in the final message in one line: the need, and what in the project covers it. When something new is added, the final message names it, why the existing stack did not cover it, and one alternative.

## Needs, not products

The table names kinds of candidates, not products, because product names go stale. List today's concrete candidates yourself, always including a managed or hosted option when one exists and the deployment allows it, and check each one against the criteria below.

| Need | Usually suffices first | Signal it no longer suffices | Kinds of candidates |
|---|---|---|---|
| Related data with transactions | The existing relational database | Measured load or size the database cannot serve after tuning | A managed relational service; a self-hosted relational database; a hosted platform that bundles a database |
| Documents whose shape truly varies | A JSON column in the existing database | Queries across the varying fields cannot be indexed | A document database, self-hosted or managed |
| Short-lived or derived data that must be fast | An in-process cache, or a table | The same expensive result is read often, measured, and must be shared across instances | An in-memory store, self-hosted or managed |
| Work to be done later or retried | A jobs table or the framework's scheduler, only with durable claiming, crash recovery and safe retries when delivery matters | Several services produce work, or retries and ordering outgrow a table | A message broker, or a managed queue from the hosting provider |
| An ordered log of events that many consumers replay | A table with an ordering column, checking ordering, retention and per-consumer checkpoints | Write throughput, retention volume or consumer fan-out outgrows a table (replay alone is not the escalation signal) | A log or stream platform, self-hosted or managed |
| Full-text or similarity search | The database's text search for full-text; for similarity, verify the database supports the needed similarity measure first | Missing similarity support, or ranking, typo tolerance or scale beyond it | A search engine, self-hosted or managed |
| Files and blobs | Local storage for disposable or reproducible files only; for retained files, verify persistence across instance replacement, backup and restore before choosing local storage | More than one instance, or durability needs | An object store, from a cloud provider or self-hosted |

## Criteria, in order

Stop when the existing stack meets the need. First eliminate candidates that violate deployment, security, data residency, licensing or budget requirements. Then compare the feasible ones, in order:

1. Fit to the concrete need.
2. Operating burden (self-hosted or managed) and whether the team can carry it.
3. Team familiarity (what the team already runs and knows).
4. Maturity and maintenance status.
5. Cost at the expected scale, including lock-in and exit cost.

Licence, pricing, versions and whether a product is still maintained change over time. Check them against a current source, or mark them unverified (see [understand.md](understand.md)). Never state them from memory.

## How to propose

Check whether a dependency adds a process, external account, credential, data destination, recurring cost or deployment requirement. Treat any such obligation as operational weight.

For new infrastructure, a service or a library with operational weight, proceed if the user has already approved that specific addition. Otherwise write a short proposal and wait for approval:

- The need, in one sentence.
- What the project already has that you considered.
- Two or more options, one of them "nothing new".
- The recommendation with its cost (operations, failure modes, lock-in) and what would make you choose differently.
- The assumptions about team, hosting, budget and data location. Ask for the ones that would change the answer.

A library with no operational weight may be added without approval. The final message still says what was added, why the existing stack did not cover it, and one alternative.

When the need is met within the existing stack, no proposal is needed; give the one-line statement above and say what would make a new technology worth proposing.

## Claims about performance

For a performance-driven addition, establish the bottleneck and a baseline first (query plan, timing or load figure), then measure after. If measurement is not possible, label the benefit a hypothesis and state the test that would justify adopting it. Find the cause (query, index, pagination, repeated calls) before adding a cache.

## Containers

Use them where there is a real external dependency.

- For local development, use Compose to start the dependencies the app needs. For each service that stores developer data, mount a named volume at its data directory so the data survives container recreation.
- For tests, run the real dependency in a disposable container with fresh, isolated storage. Clean it up after the run. Never reuse the developer volume.
- Skip containers when all dependencies are in-memory or embedded.
- Build an image for the app itself only when deployment asks for it.

Keep the root filesystem read-only where supported. Make writable paths explicit. Use named volumes for retained data and state how to back it up and restore it. Reserve `tmpfs` for temporary files or disposable test data.

Pin image versions (never `latest`). Keep authentication on. Add a health check. Publish only needed host ports, on loopback by default. Run as a non-root user and set resource limits where supported. Keep real secrets out of committed files, exclude local secret files from git and image builds, and inject deployed secrets per service.
