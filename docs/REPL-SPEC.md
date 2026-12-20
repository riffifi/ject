# Ject REPL product specification

The REPL should make it possible to discover Ject, inspect unfamiliar data, and
debug a program without leaving the terminal. The default interaction should be
predictable for someone who has never used Ject. Frequent actions should be
fast enough to become muscle memory.

This document defines acceptance for future REPL work. [The user guide](REPL.md)
describes the behavior available today. The requirements below include work
that has yet to ship.

## 1. Start and discover

- Launch directly into a usable prompt. An optional short welcome shows how to
  get help and quit. Avoid repeating it during a session. Quiet mode suppresses
  it for people who use the REPL daily.
- Make help searchable by task as well as command name. Every command documents
  its arguments, keys, one copyable example, and any effects it can have.
- Let users inspect live bindings, imported modules, fields, and available
  commands with no prior knowledge of their names. Show where a name came from
  when several modules expose similar names.
- Check every first-session example against the released binary. A beginner
  should be able to evaluate an expression, inspect it, and recover from a typo
  without consulting the language reference.

## 2. Edit and navigate

- Keep a complete cell editable until submission, including multiline paste.
  Display continuation and indentation clearly. Preserve selection, cursor
  position, and undo when a paste, completion, or indentation action is applied.
- Enter submits a complete cell. Incomplete syntax opens a continuation line.
  Provide a discoverable way to insert a newline and a way to submit a malformed
  cell to see the error. Foreground input must stay editable after a syntax error.
- Support multiline navigation, word movement, selection where the terminal
  supports it, undo, searchable history, and recall as an editable draft.
  Retain ordinary Emacs/readline behavior and document supported alternate keys.
- Match cursor movement and deletion to grapheme clusters. Test arrows,
  deletion, undo, selection, and line wrapping with combining accents, emoji
  sequences, CJK text, and narrow terminals.
- Restore terminal state after normal exit, interruption, suspension where
  supported, a render error, or a failing child process.

## 3. Predict and complete

- Draw predictions separately from editable text. Enter evaluates exactly the
  visible input the user entered or accepted. Right Arrow at the end of input
  accepts the predicted code. Esc dismisses it. Acceptance is one undo step.
- Rank exact and prefix matches above fuzzy matches. Use syntax and cursor
  context to distinguish bindings, fields, named arguments, imports, paths,
  commands, and diagnostic codes. Draw candidates from the current session.
  Show a safe common extension for ambiguity. Offer history only when context
  permits and a stronger completion is absent.
- Tab completes a unique match. For ambiguous matches, expose a navigable list
  with names, kinds, useful signatures, and bounded previews. Keep the candidate
  list stable across a repaint and expose the selection in plain-text mode.
- Replace only the intended token or path component. Preserve the rest of the
  line, closing quotes, and indentation. Match Unicode names consistently with
  the lexer. Do not inject a guess inside an ordinary string or comment.
- Describe call parameters on demand, including the current argument and
  available named arguments. Completion must not evaluate expressions, invoke
  user or native functions, or load modules. Defer filesystem work and discard
  stale results when the buffer or cursor changes.
- Make prediction and completion policy configurable. Keep commands, recent
  history, and file paths from exposing or inserting terminal control sequences.
  Offer a way to use private sessions without reading or writing history.

## 4. Explain results and errors

- Show the runtime value and its type for expressions and definitions. Distinguish
  mutable and immutable bindings, preserve declaration order, and expose
  callable signatures. Preview sizes and nested fields without walking entire
  collections or invoking user code.
- Wrap at semantic boundaries using the current terminal width. Bound display
  work by depth, item count, and visible characters. Clearly distinguish
  truncation, recursive references, nil, and empty values. Let the user expand
  or inspect individual paths without rerunning the expression.
- Use one consistent palette for editing, completion, and output. Distinguish
  symbols, literals, comments, operators, warnings, and errors without relying
  on color alone. Honor NO_COLOR and support a plain, low-motion terminal mode.
- Report source spans, a stable code, and concrete recovery help. Use distinct
  codes for issues that require different fixes as the diagnostic catalog
  grows. Preserve source/cell context and show relevant stack frames. Warnings
  should be distinguishable from errors and normal output.
- Make a proposed correction inspectable before it is applied. Offer a way to
  return to the exact failed source with the cursor at the relevant span.
  Document which effects can persist after a runtime error. A parse or checker
  error leaves session bindings and effects untouched.

## 5. Keep sessions reliable

- Ctrl+C cancels editing when idle and interrupts evaluation where supported.
  Report when a blocking native operation prevents immediate interruption.
  Ctrl+D at an empty prompt exits cleanly. A cancelled edit never runs.
- Store completed history cells as units. In-memory history remains usable if
  persistent storage fails. Keep history limits and privacy controls explicit.
- Make recording opt-in. Journals describe which cells were completed and can
  recover from a partial final write. Before replay, identify the source,
  side effects, and number of cells. Recovery must never replay on startup.
- Keep scripted input stable and machine-readable. Terminal repaint sequences,
  menus, and suggestions must never leak into redirected output. Keep
  diagnostics on stderr and test redirected stdin and stdout independently.

## 6. Measure and ship

Use a released baseline of Ject and record exact OCaml and utop versions. Give
the same task to each tool with equivalent code and a clean configuration.
Record keystrokes, time to completion, wrong turns, and whether the user had to
look outside the terminal. Record where OCaml or utop still does better.

| Task | Required evidence |
| --- | --- |
| First expression and first binding | Actionable help and accurate previews in a clean terminal |
| Ambiguous completion and nested member | Stable candidate order, type detail, exact accepted text, one-step undo |
| Multiline edit and paste | No accidental execution, preserved indentation and cursor position |
| Error, warning, and correction | Accurate span, fix, restored source, and verified session state |
| Massive or recursive value | Responsive prompt, bounded output, and a precise way to inspect further |
| History, interrupted execution, and restart | Correct recalled input, terminal recovery, and explicit replay |
| Color and accessibility | Color and plain output both readable at 40, 80, and 120 columns |
| Compatibility | Linux and macOS PTY tests, Windows ConPTY tests, and scripted CLI tests |

Measure from input to visible repaint using a fixed fixture and machine. Target
p95 below 30 ms for ordinary editing and 75 ms for cached completion. Cold or
remote discovery needs a cancellable response and must never freeze typing.
Test at least one large session and a 1 MiB paste. Record hardware, sample size,
and distributions so failures can be reproduced. Use synthetic input and
history fixtures so benchmark output contains no personal data.

Release acceptance requires all rows above, targeted regression tests,
workspace CI, verification of installed binaries, updated help and user
documentation, and feedback from both first-time and experienced REPL users.
Local or automated checks can establish correctness and latency. They cannot
establish subjective usability by themselves.

## Implementation order

1. Establish terminal baselines and a checklist mapping each requirement to
   tests or an observed session. Surface current shortcomings explicitly.
2. Fix cell editing, completion acceptance, and repaint reliability together.
   Preserve input and scripted output before redesigning presentation.
3. Build context-aware completion and structured value previews. Add
   discoverability and diagnostics over the same editor and rendering behavior.
4. Work through accessibility, session recovery, cross-platform performance,
   and comparative usability. Ship only with evidence for the affected paths.

## Initial baseline

Ject 1.1.0 x86-64 Linux passes the repository's PTY suite in color and with
`NO_COLOR=1`. That suite covers Unicode suffix acceptance, Tab completion
inside a name, named and local imports, multiline editing, interrupts,
inspection, history recall, and journal recovery. It does not measure latency,
keyboard discoverability, terminal-width adaptation, or Windows ConPTY.

A Linux PTY comparison used Ject 1.1.0 built from commit `4c5e816`,
OCaml 5.4.1 with `-noinit`, and utop 2.17.0 with
`-init /dev/null -no-autoload`. Each ran from a fresh directory in a
100-column terminal. The test defined `count_total` as 41, evaluated
`count_totla + 1`, then retried with `count_total + 1`. OCaml and utop
received the usual `;;` terminator. All three pointed to the misspelled
identifier, suggested `count_total`, and returned 42 on retry without
requiring the binding to be recreated. Ject additionally printed the
diagnostic code and a numbered source span. The retry was retyped for each
tool, so this run does not establish which offers faster keyboard recovery.

The editor currently configures Rustyline's list completion. The preview
renderer wraps at a fixed width of 68 columns. Use these two paths as initial
implementation targets. Validate 40-, 80-, and 120-column rendering before
changing the layout so the resulting evidence includes an actual regression
test. The first comparative capture used utop 2.17.0 with OCaml 5.4.1. Both
REPLs displayed a value after declaring a binding. utop displayed the inferred
static type. Ject displayed its runtime type and showed the dictionary's size
in the following completion. Broader comparison still needs the task matrix.

### Run the terminal latency baseline

Build with `cargo build --release --locked --bin ject`, then run
`python3 scripts/bench-repl-pty.py target/release/ject --check` on Linux or macOS.
The driver uses an 80-column PTY, disables color, and reports median, p95, and
maximum after five warm-up iterations. It measures the interval from writing a
key to observing the expected edit in the PTY output. This excludes the
terminal emulator's drawing time. The fixture measures basic editing and a
cached binding completion. The driver repeats both measurements after creating 512 synthetic bindings. History uses the REPL default limit.
It also measures a 1 MiB bracketed paste in cell mode through the last
visible marker, cancels it, and verifies the next evaluation. The paste is
intentionally discarded because it exceeds the submitted-cell limit. Cold
discovery and Windows need separate measurements.
