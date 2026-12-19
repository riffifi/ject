# Changelog

## Unreleased

## 1.1.0

- See type and size previews for bindings and nested members in completion.
  Accept inline code with Right Arrow. When name completion has no suffix,
  the REPL can suggest a matching recent history entry.
- See the name, type, and value when an interactive cell ends in a declaration.
  Function previews show bounded signatures, with ellipses for complex defaults.
- Distinguish declarations, calls, operators, and delimiters by color. Obey
  `NO_COLOR` for interactive display.
- Get a correction for a mistyped command, help topic, or inspection target when
  there is a unique nearby match.
- Keep wide collection previews bounded and avoid sorting every entry in a
  large dictionary, set, or module.
- Keep interpolation between finite endpoints stable across large ranges.
- Follow a verified first REPL session in the README.

## 1.0.6

- Interactive REPL results show their runtime type. Value previews use syntax
  colors and wrap wide collections at item boundaries.
- Inline predictions extend through the common prefix when several names
  match. Tab also completes supported diagnostic codes after `:explain`.
- The REPL highlights command names and dims comments while editing.
- Fix Unicode character-code round trips, Unicode-aware word counting, and
  extracting decimal numbers from text containing standalone punctuation.
- Correct signed array rotations and handle stalled or overflowing range steps.
- Report malformed table rows before rendering.

## 1.0.5

- Use `:help COMMAND` for REPL command examples and `:help keys` for keyboard
  shortcuts. Tab completes help topics.
- Undefined-name diagnostics prioritize case-only corrections and closer
  spellings.
- Concurrent locked installs reuse a Git checkout published by another process
  and clean up their temporary directories.
- Bundled JNUM preserves finite `linspace` samples across large ranges and
  returns a Ject error for invalid `clip` bounds.

## 1.0.4

- Use `:explain CODE` in the REPL or `ject --explain CODE` in your shell for
  examples and fixes for common diagnostics.
- The REPL displays checker warnings without blocking evaluation. Diagnostics
  identify the loaded file or journal cell when evaluating saved source.
- Bindings that replace a built-in name retain their mutability across REPL cells.
- The checker displays typo suggestions below the highlighted source in its help section.
- Diagnostic carets cover the full identifier and stay aligned after wide
  characters and combining marks.

## 1.0.3

- Opt in to REPL session recording with `:record` and replay a journal in a
  fresh session with `:restore`. Replay is explicit and can repeat side effects.
- Search history with `:history`, preview and edit earlier cells with `:show`
  and `:edit`, and export selected cells as source with `:save` without
  rerunning them.
- Use `:check` to validate a file against current REPL bindings without running
  it, and `:load` to evaluate trusted source in the active session.
- Discover named imports with `:imports` and complete file commands and
  relative module imports with Tab, including paths with spaces or Unicode.
- Verify export, standalone execution, and journal replay together in a real
  terminal.

## 1.0.2

- Add an optional editable REPL cell. Revise earlier lines, indent with Tab,
  insert lines before submitting, and discard the draft with Ctrl+C.
- Add terminal syntax colors with `NO_COLOR` support.
- Navigate live bindings without evaluating expressions: complete nested
  fields and array entries, list member types with `:members`, and inspect
  literal dictionary keys or array indices. Filter globals with `:bindings PREFIX`.
- Exercise the editor and live inspection through a real terminal and
  preserve the original prompt behavior for editor clients and piped input.

## 1.0.1

- Reworked the REPL around the Ject parser. Blank lines and grouped expressions
  no longer end unfinished input, and rejected declarations do not leak into
  later commands.
- Added live completion for bindings, module exports, object fields, embedded
  modules, and installed dependencies, with inline suggestions and Unicode
  support.
- Added `ject repl`, inspection and reset commands, bounded value previews,
  and opt-out history. Added real terminal tests for editing and interrupts.
- Added native Windows ARM64 downloads and PowerShell architecture selection,
  and expanded installer tests to run an installed Ject project.

## 1.0.0

- Added checksummed prebuilt downloads and installer management for Linux,
  macOS, and Windows. The optimized Rust frontend is the default.
- Kept the self-hosted compiler available for development and artifact builds.
- Made dependency lockfiles portable across checkouts and independent of
  edits to the root application's source.
- Added locked Git and registry source packages to standalone binary builds
  from a Ject source checkout.
- Fixed cross-platform package-cache discovery and editor import resolution.

- `io.copy_file` now provides no-clobber file copying, and `io.remove_dir`
  supports safe empty-directory removal plus explicit recursive cleanup.
- Applications can enforce a transitive native-plugin trust boundary with
  `[security].trusted-native`. Unlisted Rust plugins are rejected before Cargo
  runs or a dynamic library loads; documentation distinguishes this allowlist
  from sandboxing and rejects unenforceable per-capability claims for `cdylib`s.
  `ject native list`, `trust`, and `untrust` manage the policy and lockfile.
- Core constants are now discovered from the same runtime CorLib catalog as
  functions. Immutability, linting, hover inference, and completion no longer
  depend on a second hardcoded name list or assume every constant is a float.
  Unaliased imports also no longer emit unused warnings for every export made
  available by the module. CorLib functions are immutable first-class bindings
  at both check time and runtime, with a dedicated diagnostic and actionable
  help instead of conflicting “undeclared” behavior. Injected standard-library
  host primitives now exist only under private `_...` names behind their Ject
  facades.
- JGUI can now dispatch `change` and `click` events headlessly, exercising real
  Ject callbacks through ABI v2 in package tests and cross-platform CI. Headless
  JGUI errors no longer receive an unrelated graphical-display hint.
- Added bounded, streaming `http.download` with atomic no-clobber publication,
  exact response metadata, and cleanup of partial files after transport, I/O, or
  size-limit failures.
- Added a pre-1.0 compatibility and release policy covering minor versus patch
  changes, deprecations, native ABI identifiers, supported CI environments, and
  the release checklist. Tests now prevent version drift in primary docs.
- CI now separates format/Clippy checks from stable Linux, macOS, and Windows
  test-and-install lanes, with an additional non-blocking Rust beta lane.
- The checker and language server now derive CorLib names from the runtime
  catalog. Module-only functions are no longer accepted without an import, and
  completion, hover, and signature help cover every actual CorLib function.
- Unused-binding and redeclaration warnings now point to the exact declaration,
  including shadowed names. Lambda parameters are scoped correctly by the
  semantic index, and ordinary user bindings no longer inherit built-in warning
  exemptions merely because they share a name.
- Standard modules now publish host-backed functions through explicit Ject
  facade exports and private `_...` primitives. Runtime module objects therefore
  match checker/LSP interfaces; JSON parsing and encoding are real documented
  exports. Removed the misleading placeholder date-format/component functions,
  leaving `datetime.now`, `timestamp`, and `sleep` as the supported API.
- JGUI now exposes headless document validation through its public facade and
  ABI v2 plugin, including callback, widget ID, count, and layout-depth checks.
  The packaged demo is documented as its opt-in display-backed smoke test.
- Native ABI wire-tag keys are now reserved in ordinary dictionaries, preventing
  forged resource and callback handles. JNUM bounds array allocations and rejects
  non-finite or non-advancing ranges, including output allocations from linear
  algebra operations; resource cleanup now has a direct test.
- JSON serialization now detects cyclic arrays and dictionaries and rejects
  excessive nesting instead of risking a stack overflow.
- `io.list_dir` now reports non-UTF-8 filenames instead of returning lossy
  names that cannot be used to reopen the files.
- HTTP calls now accept a per-request response-byte budget up to the existing
  16 MiB ceiling; stalled response bodies have timeout regression coverage.
- `system.run_process` now supports an optional timeout and a configurable
  per-stream output limit (16 MiB by default), with bounded memory and prompt
  errors for runaway children. On Unix, aborting a command now terminates its
  entire process group instead of leaving descendants behind.
- Fixed standard-library inverse trig outside the Taylor-series convergence range,
  median indexing in `math` and `array`, and real odd roots of negative numbers.
  Integer-domain math helpers now reject fractional and overflowing inputs
  consistently; factorial no longer recurses into a stack overflow.
- `ject run`, direct scripts, the REPL, and `ject test` build native package
  artifacts before execution; `ject check` no longer requires or loads them.
- `ject test` now runs all test files, reports each result and totals, and exits
  nonzero if any fail.
- CI now tests the installed binary with source-only, native, and locked-dependency
  projects. Generated native build artifacts are no longer tracked.
- The LSP now offers `inf` and `nan` as constants and infers `float` for bindings
  initialized from them.
- Checker diagnostics for `return` outside a function now point to the offending
  keyword, even when valid returns appear earlier in the file.

## 0.11.0

- Moved `PI` and `E` out of CorLib and into explicit `math` exports. `jnum`
  retains its own exports, and unqualified constants now require an import.
- Made core `inf` and `nan` immutable and visible to the checker, matching their
  runtime status as special floating-point constants.

## 0.10.0

### Bindings and pattern matching

- Added immutable `const` bindings and `export const`, including assignment checks,
  source diagnostics, semantic symbols, completion kinds, hover types, and standard
  library constants.
- Import declarations are now immutable bindings, avoiding local reassignments that
  misleadingly look like updates to the source module.
- Added `when` guards to match arms and the readable `not` operator spelling.
- Made match ranges end-exclusive like every other range, standardized documented
  keyword arguments on `name=value`, and completed the LSP keyword catalog.
- Fixed nested calls and direct calls on returned functions so the AST and runtime
  preserve the source call tree; fixed the previously unreachable `print end=` option.
- Removed unreachable generator/member AST branches, made unique-array delimiters
  strict, and added parser validation for every Ject snippet in the documentation.
- Rewrote the README, language guide, package/native guide, and examples index around
  the behavior shipped by 0.10.0.

### Native ABI

- Fixed buffer ownership so vectors with spare capacity are freed with the
  correct allocation layout, including in the bundled JGUI/JNUM SDKs.

### System and filesystem APIs

- Added direct, argument-safe `system.run_process` with stdout, stderr, success,
  exit status, and optional child working directory.
- Made `system.change_dir` change the running process's directory and made
  `system.get_cwd` use the native current-directory API instead of shell commands.
- Implemented the previously advertised `list_dir`, `mkdir`, and `remove_file`
  primitives; exposed source-level functions in `io` and tested directory
  creation, sorted listings, file removal, and error paths.
- Added `io.read_bytes` and `io.write_bytes` for binary files with validated byte
  arrays and clear filesystem errors.
- Added a blocking source-level `http` module with direct HTTP(S) requests,
  validated headers and bodies, non-2xx responses, and bounded binary results.
- Made `system.args()` return only application arguments for direct scripts and
  `ject run`, with optional `--` separation.
- JSON objects now parse as dictionaries rather than key/value arrays;
  `json.is_valid_json` handles malformed input and `null` correctly, and
  `json.to_json_pretty` honors its indent.
- Added Webvault, a source-only HTTP snapshot CLI and end-to-end test exercising
  the new application APIs.

## 0.9.1

### Packages, runtime diagnostics, and performance

- Added exact-version HTTP(S) registries, immutable package publishing, verified
  archives, an offline package cache, and registry provenance in `Ject.lock`.
- Added positioned AST expressions and named runtime stack frames, so runtime
  diagnostics point at the failing expression and retain the user call chain.
- Moved dictionaries to shared storage, making assignment, argument passing, and
  closure capture constant-time while preserving functional copy-returning helpers.
- Added strict workspace linting and removed duplicate compiler modules from the CLI.
- Registry cache contents are now reverified on load, and published native packages
  require Cargo lockfiles and build with `--locked`.
- Runtime errors raised by imported modules now retain and render the defining
  module's filename and source excerpt.
- Registry dependencies now accept SemVer requirements and support deliberate
  upgrades through `ject update [package]` and published version indexes.
- Added content-verified Git dependencies with exact commit pinning, shared caching,
  branch/tag/HEAD updates, lockfile provenance, and `--locked` native builds.
- Replaced ad-hoc manifest parsing and dependency edits with standards-compliant,
  comment-preserving TOML handling and strict dependency-source validation.
- Added backward-compatible `ject-native-2` callback handles, explicit manifest ABI
  verification, and synchronous Rust-to-Ject function invocation with error propagation.
- Imported Ject functions now preserve default and keyword arguments at runtime,
  allowing package facades to evolve with optional parameters without breaking callers.
- Migrated the standalone JGUI package to ABI v2 events with Ject-side `on_change`
  and `on_click` callbacks.
- Added ABI wire values for NaN and infinities and extracted JNUM as an installable
  mixed package with plugin-owned arrays and an explicit `to_array` conversion.
- Namespaced module exports may now intentionally share names with global builtins
  without producing false redeclaration warnings.
- Native package scaffolding now vendors `ject-native` and uses a package-relative
  Cargo dependency, making published mixed libraries independent of the author's
  Ject checkout.
- Removed the bundled JGUI/JNUM backends and their hardcoded registry entries.
  Both libraries now live under `packages/`, require normal dependency declarations,
  and no longer add eframe, ndarray, or rand to the interpreter binary.
- Expanded JGUI 0.3 with selectable Linen and Midnight themes, reusable documents,
  nested layouts, grids, scrolling, selectors, numeric inputs,
  toggles, state-bound output, initial state, and callback-returned reactive patches.
- Added cards, collapsible and wrapping layouts, code, links, badges, password
  fields, radio groups, tooltips, enabled/visible state, and unique widget-ID
  validation.
- Exported values are now ordinary module-local declarations as well as public
  members, so later exports and exported functions can reference them reliably.

## 0.9.0

### Diagnostics and local installation

- Replaced generic output with one Rust-style renderer for parser, linter, runtime,
  command, package, and native failures. Diagnostics use stable subsystem codes,
  stderr, terminal-aware color, source underlines, notes, help, and summaries.
- Added `ject add <name> --path <path>`, `ject remove <name>`, and `ject install`.
  Source-only and mixed dependencies are validated, resolved transitively, recorded
  in an atomically written deterministic `Ject.lock`, and native parts are built by
  the same `ject` executable.
- Added diagnostic rendering and end-to-end install/lock regression tests.
- Updated the documentation and bumped Ject to 0.9.0.

## 0.8.0

### Mixed Ject/Rust packages

- Public `jnum` and `jgui` imports are now Ject source facades over private
  `@native/jnum` and `@native/jgui` backends. JGUI window handles are generic native
  resources rather than integer IDs, and higher-level dialogs are implemented in Ject.
- Added the `ject-native` Rust SDK and stable `ject-native-1` C descriptor ABI. Dynamic
  libraries publish one entry symbol and exchange versioned values without passing Rust
  layouts across the boundary.
- The ABI supports discovered function exports and opaque, typed, reference-counted native
  resources with plugin-owned destruction.
- `Ject.toml` supports Rust native components and local path dependencies. `ject build`
  builds the complete native dependency graph; `ject run`, `check`, and `test` discover and
  load the resulting platform libraries automatically.
- `ject new <name> --native` scaffolds a mixed package with a Ject facade, Rust `cdylib`,
  manifest metadata, SDK wiring, and an example export.
- Added `examples/native_double` and `examples/native_double_demo` as a complete native
  library and consuming application, including an opaque resource crossing the ABI.
- Replaced the private, missing `n.jt` parser fixture with a corpus test covering every
  shipped `.ject` source file. Added ABI envelope/resource/error tests, native scaffolding
  tests, facade privacy tests, and meaningful module-import assertions; the workspace now
  completes with no failed, ignored, or filtered tests.
- Rewrote `docs/DOCS.md` as a beginner-first language guide and precise 0.8 reference,
  including packages, JGUI, JNUM, mixed Rust libraries, current limitations, and CLI usage.
- Fixed injected module primitives overwriting same-named Ject exports, which made selective
  imports such as `clamp` resolve to an invalid builtin instead of the module implementation.

## 0.7.0

### Native modules and package tooling
- Added `NativeObject` and `NativeModule` traits (`src/native.rs`). Any native (Rust-backed)
  value type or pluggable module can now implement these instead of being hardcoded into the
  interpreter -- this replaces `Value::NdArray(NdArray)` as a hardcoded core-enum variant, the
  `"np_"`/`"gui_"` function-name-prefix dispatch hack, and the `"base" | "jgui" | "jnum"` hardcoded
  module allowlist (the last one is now allowlist-plus-registry: any future registered native
  module is automatically recognized without another hardcoded match arm).
- `jnum` fully migrated onto the new system (this release's actual proof that the design works,
  not just scaffolding): `NdArray` implements `NativeObject`, `Value::Native` replaces
  `Value::NdArray`, and a new `Value::NativeFunction { module, name }` replaces the old
  `BuiltinFunction("np_...")` string-prefix convention. `interpreter.rs` and `stdlib.rs` no longer
  reference `crate::jnum` directly anywhere except through the registry.
- Renamed the public native modules and their Rust source files from `numpy`/`gui` to
  `jnum`/`jgui`. Both modules now implement `NativeModule`; the interpreter no longer dispatches
  GUI calls by recognizing a function-name prefix.
- Added the first local package workflow to the main executable: `ject new`, `ject init`,
  `ject run`, `ject check`, `ject test`, and `ject build`, backed by project discovery through
  `Ject.toml`.
- Documented the complete package, lockfile, module-provider, and versioned native-component
  design in `docs/PACKAGES.md`. The current compiled-in registry is explicitly transitional.
- Found and fixed a real equality bug while verifying this: `Value::Native == Value::Native` fell
  through to the generic "different types are never equal" catch-all, so two jnum arrays with
  identical contents compared unequal. Fixed.
- Found, verified as pre-existing (not a regression), and left unfixed for the later "fix remaining
  bugs" step: `np.array()` silently zeroes out nested array literals (`np.array([[1,2],[3,4]])`
  produces zeros, not a 2D array) -- it only ever supported flat 1D input.
- Verified: array creation/display, unary and binary element-wise ops, the three functions that
  dispatch on either an `ndarray` or a plain `array` (`shape`/`ndim`/`size` and
  `sum`/`mean`/`std`/`min`/`max`), `concatenate`, `zeros`/`ones`/`arange`, the `NAN`/`INF`/`PI`
  constants, `random()`, equality, and `type_of()` -- all still correct after the migration.

## 0.6.0

### Performance & correctness: Array is now reference-counted
- `Array` changed from a plain `Vec<Value>` (deep-copied on every clone/pass/return) to
  `Rc<RefCell<Vec<Value>>>` -- passing or storing an array is now O(1) instead of an O(n) deep
  copy, matching how Python/JS/Ruby handle lists. Verified: passing a 20,000-element array through
  50,000 function calls (which would have required ~1 billion element copies under the old value
  semantics) now completes in well under 100ms.
- This also fixes real aliasing bugs that were present under value semantics: `let b = a; a[0] = 99`
  now correctly updates `b` too (previously `b` silently stayed a stale independent copy), and the
  same for nested index assignment (`a[0][0] = 99`) and mutating an array passed into a function
  (the caller now sees the mutation after the call returns, as expected).
- Functional operations (`push`, `map`, `filter`, `sort`, `reverse`, slicing, etc.) still correctly
  return a new, independent array rather than mutating the original -- verified explicitly.
- `for` loops over an array still iterate over a snapshot taken at the start of the loop, so
  mutating the array from within the loop body doesn't affect what's being iterated -- same
  behavior as before, verified explicitly.
- `UniqueArray` and `Dictionary` are unchanged in this pass (still plain value types) -- staged
  as a deliberately separate, smaller-scope follow-up rather than doing everything at once.

### Project completeness
- `Cargo.toml` now has real publish metadata (`description`, `license`, `repository`, `keywords`,
  `categories`) -- previously missing entirely, which would have made `cargo publish` fail outright.
- Zero `cargo build` warnings (was 11: unused imports, dead fields, an unused enum, a fully
  unreachable method). Removed the genuinely dead code rather than silencing the warnings.
- CI: cross-platform build matrix (Linux/macOS/Windows), warnings now fail the build (verified
  clean), added a non-blocking clippy job (informational only -- not verified clean in this
  environment yet, so it doesn't gate merges until someone confirms it).

## 0.5.0

### REPL rewrite
- Bare expressions now auto-print their result (`2 + 2` -> `4`), the way Python's/Node's/Ruby's
  REPLs do -- previously nothing was echoed unless you wrote `print(...)` explicitly. `nil`
  results are not echoed, so a bare `print(...)` call doesn't double-print.
- Multi-line input: an unclosed `fn ... end`/`if ... end`/`while ... end`/etc., an open
  paren/bracket/brace, or a trailing operator (`1 +`, `let x =`, a dangling `,`) now switches to
  a `.. ` continuation prompt and keeps accumulating lines until the statement is actually
  complete, instead of erroring on the first incomplete line.
- Ctrl+C now genuinely interrupts a *running* script (e.g. an infinite `while true do ... end`),
  not just line input that hasn't been submitted yet -- via a shared interrupt flag the
  interpreter checks once per loop iteration. Ctrl+C while typing still just cancels that line,
  as before; Ctrl+D still exits.

### Correctness fix
- Fixed a real parser bug found while building the above: a block missing its closing `end`
  (`fn foo(x)` with nothing after it, or similar for `if`/`while`/`for`/`try`/`match`) used to
  parse *successfully* with a silently empty body, instead of erroring. Now it errors clearly.
  This was also what made reliable "is this input incomplete" detection for the REPL possible in
  the first place -- the parser needed to actually say so.

## 0.4.0

### Language features
- **Match v2**: relational patterns (`> 90`), inclusive range patterns (`0..12`), comma-separated
  multi-value patterns (`"quit", "exit", "q" -> ...`), expression and block arm bodies, a
  `value.match ... end` method-call form, and validation that `_` is at most one arm and always last.
- **Unified `fn`/`lambda` syntax**: anonymous functions can now be written as `fn(x) -> expr`
  (OCaml-style value function) or `fn(x) ... end` (block body, with the trailing bare expression
  implicitly returned -- no `return` needed). Named functions gained the same expression-body sugar:
  `fn square(x) -> x * x`. `lambda(x) -> expr` still works unchanged as a compatibility alias.
- **Method-call syntax sugar**: `obj.method(args)` now works uniformly. If `method` is a genuine
  member (a struct field, dictionary key, or module export -- e.g. `import "math" as m; m.log(x, b)`),
  that's called directly; otherwise it desugars to `method(obj, args)`, so `arr.map(f)`, `arr.push(x)`,
  `arr.len()` etc. all work as methods without every container type needing real methods.
- Real closures: environments are now shared (`Rc<RefCell<_>>`) instead of deep-cloned, so nested
  functions correctly close over outer variables, closures see mutations made after they were
  created (a counter closure persists state across calls), and cloning an environment for a closure
  is O(depth) instead of O(size) -- this also fixes what would otherwise have been exponential memory
  blowup when a scope declares many functions in sequence (e.g. loading a stdlib module).
- `throw`/`try`/`catch` confirmed and hardened (works with any value, not just strings; a thrown
  value crossing a function-call boundary is no longer wrapped in confusing "Error in function:"
  text or quote-escaped).

### Correctness fixes
- `and`/`or` now short-circuit (previously always evaluated both sides).
- `reduce()` without an initial value now seeds the accumulator from the first element instead of
  `nil`.
- `map`/`filter`/`reduce`/`any`/`all` now validate callback arity instead of silently misbehaving,
  and no longer double-evaluate the receiver when called via method syntax (`arr.map(f)`).
- `==` now does structural equality for `Dictionary`, `UniqueArray`, and `StructInstance` (previously
  always `false`).
- Empty `UniqueArray` is now falsy, matching empty `Array`.
- Fixed a systemic bug where a runtime error escaping a lambda/function call, a `for` loop body, a
  list comprehension, or a `catch` block left the interpreter's environment corrupted instead of
  restoring the caller's environment -- introduced one shared, safe call-invocation path
  (`invoke_callable`) that guarantees cleanup on every exit path.
- `range()` with a step now errors clearly on integer overflow instead of wrapping/panicking.
- `take()`/`drop()` with a negative count now clamp to zero instead of wrapping to a huge count.
- String interpolation (`"$name"`) and `to_string()` no longer wrap string values in literal quote
  characters.
- Relative imports (`./x`) now resolve against the *importing file's own directory* instead of the
  process's working directory -- previously any multi-file library with internal relative imports
  broke outside one specific directory.
- Circular imports now error clearly instead of recursing until the stack overflows; importing the
  same module twice reuses its already-executed state (a real singleton, like Python/JS modules)
  instead of re-parsing and re-running the file.
- `"error"` is no longer a reserved keyword -- it had no parser support anywhere and only blocked a
  very natural identifier/function name.
- `np.NAN` / `np.INF` (and `import {NAN} from "jnum"`) now work -- the wrapper file that used to
  define these aliases was unreachable dead code, since `jnum` resolves natively.
- List comprehensions and generators now support iterating over a string's characters, matching
  `for` loops.
- `fn(x) ... end` / `fn(x) -> expr` as a bare statement (not assigned to anything) now parses
  correctly instead of erroring "Expected function name" -- it was only being routed to
  named-function parsing regardless of whether a name followed.
- Whole-number floats (`10.0 / 2`) now print with an explicit `.0` (`5.0`) instead of looking
  identical to an integer (`5`) -- there was previously no way to tell a Float from an Integer
  apart in printed output.
- `log()` and `exp()` now accept integer arguments (coerced to float) instead of requiring exact
  float literals.

### New in the standard library
- `inf` / `nan` as first-class corlib constants (`f64::INFINITY` / `f64::NAN`).
- `color` module: ANSI foreground/background/style helpers, 24-bit RGB, and semantic
  `success`/`error`/`warning`/`info` shortcuts. Pure Ject, no native code.
- `table` module: aligned ASCII table rendering from arrays or from an array of dictionaries
  (headers auto-derived). Pure Ject, no native code.

### VS Code extension (0.3.0)
- Fixed autocomplete firing on blank lines/whitespace and matching finished expressions (e.g.
  suggesting the `E` constant after `e(...)` had already been typed and closed) -- suggestions now
  require an actual identifier prefix at the cursor and are filtered to it.
- Added `match`/`when` to keywords and syntax highlighting (previously missing entirely).
- Added `inf`/`nan` to constant highlighting and completions.
- Added the `color`/`table` modules to module completions.
- Refreshed hover docs: fixed an outdated `lambda` doc that claimed `fn(...) -> expr` didn't work,
  documented the new `fn` forms, added `match`/`when`/`throw`/`and`/`or`/`inf`/`nan` docs.
