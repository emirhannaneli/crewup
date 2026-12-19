# Tests

This file covers how a test reads and what to do when one fails, not when it is written. Order of work is the user's choice; the shape below applies either way.

## Test structure

- The test name reads as a sentence and states the behavior, for example "rejects an expired token" rather than `expired`. A failing name should tell the reader what broke without opening the body.
- Each test checks one behavior, and its arrange, act and assert phases are visible. A blank line or a short comment between the phases is enough.
- A test file reads like a document describing what the class does. Order and group tests so scanning the names gives the class's contract.
- When setup repeats, extract small helpers with descriptive names. Keep the data that matters to the test visible in the test itself.
- Test behavior, not implementation details. A refactor that keeps behavior must not break tests.

## Test results

Run a build or test command once and read the result from its output. Do not run it again just to see its output; use the report files the build writes. Keep the exit status and show only the summary on success. On failure, read the full error. Fix the code or prove the test wrong and say so. Never loosen an assertion, delete, disable or skip a test to get a green run.
