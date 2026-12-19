# Repository / Specification

## Signal

Callers build queries by combining conditions that vary from search to search. A recipe box lets each cook select tags and optionally cap the preparation time.

## When not

If the box only lists recipes for a given tag, a named lookup that accepts the tag is enough.

## Cost

Each filter becomes a predicate, and the repository evaluates their composition. Tracing a match requires checking which predicates the caller selected.

## Example

```text
Before
  search(tags, minutes):
    query = recipes
    for tag in tags: query = query.filter(r -> tag in r.tags)
    if minutes is set: query = query.filter(r -> r.prepTime <= minutes)
    return query

After
  hasTag(tag) = r -> tag in r.tags
  readyWithin(minutes) = r -> r.prepTime <= minutes
  and(left, right) = r -> left(r) and right(r)
  recipeBox.matching(spec) = recipes.filter(spec)

  search(tags, minutes):
    spec = if minutes is set then readyWithin(minutes) else (r -> true)
    for tag in tags: spec = and(spec, hasTag(tag))
    return recipeBox.matching(spec)
```

See [../lang/](../lang/) for the language form.
