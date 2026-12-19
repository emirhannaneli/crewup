# Readability

- The file reads top to bottom: what it does (public members) comes first, how it does it (private helpers) follows. A reader can stop once they know enough.
- Each function stays at one level of abstraction: it either orchestrates named steps or does the detailed work, not both. Mixed levels force the reader to keep switching context.
- Names state intent. Words are spelled out, and a name does not repeat its type or its enclosing class. The name is the cheapest documentation there is.
- Comments explain why, because the code already shows what. Public API carries doc comments in the language's standard form, since callers cannot be expected to read the body.
- Guard clauses and early returns replace nested conditionals, so the main path stays at the left edge and edge cases are dismissed first.
- One file has one responsibility. If it has two reasons to change, split it, so a change lands in one place and reviews stay small.
