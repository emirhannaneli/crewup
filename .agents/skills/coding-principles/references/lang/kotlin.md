# Kotlin

Verified against the Kotlin 2.4 documentation. Try the native form before the pattern file.

## Sealed type and `when`

Replaces [Strategy](../patterns/strategy.md) when the set of cases is closed and owned by you.

Use when: the domain is a closed set you own and every case is known at compile time. A `when` over a sealed type without `else` fails to compile when a case is added, so the compiler lists the places to update. This is also the answer when the same type check appears in several places and the set will not grow from outside.

Not when: callers outside your module must add cases (a sealed hierarchy is closed; use an interface), or the cases carry behavior that belongs on the type, or the variants are open-ended and owned by other modules.

```kotlin
sealed interface Kite {
    data class Box(val span: Int) : Kite
    data object Delta : Kite
}

fun lift(k: Kite): Int = when (k) {
    is Kite.Box -> k.span * 2
    Kite.Delta -> 7
}
```

Direct subclasses must be in the same package and module. No `else` also means no silent fallthrough: do not add one just to quiet the compiler.

## Interface with default methods

Replaces [Template Method](../patterns/template-method.md) when the shared part is small and needs no state.

Use when: implementations share a few operations expressed through the abstract ones. An interface can hold method bodies and computed properties but no state, and a class can implement several.

Not when: the shared part needs fields or protected helpers (use an abstract class), or the default only works for some implementations (then it is not a default).

```kotlin
interface Tide {
    val height: Int
    fun isHigh() = height > 4
}
```

## Delegation with `by`

Replaces hand-written forwarding in [Decorator](../patterns/decorator.md) and in composition-over-inheritance.

Use when: a class should expose an interface by forwarding to a collaborator, and override a few members.

Not when: you need to intercept most members (write the class), or the delegate's own methods call the member you override. Delegation forwards calls to the delegate, and the delegate never sees your override.

```kotlin
interface Tide { val height: Int; fun isHigh(): Boolean }

class LoggedTide(private val inner: Tide) : Tide by inner {
    override val height: Int get() = inner.height.also(::println)
}
```

## Extension functions

Use when: adding a convenience over a type you do not own, or a helper that reads naturally at the call site and needs only the public API.

Where they stop: an extension is resolved by the declared type, not the runtime type, so a top-level extension cannot be overridden by a subtype. A member of the same signature always wins. It cannot reach private state. Do not use one to hide a dependency or to add behavior that should vary by implementation; that belongs on the type or an interface. Do not scatter extensions for one type across many files: a reader cannot see the full surface.

```kotlin
class Kite(val span: Int)

fun Kite.isLarge(): Boolean = span > 3
```

## Named and default parameters

Replace [Builder](../patterns/builder.md) in almost every case.

Use when: a constructor or function has several optional values. Name arguments at the call site, give sensible defaults.

Not when: the options arrive over time in separate steps, or the constructor is called from Java. Kotlin callers can name arguments, but Java callers cannot; add `@JvmOverloads` or a factory for them. If all inputs are known at construction, validate together in an `init` block; use a staged builder only when inputs arrive in steps.

```kotlin
class Seal(val rim: String = "plain", val tint: String = "grey", val crest: String? = null)

fun blueSeal() = Seal(tint = "blue")
```

## `data class`

Use when: a type is a value: it carries a few fields and equality is by content. You get `equals`, `hashCode`, `toString`, `copy`.

Not when: identity matters (entities with a lifecycle), the type has behavior-heavy invariants, or it holds mutable state. `copy` is shallow, so a mutable list is shared between copies. Properties declared in the body are left out of equality and `copy`.

```kotlin
data class Harbor(val name: String, val berths: List<String>)

fun rename(harbor: Harbor) = harbor.copy(name = "North")
```

## Scope functions

Use when: it removes a temporary name and the block is short: `?.let` to handle a nullable once, `apply` to configure an object right after creating it.

Not when: nesting them, chaining several, or using one only to look idiomatic. They add no capability, and `this` / `it` becomes ambiguous fast. If you must stop to work out what `it` means, use a named variable.

```kotlin
fun label(name: String?): String? = name?.takeIf { it.isNotBlank() }?.let { "Pier $it" }
```

## Comments and doc comments

Use KDoc (`/** ... */`) with Markdown formatting and `[Symbol]` reference links on public declarations. Write a clear first sentence stating the outcome or contract without repeating the function signature. Include `@param`, `@return`, `@throws`, or `@property` only when they add units, bounds, or failure conditions that names and types do not already convey; omit trivial tags that merely echo parameter names or restate the summary sentence.

```kotlin
/**
 * Returns [amountCents] reduced by [percent], rounded half-up to the nearest cent.
 *
 * @param amountCents non-negative base amount in minor currency units.
 * @param percent whole-number discount in `0..100`.
 * @throws IllegalArgumentException when inputs are out of range.
 */
fun applyDiscount(amountCents: Long, percent: Int): Long {
    require(amountCents >= 0 && percent in 0..100) { "invalid discount inputs" }
    // Integer arithmetic avoids float drift on exact half-cent boundaries.
    return (amountCents * (100 - percent) + 50) / 100
}
```
