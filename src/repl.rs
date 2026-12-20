use crate::{
    diagnostic, env, interpreter::Interpreter, lexer::Lexer, linter::Linter, parser::Parser,
    value::Value,
};
use rustyline::completion::{Completer, Pair};
use rustyline::error::ReadlineError;
use rustyline::highlight::Highlighter;
use rustyline::hint::{Hint, Hinter};
use rustyline::history::{DefaultHistory, History as _, SearchDirection};
use rustyline::validate::{ValidationContext, ValidationResult, Validator};
use rustyline::{
    Cmd, CompletionType, ConditionalEventHandler, Config, Context, Editor, Event, EventContext,
    EventHandler, Helper, KeyCode, KeyEvent, Modifiers, Movement, RepeatCount,
};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::io::{IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

#[path = "repl_journal.rs"]
mod journal;
use journal::{Journal, SavedSession, MAX_CELL_BYTES};

struct CommandHelp {
    name: &'static str,
    arguments: &'static str,
    summary: &'static str,
    detail: &'static str,
}

const fn help(
    name: &'static str,
    arguments: &'static str,
    summary: &'static str,
    detail: &'static str,
) -> CommandHelp {
    CommandHelp {
        name,
        arguments,
        summary,
        detail,
    }
}

const COMMANDS: &[CommandHelp] = &[
    help(":bindings", "[PREFIX]", "List names and runtime types", "Example: :bindings count"),
    help(":check", "PATH", "Check source against live bindings without running it",
        "Example: :check \"my draft.ject\"
Checks syntax and names, not runtime errors. It does not initialize imports or add bindings."),
    help(":edit", "NUMBER|failed", "Open a history cell or rejected input for editing",
        "Example: :edit 1 or :edit failed
Requires an interactive terminal. Enter submits the edited cell; Ctrl+C discards it."),
    help(":explain", "CODE", "Explain a diagnostic code and show how to fix it",
        "Example: :explain E3101
Use a code printed in a diagnostic heading. From the shell, run ject --explain CODE."),
    help(":frames", "", "Show the last runtime call stack",
        "Example: :frames
A successful cell or :forget clears the saved stack."),
    help(":frame", "NUMBER", "Select a saved named call for local inspection",
        "Example: :frame 2
Use :frames to see the available frame numbers."),
    help(":locals", "", "Show local values from the selected failed call",
        "Example: :locals"),
    help(":forget", "", "Clear the saved runtime call stack",
        "Example: :forget"),
    help(":help", "[COMMAND]", "List commands or show targeted help",
        "Example: :help load
Type :help keys for keyboard shortcuts. Tab completes help topics."),
    help(":history", "[TEXT]", "Find earlier submissions, newest first",
        "Example: :history return
Searches the last submissions by case-sensitive substring, including within multiline cells."),
    help(":imports", "[PREFIX]", "Find standard and project imports without loading code",
        "Example: :imports ma
Lists copyable import statements. Relative source files are not listed."),
    help(":inspect", "PATH", "Preview a value without evaluating code", "Example: :inspect rows[0].name
Only literal selectors are supported; no function calls or computed indices."),
    help(":load", "PATH", "Evaluate trusted source as one cell in the live session",
        "Example: :load \"my draft.ject\"
This runs code. Existing bindings remain available, and earlier effects aren't undone if execution fails. Use :check first to validate syntax and names."),
    help(":members", "PATH", "List fields, keys, or array entries with runtime types", "Example: :members rows[0]"),
    help(":quit", "", "Exit the REPL", "You can also type exit or press Ctrl+D at an empty prompt."),
    help(":record", "PATH", "Save each successful cell to a new journal",
        "Example: :record scratch.jrep
Start in a fresh session. The file is not overwritten. Use :stop to finish; the journal contains plain source and may contain secrets you typed."),
    help(":reset", "", "Start a fresh session", "Clears live bindings, not history. Any active journal stops recording."),
    help(":restore", "PATH", "Replay a journal in a fresh session",
        "Example: :restore scratch.jrep
Only restore trusted journals. This runs the recorded code again and may repeat side effects such as writing files."),
    help(":save", "NUMBERS PATH", "Write selected history cells to a new source file",
        "Example: :save 3,2,1 \"my draft.ject\"
Numbers are newest-first as in :history. Files are never overwritten, and exporting does not run code."),
    help(":show", "NUMBER", "Read a history cell with line numbers, without running it",
        "Example: :show 1
Numbers are relative to the most recent submission."),
    help(":stop", "", "Finish recording", "The current bindings stay available."),
    help(":type", "PATH", "Show the runtime type of a binding or member", "Example: :type rows[0].name"),
];

const KEY_HELP: &str = "Tab: complete names, paths and commands
Right Arrow: accept the inline suggestion at the end of the line
Up/Down: browse history; Ctrl+R: search history
Ctrl+C: cancel input or interrupt a running Ject loop
Ctrl+D: exit at an empty prompt
With --cell: Ctrl+O / Alt+Enter add a line; Tab / Shift+Tab indent and outdent.";

const KEYWORDS: &[&str] = &[
    "as", "break", "catch", "const", "continue", "do", "else", "elif", "end", "false", "fn", "for",
    "from", "if", "import", "in", "let", "match", "new", "nil", "print", "return", "struct",
    "then", "throw", "true", "try", "while", "when",
];

#[derive(Default)]
struct BindingInfo {
    kind: String,
    size: Option<usize>,
}

impl BindingInfo {
    fn new(value: &Value) -> Self {
        Self {
            kind: value
                .type_name()
                .chars()
                .filter(|&ch| !unsafe_path_character(ch))
                .take(48)
                .collect(),
            size: match value {
                Value::Array(items) => Some(items.borrow().len()),
                Value::Dictionary(items) => Some(items.borrow().len()),
                Value::UniqueArray(items) => Some(items.len()),
                Value::Collection(items) => Some(items.len()),
                Value::ModuleObject(items) => Some(items.len()),
                Value::StructInstance { fields, .. } => Some(fields.len()),
                _ => None,
            },
        }
    }

    fn description(&self) -> String {
        match self.size {
            Some(size) => format!("({}, {size})", self.kind),
            None => format!("({})", self.kind),
        }
    }
}

#[derive(Default)]
struct ReplHelper {
    bindings: BTreeMap<String, BindingInfo>,
    completion_members: BTreeMap<String, BTreeMap<String, BindingInfo>>,
    import_names: BTreeSet<String>,
    pending: String,
    cell_mode: bool,
    color: bool,
}

impl ReplHelper {
    fn load_imports(&mut self, interpreter: &Interpreter) {
        self.import_names = crate::stdlib::embedded_stdlib_module_names()
            .chain(std::iter::once("base"))
            .map(str::to_owned)
            .chain(interpreter.repl_package_names().map(str::to_owned))
            .collect();
    }

    fn update(&mut self, interpreter: &Interpreter) {
        self.bindings.clear();
        self.completion_members.clear();
        let mut budget = 8192;
        interpreter.visit_repl_bindings(|name, value| {
            self.bindings.insert(name.into(), BindingInfo::new(value));
            let mut per_binding = budget.min(128);
            let initial = per_binding;
            snapshot_members(
                name,
                value,
                5,
                &mut per_binding,
                &mut self.completion_members,
            );
            budget -= initial - per_binding;
        });
    }

    fn candidates(&self, before: &str, complete_import_paths: bool) -> (usize, Vec<String>) {
        let ident = |c: char| c == '_' || c.is_alphanumeric();
        let start = before
            .char_indices()
            .rev()
            .find(|&(_, c)| !ident(c))
            .map_or(0, |(i, c)| i + c.len_utf8());
        let prefix = &before[start..];
        let head = before.trim_start();
        if self.pending.is_empty() && head.starts_with(':') {
            if let Some(raw) = head
                .strip_prefix(":help")
                .filter(|rest| rest.starts_with(char::is_whitespace))
            {
                let topic = raw.trim_start();
                let with_colon = topic.starts_with(':');
                let topics = COMMANDS
                    .iter()
                    .map(|command| {
                        if with_colon {
                            command.name
                        } else {
                            &command.name[1..]
                        }
                    })
                    .chain(std::iter::once(if with_colon { ":keys" } else { "keys" }));
                return (
                    before.len() - topic.len(),
                    topics
                        .filter(|name| name.starts_with(topic))
                        .map(str::to_owned)
                        .collect(),
                );
            }
            if let Some(raw) = head
                .strip_prefix(":explain")
                .filter(|rest| rest.starts_with(char::is_whitespace))
            {
                let prefix = raw.trim_start();
                let uppercase = prefix.to_ascii_uppercase();
                return (
                    before.len() - prefix.len(),
                    diagnostic::explanation_codes()
                        .filter_map(|code| {
                            let suffix = code.strip_prefix(&uppercase)?;
                            Some(format!("{prefix}{suffix}"))
                        })
                        .collect(),
                );
            }
            if let Some(raw) = head.strip_prefix(":imports ") {
                let prefix = raw.trim_start();
                return (
                    before.len() - prefix.len(),
                    self.import_names
                        .iter()
                        .filter(|name| name.starts_with(prefix))
                        .cloned()
                        .collect(),
                );
            }
            if let Some(prefix) = head
                .strip_prefix(":type ")
                .or_else(|| head.strip_prefix(":inspect "))
                .or_else(|| head.strip_prefix(":members "))
                .or_else(|| head.strip_prefix(":bindings "))
            {
                if prefix.contains('.') {
                    if let Some(matches) = self.member_candidates(before, start) {
                        return (start, matches);
                    }
                }
                if prefix.chars().all(ident) {
                    return (
                        start,
                        self.bindings
                            .keys()
                            .filter(|n| n.starts_with(prefix))
                            .cloned()
                            .collect(),
                    );
                }
            } else if !head.contains(char::is_whitespace) {
                return (
                    before.len() - head.len(),
                    COMMANDS
                        .iter()
                        .map(|command| command.name)
                        .filter(|n| n.starts_with(head))
                        .map(str::to_owned)
                        .collect(),
                );
            }
            return (start, Vec::new());
        }

        // A continuation can still be inside a multiline string or comment.
        let mut source = self.pending.clone();
        if !source.is_empty() {
            source.push('\n');
        }
        source.push_str(before);
        let mut lexer = Lexer::new(&source);
        let tokens = lexer.tokenize_with_positions();
        use crate::lexer::Token;
        if let [.., introducer, literal, eof] = tokens.as_slice() {
            if matches!(introducer.token, Token::Import | Token::From)
                && matches!(literal.token, Token::UnterminatedString)
                && matches!(eof.token, Token::Eof)
                && literal.position.line == eof.position.line
            {
                let quote_start = source
                    .char_indices()
                    .nth(literal.position.position)
                    .map_or(source.len(), |(i, _)| i);
                let name_start = quote_start.saturating_add(1);
                let local_offset = source.len() - before.len();
                if name_start >= local_offset && name_start <= source.len() {
                    let prefix = &source[name_start..];
                    if complete_import_paths
                        && (prefix.starts_with("./") || prefix.starts_with("../"))
                    {
                        return (name_start - local_offset, import_path_candidates(prefix));
                    }
                    if prefix
                        .chars()
                        .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-'))
                    {
                        let imports = self
                            .import_names
                            .iter()
                            .filter(|name| name.starts_with(prefix))
                            .map(|name| format!("{name}\""))
                            .collect();
                        return (name_start - local_offset, imports);
                    }
                }
            }
        }
        if in_literal_or_comment(&lexer, &tokens) {
            return (start, Vec::new());
        }
        if let Some(matches) = self.member_candidates(before, start) {
            return (start, matches);
        }
        if prefix.is_empty() || prefix.starts_with(|c: char| c.is_numeric()) {
            return (start, Vec::new());
        }
        let names: BTreeSet<_> = self
            .bindings
            .keys()
            .map(String::as_str)
            .chain(KEYWORDS.iter().copied())
            .filter(|n| n.starts_with(prefix))
            .collect();
        (start, names.into_iter().map(str::to_owned).collect())
    }

    fn member_candidates(&self, before: &str, start: usize) -> Option<Vec<String>> {
        let path = member_path(&before[..start])?;
        let prefix = &before[start..];
        Some(
            self.completion_members
                .get(path)
                .into_iter()
                .flat_map(|members| members.keys())
                .filter(|name| name.starts_with(prefix))
                .cloned()
                .collect(),
        )
    }

    fn candidate_binding(&self, head: &str, name: &str) -> Option<&BindingInfo> {
        if let Some(path) = member_path(head) {
            return self.completion_members.get(path)?.get(name);
        }
        let command = head.trim_start();
        if command.starts_with(':')
            && !matches!(head.trim(), ":type" | ":inspect" | ":members" | ":bindings")
        {
            return None;
        }
        self.bindings.get(name)
    }
}

fn member_path(head: &str) -> Option<&str> {
    let object = head.strip_suffix('.')?;
    let start = object
        .char_indices()
        .rev()
        .find(|&(_, ch)| !(ch == '_' || ch.is_alphanumeric() || matches!(ch, '.' | '[' | ']')))
        .map_or(0, |(index, ch)| index + ch.len_utf8());
    Some(&object[start..])
}

fn completion_key(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c == '_' || c.is_alphabetic())
        && chars.all(|c| c == '_' || c.is_alphanumeric())
}

fn snapshot_members(
    path: &str,
    value: &Value,
    depth: usize,
    budget: &mut usize,
    output: &mut BTreeMap<String, BTreeMap<String, BindingInfo>>,
) {
    use std::collections::HashMap;
    if depth == 0 || *budget == 0 {
        return;
    }
    *budget -= 1;
    let mut fields = |map: &HashMap<String, Value>| {
        let mut keys = BTreeSet::new();
        const MAX_KEYS: usize = 96;
        for key in map.keys().filter(|key| completion_key(key)) {
            if keys.len() < MAX_KEYS || keys.last().is_some_and(|last| key < *last) {
                keys.insert(key);
                if keys.len() > MAX_KEYS {
                    keys.pop_last();
                }
            }
        }
        if !keys.is_empty() {
            output.insert(
                path.to_owned(),
                keys.iter()
                    .map(|&name| (name.clone(), BindingInfo::new(&map[name])))
                    .collect(),
            );
        }
        for key in keys {
            if *budget == 0 {
                break;
            }
            snapshot_members(
                &format!("{path}.{key}"),
                &map[key],
                depth - 1,
                budget,
                output,
            );
        }
    };
    match value {
        Value::ModuleObject(map) => fields(map),
        Value::StructInstance { fields: map, .. } => fields(map),
        Value::Dictionary(map) => fields(&map.borrow()),
        Value::Array(values) => {
            for (index, item) in values.borrow().iter().take(24).enumerate() {
                if *budget == 0 {
                    break;
                }
                snapshot_members(&format!("{path}[{index}]"), item, depth - 1, budget, output);
            }
        }
        Value::UniqueArray(values) => {
            for (index, item) in values.iter().take(24).enumerate() {
                if *budget == 0 {
                    break;
                }
                snapshot_members(&format!("{path}[{index}]"), item, depth - 1, budget, output);
            }
        }
        _ => {}
    }
}

impl Completer for ReplHelper {
    type Candidate = Pair;
    fn complete(
        &self,
        line: &str,
        pos: usize,
        _: &Context<'_>,
    ) -> rustyline::Result<(usize, Vec<Pair>)> {
        let before = &line[..pos];
        let paths = (self.pending.is_empty() && pos == line.len())
            .then(|| path_completion_argument(before))
            .flatten();
        let (start, candidates) = match paths {
            Some((argument, directories_only)) => (
                before.len() - argument.len(),
                path_candidates(argument, directories_only),
            ),
            None => self.candidates(before, pos == line.len()),
        };
        let mut pairs = completion_pairs(line, start, pos, candidates);
        if paths.is_none() {
            for pair in &mut pairs {
                if let Some(binding) = self.candidate_binding(&before[..start], &pair.display) {
                    pair.display = format!("{}  {}", pair.display, binding.description());
                }
            }
        }
        Ok((start, pairs))
    }
}

// Rustyline extends a completion only up to the cursor, leaving text to its
// right untouched. Only offer candidates compatible with an existing word tail.
fn completion_pairs(line: &str, start: usize, pos: usize, candidates: Vec<String>) -> Vec<Pair> {
    if pos == line.len() {
        return candidates
            .into_iter()
            .map(|name| Pair {
                display: name.clone(),
                replacement: name,
            })
            .collect();
    }
    let tail = &line[pos..];
    let word_len = tail
        .char_indices()
        .find(|&(_, ch)| !(ch == '_' || ch.is_alphanumeric()))
        .map_or(tail.len(), |(offset, _)| offset);
    let prefix = &line[start..pos];
    candidates
        .into_iter()
        .filter_map(|name| {
            let suffix = if name.ends_with('"') {
                // A quoted import completion includes the terminator. Keep the
                // user's terminator (and any remaining module name), if present.
                let end = tail
                    .char_indices()
                    .find(|&(_, ch)| !(ch == '_' || ch == '-' || ch.is_alphanumeric()))
                    .map_or(tail.len(), |(offset, _)| offset);
                if tail[end..].starts_with('"') {
                    &tail[..end + 1]
                } else if end == 0 {
                    ""
                } else {
                    return None;
                }
            } else {
                &tail[..word_len]
            };
            let replacement = name.strip_suffix(suffix)?;
            if !replacement.starts_with(prefix) || (!suffix.is_empty() && replacement == prefix) {
                return None;
            }
            Some(Pair {
                replacement: replacement.to_owned(),
                display: name,
            })
        })
        .collect()
}

fn path_completion_argument(line: &str) -> Option<(&str, bool)> {
    let (verb, rest) = line.trim_start().split_once(char::is_whitespace)?;
    let rest = rest.trim_start();
    match verb {
        ":check" | ":load" | ":restore" => Some((rest, false)),
        ":record" => Some((rest, true)),
        ":save" => {
            let (_, path) = rest.split_once(char::is_whitespace)?;
            Some((path.trim_start(), true))
        }
        _ => None,
    }
}

fn path_candidates(argument: &str, directories_only: bool) -> Vec<String> {
    if argument.len() > 4096 {
        return Vec::new();
    }
    let quoted = argument.starts_with('"');
    let decoded;
    let argument = if quoted {
        // A complete quoted argument needs no completion. Close an open JSON
        // string temporarily to decode exactly the same escapes as command_path.
        let Ok(value) = serde_json::from_str::<String>(&format!("{argument}\"")) else {
            return Vec::new();
        };
        decoded = value;
        decoded.as_str()
    } else {
        argument
    };
    let mode = if directories_only {
        PathMode::Directories
    } else {
        PathMode::All
    };
    filesystem_candidates(argument, mode)
        .into_iter()
        .map(|(mut path, is_directory)| {
            if quoted || path.starts_with('"') || path.trim() != path {
                path = serde_json::to_string(&path).expect("a path string is serializable");
                if is_directory {
                    path.pop(); // Leave room to complete another component.
                }
            }
            path
        })
        .collect()
}

fn import_path_candidates(prefix: &str) -> Vec<String> {
    use crate::lexer::Token;

    if prefix.len() > 4096 {
        return Vec::new();
    }
    // Decode using Ject rather than JSON: for example, dollar signs are escaped
    // to prevent interpolation in a generated module specifier.
    let quoted = format!("\"{prefix}\"");
    let tokens = Lexer::new(&quoted).tokenize_with_positions();
    let [literal, end] = tokens.as_slice() else {
        return Vec::new();
    };
    let (Token::String(path), Token::Eof) = (&literal.token, &end.token) else {
        return Vec::new();
    };
    filesystem_candidates(path, PathMode::JectSources)
        .into_iter()
        .map(|(path, is_directory)| {
            let mut escaped = String::new();
            for ch in path.chars() {
                if matches!(ch, '\\' | '"' | '$') {
                    escaped.push('\\');
                }
                escaped.push(ch);
            }
            if !is_directory {
                escaped.push('"');
            }
            escaped
        })
        .collect()
}

enum PathMode {
    All,
    Directories,
    JectSources,
}

fn filesystem_candidates(argument: &str, mode: PathMode) -> Vec<(String, bool)> {
    const MAX_ENTRIES: usize = 4096;
    const MAX_MATCHES: usize = 64;
    if argument.chars().any(unsafe_path_character) {
        return Vec::new();
    }
    let split = argument
        .rfind(std::path::is_separator)
        .map_or(0, |index| index + 1);
    let (directory, prefix) = argument.split_at(split);
    let separator = directory
        .chars()
        .last()
        .unwrap_or(std::path::MAIN_SEPARATOR);
    let directory_path = Path::new(directory);
    let absolute;
    let directory_path = if directory_path.is_absolute() {
        directory_path
    } else {
        let Ok(current) = std::env::current_dir() else {
            return Vec::new();
        };
        absolute = current.join(directory_path);
        &absolute
    };
    let Ok(entries) = std::fs::read_dir(directory_path) else {
        return Vec::new();
    };
    let mut candidates = Vec::new();
    for entry in entries.take(MAX_ENTRIES).flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if !name.starts_with(prefix)
            || (name.starts_with('.') && !prefix.starts_with('.'))
            || name.chars().any(unsafe_path_character)
        {
            continue;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let kind = if kind.is_symlink() {
            let Ok(metadata) = std::fs::metadata(entry.path()) else {
                continue;
            };
            metadata.file_type()
        } else {
            kind
        };
        let mut path = format!("{directory}{name}");
        if kind.is_dir() {
            path.push(separator);
        } else if matches!(mode, PathMode::Directories)
            || !kind.is_file()
            || (matches!(mode, PathMode::JectSources)
                && Path::new(&name).extension() != Some(std::ffi::OsStr::new("ject")))
        {
            continue;
        }
        candidates.push((path, kind.is_dir()));
        if candidates.len() == MAX_MATCHES {
            break;
        }
    }
    candidates.sort_unstable();
    candidates
}

fn in_literal_or_comment(lexer: &Lexer, tokens: &[crate::lexer::LocatedToken]) -> bool {
    use crate::lexer::Token;

    lexer.ends_in_line_comment()
        || tokens.iter().any(|token| {
            matches!(
                token.token,
                Token::UnterminatedString | Token::UnterminatedComment
            )
        })
}

fn unsafe_path_character(ch: char) -> bool {
    ch.is_control()
        || matches!(
            ch,
            '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}'
                | '\u{2066}'..='\u{2069}'
        )
}
struct ReplHint {
    display: String,
    insertion_end: usize,
}

impl Hint for ReplHint {
    fn display(&self) -> &str {
        &self.display
    }

    fn completion(&self) -> Option<&str> {
        Some(&self.display[..self.insertion_end])
    }
}

impl From<String> for ReplHint {
    fn from(display: String) -> Self {
        Self {
            insertion_end: display.len(),
            display,
        }
    }
}

impl Hinter for ReplHelper {
    type Hint = ReplHint;

    fn hint(&self, line: &str, pos: usize, context: &Context<'_>) -> Option<ReplHint> {
        if pos != line.len() || line.trim().is_empty() || line.len() + self.pending.len() > 4096 {
            return None;
        }
        self.name_hint(line).or_else(|| {
            if !self.pending.is_empty() || line.chars().take(3).count() < 3 || line.contains('\n') {
                return None;
            }
            // Name completion already suppresses suggestions here. Apply the
            // same lexical boundary before falling back to whole-line history.
            let mut lexer = Lexer::new(line);
            let tokens = lexer.tokenize_with_positions();
            if in_literal_or_comment(&lexer, &tokens) {
                return None;
            }
            let history = context.history();
            let start = context.history_index().min(history.len().checked_sub(1)?);
            for index in (0..=start).rev().take(128) {
                let Some(entry) = history.get(index, SearchDirection::Reverse).ok().flatten()
                else {
                    continue;
                };
                if let Some(suffix) = entry.entry.strip_prefix(line) {
                    if !suffix.is_empty()
                        && suffix.len() <= 256
                        && !suffix.chars().any(unsafe_path_character)
                    {
                        return Some(suffix.to_owned().into());
                    }
                }
            }
            None
        })
    }
}

impl ReplHelper {
    fn name_hint(&self, line: &str) -> Option<ReplHint> {
        let (start, candidates) = self.candidates(line, false);
        let prefix = line.get(start..).filter(|prefix| !prefix.is_empty())?;
        let first = candidates.first()?.strip_prefix(prefix)?;
        let shared = candidates
            .iter()
            .skip(1)
            .try_fold(first, |shared, candidate| {
                let suffix = candidate.strip_prefix(prefix)?;
                let bytes = shared
                    .chars()
                    .zip(suffix.chars())
                    .take_while(|(left, right)| left == right)
                    .map(|(ch, _)| ch.len_utf8())
                    .sum::<usize>();
                Some(&shared[..bytes])
            })?;
        if shared.is_empty() {
            return None;
        }
        let mut hint = ReplHint::from(shared.to_owned());
        if candidates.len() == 1 {
            if let Some(binding) = self.candidate_binding(&line[..start], &candidates[0]) {
                hint.display.push_str("  ");
                hint.display.push_str(&binding.description());
            }
        }
        Some(hint)
    }
}
impl Highlighter for ReplHelper {
    fn highlight<'h>(&self, line: &'h str, _pos: usize) -> Cow<'h, str> {
        if self.color && line.len() <= 4096 {
            if self.pending.is_empty() {
                if let Some(command) = color_command(line) {
                    return Cow::Owned(command);
                }
            }
            return Cow::Owned(color_source(line));
        }
        Cow::Borrowed(line)
    }

    fn highlight_char(&self, line: &str, _pos: usize) -> bool {
        self.color && line.len() <= 4096
    }

    fn highlight_candidate<'h>(&self, candidate: &'h str, _: CompletionType) -> Cow<'h, str> {
        if self.color {
            if let Some((name, details)) = candidate.split_once("  (") {
                return Cow::Owned(format!("{name}  \x1b[2m({details}\x1b[0m"));
            }
        }
        Cow::Borrowed(candidate)
    }

    fn highlight_hint<'h>(&self, hint: &'h str) -> Cow<'h, str> {
        if !self.color {
            Cow::Borrowed(hint)
        } else {
            Cow::Owned(format!("\x1b[2;36m{hint}\x1b[0m"))
        }
    }
}
fn color_command(line: &str) -> Option<String> {
    let command = line.trim_start();
    if !command.starts_with(':') {
        return None;
    }
    let start = line.len() - command.len();
    let end = start + command.find(char::is_whitespace).unwrap_or(command.len());
    Some(format!(
        "{}\x1b[36m{}\x1b[0m{}",
        &line[..start],
        &line[start..end],
        &line[end..]
    ))
}

fn color_source(line: &str) -> String {
    use crate::lexer::Token::*;

    fn write_gap(output: &mut std::string::String, gap: &str) {
        // The lexer skips complete comments and the whitespace around them.
        if let Some(start) = gap.find('#') {
            output.push_str(&gap[..start]);
            output.push_str("\x1b[2m");
            output.push_str(gap[start..].trim_end());
            output.push_str("\x1b[0m");
            output.push_str(&gap[gap.trim_end().len()..]);
        } else {
            output.push_str(gap);
        }
    }

    let offsets: Vec<_> = line
        .char_indices()
        .map(|(byte, _)| byte)
        .chain(std::iter::once(line.len()))
        .collect();
    let mut lexer = Lexer::new(line);
    let mut output = std::string::String::with_capacity(line.len());
    let mut previous = 0;
    let mut declaration = false;
    loop {
        let token = lexer.next_token();
        if token.token == Eof {
            break;
        }
        let start = offsets[token.position.position];
        let end = offsets
            .get(lexer.cursor_char_offset())
            .copied()
            .unwrap_or(line.len());
        let color = match token.token {
            String(_) | InterpolatedString(_) | UnterminatedString => "\x1b[32m",
            Integer(_) | Float(_) | True | False | Nil => "\x1b[33m",
            Fn | Lambda | End | Let | Const | If | Else | ElseIf | Then | While | For | Do | In
            | Return | Throw | Break | Continue | Try | Catch | Import | Export | From | As
            | Match | When | Struct | New | To => "\x1b[36m",
            Identifier(_) if declaration => "\x1b[1;34m",
            Identifier(_) if line[end..].trim_start().starts_with('(') => "\x1b[34m",
            Plus | Minus | Star | Slash | Percent | Equal | EqualEqual | BangEqual | Less
            | Greater | LessEqual | GreaterEqual | And | Or | Bang | PlusEqual | MinusEqual
            | StarEqual | SlashEqual | PercentEqual | PlusPlus | MinusMinus | DotDot | Arrow => {
                "\x1b[35m"
            }
            LeftParen | RightParen | LeftBracket | RightBracket | LeftBrace | RightBrace
            | LeftBracePipe | RightPipeBrace | Comma | Dot | Colon | Semicolon => "\x1b[2m",
            Invalid('…') => "\x1b[2m",
            Invalid(_) | InvalidNumber(_) => "\x1b[31m",
            UnterminatedComment => "\x1b[2m",
            _ => "",
        };
        declaration = matches!(token.token, Let | Const | Fn | Struct);
        write_gap(&mut output, &line[previous..start]);
        output.push_str(color);
        output.push_str(&line[start..end]);
        if !color.is_empty() {
            output.push_str("\x1b[0m");
        }
        previous = end;
    }
    write_gap(&mut output, &line[previous..]);
    output
}

impl Validator for ReplHelper {
    fn validate(&self, context: &mut ValidationContext<'_>) -> rustyline::Result<ValidationResult> {
        let input = context.input();
        if self.cell_mode && input.len() <= 256 * 1024 && !input.trim_start().starts_with(':') {
            let tokens = Lexer::new(input)
                .tokenize_with_positions()
                .into_iter()
                .map(|token| (token.token, token.position))
                .collect();
            if matches!(Parser::new(tokens).parse_interactive(), Ok(None)) {
                return Ok(ValidationResult::Incomplete);
            }
        }
        Ok(ValidationResult::Valid(None))
    }
}
impl Helper for ReplHelper {}

const CELL_INDENT: usize = 4;
const MAX_CELL_INDENT: usize = 128;

fn cell_indent_width(line: &str) -> usize {
    line.bytes().take_while(|&ch| ch == b' ').count()
}

fn cell_code_tokens(source: &str) -> Option<Vec<crate::lexer::LocatedToken>> {
    use crate::lexer::Token;

    if source.len() > MAX_CELL_BYTES {
        return None;
    }
    let tokens = Lexer::new(source).tokenize_with_positions();
    (!tokens.iter().any(|token| {
        matches!(
            token.token,
            Token::UnterminatedString | Token::UnterminatedComment
        )
    }))
    .then_some(tokens)
}

fn explicit_newline_indent(before: &str, after: &str) -> Option<usize> {
    use crate::lexer::Token;

    // Splitting an existing row must not rewrite what's after the cursor.
    if !after.starts_with('\n') && !after.is_empty() {
        return None;
    }
    let current = before.rsplit('\n').next()?;
    let indent = cell_indent_width(current);
    let current_line = before.bytes().filter(|&ch| ch == b'\n').count() + 1;
    let tokens = cell_code_tokens(before)?;
    let opens_body = tokens
        .iter()
        .rev()
        .find(|token| !matches!(token.token, Token::Eof | Token::Newline))
        .is_some_and(|last| {
            last.position.line == current_line
                && matches!(
                    last.token,
                    Token::Then
                        | Token::Do
                        | Token::Else
                        | Token::Try
                        | Token::LeftParen
                        | Token::LeftBracket
                        | Token::LeftBrace
                        | Token::LeftBracePipe
                )
        });
    Some((indent + if opens_body { CELL_INDENT } else { 0 }).min(MAX_CELL_INDENT))
}

#[derive(Clone, Copy)]
enum CellEdit {
    Indent,
    Outdent,
    Newline,
}

impl ConditionalEventHandler for CellEdit {
    fn handle(&self, _: &Event, _: RepeatCount, _: bool, ctx: &EventContext<'_>) -> Option<Cmd> {
        let before = ctx.line().get(..ctx.pos())?;
        if matches!(self, Self::Newline) {
            let after = ctx.line().get(ctx.pos()..)?;
            return Some(match explicit_newline_indent(before, after) {
                Some(indent) if indent > 0 => Cmd::Insert(1, format!("\n{}", " ".repeat(indent))),
                _ => Cmd::Newline,
            });
        }
        let (prefix, indent) = before.rsplit_once('\n')?;
        if cell_indent_width(indent) != indent.len() {
            return None;
        }
        cell_code_tokens(prefix)?;
        let remainder = indent.len() % CELL_INDENT;
        match self {
            Self::Indent => Some(Cmd::Insert(1, " ".repeat(CELL_INDENT - remainder))),
            Self::Outdent if !indent.is_empty() => {
                let remove = if remainder == 0 {
                    CELL_INDENT
                } else {
                    remainder
                };
                Some(Cmd::Replace(
                    Movement::BeginningOfLine,
                    Some(" ".repeat(indent.len() - remove)),
                ))
            }
            _ => None,
        }
    }
}

type PositionedTokens = Vec<(crate::lexer::Token, crate::lexer::SourcePosition)>;

#[derive(Default)]
struct CellSources {
    next: usize,
    recent: VecDeque<(String, String)>,
}

impl CellSources {
    fn record(&mut self, source: &str) -> String {
        self.next += 1;
        let label = format!("<cell {}>", self.next);
        if self.recent.len() == 64 {
            self.recent.pop_front();
        }
        self.recent.push_back((label.clone(), source.to_owned()));
        label
    }

    fn get(&self, label: &str) -> Option<&str> {
        self.recent
            .iter()
            .find_map(|(name, source)| (name == label).then_some(source.as_str()))
    }
}

struct ReplOutput<'a> {
    renderer: &'a diagnostic::DiagnosticRenderer,
    columns: Option<usize>,
    cell_sources: &'a CellSources,
    last_frames: &'a std::cell::RefCell<Vec<String>>,
}

pub(crate) fn run(edit_cells: bool) {
    let terminal = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    let cell_mode = edit_cells && terminal;
    println!("Ject REPL - version {}", env!("CARGO_PKG_VERSION"));
    println!(
        "Tab completes, Up recalls history, :help lists commands. Ctrl+C cancels; Ctrl+D exits.\n"
    );
    if cell_mode {
        println!("Cell editing: use the arrow keys to revise earlier lines before submitting.\n");
    }
    let cwd = env::current_dir().ok();
    if let Some(cwd) = &cwd {
        super::prepare_native_for_execution(cwd);
    }
    let interrupt = Arc::new(AtomicBool::new(false));
    let signal = Arc::clone(&interrupt);
    let _ = ctrlc::set_handler(move || signal.store(true, Ordering::Relaxed));
    let new_linter = || match &cwd {
        Some(dir) => Linter::new()
            .with_source_path(dir.join(".ject-repl.ject"))
            .with_import_directory(dir),
        None => Linter::new(),
    };
    let new_interpreter = || {
        let mut interpreter = Interpreter::new();
        if let Some(cwd) = &cwd {
            interpreter.set_script_dir(cwd.clone());
        }
        interpreter.set_interrupt_flag(Arc::clone(&interrupt));
        interpreter
    };
    let mut interpreter = new_interpreter();
    let mut linter = new_linter();
    let config = Config::builder()
        .completion_type(CompletionType::List)
        .history_ignore_space(true)
        .build();
    let mut editor = match Editor::<ReplHelper, DefaultHistory>::with_config(config) {
        Ok(editor) => editor,
        Err(err) => {
            super::emit_cli_error("E4006", format!("REPL input failed: {err}"), None);
            return;
        }
    };
    if cell_mode {
        for (key, edit) in [
            (KeyEvent::ctrl('O'), CellEdit::Newline),
            (KeyEvent(KeyCode::Enter, Modifiers::ALT), CellEdit::Newline),
            (KeyEvent(KeyCode::Tab, Modifiers::NONE), CellEdit::Indent),
            (
                KeyEvent(KeyCode::BackTab, Modifiers::NONE),
                CellEdit::Outdent,
            ),
        ] {
            editor.bind_sequence(key, EventHandler::Conditional(Box::new(edit)));
        }
        #[cfg(windows)]
        editor.bind_sequence(
            KeyEvent::ctrl('I'),
            EventHandler::Conditional(Box::new(CellEdit::Indent)),
        );
    }
    let mut helper = ReplHelper {
        cell_mode,
        color: env::var_os("NO_COLOR").is_none(),
        ..ReplHelper::default()
    };
    helper.load_imports(&interpreter);
    editor.set_helper(Some(helper));

    let history = match env::var_os("JECT_REPL_HISTORY") {
        Some(path) if path.is_empty() => None,
        Some(path) => Some(PathBuf::from(path)),
        None => Some(PathBuf::from(".ject_history")),
    };
    if let Some(path) = &history {
        let _ = editor.load_history(path);
    }

    let renderer = diagnostic::DiagnosticRenderer::new();
    let mut buffer = String::new();
    let mut recall: Option<(String, usize)> = None;
    let mut rejected: Option<(String, usize)> = None;
    let mut journal: Option<Journal> = None;
    let mut session_started = false;
    let mut cell_sources = CellSources::default();
    let mut saved_frames: Vec<crate::interpreter::ReplFailureFrame> = Vec::new();
    let mut selected_frame = 0;
    let last_frames = std::cell::RefCell::new(Vec::new());
    loop {
        let helper = editor.helper_mut().expect("installed REPL helper");
        helper.pending.clone_from(&buffer);
        helper.update(&interpreter);
        let prompt = if buffer.is_empty() { ">> " } else { ".. " };
        let input = match recall.take() {
            Some((source, cursor)) => editor.readline_with_initial(prompt, source.split_at(cursor)),
            None => editor.readline(prompt),
        };
        match input {
            Ok(line) => {
                let output = ReplOutput {
                    renderer: &renderer,
                    cell_sources: &cell_sources,
                    last_frames: &last_frames,
                    columns: editor
                        .dimensions()
                        .map(|(width, _)| width)
                        .filter(|&width| width > 0),
                };
                if buffer.is_empty() {
                    let trimmed = line.trim();
                    if trimmed == "exit" || trimmed == ":quit" {
                        println!("Goodbye!");
                        break;
                    }
                    if trimmed.is_empty() {
                        continue;
                    }
                    if trimmed.starts_with(':') {
                        let (verb, arg) = trimmed
                            .split_once(char::is_whitespace)
                            .map_or((trimmed, ""), |(verb, rest)| (verb, rest.trim()));
                        match (verb, arg) {
                            (":frames", "") => {
                                show_frames(&last_frames.borrow());
                                for (index, frame) in saved_frames.iter().enumerate() {
                                    let marker = if index == selected_frame { "*" } else { " " };
                                    println!("{marker} {}  {}", index + 1, frame.name);
                                }
                            }
                            (":frame", number) => {
                                let index =
                                    number.parse::<usize>().ok().and_then(|n| n.checked_sub(1));
                                match index.and_then(|index| {
                                    saved_frames.get(index).map(|frame| (index, frame))
                                }) {
                                    Some((index, frame)) => {
                                        selected_frame = index;
                                        println!("Selected frame {} ({})", index + 1, frame.name);
                                    }
                                    None => {
                                        eprintln!("No such saved frame. Use :frames to list them.")
                                    }
                                }
                            }
                            (":locals", "") => match saved_frames
                                .get(selected_frame)
                                .map(|frame| frame.locals.as_slice())
                            {
                                Some([]) => println!("The failed call has no locals."),
                                Some(locals) => {
                                    locals.iter().for_each(|local| println!("  {local}"))
                                }
                                None => println!("No failed call locals are available."),
                            },
                            (":forget", "") => {
                                saved_frames.clear();
                                last_frames.borrow_mut().clear();
                                println!("Cleared the saved runtime call stack.");
                            }
                            (":history", query) => show_history(editor.history(), query),
                            (":show", number) => show_history_cell(editor.history(), number),
                            (":imports", prefix) => show_imports(
                                &editor.helper().expect("installed REPL helper").import_names,
                                prefix,
                            ),
                            (":check", arg) => check_cell(arg, &linter, &renderer),
                            (":load", arg) => {
                                interrupt.store(false, Ordering::Relaxed);
                                if let Some((source, outcome)) = load_cell(
                                    arg,
                                    &mut interpreter,
                                    &mut linter,
                                    &output,
                                    &interrupt,
                                ) {
                                    finish_evaluation(
                                        outcome,
                                        &source,
                                        &mut session_started,
                                        &mut journal,
                                    );
                                }
                                interrupt.store(false, Ordering::Relaxed);
                            }
                            (":edit", _) if !terminal => {
                                eprintln!(":edit needs an interactive terminal.");
                            }
                            (":edit", "failed") => match &rejected {
                                Some(draft) => recall = Some(draft.clone()),
                                None => eprintln!("No rejected cell is available to edit."),
                            },
                            (":edit", number) => match recall_cell(editor.history(), number) {
                                Ok(source) => {
                                    let cursor = source.len();
                                    recall = Some((source, cursor));
                                }
                                Err(error) => eprintln!("{error}"),
                            },
                            (":save", selection) => match save_cells(editor.history(), selection) {
                                Ok((count, path)) => println!(
                                    "Saved {count} {} to {:?}.",
                                    if count == 1 { "cell" } else { "cells" },
                                    path
                                ),
                                Err(error) => eprintln!("Cannot save cells: {error}"),
                            },
                            (":reset", "") => {
                                interpreter = new_interpreter();
                                linter = new_linter();
                                editor
                                    .helper_mut()
                                    .expect("installed REPL helper")
                                    .load_imports(&interpreter);
                                journal = None;
                                session_started = false;
                                cell_sources = CellSources::default();
                                last_frames.borrow_mut().clear();
                                saved_frames.clear();
                                rejected = None;
                                println!("Session reset.");
                            }
                            (":stop", "") => match journal.take() {
                                Some(journal) => println!(
                                    "Recording stopped ({} completed cells).",
                                    journal.count()
                                ),
                                None => println!("No session journal is recording."),
                            },
                            (":record" | ":restore", _) if session_started || journal.is_some() => {
                                eprintln!("Start a fresh REPL or use :reset before {verb}; the current session was not changed.");
                            }
                            (":record", _) => match command_path(arg).and_then(|path| {
                                Journal::create(&path).map_err(|error| error.to_string())
                            }) {
                                Ok(new) => {
                                    journal = Some(new);
                                    println!("Recording completed cells. Use :stop to finish.");
                                }
                                Err(error) => eprintln!("Cannot record session: {error}"),
                            },
                            (":restore", _) => match command_path(arg).and_then(|path| {
                                SavedSession::read(&path).map_err(|error| error.to_string())
                            }) {
                                Ok(saved) => {
                                    interrupt.store(false, Ordering::Relaxed);
                                    session_started = restore_session(
                                        saved,
                                        &mut interpreter,
                                        &mut linter,
                                        &output,
                                        &interrupt,
                                    );
                                    interrupt.store(false, Ordering::Relaxed);
                                }
                                Err(error) => eprintln!("Cannot restore session: {error}"),
                            },
                            _ => command(
                                trimmed,
                                &editor.helper().expect("installed REPL helper").bindings,
                                &interpreter,
                                output.columns,
                            ),
                        }
                        continue;
                    }
                } else {
                    buffer.push('\n');
                }
                buffer.push_str(&line);
                if buffer.len() > MAX_CELL_BYTES {
                    eprintln!("REPL input exceeds 256 KiB; run it from a file instead.");
                    buffer.clear();
                    continue;
                }
                let tokens: PositionedTokens = Lexer::new(&buffer)
                    .tokenize_with_positions()
                    .into_iter()
                    .map(|token| (token.token, token.position))
                    .collect();
                match Parser::new(tokens.clone()).parse_interactive() {
                    Ok(None) => continue,
                    Ok(Some(statements)) => {
                        if statements.is_empty() {
                            buffer.clear();
                            continue;
                        }
                        let _ = editor.add_history_entry(&buffer);
                        interrupt.store(false, Ordering::Relaxed);
                        let columns = output.columns;
                        let label = cell_sources.record(&buffer);
                        interpreter.set_repl_cell_source(Some(label));
                        let output = ReplOutput {
                            renderer: &renderer,
                            columns,
                            cell_sources: &cell_sources,
                            last_frames: &last_frames,
                        };
                        let outcome = evaluate(
                            &buffer,
                            None,
                            statements,
                            tokens,
                            &mut interpreter,
                            &mut linter,
                            &output,
                        );
                        interrupt.store(false, Ordering::Relaxed);
                        let captured_frames = interpreter.take_repl_failure_frames();
                        interpreter.set_repl_cell_source(None);
                        if outcome == EvalOutcome::RuntimeError {
                            saved_frames = captured_frames;
                            selected_frame = 0;
                        }
                        if outcome == EvalOutcome::Complete {
                            saved_frames.clear();
                            last_frames.borrow_mut().clear();
                        }
                        finish_evaluation(outcome, &buffer, &mut session_started, &mut journal);
                    }
                    Err(error) => {
                        let diag =
                            diagnostic::parse_diagnostic(&error.message, error.line, error.column);
                        renderer.render(&diag, None, Some(&buffer));
                        if terminal
                            && buffer
                                .chars()
                                .all(|ch| !unsafe_path_character(ch) || matches!(ch, '\n' | '\t'))
                        {
                            let cursor = source_cursor(&buffer, error.line, error.column);
                            rejected = Some((buffer.clone(), cursor));
                            eprintln!("Use :edit failed to reopen this cell at the error.");
                        }
                    }
                }
                buffer.clear();
            }
            Err(ReadlineError::Interrupted) => {
                buffer.clear();
                println!("\n^C");
            }
            Err(ReadlineError::Eof) => break,
            Err(err) => {
                super::emit_cli_error("E4006", format!("REPL input failed: {err}"), None);
                break;
            }
        }
    }
    if let Some(path) = history {
        let _ = editor.append_history(&path);
    }
}

fn show_frames(frames: &[String]) {
    if frames.is_empty() {
        println!("No runtime call stack is available.");
        return;
    }
    for frame in frames {
        println!("  {frame}");
    }
}

const HISTORY_RESULTS: usize = 20;
const HISTORY_PREVIEW_CHARS: usize = 80;

fn show_imports(names: &BTreeSet<String>, prefix: &str) {
    const LIMIT: usize = 40;
    let mut matching = names
        .iter()
        .filter(|name| name.starts_with(prefix))
        .peekable();
    if matching.peek().is_none() {
        println!("No named imports match {prefix:?}.");
        return;
    }
    for name in matching.by_ref().take(LIMIT) {
        println!("  import {name:?}");
    }
    if matching.next().is_some() {
        println!("Showing the first {LIMIT} matches; narrow with :imports PREFIX.");
    }
}

fn show_history(history: &DefaultHistory, query: &str) {
    let mut shown = 0;
    for offset in 1..=history.len() {
        let Ok(Some(entry)) = history.get(history.len() - offset, SearchDirection::Forward) else {
            continue;
        };
        if !entry.entry.contains(query) {
            continue;
        }
        if shown == HISTORY_RESULTS {
            println!("Showing the newest {HISTORY_RESULTS} matches; narrow with :history TEXT.");
            break;
        }
        println!("{offset:>4}  {}", history_preview(&entry.entry));
        shown += 1;
    }
    if shown == 0 {
        println!("No matching history entries.");
    }
}

fn history_preview(source: &str) -> String {
    let mut chars = source.chars();
    let mut preview = String::new();
    for ch in chars.by_ref().take(HISTORY_PREVIEW_CHARS) {
        match ch {
            '\n' => preview.push_str("\\n"),
            '\t' => preview.push_str("\\t"),
            c if c.is_control() => preview.extend(c.escape_default()),
            c => preview.push(c),
        }
    }
    if chars.next().is_some() {
        preview.push('…');
    }
    preview
}

fn source_cursor(source: &str, line: Option<usize>, column: Option<usize>) -> usize {
    let Some((line, column)) = line.zip(column) else {
        return source.len();
    };
    let mut offset = 0;
    for (index, text) in source.split_inclusive('\n').enumerate() {
        if index + 1 == line {
            let text = text.strip_suffix('\n').unwrap_or(text);
            return offset
                + text
                    .char_indices()
                    .nth(column.saturating_sub(1))
                    .map_or(text.len(), |(byte, _)| byte);
        }
        offset += text.len();
    }
    source.len()
}

fn recall_cell(history: &DefaultHistory, number: &str) -> Result<String, &'static str> {
    select_history_cell(history, number)
        .map(Cow::into_owned)
        .map_err(|error| match error {
            CellSelectionError::InvalidNumber => {
                "Usage: :edit NUMBER (see :history for available numbers)"
            }
            CellSelectionError::Unavailable => "That history entry is no longer available.",
            CellSelectionError::InvalidSource => {
                "That history entry cannot be opened in the editor."
            }
        })
}

fn show_history_cell(history: &DefaultHistory, number: &str) {
    const MAX_LINES: usize = 200;
    const MAX_CHARS: usize = 8192;
    let source = match select_history_cell(history, number) {
        Ok(source) => source,
        Err(CellSelectionError::InvalidNumber) => {
            eprintln!("Usage: :show NUMBER (see :history for available numbers)");
            return;
        }
        Err(CellSelectionError::Unavailable | CellSelectionError::InvalidSource) => {
            eprintln!("That history entry cannot be displayed.");
            return;
        }
    };
    let mut budget = MAX_CHARS;
    for (index, line) in source.split('\n').enumerate() {
        if index == MAX_LINES || budget == 0 {
            println!("Preview truncated. Use :save {number} PATH to see the full cell.");
            return;
        }
        let mut line = line.chars();
        let mut preview = String::new();
        for ch in line.by_ref().take(budget) {
            budget -= 1;
            match ch {
                '\u{061c}'
                | '\u{200e}'
                | '\u{200f}'
                | '\u{202a}'..='\u{202e}'
                | '\u{2066}'..='\u{2069}' => preview.extend(ch.escape_unicode()),
                _ => preview.push(ch),
            }
        }
        println!("{:>3} | {preview}", index + 1);
        if line.next().is_some() {
            println!("Preview truncated. Use :save {number} PATH to see the full cell.");
            return;
        }
    }
}

#[derive(Clone, Copy)]
enum CellSelectionError {
    InvalidNumber,
    Unavailable,
    InvalidSource,
}

fn select_history_cell<'a>(
    history: &'a DefaultHistory,
    number: &str,
) -> Result<Cow<'a, str>, CellSelectionError> {
    let offset = number
        .parse::<usize>()
        .ok()
        .filter(|&n| n > 0 && n <= history.len())
        .ok_or(CellSelectionError::InvalidNumber)?;
    let entry = history
        .get(history.len() - offset, SearchDirection::Forward)
        .ok()
        .flatten()
        .ok_or(CellSelectionError::Unavailable)?;
    let source = entry.entry;
    // Never prefill or export commands or terminal controls from an edited history file.
    if source.len() > MAX_CELL_BYTES
        || source.trim().is_empty()
        || source.trim_start().starts_with(':')
        || source.trim() == "exit"
        || source
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
    {
        return Err(CellSelectionError::InvalidSource);
    }
    Ok(source)
}

fn save_cells(history: &DefaultHistory, selection: &str) -> Result<(usize, PathBuf), String> {
    const USAGE: &str = "use :save NUMBER[,NUMBER…] PATH (see :history for numbers)";
    const MAX_EXPORT_CELLS: usize = 32;
    const MAX_EXPORT_BYTES: usize = 1024 * 1024;

    let (numbers, destination) = selection.split_once(char::is_whitespace).ok_or(USAGE)?;
    let path = command_path(destination.trim_start())?;
    let mut output = String::new();
    let mut count = 0;
    for number in numbers.split(',') {
        count += 1;
        if count > MAX_EXPORT_CELLS {
            return Err(format!("select at most {MAX_EXPORT_CELLS} cells"));
        }
        let source = select_history_cell(history, number).map_err(|error| match error {
            CellSelectionError::InvalidNumber => {
                format!("invalid history number {number:?}; {USAGE}")
            }
            CellSelectionError::Unavailable | CellSelectionError::InvalidSource => {
                format!("history entry {number:?} cannot be exported")
            }
        })?;
        let separator = if count == 1 { "" } else { "\n" };
        let ending = if source.ends_with('\n') { "" } else { "\n" };
        if output.len() + separator.len() + source.len() + ending.len() > MAX_EXPORT_BYTES {
            return Err("selected source exceeds 1 MiB".into());
        }
        output.push_str(separator);
        output.push_str(source.as_ref());
        output.push_str(ending);
    }

    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::AlreadyExists {
            format!("{path:?} already exists; choose a new path")
        } else {
            format!("{path:?}: {error}")
        }
    })?;
    file.write_all(output.as_bytes())
        .and_then(|_| file.sync_all())
        .map_err(|error| format!("{path:?} may contain a partial write: {error}"))?;
    Ok((count, path))
}

const INSPECTION_USAGE: &str =
    "Use a binding or member name, for example :inspect math.gcd or :inspect rows[0].name";

// A unique one-edit match is actionable. Leave ambiguous guesses to Tab.
fn nearby_name<'a>(input: &str, names: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let input: Vec<_> = input
        .chars()
        .flat_map(char::to_lowercase)
        .take(65)
        .collect();
    if !(3..=64).contains(&input.len()) {
        return None;
    }
    let mut matches = names.into_iter().filter(|name| {
        let candidate: Vec<_> = name.chars().flat_map(char::to_lowercase).take(66).collect();
        let common = input
            .iter()
            .zip(&candidate)
            .take_while(|(a, b)| a == b)
            .count();
        let left = &input[common..];
        let right = &candidate[common..];
        match (left, right) {
            ([], []) => true,
            ([_, tail @ ..], _) if tail == right => true,
            (_, [_, tail @ ..]) if left == tail => true,
            ([_, a @ ..], [_, b @ ..]) if a == b => true,
            ([a, b, rest @ ..], [c, d, tail @ ..]) => a == d && b == c && rest == tail,
            _ => false,
        }
    });
    let suggestion = matches.next()?;
    matches.next().is_none().then_some(suggestion)
}

fn show_help(topic: &str) {
    if topic.is_empty() {
        for command in COMMANDS {
            let usage = [command.name, command.arguments].join(" ");
            println!("{:<21} {}", usage.trim_end(), command.summary);
        }
        println!("Type :help COMMAND for examples or :help keys for shortcuts.");
        return;
    }
    let topic = topic.strip_prefix(':').unwrap_or(topic);
    if topic == "keys" {
        println!("{KEY_HELP}");
    } else if let Some(command) = COMMANDS.iter().find(|command| &command.name[1..] == topic) {
        let usage = [command.name, command.arguments].join(" ");
        println!(
            "Usage: {}\n{}\n{}",
            usage.trim_end(),
            command.summary,
            command.detail
        );
    } else {
        let topics = COMMANDS
            .iter()
            .map(|command| &command.name[1..])
            .chain(["keys"]);
        if let Some(suggestion) = nearby_name(topic, topics) {
            eprintln!("Unknown help topic. Try :help {suggestion}.");
        } else {
            eprintln!("Unknown help topic. Type :help to list commands.");
        }
    }
}

fn command(
    line: &str,
    bindings: &BTreeMap<String, BindingInfo>,
    interpreter: &Interpreter,
    columns: Option<usize>,
) {
    let (action, path) = line
        .split_once(char::is_whitespace)
        .map_or((line, ""), |(verb, rest)| (verb, rest.trim()));
    match action {
        ":help" => show_help(path),
        ":explain" => explain_diagnostic(path),
        ":bindings" => {
            let mut list = bindings
                .iter()
                .filter(|(name, _)| name.starts_with(path))
                .peekable();
            if list.peek().is_none() {
                println!("No bindings match {path:?}");
            }
            for (name, info) in list {
                println!("{name}: {}", info.kind);
            }
        }
        ":inspect" | ":type" | ":members" if path.is_empty() => {
            eprintln!("Usage: {action} NAME[.MEMBER][INDEX]");
        }
        ":inspect" | ":type" | ":members" => {
            let Some((root, parts)) = parse_inspect_path(path) else {
                eprintln!("{INSPECTION_USAGE}");
                return;
            };
            let mut found = false;
            interpreter.visit_repl_bindings(|candidate, value| {
                if candidate == root {
                    found = inspect_path(path, value, &parts, action, columns);
                }
            });
            if !found {
                if parts.is_empty() {
                    eprintln!("No binding named {path:?}");
                    if let Some(suggestion) = nearby_name(path, bindings.keys().map(String::as_str))
                    {
                        eprintln!("Try {action} {suggestion}.");
                    }
                } else {
                    eprintln!("No binding or member matches {path:?}");
                }
            }
        }
        _ => {
            let names = COMMANDS.iter().map(|command| &command.name[1..]);
            if let Some(suggestion) = action
                .strip_prefix(':')
                .and_then(|name| nearby_name(name, names))
            {
                eprintln!("Unknown REPL command. Try :{suggestion} or :help {suggestion}.");
            } else {
                eprintln!("Unknown REPL command. Try :help.");
            }
        }
    }
}

fn explain_diagnostic(code: &str) {
    if code.is_empty() {
        eprintln!("Usage: :explain CODE (for example, :explain E3101)");
    } else if let Some(explanation) = diagnostic::explain(code) {
        println!("{explanation}");
    } else {
        eprintln!(
            "No REPL explanation available for {code:?}. See the original diagnostic for details."
        );
    }
}

enum InspectPart {
    Field(String),
    Index(usize),
}

/// Deliberately parse only a binding and literal selectors, not Ject expressions.
fn parse_inspect_path(path: &str) -> Option<(String, Vec<InspectPart>)> {
    use crate::lexer::Token;
    if path.len() > 4096 {
        return None;
    }
    let mut tokens = Lexer::new(path).tokenize().into_iter();
    let Token::Identifier(root) = tokens.next()? else {
        return None;
    };
    let mut parts = Vec::new();
    loop {
        let token = tokens.next()?;
        if token == Token::Eof {
            return Some((root, parts));
        }
        if parts.len() >= 16 {
            return None;
        }
        let part = match token {
            Token::Dot => match tokens.next()? {
                Token::Identifier(name) => InspectPart::Field(name),
                _ => return None,
            },
            Token::LeftBracket => {
                let part = match tokens.next()? {
                    Token::Integer(index) => InspectPart::Index(index.try_into().ok()?),
                    Token::String(key) => InspectPart::Field(key),
                    _ => return None,
                };
                if tokens.next()? != Token::RightBracket {
                    return None;
                }
                part
            }
            _ => return None,
        };
        parts.push(part);
    }
}

fn inspect_path(
    display: &str,
    value: &Value,
    path: &[InspectPart],
    action: &str,
    columns: Option<usize>,
) -> bool {
    let Some((part, rest)) = path.split_first() else {
        match action {
            ":members" => list_members(display, value),
            ":inspect" => print_preview(
                &format!("{display}: {} = ", value.type_name()),
                value,
                columns,
            ),
            _ => println!("{display}: {}", value.type_name()),
        }
        return true;
    };
    let visit = |child: &Value| inspect_path(display, child, rest, action, columns);
    match (part, value) {
        (InspectPart::Field(name), Value::ModuleObject(m)) => m.get(name).is_some_and(visit),
        (InspectPart::Field(name), Value::StructInstance { fields, .. }) => {
            fields.get(name).is_some_and(visit)
        }
        (InspectPart::Field(name), Value::Dictionary(m)) => m.borrow().get(name).is_some_and(visit),
        (InspectPart::Index(index), Value::Array(values)) => {
            values.borrow().get(*index).is_some_and(visit)
        }
        (InspectPart::Index(index), Value::UniqueArray(values)) => {
            values.get(*index).is_some_and(visit)
        }
        _ => false,
    }
}

fn list_members(display: &str, value: &Value) {
    use std::collections::HashMap;
    const MAX_MEMBERS: usize = 24;
    let fields = |map: &HashMap<String, Value>| {
        let mut keys = BTreeSet::new();
        for key in map.keys() {
            if keys.len() < MAX_MEMBERS || keys.last().is_some_and(|last| key < *last) {
                keys.insert(key);
                if keys.len() > MAX_MEMBERS {
                    keys.pop_last();
                }
            }
        }
        for key in keys {
            let prefix: String = key.chars().take(96).collect();
            let ellipsis = if prefix.len() < key.len() { "…" } else { "" };
            println!("  {prefix:?}{ellipsis}: {}", map[key].type_name());
        }
        map.len()
    };
    let indices = |values: &[Value]| {
        for (index, item) in values.iter().take(MAX_MEMBERS).enumerate() {
            println!("  [{index}]: {}", item.type_name());
        }
        values.len()
    };
    let count = match value {
        Value::ModuleObject(exports) => fields(exports),
        Value::StructInstance {
            fields: members, ..
        } => fields(members),
        Value::Dictionary(map) => fields(&map.borrow()),
        Value::Array(values) => indices(&values.borrow()),
        Value::UniqueArray(values) => indices(values),
        _ => 0,
    };
    if count == 0 {
        println!("{display}: {} (no members)", value.type_name());
    } else if count > MAX_MEMBERS {
        println!("  … {} more", count - MAX_MEMBERS);
    }
}

fn command_path(argument: &str) -> Result<PathBuf, String> {
    if argument.is_empty() {
        return Err("give a path (quote it with double quotes if needed)".into());
    }
    let path: String = if argument.starts_with('"') {
        serde_json::from_str(argument).map_err(|error| format!("invalid quoted path: {error}"))?
    } else {
        argument.to_owned()
    };
    if path.is_empty() {
        return Err("give a nonempty path".into());
    }
    Ok(PathBuf::from(path))
}

fn read_cell_file(path: &Path) -> Result<String, String> {
    if !path
        .metadata()
        .map_err(|error| error.to_string())?
        .is_file()
    {
        return Err("give a regular source file".into());
    }
    let file = std::fs::File::open(path).map_err(|error| error.to_string())?;
    let mut source = Vec::new();
    file.take((MAX_CELL_BYTES + 1) as u64)
        .read_to_end(&mut source)
        .map_err(|error| error.to_string())?;
    if source.len() > MAX_CELL_BYTES {
        return Err("source exceeds 256 KiB; use the standalone CLI instead".into());
    }
    String::from_utf8(source).map_err(|_| "source is not valid UTF-8".into())
}

struct SourceFile {
    path: PathBuf,
    source: String,
    tokens: PositionedTokens,
    statements: Vec<ject::ast::Stmt>,
}

fn parse_source_file(
    argument: &str,
    action: &str,
    renderer: &diagnostic::DiagnosticRenderer,
) -> Option<SourceFile> {
    let (path, source) = match command_path(argument).and_then(|path| {
        read_cell_file(&path)
            .map(|source| (path.clone(), source))
            .map_err(|error| format!("{path:?}: {error}"))
    }) {
        Ok(cell) => cell,
        Err(error) => {
            eprintln!("Cannot {action} source: {error}");
            return None;
        }
    };
    let tokens: PositionedTokens = Lexer::new(&source)
        .tokenize_with_positions()
        .into_iter()
        .map(|token| (token.token, token.position))
        .collect();
    let statements = match Parser::new(tokens.clone()).parse_interactive() {
        Ok(Some(statements)) if !statements.is_empty() => statements,
        Ok(_) => {
            eprintln!("Cannot {action} {path:?}: incomplete or empty source. Nothing ran.");
            return None;
        }
        Err(error) => {
            let diag = diagnostic::parse_diagnostic(&error.message, error.line, error.column);
            renderer.render(&diag, Some(&format!("{path:?}")), Some(&source));
            return None;
        }
    };
    Some(SourceFile {
        path,
        source,
        tokens,
        statements,
    })
}

fn check_cell(argument: &str, linter: &Linter, renderer: &diagnostic::DiagnosticRenderer) {
    let Some(SourceFile {
        path,
        source,
        tokens,
        statements,
    }) = parse_source_file(argument, "check", renderer)
    else {
        return;
    };
    let mut snapshot = linter
        .clone()
        .with_tokens_and_source(tokens, source.clone());
    let (diagnostics, has_errors) = snapshot.lint_repl(&statements);
    let filename = format!("{path:?}");
    for diagnostic in &diagnostics {
        renderer.render(diagnostic, Some(&filename), Some(&source));
    }
    if has_errors {
        eprintln!("Check failed for {path:?}. Nothing ran.");
    } else {
        println!("Checked {path:?}. Nothing ran.");
    }
}

fn load_cell(
    argument: &str,
    interpreter: &mut Interpreter,
    linter: &mut Linter,
    output: &ReplOutput<'_>,
    interrupt: &AtomicBool,
) -> Option<(String, EvalOutcome)> {
    let SourceFile {
        path,
        source,
        tokens,
        statements,
    } = parse_source_file(argument, "load", output.renderer)?;
    if interrupt.load(Ordering::Relaxed) {
        eprintln!("Load cancelled. Nothing ran.");
        return None;
    }
    let filename = format!("{path:?}");
    let outcome = evaluate(
        &source,
        Some(&filename),
        statements,
        tokens,
        interpreter,
        linter,
        output,
    );
    match outcome {
        EvalOutcome::Complete => println!("Loaded {path:?}."),
        EvalOutcome::LintError => eprintln!("Cannot load {path:?}: nothing ran."),
        EvalOutcome::RuntimeError => {
            eprintln!("Stopped loading {path:?}; earlier effects were not undone.")
        }
    }
    Some((source, outcome))
}

fn restore_session(
    saved: SavedSession,
    interpreter: &mut Interpreter,
    linter: &mut Linter,
    output: &ReplOutput<'_>,
    interrupt: &AtomicBool,
) -> bool {
    let count = saved.cells.len();
    let mut validated = Vec::with_capacity(count);
    for (index, source) in saved.cells.into_iter().enumerate() {
        if interrupt.load(Ordering::Relaxed) {
            eprintln!("Restore cancelled during validation. No cells ran.");
            return false;
        }
        let tokens: PositionedTokens = Lexer::new(&source)
            .tokenize_with_positions()
            .into_iter()
            .map(|token| (token.token, token.position))
            .collect();
        match Parser::new(tokens.clone()).parse_interactive() {
            Ok(Some(statements)) if !statements.is_empty() => {
                validated.push((source, tokens, statements))
            }
            Ok(_) => {
                eprintln!(
                    "Cannot restore: cell {} is incomplete or empty. No cells ran.",
                    index + 1
                );
                return false;
            }
            Err(error) => {
                eprintln!(
                    "Cannot restore: cell {} is invalid. No cells ran.",
                    index + 1
                );
                let diag = diagnostic::parse_diagnostic(&error.message, error.line, error.column);
                output.renderer.render(&diag, None, Some(&source));
                return false;
            }
        }
    }
    if saved.incomplete_tail {
        eprintln!("Ignoring an incomplete final journal entry.");
    }
    for (index, (source, tokens, statements)) in validated.into_iter().enumerate() {
        if interrupt.load(Ordering::Relaxed) {
            eprintln!("Restore cancelled after {index} of {count} cells.");
            return index != 0;
        }
        let cell = format!("<journal cell {}>", index + 1);
        let outcome = evaluate(
            &source,
            Some(&cell),
            statements,
            tokens,
            interpreter,
            linter,
            output,
        );
        if outcome != EvalOutcome::Complete {
            eprintln!(
                "Restore stopped at cell {} of {count}. Earlier effects were not undone.",
                index + 1
            );
            return index != 0 || outcome == EvalOutcome::RuntimeError;
        }
    }
    println!("Restored {count} completed cells.");
    count != 0
}

#[derive(PartialEq, Eq)]
enum EvalOutcome {
    Complete,
    LintError,
    RuntimeError,
}

fn finish_evaluation(
    outcome: EvalOutcome,
    source: &str,
    session_started: &mut bool,
    journal: &mut Option<Journal>,
) {
    match outcome {
        EvalOutcome::Complete => {
            *session_started = true;
            if let Some(active) = journal {
                if let Err(error) = active.push(source) {
                    eprintln!(
                        "Recording stopped: {error}. The live session is not fully recorded."
                    );
                    *journal = None;
                }
            }
        }
        EvalOutcome::RuntimeError => {
            *session_started = true;
            if journal.take().is_some() {
                eprintln!("Recording stopped after a runtime error. The journal preserves earlier completed cells only.");
            }
        }
        EvalOutcome::LintError => {}
    }
}

fn evaluate(
    source: &str,
    filename: Option<&str>,
    statements: Vec<ject::ast::Stmt>,
    tokens: PositionedTokens,
    interpreter: &mut Interpreter,
    linter: &mut Linter,
    output: &ReplOutput<'_>,
) -> EvalOutcome {
    let mut candidate = linter
        .clone()
        .with_tokens_and_source(tokens, source.to_string());
    let (diagnostics, has_errors) = candidate.lint_repl(&statements);
    for diag in &diagnostics {
        output.renderer.render(diag, filename, Some(source));
    }
    if has_errors {
        return EvalOutcome::LintError;
    }
    let mut completed = 0;
    let mut outcome = EvalOutcome::Complete;
    match interpreter.interpret_repl_record(&statements, &mut completed) {
        Ok(Some(result)) => {
            if std::io::stdout().is_terminal() {
                print_preview(
                    &format!("{} = ", result.type_name()),
                    &result,
                    output.columns,
                );
            } else {
                println!("{}", preview(&result));
            }
        }
        Ok(_) => {}
        Err(error) => {
            outcome = EvalOutcome::RuntimeError;
            if error.message == "Interrupted" {
                if filename.is_none() {
                    output.last_frames.borrow_mut().clear();
                }
                println!("\n^C");
            } else {
                let diagnostic = diagnostic::runtime_diagnostic(&error.message);
                if filename.is_none() {
                    *output.last_frames.borrow_mut() = diagnostic
                        .notes
                        .iter()
                        .filter(|note| note.starts_with("at ") || note.starts_with("called from "))
                        .take(64)
                        .map(|note| {
                            note.chars()
                                .filter(|&ch| !unsafe_path_character(ch))
                                .take(256)
                                .collect()
                        })
                        .collect();
                }
                if let Some(cell) = diagnostic
                    .filename
                    .as_deref()
                    .filter(|name| name.starts_with("<cell ") && name.ends_with('>'))
                {
                    output
                        .renderer
                        .render(&diagnostic, Some(cell), output.cell_sources.get(cell));
                } else {
                    super::render_runtime(output.renderer, &error.message, filename, source);
                }
            }
            // Keep definitions that actually ran, but never perform the execution
            // again or remember signatures declared after the error.
            let tokens = Lexer::new(source)
                .tokenize_with_positions()
                .into_iter()
                .map(|token| (token.token, token.position))
                .collect();
            candidate = linter
                .clone()
                .with_tokens_and_source(tokens, source.to_string());
            let _ = candidate.lint_repl(&statements[..completed]);
        }
    }
    use ject::ast::Stmt;
    let binding_preview = if outcome == EvalOutcome::Complete
        && filename.is_none()
        && std::io::stdin().is_terminal()
        && std::io::stdout().is_terminal()
    {
        match statements.last() {
            Some(
                Stmt::Let { name, .. }
                | Stmt::Const { name, .. }
                | Stmt::Function { name, .. }
                | Stmt::Struct { name, .. },
            ) => Some(name.as_str()),
            _ => None,
        }
    } else {
        None
    };
    let mut live = HashSet::new();
    interpreter.visit_repl_bindings(|name, value| {
        if binding_preview == Some(name) {
            print_preview(
                &format!("{name}: {} = ", value.type_name()),
                value,
                output.columns,
            );
        }
        live.insert(name.to_owned());
    });
    candidate.retain_repl_bindings(&live);
    *linter = candidate;
    outcome
}

fn print_preview(label: &str, value: &Value, columns: Option<usize>) {
    use unicode_width::UnicodeWidthStr;

    let terminal = std::io::stdout().is_terminal();
    let width = terminal.then(|| columns.unwrap_or(80).saturating_sub(label.width()));
    let plain = render_preview(value, width);
    if terminal && env::var_os("NO_COLOR").is_none() {
        println!("{label}{}", color_source(&plain));
    } else {
        println!("{label}{plain}");
    }
}

/// Bounded, stable output. Depth and item budgets also cover cycles in
/// mutable arrays and dictionaries without changing the values themselves.
fn preview(value: &Value) -> String {
    render_preview(value, None)
}

fn render_preview(value: &Value, width: Option<usize>) -> String {
    use unicode_width::UnicodeWidthStr;

    const MAX_ITEMS: usize = 12;

    fn first_names<'a>(names: impl Iterator<Item = &'a String>) -> Vec<&'a String> {
        let mut names: Vec<_> = names.collect();
        if names.len() > MAX_ITEMS {
            names.select_nth_unstable(MAX_ITEMS);
            names.truncate(MAX_ITEMS);
        }
        names.sort_unstable();
        names
    }

    fn quote(mut value: &str) -> String {
        if let Some((end, _)) = value.char_indices().nth(160) {
            value = &value[..end];
            return format!("{value:?}…");
        }
        format!("{value:?}")
    }

    fn short_name(name: &str) -> String {
        match name.char_indices().nth(64) {
            Some((end, _)) => format!("{}…", &name[..end]),
            None => name.to_owned(),
        }
    }

    fn parameter_preview(parameter: &ject::ast::Parameter) -> String {
        use ject::ast::Expr;

        let name = short_name(&parameter.name);
        let Some(mut default) = parameter.default_value.as_ref() else {
            return name;
        };
        while let Expr::Located { expression, .. } = default {
            default = expression;
        }
        let default = match default {
            Expr::String(value) => quote(value),
            Expr::Identifier(name) => short_name(name),
            Expr::Integer(_) | Expr::Float(_) | Expr::Bool(_) | Expr::Nil => default.to_string(),
            _ => "…".into(),
        };
        format!("{name} = {default}")
    }

    fn items<'a, T>(
        count: usize,
        values: impl Iterator<Item = T>,
        budget: &mut usize,
        width: Option<usize>,
        mut render: impl FnMut(T, &mut usize) -> String,
    ) -> String
    where
        T: 'a,
    {
        let n = MAX_ITEMS.min(count).min(*budget);
        let mut result = Vec::new();
        for element in values.take(n) {
            if *budget == 0 {
                break;
            }
            result.push(render(element, budget));
        }
        if count > result.len() {
            result.push(format!("… +{}", count - result.len()));
        }
        let compact = result.join(", ");
        if !result.is_empty()
            && width.is_some_and(|width| {
                compact.contains('\n') || compact.width().saturating_add(2) > width
            })
        {
            format!("\n  {}\n", result.join(",\n").replace('\n', "\n  "))
        } else {
            compact
        }
    }

    fn show(value: &Value, depth: usize, budget: &mut usize, width: Option<usize>) -> String {
        if depth == 0 || *budget == 0 {
            return "…".into();
        }
        *budget -= 1;
        let next =
            |v, b: &mut usize| show(v, depth - 1, b, width.map(|width| width.saturating_sub(2)));
        match value {
            Value::String(s) => quote(s),
            Value::Array(values) => {
                let v = values.borrow();
                format!("[{}]", items(v.len(), v.iter(), budget, width, next))
            }
            Value::UniqueArray(v) => {
                format!("{{|{}|}}", items(v.len(), v.iter(), budget, width, next))
            }
            Value::Dictionary(values) => {
                let v = values.borrow();
                let keys = first_names(v.keys());
                let body = items(v.len(), keys.into_iter(), budget, width, |key, b| {
                    format!("{}: {}", quote(key), next(&v[key], b))
                });
                format!("{{{body}}}")
            }
            Value::Collection(v) => {
                let names = first_names(v.iter());
                format!(
                    "collection{{{}}}",
                    items(v.len(), names.into_iter(), budget, width, |s, b| {
                        *b -= 1;
                        quote(s)
                    })
                )
            }
            Value::StructInstance {
                struct_name,
                fields,
            } => {
                let keys = first_names(fields.keys());
                let body = items(fields.len(), keys.into_iter(), budget, width, |key, b| {
                    format!("{key}: {}", next(&fields[key], b))
                });
                format!("{struct_name} {{{body}}}")
            }
            Value::ModuleObject(v) => {
                let names = first_names(v.keys());
                format!(
                    "module {{{}}}",
                    items(v.len(), names.into_iter(), budget, width, |s, b| {
                        *b -= 1;
                        s.to_owned()
                    })
                )
            }
            Value::Function { params, .. } | Value::ModuleFunction { params, .. }
                if width.is_some() =>
            {
                let body = items(
                    params.len(),
                    params.iter(),
                    budget,
                    width,
                    |parameter, b| {
                        *b -= 1;
                        parameter_preview(parameter)
                    },
                );
                format!("fn({body})")
            }
            Value::Lambda { params, .. } if width.is_some() => {
                let body = items(params.len(), params.iter(), budget, width, |name, b| {
                    *b -= 1;
                    short_name(name)
                });
                format!("lambda({body})")
            }
            Value::StructDefinition { name, fields } if width.is_some() => {
                let body = items(fields.len(), fields.iter(), budget, width, |field, b| {
                    *b -= 1;
                    short_name(field)
                });
                format!("struct {} {{{body}}}", short_name(name))
            }
            Value::Native(_) => format!("<{}>", value.type_name()),
            Value::Error(s) => format!("error {}", quote(s)),
            _ => value.to_string(),
        }
    }

    show(value, 5, &mut 80, width)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_hints_respect_string_and_comment_boundaries() {
        let helper = ReplHelper::default();
        let mut history = DefaultHistory::new();
        for entry in [
            r#"print "secret""#,
            "42 # secret",
            "42 #* secret *#",
            "21 * 2",
        ] {
            history.add(entry).unwrap();
        }
        let context = Context::new(&history);
        for prefix in [r#"print "sec"#, "42 # sec", "42 #* sec"] {
            assert!(
                helper.hint(prefix, prefix.len(), &context).is_none(),
                "{prefix}"
            );
        }
        assert_eq!(
            helper.hint("21 *", 4, &context).unwrap().completion(),
            Some(" 2")
        );
    }

    use std::{cell::RefCell, rc::Rc};

    #[test]
    fn midline_completion_preserves_existing_word_tail_and_import_quote() {
        for (line, start, prefix, names, expected) in [
            (
                "récal + 1",
                0,
                "réc",
                vec!["récital", "récitalé"],
                Some("récit"),
            ),
            (
                "obj.lade)",
                4,
                "la",
                vec!["latitude", "label"],
                Some("latitu"),
            ),
            (r#"import "mh" as m"#, 8, "m", vec![r#"math""#], Some("mat")),
            (
                r#"import "ma" as m"#,
                8,
                "ma",
                vec![r#"math""#],
                Some("math"),
            ),
            ("abc", 0, "ab", vec!["ab"], None),
            ("aba", 0, "ab", vec!["aba"], None),
            ("abba", 0, "abb", vec!["abba"], None),
        ] {
            let pos = start + prefix.len();
            assert_eq!(&line[start..pos], prefix);
            let pairs = completion_pairs(
                line,
                start,
                pos,
                names.into_iter().map(str::to_owned).collect(),
            );
            assert_eq!(pairs.first().map(|p| p.replacement.as_str()), expected);
            assert_eq!(pairs.len(), usize::from(expected.is_some()));
        }
    }

    #[test]
    fn explicit_newline_respects_lexical_context_and_cursor_position() {
        assert_eq!(
            explicit_newline_indent("if true then # reason", ""),
            Some(4)
        );
        assert_eq!(
            explicit_newline_indent("if true then\n    if true then", ""),
            Some(8)
        );
        assert_eq!(
            explicit_newline_indent("    let answer = 42", "\nend"),
            Some(4)
        );
        assert_eq!(explicit_newline_indent("    let ans", "wer = 42"), None);
        assert_eq!(explicit_newline_indent("    let words = \"do", ""), None);
        assert_eq!(explicit_newline_indent("    #* comment", ""), None);
        assert_eq!(explicit_newline_indent("    print \"then\"", ""), Some(4));
        assert_eq!(explicit_newline_indent("    # The word then", ""), Some(4));
        let large_indent = format!("{}[", " ".repeat(MAX_CELL_INDENT + 4));
        assert_eq!(
            explicit_newline_indent(&large_indent, ""),
            Some(MAX_CELL_INDENT)
        );
    }

    #[test]
    fn history_preview_escapes_controls_and_bounds_unicode() {
        assert_eq!(history_preview("café\n\t\x1b[2J"), r"café\n\t\u{1b}[2J");
        let long = "茶".repeat(HISTORY_PREVIEW_CHARS + 1);
        assert_eq!(
            history_preview(&long),
            format!("{}…", "茶".repeat(HISTORY_PREVIEW_CHARS))
        );
    }

    #[test]
    fn edit_recalls_by_recency_without_changing_source_or_history() {
        let mut history = DefaultHistory::new();
        let original = "fn tâche()\n    return 7\nend";
        history.add(original).unwrap();
        history.add("42").unwrap();
        assert_eq!(recall_cell(&history, "1").unwrap(), "42");
        assert_eq!(recall_cell(&history, "2").unwrap(), original);
        assert!(recall_cell(&history, "0").is_err());
        assert!(recall_cell(&history, "3").is_err());
        assert_eq!(history.len(), 2);

        for injected in [":restore replay.jrep", "exit", "42\x1b[2J"] {
            history.add(injected).unwrap();
            assert!(recall_cell(&history, "1").is_err());
        }
    }

    #[test]
    fn explain_completion_uses_the_diagnostic_catalog() {
        let helper = ReplHelper::default();
        assert_eq!(
            helper.candidates(":explain e31", false),
            (9, vec!["e3101".into()])
        );
        assert!(helper.candidates(":explain X", false).1.is_empty());
    }

    #[test]
    fn colors_command_names_without_treating_paths_as_source() {
        let input = "  :load \"東京 #1.ject\"";
        assert_eq!(
            color_command(input).as_deref(),
            Some("  \x1b[36m:load\x1b[0m \"東京 #1.ject\"")
        );
        assert!(color_command("let path = \":load\"").is_none());
    }

    #[test]
    fn colors_keep_unicode_source_and_comment_bytes_unchanged() {
        let code = "let café = \"🫖\" # trailing 41";
        assert_eq!(
            color_source(code),
            "\x1b[36mlet\x1b[0m \x1b[1;34mcafé\x1b[0m \x1b[35m=\x1b[0m \x1b[32m\"🫖\"\x1b[0m \x1b[2m# trailing 41\x1b[0m"
        );
    }

    #[test]
    fn colorizing_partial_input_does_not_change_any_source_bytes() {
        for source in [
            r#"import {PI, sin} from "math""#,
            "#* unfinished",
            "#* complete 🫖 *# 42 # trailing",
            "fn naïve(🫖)\nend",
            r#"let a = "escaped \" quote\n""#,
            "point.x + [1, 2][0]",
            "# comment\r\n42",
            "let x = @",
            r#""""""#,
        ] {
            for (end, _) in source
                .char_indices()
                .chain(std::iter::once((source.len(), ' ')))
            {
                let prefix = &source[..end];
                let visible = [
                    "\x1b[0m",
                    "\x1b[2m",
                    "\x1b[31m",
                    "\x1b[32m",
                    "\x1b[33m",
                    "\x1b[36m",
                    "\x1b[1;34m",
                    "\x1b[34m",
                    "\x1b[35m",
                ]
                .into_iter()
                .fold(color_source(prefix), |s, ansi| s.replace(ansi, ""));
                assert_eq!(visible, prefix);
            }
        }
    }

    #[test]
    fn truncated_dictionary_preview_keeps_sorted_keys_and_omission_count() {
        let value = Value::dictionary(
            (0..30)
                .rev()
                .map(|n| (format!("key{n:02}"), Value::Integer(n)))
                .collect(),
        );
        let output = preview(&value);
        assert!(output.starts_with("{\"key00\": 0, \"key01\": 1"));
        assert!(output.ends_with("\"key11\": 11, … +18}"));
    }

    #[test]
    fn wide_terminal_previews_wrap_at_collection_boundaries() {
        let value = Value::array(vec![Value::String("東京".repeat(10)); 2]);
        let wrapped = render_preview(&value, Some(70));
        assert_eq!(wrapped.lines().count(), 4);
        assert!(wrapped.lines().nth(1).unwrap().starts_with("  \"東京"));
        assert_eq!(preview(&value).lines().count(), 1);
    }

    #[test]
    fn previews_quote_control_characters_and_bound_cycles() {
        let items = Rc::new(RefCell::new(Vec::new()));
        let cyclic = Value::Array(Rc::clone(&items));
        items.borrow_mut().push(cyclic.clone());
        assert_eq!(preview(&cyclic), "[[[[[…]]]]]");
        items.borrow_mut().clear();
        assert_eq!(
            preview(&Value::String("a\u{1b}\nb".into())),
            r#""a\u{1b}\nb""#
        );
    }

    #[test]
    fn path_completion_matches_command_paths_without_accepting_unsafe_names() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("ject-path-{}-{stamp}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let directory = root.join("source notes");
        let file = directory.join("script Résumé file.ject");
        std::fs::create_dir(&directory).unwrap();
        std::fs::write(&file, "42").unwrap();
        std::fs::write(directory.join("script\u{202e}unsafe.ject"), "").unwrap();
        std::fs::write(root.join("source.txt"), "").unwrap();
        let prefix = root.join("sou");
        let input = serde_json::to_string(prefix.to_str().unwrap()).unwrap();
        let input = input.strip_suffix('"').unwrap();
        let dirs = path_candidates(input, true);
        assert_eq!(dirs.len(), 1);
        let next = format!("{}sc", dirs[0]);
        let files = path_candidates(&next, false);
        assert_eq!(files.len(), 1);
        assert_eq!(
            std::fs::read_to_string(command_path(&files[0]).unwrap()).unwrap(),
            "42"
        );
        assert!(path_candidates(&files[0], false).is_empty());
        assert_eq!(path_candidates(input, false).len(), 2);
        let source_only = filesystem_candidates(prefix.to_str().unwrap(), PathMode::JectSources);
        assert!(matches!(source_only.as_slice(), [(_, true)]));
        let with_leaf = directory.join("script");
        let matches = filesystem_candidates(with_leaf.to_str().unwrap(), PathMode::JectSources);
        assert_eq!(matches, vec![(file.to_str().unwrap().to_string(), false)]);
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(
            path_completion_argument(":save 3,2,1  so"),
            Some(("so", true))
        );
        assert_eq!(path_completion_argument(":load  "), Some(("", false)));
        assert_eq!(path_completion_argument(":record  "), Some(("", true)));
        assert_eq!(path_completion_argument(":restore so"), Some(("so", false)));
        assert_eq!(path_completion_argument(":save 3,2,1"), None);
        assert_eq!(path_completion_argument("print \"file"), None);
    }
}
