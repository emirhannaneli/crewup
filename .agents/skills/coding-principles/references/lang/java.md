# Java

Verified against Java SE 25 (current LTS). Prefer the language feature over a hand-built pattern.

## `record`

Replaces a hand-written value class.

Use when: a type only carries data and equality is by content. The compiler generates the constructor, accessors, `equals`, `hashCode`, `toString`. A compact constructor validates or normalizes.

Not when: the type is mutable, has identity (an entity), needs a superclass, or needs extra instance fields (a record cannot declare them and is final). Immutability is shallow: a record holding a `List` still exposes that list, so copy it with `List.copyOf` in the compact constructor. A record with many optional components is hard to call; that is a [Builder](../patterns/builder.md) signal.

```java
record Berth(String pier, int depth) {
    Berth { if (depth < 0) throw new IllegalArgumentException("depth"); }
}
```

## `sealed interface`

Replaces [Strategy](../patterns/strategy.md) when the set of cases is closed and owned by you.

Use when: the domain is a closed set you own and all cases are known. One exhaustive switch already benefits; so does the same check repeated in several places. Each permitted subtype is `final`, `sealed` or `non-sealed`. A `switch` over the interface needs no `default`, so adding a case breaks compilation at every switch that must handle it.

Not when: outside code must add implementations, behavior belongs on the type (use polymorphism), or the variants are open-ended and owned elsewhere. The permitted types must live in the same module, or the same package in the unnamed module.

```java
sealed interface Tide permits Tide.Ebb, Tide.Flood {
    record Ebb(int drop) implements Tide {}
    record Flood(int rise) implements Tide {}

    static int shift(Tide t) {
        return switch (t) {
            case Ebb e -> -e.drop();
            case Flood f -> f.rise();
        };
    }
}
```

Do not add `default` to a switch over a sealed type; it removes the compile-time check.

## Functional interface as a light Strategy

Replaces a [Strategy](../patterns/strategy.md) class hierarchy when the variation is one operation.

Use when: the varying part is a single method. Pass a lambda or method reference. Use `java.util.function` types when a general shape fits, or declare your own interface when the name carries meaning.

Not when: callers need several operations (use a wider interface), or the strategy has a lifecycle or managed state (use a named class; a lambda can still capture a collaborator). Do not wrap a one-line choice in a functional interface when a plain `if` in one place is enough.

```java
interface Tracer { String trace(String outline); }

class Stencil {
    private final Tracer tracer;
    Stencil(Tracer tracer) { this.tracer = tracer; }
    String cut(String outline) { return tracer.trace(outline); }

    static Stencil scalloped() { return new Stencil(o -> o + "~"); }
}
```

## Abstract class or interface

Use an interface when: unrelated classes may implement it, you describe behavior and not a family, or a class needs several of them. Default methods can share small, stateless logic.

Use an abstract class when: closely related classes share fields, protected helpers or a fixed skeleton ([Template Method](../patterns/template-method.md)).

Not when: the abstract class has one subclass, or it exists only to share a helper a collaborator could provide. Prefer a collaborator passed by constructor. A class extends only one class, so an abstract base is a choice you cannot take back cheaply.

```java
abstract class Chime {
    final void mount() { prepare(); tune(); }
    abstract void tune();
    void prepare() {}
}
```

## Comments and doc comments

Write Javadoc (`/** ... */`) on public classes, methods, and constants (or Markdown `///` doc comments in Java 23+ when the repository adopts them; match existing files). End the first sentence with a period because Javadoc copies it verbatim into summary tables. Wrap inline literals in `{@code ...}`, reference types or members with `{@link ...}`, document units and bounds in `@param`, describe results in `@return`, and list checked or notable unchecked exceptions with `@throws`.

```java
final class Pricing {
    /**
     * Returns {@code amountCents} reduced by {@code percent}, rounded half-up.
     *
     * @param amountCents non-negative base amount in minor currency units
     * @param percent whole-number discount from {@code 0} to {@code 100} inclusive
     * @return net amount in cents
     * @throws IllegalArgumentException if {@code amountCents} is negative or {@code percent} is out of range
     */
    static long applyDiscount(long amountCents, int percent) {
        if (amountCents < 0 || percent < 0 || percent > 100) {
            throw new IllegalArgumentException("invalid discount inputs");
        }
        // Integer arithmetic avoids float drift on exact half-cent boundaries.
        return (amountCents * (100 - percent) + 50) / 100;
    }
}
```
