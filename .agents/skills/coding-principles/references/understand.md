# Understand before writing

Never write against a library, framework feature or API you have not checked. An API recalled from memory is a guess, even when it feels certain.

## Where to look, in order

Check the installed version in the build file or lockfile. If you need the resolved version from Gradle, use `dependencyInsight` for just that dependency and configuration.

1. The project's own code and the map. This settles project conventions, and it verifies only the exact calls literally present there. Any type, annotation, signature or framework behavior not literally shown needs step 2 or 3.
2. The dependency's own source or API docs, in whatever form the ecosystem ships them: a sources archive, vendored or installed package source, type declarations, compiled signatures (on the JVM: KDoc or Javadoc in a cached sources archive, or signatures in the cached compiled archive). Use go-to-definition if the editor offers it.
3. The official documentation for the installed version.
4. Release notes and migration guides, when behavior changed between versions.

Stop at the first step that answers the exact question. Filter command output to the evidence you need. For example, show only the relevant signatures from `javap`, including overloads.

## When something does not work

Stop. Do not try variations of the same call. Read the full error, then the docs or source for the thing that failed. State the cause in one sentence before changing anything; if you cannot, read more.

## Signs of forcing

Seeing any of these, or something like them, means stop and read:

- The same approach has failed a second time.
- A suppression, unchecked cast or non-null assertion was added only so the code compiles.
- Reflection reaches into a private field.
- A fix is copied and you cannot say why it works.
- Hand-written code works around what the framework already offers.
- An assertion was loosened, or a test was deleted, disabled or skipped, so that the suite passes.

## Excuses that mean you skipped a step (examples)

| Excuse | Reality |
|---|---|
| "A nearby file uses this library, I'll extrapolate." | It shows only the calls it makes. Check anything else. |
| "Web tools exist, but I know this API." | Knowing is how stale or invented signatures get written. |
| "The compiler or tests will catch it." | They catch wrong names, not wrong behavior, and invite guessing. |
| "As far as I can tell", "probably", "should work" | A hedge means unverified. Verify, or stop. |
| "Run the build to confirm." | Run it yourself before handing over. If you cannot run it, say so and say what you checked another way. |

## When documentation is unreachable or unclear

Check local dependency archives first; losing the network does not remove them. If neither they nor the docs settle the question, do not write the one call that depends on it, and never invent an API, parameter or annotation.

Scope the stop to that call:

- Write everything the project's own code already demonstrates, including new members that follow an existing family.
- A question the existing code answers (scope, shape, naming) is answered by reading it, not by asking the user.
- Ask only what no available source can answer, naming the symbol, the installed version and the sources checked.
- Whatever happens, the final message states which source could not be reached and what you verified instead.
