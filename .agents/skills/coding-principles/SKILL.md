---
name: coding-principles
description: Use when writing or changing code in any language, whenever the change alters what the code does or who may do it (a feature, endpoint, bug or build fix, access or permission rule, refactor), reviewing code, or answering a design question (interface or abstract class, which pattern, how to structure or split a class, architecture decision). Kotlin, Java, Go, Rust, Python, TypeScript, Spring Boot and the common Go, Rust, Python and TypeScript web frameworks have dedicated references; any other language, framework or technology follows the same rules.
metadata:
  version: "0.10.0" # x-release-please-version
---

# Coding principles

- **Readable:** reads top to bottom like a story, across code, comments and tests.
- **Minimal:** write only what the task needs.
- **Flexible:** a change lands in one place.
- **Modular:** each part has one reason to change.

## Main rule

Open a seam only on a concrete signal, such as a second implementation or an external service you cannot replace in tests. Add only what the signal calls for. Otherwise write plain code with one concrete type.

## Workflow

Infer the scope from the task. Never ask the user to pick a mode. Check risk before file count. A one-line authorization change is Deep.

| Scope | When | What to check |
|---|---|---|
| Light | A low-risk fix in one file | Inspect the relevant code and tests. Skip mapping. |
| Standard | Work within an existing structure, such as a new feature | Search the affected module, its callers, existing helpers and tests. |
| Deep | High risk or wide impact, such as authorization, data integrity, new infrastructure or cross-module changes | Trace affected dependencies. Test failure paths and boundary cases. |

Widen the search if a local search finds nothing or multiple modules are involved. Reassess scope as you learn.

- For reviews and design advice at any scope, create or edit no files, including the map. Report missing tests.
- For a refactor or scan, start with [references/refactor.md](references/refactor.md). On the report branch, change no files before approval.
- For an explicit map request, follow [references/map.md](references/map.md) and stop. For Standard and Deep work, consult relevant parts of `docs/architecture/MAP.md` if present, and check each map entry you rely on against the code you read; if they disagree, trust the code and report the mismatch. Keep it current when you change the structure, then regenerate the diagram page (see map.md). Build a missing map only for Deep structural changes to an existing codebase.

### In every scope

- Reuse project code first, then the standard library, then installed dependencies. Before adding a dependency, check its operational impact and follow the proposal rules in [references/technology.md](references/technology.md).
- Before writing code that relies on an unverified API or framework behavior, check the installed version's source or documentation. Existing project code verifies only the exact calls it shows. If verification fails, hold back only the dependent code and report what you could not verify. Never guess.
- On failure, read the full error and check the source or docs before trying a fix.
- When fixing a defect, search the code for the same faulty condition, computation or check, by what it does and not by name, in other classes and copies. Fix every occurrence and give each a test, or name each one you left and why.
- After code or configuration changes, run the build and tests covering the change before reporting. Validate changed configuration with the relevant tools. Run project commands from the project root. If blocked, say what you checked instead. Claim only what you ran.

## Which reference to open

Read skill files by path. Scan headings first, then read only the relevant sections. Always include applicable correctness and security rules. Follow required steps within those sections. Lists in this skill are examples, not limits; the scope rules and required sections are not. For unlisted cases, apply the criteria behind the examples and state the choice and its signal in the final message.

| Situation | Open |
|---|---|
| Writing or reviewing code | [references/readability.md](references/readability.md) |
| Writing or reviewing comments, doc comments, TODOs or workarounds | [references/comments.md](references/comments.md) |
| Writing, reviewing or running tests | [references/tests.md](references/tests.md) |
| Checking an API or investigating a failure | [references/understand.md](references/understand.md) |
| Considering an abstraction or pattern, or seeing a signal such as a second implementation, repeated type checks, a shared skeleton, two reasons to change, a hard-wired external service, many optional parameters, runtime type choice, wrapped behavior, piecemeal subsystem calls, one event fanning out or combined query filters | [references/patterns.md](references/patterns.md) signal table. Follow the matching row's Open column or use "A pattern not listed". |
| Storing or moving data, deferring or retrying work, performance, search, files, local or test environments, dependencies or services | [references/technology.md](references/technology.md) |
| Transactions, calls to other services, logging failures or access rules | [references/backend.md](references/backend.md) |
| Kotlin | [references/lang/kotlin.md](references/lang/kotlin.md) |
| Java | [references/lang/java.md](references/lang/java.md) |
| Spring Boot | [references/lang/spring-boot.md](references/lang/spring-boot.md) |
| Go | [references/lang/go.md](references/lang/go.md) |
| Go HTTP services, including chi, gin, echo and fiber | [references/lang/go-http.md](references/lang/go-http.md) |
| Rust | [references/lang/rust.md](references/lang/rust.md) |
| Rust web services, including axum, actix-web and rocket | [references/lang/rust-web.md](references/lang/rust-web.md) |
| Python | [references/lang/python.md](references/lang/python.md) |
| Python web services, including FastAPI, Django and Flask | [references/lang/python-web.md](references/lang/python-web.md) |
| TypeScript | [references/lang/typescript.md](references/lang/typescript.md) |
| TypeScript web services, including Express, Fastify, NestJS, Hono and Next.js | [references/lang/typescript-web.md](references/lang/typescript-web.md) |

For other languages and frameworks, follow the same rules and project conventions. Prefer native constructs over hand-built patterns and verify them in the documentation.
