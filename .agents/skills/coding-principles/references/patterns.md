# Patterns

These are the common cases. The table is a set of examples, not a closed list; see "A pattern not listed" below.

| Signal | Response | Open |
|---|---|---|
| The same type check (`if`/`when`/`switch`) appears in a second place | Strategy / polymorphism | [`patterns/strategy.md`](patterns/strategy.md) |
| A second implementation of the same behavior is arriving | Extract an interface | below |
| Same skeleton, one step varies | Template Method | [`patterns/template-method.md`](patterns/template-method.md) |
| A class changes for two different reasons | Split it | below, [`readability.md`](readability.md) |
| Bound directly to an external service, cannot be tested | Invert the dependency, Adapter | [`patterns/adapter.md`](patterns/adapter.md) |
| A constructor takes four or more optional parameters | Builder / named parameters | [`patterns/builder.md`](patterns/builder.md) |
| The class to create is known only at runtime | Factory | [`patterns/factory.md`](patterns/factory.md) |
| Extra behavior wrapped around existing behavior | Decorator | [`patterns/decorator.md`](patterns/decorator.md) |
| The caller drives a complex subsystem piece by piece | Facade | [`patterns/facade.md`](patterns/facade.md) |
| One event triggers several unrelated places | Observer / event | [`patterns/observer.md`](patterns/observer.md) |
| Query conditions are built by combining | Specification / Repository | [`patterns/repository-specification.md`](patterns/repository-specification.md) |

## Signals without a pattern file

**Extract an interface.** Keep the concrete implementation until the second one arrives. Then extract the operations their caller needs and both implementations share. Leave details unique to each implementation on its concrete type.

**Split a class.** Identify which methods and data change together for each reason. Move each group behind an operation its caller can name. See [`readability.md`](readability.md).

## A pattern not listed

These criteria apply when a pattern or unlisted construct introduces an abstraction (a new type, interface, layer or indirection), not to ordinary language constructs. A pattern or a language or framework construct that is not in the table is allowed when you can name all of these in the order the pattern files use (Signal, When not, Cost; the pattern files then give an Example):

- **Signal:** the concrete signal in the code or the request that calls for it. A state machine fits an object whose behavior changes with a status that several methods check; a pipeline fits one input passing through ordered, independently changing stages.
- **When not:** the case where it is not worth it. A single status check in one place needs no state machine.
- **Cost:** what it adds to read, trace, test or maintain.
- **Already provided:** whether the project, language or framework already offers it; if so, use that instead of building the pattern by hand.
- **Example:** one short, language-neutral case that shows the before and after.

If you cannot name a concrete signal, write plain code with no abstraction. Check the construct in its documentation before use (see [`understand.md`](understand.md)), and state the choice and its signal in the final message.
