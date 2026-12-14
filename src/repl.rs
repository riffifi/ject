use crate::{
    diagnostic, env, interpreter::Interpreter, lexer::Lexer, linter::Linter, parser::Parser,
    value::Value,
};
use rustyline::completion::{Completer, Pair};
use rustyline::error::ReadlineError;
use rustyline::highlight::Highlighter;
use rustyline::hint::Hinter;
use rustyline::history::DefaultHistory;
use rustyline::validate::Validator;
use rustyline::{CompletionType, Config, Context, Editor, Helper};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

const COMMANDS: &[&str] = &[":bindings", ":help", ":inspect", ":quit", ":reset", ":type"];
const KEYWORDS: &[&str] = &[
    "as", "break", "catch", "const", "continue", "do", "else", "elif", "end", "false", "fn", "for",
    "from", "if", "import", "in", "let", "match", "new", "nil", "print", "return", "struct",
    "then", "throw", "true", "try", "while", "when",
];

#[derive(Default)]
struct BindingInfo {
    kind: String,
    members: BTreeSet<String>,
}

#[derive(Default)]
struct ReplHelper {
    bindings: BTreeMap<String, BindingInfo>,
    import_names: BTreeSet<String>,
    pending: String,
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
        interpreter.visit_repl_bindings(|name, value| {
            let members = match value {
                Value::ModuleObject(m) => m.keys().cloned().collect(),
                Value::StructInstance { fields, .. } => fields.keys().cloned().collect(),
                Value::Dictionary(m) => m.borrow().keys().cloned().collect(),
                _ => BTreeSet::new(),
            };
            self.bindings.insert(
                name.into(),
                BindingInfo {
                    kind: value.type_name().into(),
                    members,
                },
            );
        });
    }

    fn candidates(&self, before: &str) -> (usize, Vec<String>) {
        let ident = |c: char| c == '_' || c.is_alphanumeric();
        let start = before
            .char_indices()
            .rev()
            .find(|&(_, c)| !ident(c))
            .map_or(0, |(i, c)| i + c.len_utf8());
        let prefix = &before[start..];
        let head = before.trim_start();
        if self.pending.is_empty() && head.starts_with(':') {
            if let Some(prefix) = head
                .strip_prefix(":type ")
                .or_else(|| head.strip_prefix(":inspect "))
            {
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
                        .filter(|n| n.starts_with(head))
                        .map(|&n| n.to_owned())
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
        if lexer.ends_in_line_comment()
            || tokens.iter().any(|t| {
                matches!(
                    t.token,
                    crate::lexer::Token::UnterminatedString
                        | crate::lexer::Token::UnterminatedComment
                )
            })
        {
            return (start, Vec::new());
        }
        if let Some(object) = before[..start].strip_suffix('.') {
            let object_start = object
                .char_indices()
                .rev()
                .find(|&(_, c)| !ident(c))
                .map_or(0, |(i, c)| i + c.len_utf8());
            let name = &object[object_start..];
            let after_chain = object[..object_start].ends_with('.');
            let matches = if after_chain {
                None
            } else {
                self.bindings.get(name)
            };
            return (
                start,
                matches
                    .into_iter()
                    .flat_map(|b| b.members.iter())
                    .filter(|s| {
                        s.starts_with(prefix)
                            && s.chars()
                                .next()
                                .is_some_and(|c| c.is_alphabetic() || c == '_')
                            && s.chars().all(ident)
                    })
                    .cloned()
                    .collect(),
            );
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
}

impl Completer for ReplHelper {
    type Candidate = Pair;
    fn complete(
        &self,
        line: &str,
        pos: usize,
        _: &Context<'_>,
    ) -> rustyline::Result<(usize, Vec<Pair>)> {
        let (start, candidates) = self.candidates(&line[..pos]);
        Ok((
            start,
            candidates
                .into_iter()
                .map(|name| Pair {
                    display: name.clone(),
                    replacement: name,
                })
                .collect(),
        ))
    }
}
impl Hinter for ReplHelper {
    type Hint = String;

    fn hint(&self, line: &str, pos: usize, _: &Context<'_>) -> Option<String> {
        if pos != line.len() || line.trim().is_empty() || line.len() + self.pending.len() > 4096 {
            return None;
        }
        let (start, candidates) = self.candidates(line);
        match candidates.as_slice() {
            [candidate] if start < pos => candidate
                .strip_prefix(&line[start..])
                .filter(|suffix| !suffix.is_empty())
                .map(str::to_owned),
            _ => None,
        }
    }
}
impl Highlighter for ReplHelper {
    fn highlight_hint<'h>(&self, hint: &'h str) -> Cow<'h, str> {
        if env::var_os("NO_COLOR").is_some() {
            Cow::Borrowed(hint)
        } else {
            Cow::Owned(format!("\x1b[2m{hint}\x1b[0m"))
        }
    }
}
impl Validator for ReplHelper {}
impl Helper for ReplHelper {}

type PositionedTokens = Vec<(crate::lexer::Token, crate::lexer::SourcePosition)>;

pub(crate) fn run() {
    println!("Ject REPL - version {}", env!("CARGO_PKG_VERSION"));
    println!(
        "Tab completes, Up recalls history, :help lists commands. Ctrl+C cancels; Ctrl+D exits.\n"
    );
    let cwd = env::current_dir().ok();
    if let Some(cwd) = &cwd {
        super::prepare_native_for_execution(cwd);
    }
    let interrupt = Arc::new(AtomicBool::new(false));
    let signal = Arc::clone(&interrupt);
    let _ = ctrlc::set_handler(move || signal.store(true, Ordering::Relaxed));
    let new_interpreter = || {
        let mut interpreter = Interpreter::new();
        if let Some(cwd) = &cwd {
            interpreter.set_script_dir(cwd.clone());
        }
        interpreter.set_interrupt_flag(Arc::clone(&interrupt));
        interpreter
    };
    let mut interpreter = new_interpreter();
    let mut linter = Linter::new();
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
    let mut helper = ReplHelper::default();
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
    loop {
        let helper = editor.helper_mut().expect("installed REPL helper");
        helper.pending.clone_from(&buffer);
        helper.update(&interpreter);
        let prompt = if buffer.is_empty() { ">> " } else { ".. " };
        match editor.readline(prompt) {
            Ok(line) => {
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
                        if trimmed == ":reset" {
                            interpreter = new_interpreter();
                            linter = Linter::new();
                            editor
                                .helper_mut()
                                .expect("installed REPL helper")
                                .load_imports(&interpreter);
                            println!("Session reset.");
                        } else {
                            command(
                                trimmed,
                                &editor.helper().expect("installed REPL helper").bindings,
                                &interpreter,
                            );
                        }
                        continue;
                    }
                } else {
                    buffer.push('\n');
                }
                buffer.push_str(&line);
                if buffer.len() > 256 * 1024 {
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
                        let _ = editor.add_history_entry(&buffer);
                        interrupt.store(false, Ordering::Relaxed);
                        evaluate(
                            &buffer,
                            statements,
                            tokens,
                            &mut interpreter,
                            &mut linter,
                            cwd.as_deref(),
                            &renderer,
                        );
                        interrupt.store(false, Ordering::Relaxed);
                    }
                    Err(error) => {
                        let diag =
                            diagnostic::parse_diagnostic(&error.message, error.line, error.column);
                        renderer.render(&diag, None, Some(&buffer));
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

fn command(line: &str, bindings: &BTreeMap<String, BindingInfo>, interpreter: &Interpreter) {
    match line {
        ":help" => println!(":bindings         List names and runtime types\n:type NAME        Show the runtime type of a binding\n:inspect NAME     Preview a binding without evaluating code\n:reset            Start a fresh session\n:quit             Exit the REPL"),
        ":bindings" => {
            for (name, info) in bindings {
                println!("{name}: {}", info.kind);
            }
        }
        ":type" => eprintln!("Usage: :type NAME"),
        ":inspect" => eprintln!("Usage: :inspect NAME"),
        other if other.starts_with(":inspect ") => {
            let name = other[9..].trim();
            let mut found = false;
            interpreter.visit_repl_bindings(|candidate, value| {
                if candidate == name {
                    println!("{name}: {} = {}", value.type_name(), preview(value));
                    found = true;
                }
            });
            if !found {
                eprintln!("No binding named {name:?}");
            }
        }
        other if other.starts_with(":type ") => {
            let name = other[6..].trim();
            if let Some(info) = bindings.get(name) {
                println!("{name}: {}", info.kind);
            } else {
                eprintln!("No binding named {name:?}");
            }
        }
        _ => eprintln!("Unknown REPL command. Try :help."),
    }
}

fn evaluate(
    source: &str,
    statements: Vec<ject::ast::Stmt>,
    tokens: PositionedTokens,
    interpreter: &mut Interpreter,
    linter: &mut Linter,
    cwd: Option<&Path>,
    renderer: &diagnostic::DiagnosticRenderer,
) {
    let mut candidate = linter
        .clone()
        .with_tokens_and_source(tokens, source.to_string());
    let source_path = cwd.map(|path| path.join(".ject-repl.ject"));
    if let Some(path) = &source_path {
        candidate = candidate.with_source_path(path.clone());
    }
    let (diagnostics, has_errors) = candidate.lint_repl(&statements);
    for diag in &diagnostics {
        if diag.level == diagnostic::DiagnosticLevel::Error {
            renderer.render(diag, None, Some(source));
        }
    }
    if has_errors {
        return;
    }
    let mut completed = 0;
    match interpreter.interpret_repl_record(&statements, &mut completed) {
        Ok(Some(result)) => println!("{}", preview(&result)),
        Ok(_) => {}
        Err(error) => {
            if error.message == "Interrupted" {
                println!("\n^C");
            } else {
                super::render_runtime(renderer, &error.message, None, source);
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
            if let Some(path) = source_path {
                candidate = candidate.with_source_path(path);
            }
            let _ = candidate.lint_repl(&statements[..completed]);
        }
    }
    let mut live = HashSet::new();
    interpreter.visit_repl_bindings(|name, _| {
        live.insert(name.to_owned());
    });
    candidate.retain_repl_bindings(&live);
    *linter = candidate;
}

/// Bounded, stable terminal output. Depth and item budgets also cover cycles in
/// mutable arrays and dictionaries without changing the values themselves.
fn preview(value: &Value) -> String {
    fn quote(mut value: &str) -> String {
        if let Some((end, _)) = value.char_indices().nth(160) {
            value = &value[..end];
            return format!("{value:?}…");
        }
        format!("{value:?}")
    }

    fn items<'a, T>(
        count: usize,
        values: impl Iterator<Item = T>,
        budget: &mut usize,
        mut render: impl FnMut(T, &mut usize) -> String,
    ) -> String
    where
        T: 'a,
    {
        let n = 12.min(count).min(*budget);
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
        result.join(", ")
    }

    fn show(value: &Value, depth: usize, budget: &mut usize) -> String {
        if depth == 0 || *budget == 0 {
            return "…".into();
        }
        *budget -= 1;
        let next = |v, b: &mut usize| show(v, depth - 1, b);
        match value {
            Value::String(s) => quote(s),
            Value::Array(values) => {
                let v = values.borrow();
                format!("[{}]", items(v.len(), v.iter(), budget, next))
            }
            Value::UniqueArray(v) => format!("{{|{}|}}", items(v.len(), v.iter(), budget, next)),
            Value::Dictionary(values) => {
                let v = values.borrow();
                let mut keys: Vec<_> = v.keys().collect();
                keys.sort_unstable();
                let body = items(keys.len(), keys.into_iter(), budget, |key, b| {
                    format!("{}: {}", quote(key), next(&v[key], b))
                });
                format!("{{{body}}}")
            }
            Value::Collection(v) => {
                let mut names: Vec<_> = v.iter().collect();
                names.sort_unstable();
                format!(
                    "collection{{{}}}",
                    items(v.len(), names.into_iter(), budget, |s, b| {
                        *b -= 1;
                        quote(s)
                    })
                )
            }
            Value::StructInstance {
                struct_name,
                fields,
            } => {
                let mut keys: Vec<_> = fields.keys().collect();
                keys.sort_unstable();
                let body = items(keys.len(), keys.into_iter(), budget, |key, b| {
                    format!("{key}: {}", next(&fields[key], b))
                });
                format!("{struct_name} {{{body}}}")
            }
            Value::ModuleObject(v) => {
                let mut names: Vec<_> = v.keys().collect();
                names.sort_unstable();
                format!(
                    "module {{{}}}",
                    items(v.len(), names.into_iter(), budget, |s, b| {
                        *b -= 1;
                        s.to_owned()
                    })
                )
            }
            Value::Native(_) => format!("<{}>", value.type_name()),
            Value::Error(s) => format!("error {}", quote(s)),
            _ => value.to_string(),
        }
    }

    show(value, 5, &mut 80)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, rc::Rc};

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
}
