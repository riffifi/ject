# The Ject REPL

Run `ject` or `ject repl` from your project. Imports use the project's normal
dependency resolution; its native trust rules still apply. The session keeps
values, imports and functions until you reset or leave.

```ject
let quantity = 6
fn total(price)
    return price * quantity
end
total(7)
```

The final expression displays `42`. You can leave blank lines inside blocks and
grouped expressions. The `.. ` prompt means the parser needs more input, not that
the code has run. Ctrl+C cancels unfinished input or interrupts a running Ject
loop without restarting your session; a blocking native function may not stop
until it returns.

- **Tab** completes keywords, live names, standard modules and installed
  dependency names after `import "`, plus exports and fields of bound objects.
  For a local module, type `import "./` or `import {name} from "../` and
  press Tab to complete directories and `.ject` files. Local paths are
  relative to the directory where you opened the REPL. Tab never loads the
  module. Right Arrow at the end of the line accepts the inline suggestion. When
  several names match, name completion extends only as far as their shared
  prefix. When name completion has no suffix, a matching recent, single-line
  history entry can supply the suggestion. History predictions start after three
  characters. A unique binding or member suggestion and Tab's candidate list show the
  value's type and, for containers, its size. Set `NO_COLOR=1` to disable REPL colors.
- When an interactive cell ends in a declaration, the REPL displays its name,
  runtime type, and a bounded preview of its value. For example, `let n = 42`
  displays `n: integer = 42`. Function previews show parameters and simple
  defaults. An ellipsis stands in for a longer default expression.
- After a runtime error, **`:frames`** shows the saved call stack and any
  available call sites. Select a saved named call with **`:frame NUMBER`**.
  Up to 16 frames are available, with frame 1 as the innermost call.
  **`:locals`** previews up to 64 bindings from the selected call.
  Scalars show their values and composite values
  show their types. The next successful interactive cell, `:forget`, or
  `:reset` clears the saved information.
- **`:help COMMAND`** gives syntax and an example, such as `:help restore`.
  Use `:help keys` for shortcuts. Typing help never runs the target command.
- **`:imports [PREFIX]`** lists copyable import statements for standard modules
  and dependency names resolved for this session, without loading those modules.
  For example, `:imports ma` finds `import "math"`. Tab completes the prefix
  too. Relative files aren't listed, and native trust rules still apply when
  you actually import a module.
- While editing, **Tab** preserves the part of a name after the cursor and
  completes only matching names. It also keeps an existing import quote.
- **Up/Down** browse history; **Ctrl+R** searches it. A completed multiline
  submission is stored as one history entry.
- **`:history [TEXT]`** shows the newest 20 matching history entries. The
  optional search is a case-sensitive substring, including within multiline
  cells. **`:show NUMBER`** displays a read-only, line-numbered preview without
  evaluating anything (up to 200 lines or 8,192 source characters).
  **`:edit failed`** reopens the latest syntax error at the reported location.
  Edit the source and press Enter to submit it again.
  **`:edit NUMBER`** loads one into the terminal prompt as editable
  text without running it. Press Enter to submit or Ctrl+C to discard the
  draft. Numbers are relative to the newest entry and can change after a
  submission. Use `--cell` for easier movement through multiline drafts.
- **`:save NUMBERS PATH`** writes selected history cells to a new source file
  without running them. For example, `:save 3,2,1 "my scratch.ject"` writes
  those three cells in that order. Use the numbers from `:history` before
  submitting another cell. Include any earlier bindings or imports your code
  needs; the command writes source, not a snapshot of live values.
  It never overwrites an existing file. Exports are limited to 32 cells and
  1 MiB, and start with owner-only permissions on Unix.
- **`:bindings`** lists live names with their runtime types.
- **`:type NAME`** shows a binding's type, and **`:inspect NAME`** shows a bounded
  preview without invoking the binding. Use a dotted name like `:inspect math.gcd`
  to inspect an imported function. Literal array indices and dictionary keys work
  too: `:inspect rows[0].name` or `:inspect config["retry.count"]`. Calls and
  computed indices are not evaluated. Long or recursive values are abbreviated.
- **`:members PATH`** lists up to 24 fields, dictionary keys, or array entries
  with their runtime types. **`:bindings PREFIX`** narrows the binding list.
  Tab completion follows nested members, including early array entries, without
  running the program. The completion index is bounded for large values.
- **`:reset`** clears the session, not the history.
- **`:quit`**, **`exit`**, or **Ctrl+D** at an empty prompt exit.

History defaults to `.ject_history` in the current working directory. Set
`JECT_REPL_HISTORY` to an alternate path, or to an empty value to disable disk
history. Submissions beginning with a space are not recorded. Avoid entering
secrets directly: even with disk history disabled, terminal scrollback can
retain them.


In an interactive terminal, expression results show their runtime type, such
as `integer = 42`. The `print` statement writes the values it is given.
Collection previews use the current terminal width to decide when to wrap at
item boundaries. Input and value previews use the terminal palette. Set `NO_COLOR=1` for
plain output. Wide collections are shown on indented lines in interactive
terminals. Piped results remain compact plain text.

## Read and fix diagnostics

A diagnostic shows the severity, the code, and the source location when
available. Read the message at the caret first, then look for a `help` line
with a suggested fix. Tab completes known codes after `:explain`. Try `:explain E3101` for a longer explanation of an
import diagnostic. The REPL also explains `E1103`, `E2001`, `E3003`,
`E3007`, and `W2001`. From your shell, use `ject --explain CODE`.

In a multiline submission, line numbers start at the beginning of that
submission. For `:load`, diagnostics can point to the source file. During
`:restore`, evaluation diagnostics identify the journal cell unless they
already point to an imported file.

Try this in a fresh session.

```ject
fn answer()
    let spare = 0
    return 42
end
answer()
```

The function definition emits warning **W2001** for `spare`. The next call
still prints `42`. Remove the binding or rename it to `_spare` if you intend
to keep it unused. Top-level bindings can be used in later submissions, so a
top-level binding does not warn merely because it has yet to be used.

If a cell fails to parse or check, fix the highlighted source and submit it
again. If execution fails, statements that already ran may have changed the
session. Use `:bindings` to see what's available. For a file, use
`:check PATH` to see parser and checker diagnostics before running it.

## Editing a whole submission

Start `ject repl --cell` in a terminal to keep the whole submission editable.
Enter adds a line while the parser needs more input, and runs the cell once it
is complete. Use Up and Down to move through a cell's lines, and Tab on an
empty continuation line to indent. **Shift+Tab** in a continuation line's
leading spaces moves back one indent stop. **Ctrl+O** (or Alt+Enter on
terminals that forward it) adds a line even when the code is already complete.
At the end of a code line, it keeps that line's indent and adds a level after
openers such as `then`, `do` and `[`. It adds no indentation inside an open
string or block comment, and a newline in the middle of a line is unchanged.

The default mode keeps the separate `.. ` prompt for editor integrations that
expect it. Piped input uses the default behavior with or without `--cell`.

## Save and resume experiments

Use **`:check PATH`** to check syntax and names against the current REPL
session before running a file. It reports source locations but does not run
code, initialize imports, or add names to the session. It does not predict
runtime errors. For example, try `:check "my scratch.ject"` before `:load`.

Use **`:load PATH`** to run a trusted Ject source file as one cell inside the
live session, not as a separate process. For example, `:load "my scratch.ject"`
loads a file you exported with `:save`. Its definitions stay available and can
use existing bindings. Relative imports resolve from the directory where you
started the REPL, just like handwritten cells, not from the source file's
directory. A parse or lint error runs nothing; if execution fails, earlier
effects are not undone. Source files must be UTF-8 and at most 256 KiB. Loaded
source is not added to history; if you opt in to recording, successful loads
are recorded by value as cells, not by file path.

Press Tab after a path prefix to complete files for `:check`, `:load`, and `:restore`,
or directories for `:save` and `:record`. Paths can contain spaces. A leading
double quote starts a JSON-quoted path; directory completion keeps that quote
open so you can finish completing the next component. Tab never loads a file.

Start in a fresh session (or use `:reset`), then run `:record lab.jrep`.
Each successfully run cell is saved immediately, preserving its original
line breaks. Use `:stop` to finish without exiting. Recording is explicit,
doesn't overwrite existing paths, and doesn't save syntax errors or rejected
cells. A runtime error stops recording, since the failing cell might already
have changed state. The journal keeps the successful prefix, not later state.

In a fresh session opened from the same directory, use `:restore lab.jrep`
to **run the recorded code again**. Restore syntax-checks the whole journal
before running any cells and ignores a torn final entry after an interrupted
write. It stops at the first runtime or lint error. This is a replay, not a
memory snapshot: file writes, network requests and other side effects can
happen again. Only restore trusted journals. Journal contents are plain text
and can contain secrets you typed; on Unix a new journal starts with mode 0600.
