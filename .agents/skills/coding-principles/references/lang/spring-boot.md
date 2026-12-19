# Spring Boot

Verified against Spring Boot 4.1 (Spring Framework 7.0, Spring Data JPA 4.1). Examples are Java; the same applies in Kotlin.

## Constructor injection

Replaces field injection and hand-built [Factory](../patterns/factory.md) wiring for ordinary dependencies.

Use when: always, for required dependencies. With a single constructor, `@Autowired` is not needed. Fields can be `final`, the class can be built in a plain unit test with no container, and a missing dependency fails at startup.

Not when: a dependency is optional (take `Optional<T>` or a `@Nullable` parameter in the same constructor), or it must be reconfigured after construction (setter injection fits that). Selecting among several implementations is a different case, see below. If a constructor takes many dependencies, the class has more than one reason to change; split it, do not switch to field injection.

```java
import org.springframework.stereotype.Service;

interface TideTable {}

@Service
class DockingService {
    private final TideTable tides;

    DockingService(TideTable tides) { this.tides = tides; }
}
```

## Strategy selection by injecting `List<Interface>`

Replaces a hand-written registry or a [Factory](../patterns/factory.md) with a `switch` over type.

Use when: several implementations of one interface exist and a caller picks one at runtime. Spring injects every bean of the type. Give the interface a `supports(...)` method and pick the match, or inject `Map<String, Interface>` keyed by bean name. Order with `@Order` when the first match wins.

Not when: there is one implementation, or the choice is fixed at startup by configuration (use a conditional bean or a qualifier). An empty list is legal with constructor injection, so decide what no match means and fail loudly.

```java
import java.util.List;
import org.springframework.stereotype.Service;

record Vessel(String name) {}

interface Mooring {
    boolean supports(Vessel v);
    void secure(Vessel v);
}

@Service
class Harbor {
    private final List<Mooring> moorings;

    Harbor(List<Mooring> moorings) { this.moorings = moorings; }

    void dock(Vessel v) {
        moorings.stream().filter(m -> m.supports(v)).findFirst().orElseThrow().secure(v);
    }
}
```

## No business logic in controllers

Use when: always. A controller maps the request to a call and the result to a response. Decisions, calculations and transaction boundaries go in a service, where they run without the web layer and can be tested directly.

Not when: this is not a reason to add a service for nothing. If a controller method only forwards to a repository and no rule applies, keep it direct. Request-shape work (parsing, validation annotations, status codes) belongs in the controller.

```java
import jakarta.validation.Valid;
import org.springframework.web.bind.annotation.*;

record AssignBerth(String vessel, String pier) {}
record BerthView(String vessel, String pier) {}

interface Docking { BerthView assign(String vessel, String pier); }

@RestController
class BerthController {
    private final Docking docking;

    BerthController(Docking docking) { this.docking = docking; }

    @PostMapping("/berths")
    BerthView assign(@Valid @RequestBody AssignBerth req) {
        return docking.assign(req.vessel(), req.pier());
    }
}
```

## `@ConfigurationProperties`

Replaces scattered `@Value` fields and ad-hoc settings classes.

Use when: several related settings share a prefix. Bind to a record or an immutable class: with one parameterized constructor it is constructor-bound, no annotation needed. Use `@DefaultValue` for defaults and `@Validated` with constraint annotations to fail at startup. Register with `@ConfigurationPropertiesScan` or `@EnableConfigurationProperties`; constructor binding does not apply to a bean created by `@Component` or `@Bean`.

Not when: a single value is needed in one place (`@Value` is fine). Keep property classes as data; do not inject other beans into them.

```java
import java.time.Duration;
import org.springframework.boot.context.properties.ConfigurationProperties;
import org.springframework.boot.context.properties.bind.DefaultValue;

@ConfigurationProperties("harbor")
record HarborProperties(@DefaultValue("12") int piers, @DefaultValue("PT30S") Duration holdTime) {}
```

## One error contract with `@ControllerAdvice`

Use when: several controllers throw the same domain exceptions. Map each exception to a response in one `@RestControllerAdvice`, so every controller error has the same shape. Prefer RFC 9457 `ProblemDetail`. Extending `ResponseEntityExceptionHandler` covers Spring MVC's own exceptions in that shape. Add an `Exception` handler as the fallback, or an unexpected exception falls through to Boot's separate `/error` response in a different shape. Log the exception in that fallback, because nothing else will. It also catches exceptions a later resolver would have answered, such as one annotated with `@ResponseStatus`; rethrow those unchanged. Errors raised outside controllers (filters, container errors) still reach `/error`; align it with `ErrorAttributes` or an `ErrorController` only if clients need one shape there too.

Not when: one controller has an exception only it throws; a local `@ExceptionHandler` there is clearer. Do not catch exceptions in each controller method to build responses, and do not let the advice hold business decisions: it translates, it does not decide. Scope an advice with `basePackages` or `annotations` only when two APIs need different contracts.

```java
import org.springframework.http.HttpStatus;
import org.springframework.http.ProblemDetail;
import org.springframework.web.bind.annotation.ExceptionHandler;
import org.springframework.web.bind.annotation.RestControllerAdvice;
import org.springframework.web.servlet.mvc.method.annotation.ResponseEntityExceptionHandler;

class BerthTaken extends RuntimeException {
    BerthTaken(String message) { super(message); }
}

@RestControllerAdvice
class ApiErrors extends ResponseEntityExceptionHandler {
    @ExceptionHandler(BerthTaken.class)
    ProblemDetail taken(BerthTaken e) {
        return ProblemDetail.forStatusAndDetail(HttpStatus.CONFLICT, e.getMessage());
    }

    @ExceptionHandler(Exception.class)
    ProblemDetail unexpected(Exception e) {
        logger.error("Unexpected error", e);
        return ProblemDetail.forStatusAndDetail(HttpStatus.INTERNAL_SERVER_ERROR, "Unexpected error");
    }
}
```

## Spring Data Specification

Spring's form of [Repository / Specification](../patterns/repository-specification.md), for JPA.

Use when: query conditions are combined differently per request (optional filters, search screens). Extend `JpaSpecificationExecutor<T>`. For read queries, `PredicateSpecification` (query-type agnostic, added in 4.0) and `Specification` (bound to a query) both exist; use the first when the condition does not need the query object. Compose with `and`, `or`, `not`, `allOf`, `anyOf`; `Specification.unrestricted()` contributes nothing, which suits an absent filter. Use the fluent `findBy(spec, q -> ...)` for projection, sorting and paging. Name each condition as a static method so the call reads as a sentence.

Not when: the same few queries repeat with fixed conditions (use derived or `@Query` repository methods), the query needs joins or aggregation the Criteria API makes unreadable, or conditions are never reused or combined. A specification is a runtime-built query: its cost is hard-to-read criteria code and no startup-time check of the query.

```java
import jakarta.persistence.Entity;
import jakarta.persistence.Id;
import java.util.List;
import org.springframework.data.jpa.domain.PredicateSpecification;
import org.springframework.data.jpa.repository.JpaRepository;
import org.springframework.data.jpa.repository.JpaSpecificationExecutor;

@Entity
class Vessel {
    @Id Long id;
    String pier;
    int length;
}

interface VesselRepository extends JpaRepository<Vessel, Long>, JpaSpecificationExecutor<Vessel> {}

class VesselSpecs {
    static PredicateSpecification<Vessel> atPier(String pier) {
        return (from, cb) -> cb.equal(from.get("pier"), pier);
    }

    static PredicateSpecification<Vessel> longerThan(int metres) {
        return (from, cb) -> cb.greaterThan(from.get("length"), metres);
    }

    static List<Vessel> northLong(VesselRepository vessels) {
        return vessels.findAll(atPier("north").and(longerThan(20)));
    }
}
```

## Forcing the second write to fail in a rollback test

Shows that one `@Transactional` boundary spans two writes. A guard that rejects before any write cannot show it.

Use when: a use case saves two or more rows. Make each write an explicit `repository.save` call so the second write is a step a test can fail. If the code only changes managed entities and relies on dirty checking, there is no second call to fail: the spy below never throws and the test reports a missing exception.

Test: spy the repository bean with `@MockitoSpyBean`, make the second `save` throw, expect the exception, then read every row back through the repository. Without the boundary the first row stays changed and the test fails.

```kotlin
@SpringBootTest
class TransferRollbackTest @Autowired constructor(private val service: TransferService) {
    @MockitoSpyBean
    lateinit var stock: WarehouseStockRepository

    @Test
    fun `leaves both warehouses unchanged when the second write fails`() {
        doThrow(IllegalStateException("boom")).`when`(stock).save(argThat { it.warehouse == "south" })

        assertFailsWith<IllegalStateException> { service.move("north", "south", 1) }

        assertEquals(8, stock.findById("north").orElseThrow().units)
        assertEquals(4, stock.findById("south").orElseThrow().units)
    }
}
```

The imports are `org.springframework.test.context.bean.override.mockito.MockitoSpyBean`, `org.mockito.Mockito.doThrow` and `org.mockito.ArgumentMatchers.argThat`. The test class is not `@Transactional`: a surrounding test transaction would hide the rollback.
