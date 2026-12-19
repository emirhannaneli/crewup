# Architecture Map (`docs/architecture/MAP.md`)

## Template

Use these six sections, in order, as the required minimum. A project may need a section they do not cover, for example data stores and messaging, or build and deployment; add it after these, in the same style (what exists, where, and what to reuse):

````markdown
# Architecture Map

## Layers and dependency direction
```mermaid
flowchart TD
    Api --> Notifications
    Notifications --> Storage
```
One line per module or top-level package, in the form `<module>: <what it owns>. Depends on: <comma-separated modules, or "nothing">.`

- Api: HTTP endpoints. Depends on: Notifications.
- Notifications: sending logic. Depends on: Storage.
- Storage: persistence. Depends on: nothing.

## Extension points
First place to check before adding a feature — concrete recipes in the form "To add a new X: implement Y, register it in Z" (or how Y is discovered automatically).
- To add a new notification channel: implement `NotificationSender`, register it in `NotificationModule`.

## Patterns in use
Design patterns present in the codebase, the types and packages involved, and why each is used there.

## Shared helpers
Existing base types, utilities, mappers, and shared contracts (what exists and where) to reuse instead of writing duplicates.

## House style
Project-specific naming conventions, type prefixes or suffixes, package layout, and error-handling habits derived from the code.

## Known debt
Duplication, mixed-responsibility files, naming inconsistencies, or fragile areas noticed while reading and left untouched.
````

## How to build it

Read from the outside in, sampling enough of each group to establish the structure without reading every file line by line:

1. **Build configuration and directory tree (`Layers and dependency direction`).** Read root and module build files to identify modules, language and dependency versions, and entry points. List top-level packages and inspect `import` statements across packages to confirm the actual dependency direction. Then draw the diagram at the top of the section:
   - Write the list first: one line per module or top-level package, in the template's form. Two modules that depend on each other both say so, and the cycle is also recorded under `Known debt`.
   - Draw the diagram from the list, never the other way round: the arrows are exactly the "Depends on" entries, one arrow per entry, nothing more and nothing less. `A --> B` means A depends on B. A module with no dependencies still appears as a node.
   - One node per listed module, not per class; the nodes are exactly the listed modules.
   - Keep it readable: past about fifteen nodes or thirty arrows, write both the list and the diagram at build-module level (or at the top one or two package levels when there is a single module) and say in one line under the diagram that finer-grained dependencies are omitted. The list and the diagram always stay at the same level.
   - Plain Mermaid only: node ids are simple alphanumerics, labels with punctuation are quoted, no styling, no click handlers.
2. **Contracts, base types, and implementations (`Extension points`, `Patterns in use`).** Locate interfaces, abstract classes, sealed hierarchies, and open base classes.
   - **With LSP:** use `find-implementations` (and `find-references` for registration or wiring sites) on each contract or base type.
   - **Without LSP:** run `grep -rnE '(:|implements|extends|,)[[:space:]]*InterfaceName\b' --include='*.kt' --include='*.java' .` (adjust `--include` for other languages). Also check nested or sealed subtypes and places where the framework registers implementations.
   - Read each contract alongside representative implementations and turn families of interchangeable implementations into `Extension points` recipes.
   - Record under `Patterns in use` any contract whose implementations are chosen or combined at runtime, or whose base type fixes a skeleton and leaves steps open, with why it exists.
3. **Shared and utility code (`Shared helpers`).** Inspect common packages and list shared and utility code any feature would reuse, with paths.
4. **Conventions in concrete code (`House style`).** Sample representative classes and record how packages are organized, how things are named, how dependencies are wired, and how errors are reported — all derived from the code, never from external preferences.
5. **Structural issues (`Known debt`).** Record duplication, files or classes with more than one responsibility, and inconsistent naming spotted while reading, each with file paths. Do not fix them while mapping.

6. **Completeness pass (before the map is done).** Every template section has entries or says "none found". The diagram's nodes are the listed modules and its arrows are exactly the "Depends on" entries. Each family listed under `Extension points` carries its naming convention with one example. Each base type listed under `Patterns in use` as a fixed skeleton names the steps it fixes and the steps it leaves open. The diagram page exists (see `The diagram page`).

## The diagram page

`docs/architecture/MAP.html` is an offline, interactive view of the map: modules as boxes, arrows from a module to what it depends on, and a side panel per module with what it owns, what it depends on, what uses it, the extension recipes and known debt that mention it. It is generated from `MAP.md` and never edited by hand; the `Depends on` list in the map stays the source of truth.

- Generate it with `python3 <this skill's folder>/scripts/map-diagram.py docs/architecture/MAP.md`. It needs only Python 3.9 or newer, writes the page next to the map, makes no network requests, and gives the same bytes for the same map. Commit the page with the map.
- Run it after creating the map and after every edit to `MAP.md` that changes a module, a dependency, a recipe, a pattern, a helper, the house style or the debt. A map edit without a regenerated page leaves a stale page, which is worse than none.
- `--check` writes nothing and exits 1 when the page does not match the map. Use it where a stale page should be caught without relying on memory, for example a CI step (`python3 map-diagram.py --check`) or a pre-commit hook that runs the generator and stages `docs/architecture/MAP.html`.
- Warnings on stderr (a dependency on an unlisted module, or a Mermaid block that disagrees with the list) point at map errors; fix the map, not the page.
- If Python is not available, say so in the report and leave the page for the next person to generate; never write the HTML by hand.
- When the `architecture-map` skill is installed, the user can run `/architecture-map` (`refresh`, `check`, `open` or an area to focus on) instead of asking in words.

## How to keep it current

- **Commit it:** `docs/architecture/MAP.md` lives in the repository and is committed alongside the code changes it describes.
- **Keep the diagram in step:** when a change adds or removes a module or a dependency between modules, update the "Depends on" list and the Mermaid block in the same edit, then regenerate `docs/architecture/MAP.html`.
- **Update on new seams:** Update the map when work adds or removes a module or a dependency between modules, or adds a new extension point, shared helper or pattern use.
- **Record only project-specific facts:** Document only what is specific to this project; never record standard language or framework behavior.
- **Code is the source of truth:** when the map and the code disagree, trust the code and correct the map; on a review path or a report-only path, where no file may be created or edited, report the mismatch instead.
- **Keep it short:** Maintain a concise index of types, paths, and recipes — not tutorials or copied comments — and remove stale entries when code moves or is deleted.
