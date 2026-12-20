use colored::Colorize;
use std::fmt::Write;
use std::io::{self, IsTerminal, Write as IoWrite};
use unicode_width::UnicodeWidthStr;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DiagnosticLevel {
    Error,
    Warning,
    Note,
    Help,
}

impl DiagnosticLevel {
    fn name(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Note => "note",
            Self::Help => "help",
        }
    }
    fn paint(self, text: &str, color: bool) -> String {
        if !color {
            return text.into();
        }
        match self {
            Self::Error => text.red().bold(),
            Self::Warning => text.yellow().bold(),
            Self::Note => text.cyan().bold(),
            Self::Help => text.green().bold(),
        }
        .to_string()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourceSpan {
    pub line: usize,
    pub column: usize,
    pub length: usize,
}
impl SourceSpan {
    pub fn new(line: usize, column: usize, length: usize) -> Self {
        Self {
            line: line.max(1),
            column: column.max(1),
            length: length.max(1),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagnosticLabel {
    pub span: SourceSpan,
    pub message: Option<String>,
    pub primary: bool,
}

#[derive(Debug, Clone)]
pub struct Diagnostic {
    pub level: DiagnosticLevel,
    pub message: String,
    pub code: Option<String>,
    // Compatibility fields for existing linter consumers.
    pub line: Option<usize>,
    pub column: Option<usize>,
    pub source_line: Option<String>,
    pub filename: Option<String>,
    pub help: Option<String>,
    pub labels: Vec<DiagnosticLabel>,
    pub notes: Vec<String>,
}

impl Diagnostic {
    fn new(level: DiagnosticLevel, message: String) -> Self {
        Self {
            level,
            message,
            code: None,
            line: None,
            column: None,
            source_line: None,
            filename: None,
            help: None,
            labels: vec![],
            notes: vec![],
        }
    }
    pub fn error(message: String) -> Self {
        Self::new(DiagnosticLevel::Error, message)
    }
    pub fn warning(message: String) -> Self {
        Self::new(DiagnosticLevel::Warning, message)
    }
    pub fn note(message: String) -> Self {
        Self::new(DiagnosticLevel::Note, message)
    }
    pub fn with_location(mut self, line: usize, column: usize) -> Self {
        self.line = Some(line.max(1));
        self.column = Some(column.max(1));
        self
    }
    pub fn with_span(mut self, line: usize, column: usize, length: usize) -> Self {
        let span = SourceSpan::new(line, column, length);
        self.line = Some(span.line);
        self.column = Some(span.column);
        self.labels.push(DiagnosticLabel {
            span,
            message: None,
            primary: true,
        });
        self
    }
    pub fn with_primary_label(mut self, span: SourceSpan, message: impl Into<String>) -> Self {
        self.line = Some(span.line);
        self.column = Some(span.column);
        self.labels.push(DiagnosticLabel {
            span,
            message: Some(message.into()),
            primary: true,
        });
        self
    }
    pub fn with_secondary_label(mut self, span: SourceSpan, message: impl Into<String>) -> Self {
        self.labels.push(DiagnosticLabel {
            span,
            message: Some(message.into()),
            primary: false,
        });
        self
    }
    pub fn with_source_line(mut self, value: String) -> Self {
        self.source_line = Some(value);
        self
    }
    pub fn with_filename(mut self, value: String) -> Self {
        self.filename = Some(value);
        self
    }
    pub fn with_code(mut self, value: String) -> Self {
        self.code = Some(value);
        self
    }
    pub fn with_help(mut self, value: String) -> Self {
        self.help = Some(value);
        self
    }
    pub fn with_note(mut self, value: impl Into<String>) -> Self {
        self.notes.push(value.into());
        self
    }
}

pub struct DiagnosticRenderer {
    color: bool,
}
impl Default for DiagnosticRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl DiagnosticRenderer {
    pub fn new() -> Self {
        Self {
            color: io::stderr().is_terminal(),
        }
    }
    pub fn plain() -> Self {
        Self { color: false }
    }
    pub fn render(&self, diagnostic: &Diagnostic, filename: Option<&str>, source: Option<&str>) {
        let rendered = self.render_to_string(diagnostic, filename, source);
        let _ = io::stderr().write_all(rendered.as_bytes());
    }
    pub fn render_diagnostic(diagnostic: &Diagnostic) {
        Self::new().render(
            diagnostic,
            diagnostic.filename.as_deref(),
            diagnostic.source_line.as_deref(),
        );
    }
    pub fn render_to_string(
        &self,
        diagnostic: &Diagnostic,
        filename: Option<&str>,
        source: Option<&str>,
    ) -> String {
        let mut out = String::new();
        let heading = diagnostic
            .code
            .as_ref()
            .map(|c| format!("{}[{c}]", diagnostic.level.name()))
            .unwrap_or_else(|| diagnostic.level.name().into());
        let _ = writeln!(
            out,
            "{}: {}",
            diagnostic.level.paint(&heading, self.color),
            diagnostic.message
        );
        let primary = diagnostic
            .labels
            .iter()
            .find(|l| l.primary)
            .map(|l| l.span)
            .or_else(|| {
                diagnostic
                    .line
                    .zip(diagnostic.column)
                    .map(|(l, c)| SourceSpan::new(l, c, 1))
            });
        if let Some(span) = primary {
            let file = filename
                .or(diagnostic.filename.as_deref())
                .unwrap_or("<input>");
            let _ = writeln!(
                out,
                " {} {file}:{}:{}",
                self.blue("-->"),
                span.line,
                span.column
            );
            let lines: Vec<&str> = source.map(|s| s.lines().collect()).unwrap_or_default();
            let text = lines
                .get(span.line - 1)
                .copied()
                .or(diagnostic.source_line.as_deref());
            if let Some(text) = text {
                let gutter = " ".repeat(span.line.to_string().len());
                let _ = writeln!(out, " {gutter} {}", self.blue("|"));
                let _ = writeln!(
                    out,
                    " {} {} {text}",
                    self.blue(&span.line.to_string()),
                    self.blue("|")
                );
                let start = text
                    .char_indices()
                    .nth(span.column - 1)
                    .map_or(text.len(), |(offset, _)| offset);
                let (prefix, rest) = text.split_at(start);
                let padding = prefix
                    .split('\t')
                    .map(|part| " ".repeat(part.width()))
                    .collect::<Vec<_>>()
                    .join("\t");
                let end = rest
                    .char_indices()
                    .nth(span.length)
                    .map_or(rest.len(), |(offset, _)| offset);
                let marker = diagnostic
                    .level
                    .paint(&"^".repeat(rest[..end].width().max(1)), self.color);
                let label = diagnostic
                    .labels
                    .iter()
                    .find(|l| l.primary)
                    .and_then(|l| l.message.as_deref())
                    .map(|s| format!(" {s}"))
                    .unwrap_or_default();
                let _ = writeln!(out, " {gutter} {} {padding}{marker}{label}", self.blue("|"));
            }
        }
        for label in diagnostic.labels.iter().filter(|l| !l.primary) {
            let _ = writeln!(
                out,
                " {} {}:{}: {}",
                self.blue("="),
                label.span.line,
                label.span.column,
                label.message.as_deref().unwrap_or("related location")
            );
        }
        for note in &diagnostic.notes {
            let _ = writeln!(out, " {} {note}", self.blue("= note:"));
        }
        if let Some(help) = &diagnostic.help {
            let _ = writeln!(
                out,
                " {} {help}",
                DiagnosticLevel::Help.paint("= help:", self.color)
            );
        }
        out.push('\n');
        out
    }
    fn blue(&self, text: &str) -> String {
        if self.color {
            text.blue().bold().to_string()
        } else {
            text.into()
        }
    }
    pub fn render_summary(errors: usize, warnings: usize) {
        if errors > 0 {
            eprintln!(
                "error: aborting due to {errors} previous error(s); {warnings} warning(s) emitted"
            );
        } else if warnings > 0 {
            eprintln!("warning: {warnings} warning(s) emitted");
        }
    }
}

pub fn parse_diagnostic(message: &str, line: Option<usize>, column: Option<usize>) -> Diagnostic {
    let lower = message.to_lowercase();
    let (code, help) = if lower.contains("unterminated string") {
        (
            "E1002",
            Some("add a closing `\"` before the end of the line or file"),
        )
    } else if lower.contains("unterminated multiline comment") {
        ("E1003", Some("close the multiline comment with `*#`"))
    } else if lower.contains("numeric literal") {
        (
            "E1004",
            Some("use a valid finite number; integer literals must fit in signed 64-bit storage"),
        )
    } else if lower.contains("unexpected character") {
        (
            "E1001",
            Some("remove this character or replace it with a valid Ject token"),
        )
    } else if lower.contains("expected 'end'") || lower.contains("expected end") {
        ("E1103", Some("close the block with `end`"))
    } else if lower.contains("expected") {
        (
            "E1101",
            Some("check this token and the syntax immediately before it"),
        )
    } else if lower.contains("unexpected") {
        (
            "E1102",
            Some("remove this token or complete the surrounding expression"),
        )
    } else {
        ("E1199", None)
    };
    let mut d = Diagnostic::error(message.into()).with_code(code.into());
    if let (Some(l), Some(c)) = (line, column) {
        d = d.with_span(l, c, 1);
    }
    if let Some(help) = help {
        d = d.with_help(help.into());
    }
    d
}

pub fn runtime_diagnostic(message: &str) -> Diagnostic {
    let mut lines = message.lines();
    let message = lines.next().unwrap_or(message);
    let lower = message.to_lowercase();
    let (code, help) = if lower.contains("undefined variable") {
        (
            "E3001",
            Some("check the spelling or declare the name with `let` before using it"),
        )
    } else if lower.contains("division by zero") {
        (
            "E3002",
            Some("ensure the denominator is not zero before dividing"),
        )
    } else if lower.contains("integer overflow") {
        ("E3008", Some("keep integer results within -9223372036854775808..9223372036854775807 or use floating-point arithmetic"))
    } else if lower.contains("immutable binding") {
        (
            "E3007",
            Some("declare a mutable binding with `let` if this value must be reassigned"),
        )
    } else if message.starts_with("Cannot access field '") {
        (
            "E3009",
            Some("check the value before the dot. It must be a dictionary, struct, or module"),
        )
    } else if lower.contains("jgui::run") && lower.contains("window failed") {
        (
            "E3202",
            Some("run JGUI in a graphical desktop session and verify DISPLAY or WAYLAND_DISPLAY is available"),
        )
    } else if lower.contains("array index")
        || lower.contains("invalid index")
        || lower.contains("index out")
        || lower.contains("index must")
        || lower.contains("out of bounds")
    {
        ("E3003", Some("check the collection length and index value"))
    } else if lower.contains("argument") {
        (
            "E3004",
            Some("check the function signature and the number and types of arguments"),
        )
    } else if lower.contains("cannot call") || lower.contains("not callable") {
        (
            "E3005",
            Some("only functions, lambdas, and native functions can be called"),
        )
    } else if lower.contains("module") || lower.contains("import") || lower.contains("export") {
        (
            "E3101",
            Some("check the import path, package dependency, and exported name"),
        )
    } else if lower.contains("native") || lower.contains("abi") {
        (
            "E3201",
            Some("rebuild the native package and verify its Ject ABI version"),
        )
    } else if lower.contains("type") || lower.contains("operand") || lower.contains("expected") {
        ("E3006", Some("use values supported by this operation"))
    } else {
        ("E3999", None)
    };
    let parse_message = message.strip_prefix("Bootstrap parse error: ");
    let unlocated_check = message.strip_prefix("Bootstrap unlocated check error: ");
    let check_message = unlocated_check.or_else(|| message.strip_prefix("Bootstrap check error: "));
    let mut d = match parse_message {
        Some(message) => parse_diagnostic(message, None, None),
        None => match check_message {
            Some(message) => {
                let code = crate::linter::Linter::error_code(message);
                let diagnostic = Diagnostic::error(message.into()).with_code(code.into());
                if code == "E4102" {
                    diagnostic.with_help("check each path dependency in Ject.toml".into())
                } else if code == "E3101" {
                    diagnostic.with_help(
                        "check the import path, package dependency, and exported name".into(),
                    )
                } else if message.contains("immutable binding") {
                    diagnostic.with_help(
                        "declare a mutable binding with `let` if this value must be reassigned"
                            .into(),
                    )
                } else {
                    diagnostic
                }
            }
            None => Diagnostic::error(message.into()).with_code(code.into()),
        },
    };
    let mut check_help = None::<String>;
    for detail in lines {
        let detail = detail.trim();
        if let Some(chain) = detail
            .strip_prefix("note: import chain: ")
            .filter(|_| parse_message.is_some() || check_message.is_some())
        {
            d = d.with_note(format!("import chain: {chain}"));
            continue;
        }
        if unlocated_check.is_some() {
            continue;
        }
        if let Some(location) = detail.strip_prefix("-->") {
            let location = location.trim();
            let (location, width) = location
                .rsplit_once(" +")
                .and_then(|(location, width)| Some((location, width.parse::<usize>().ok()?)))
                .unwrap_or((location, 1));
            let mut parts = location.rsplitn(3, ':');
            if let (Some(column), Some(line)) = (parts.next(), parts.next()) {
                if let (Ok(line), Ok(column)) = (line.parse(), column.parse()) {
                    d = d.with_span(line, column, width);
                    if let Some(filename) = parts.next() {
                        d = d.with_filename(filename.to_string());
                    }
                }
            }
        } else if parse_message.is_some() || check_message.is_some() {
            if let Some(help) = detail
                .strip_prefix("help: ")
                .filter(|_| check_message.is_some())
            {
                check_help = Some(help.to_owned());
            } else if detail.starts_with("- ") {
                if let Some(help) = &mut check_help {
                    help.push_str("\n    ");
                    help.push_str(detail);
                }
            }
        } else {
            if let Some(frame) = detail.strip_prefix("at ") {
                d = d.with_note(format!("at {frame}"));
            }
        }
    }
    if let Some(help) = check_help {
        d = d.with_help(help);
    }
    if let Some(help) = help.filter(|_| parse_message.is_none() && check_message.is_none()) {
        d = d.with_help(help.into());
    }
    d
}

pub fn parse_lint_message(message: &str) -> Diagnostic {
    if let Some(m) = message.strip_prefix("error:") {
        Diagnostic::error(m.trim().into()).with_code("E2001".into())
    } else if let Some(m) = message.strip_prefix("warning:") {
        Diagnostic::warning(m.trim().into()).with_code("W2001".into())
    } else if message.contains("error") {
        Diagnostic::error(message.into()).with_code("E2099".into())
    } else {
        Diagnostic::warning(message.into()).with_code("W2099".into())
    }
}

const EXPLANATIONS: &[(&str, &str, &str)] = &[
    (
        "E3009",
        "Field access requires a dictionary, struct, or module",
        "In `value.name`, the value before the dot must support named fields.
             For example, `let person = {name: \"Ada\"}` allows `person.name`.
             If `value` is an array, select an element with an index before
             accessing a field on that element. In the REPL, use `:type value`
             to check what the binding holds.",
    ),
    (
        "E2001",
        "The checker rejected the source",
        "Read the diagnostic message for the specific reason. For example, if\n\
             `total` is undefined, declare it with `let total = 0` before using it,\n\
             or correct its spelling. In the REPL, :bindings lists the live names.",
    ),
    (
        "E3003",
        "Invalid collection index",
        "Array indices start at zero. For `let items = [10, 20]`, `items[1]`\n\
             returns 20, and `items[2]` is out of bounds. Check the index against\n\
             the collection's length before indexing.",
    ),
    (
        "E3101",
        "The module or export could not be resolved",
        "Check the relative path from the importing file, or from the starting\n\
             directory for interactive input. For a named import, check that the\n\
             module exports that name. For a package, check Ject.toml. In the\n\
             REPL, :imports lists known modules.",
    ),
    (
        "W2001",
        "The checker found a potential issue",
        "Read the warning message for the specific cause. If a local binding\n\
             is unused, remove it or prefix its name with an underscore. If a name\n\
             is already declared, check whether you meant to use the original\n\
             binding or give the new one a different name.",
    ),
    (
        "E1103",
        "A block is missing its closing keyword",
        "Close a function, conditional, or loop with `end`. If blocks are\n\
             nested, close the innermost block first. In the REPL, the continuation\n\
             prompt gives you a chance to finish the block before evaluation.",
    ),
    (
        "E3007",
        "Cannot reassign an immutable binding",
        "A binding declared with `const` cannot be reassigned. For example,\n\
             replace `const count = 0` with `let count = 0` if you intend to\n\
             update it later with `count = count + 1`.",
    ),
];

/// Codes with explanations available through the CLI and REPL.
pub fn explanation_codes() -> impl Iterator<Item = &'static str> {
    EXPLANATIONS.iter().map(|&(code, _, _)| code)
}

/// Return a longer explanation for a supported diagnostic code.
pub fn explain(code: &str) -> Option<String> {
    let &(code, title, explanation) = EXPLANATIONS
        .iter()
        .find(|entry| entry.0.eq_ignore_ascii_case(code))?;
    Some(format!("{code}: {title}\n\n{explanation}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn integer_overflow_has_a_specific_diagnostic() {
        let diagnostic = runtime_diagnostic("Integer overflow in +");
        assert_eq!(diagnostic.code.as_deref(), Some("E3008"));
        assert!(diagnostic.help.unwrap().contains("floating-point"));
    }

    #[test]
    fn renders_stable_rust_style_diagnostic() {
        let d = Diagnostic::error("unknown name `totla`".into())
            .with_code("E3001".into())
            .with_primary_label(SourceSpan::new(2, 7, 5), "not found in this scope")
            .with_note("names are case-sensitive")
            .with_help("did you mean `total`?".into());
        let out = DiagnosticRenderer::plain().render_to_string(
            &d,
            Some("main.ject"),
            Some("let total = 1\nprint totla\n"),
        );
        assert!(out.contains("error[E3001]: unknown name `totla`"));
        assert!(out.contains("--> main.ject:2:7"));
        assert!(out.contains("^^^^^ not found"));
        assert!(out.contains("= note:"));
        assert!(out.contains("= help:"));
    }
    #[test]
    fn aligns_diagnostic_markers_with_unicode_display_width() {
        let diagnostic = Diagnostic::error("unknown name".into()).with_span(1, 4, 2);
        let rendered =
            DiagnosticRenderer::plain().render_to_string(&diagnostic, None, Some("界e\u{301}名x"));
        assert!(rendered.contains("--> <input>:1:4"), "{rendered}");
        assert!(rendered.contains(" |    ^^^"), "{rendered}");
    }

    #[test]
    fn runtime_codes_are_specific() {
        assert_eq!(
            runtime_diagnostic("Undefined variable: x").code.as_deref(),
            Some("E3001")
        );
        assert_eq!(
            runtime_diagnostic("Division by zero").code.as_deref(),
            Some("E3002")
        );
        let immutable = runtime_diagnostic("Cannot assign through immutable binding 'answer'");
        assert_eq!(immutable.code.as_deref(), Some("E3007"));
        assert!(immutable.help.is_some());
        assert_eq!(
            runtime_diagnostic("jgui::run: window failed in index.crates.io")
                .code
                .as_deref(),
            Some("E3202")
        );
        let headless_jgui_error =
            runtime_diagnostic("jgui::dispatch: document has no widget with ID 'missing'");
        assert_eq!(headless_jgui_error.code.as_deref(), Some("E3999"));
        assert!(headless_jgui_error.help.is_none());
        assert_eq!(
            runtime_diagnostic("window failed to save").code.as_deref(),
            Some("E3999")
        );
        assert_eq!(
            runtime_diagnostic(
                "module './missing' not found as a package, path, or standard module"
            )
            .code
            .as_deref(),
            Some("E3101")
        );
    }

    #[test]
    fn runtime_stack_frames_render_as_notes() {
        let diagnostic = runtime_diagnostic("Undefined variable: x\n  at inner\n  at outer");
        assert_eq!(diagnostic.message, "Undefined variable: x");
        assert_eq!(diagnostic.notes, vec!["at inner", "at outer"]);
        let rendered = DiagnosticRenderer::plain().render_to_string(&diagnostic, None, None);
        assert!(rendered.contains("= note: at inner"));
        assert!(rendered.contains("= note: at outer"));
    }

    #[test]
    fn runtime_locations_render_source_spans() {
        let diagnostic = runtime_diagnostic("Undefined variable 'x'.\n  --> 2:7\n  at main");
        let rendered = DiagnosticRenderer::plain().render_to_string(
            &diagnostic,
            Some("main.ject"),
            Some("let x = 1\nprint missing\n"),
        );
        assert!(rendered.contains("--> main.ject:2:7"));
        assert!(rendered.contains("= note: at main"));
    }

    #[test]
    fn runtime_locations_accept_filenames() {
        let diagnostic = runtime_diagnostic("Division by zero\n  --> src/math.ject:8:14");
        assert_eq!(diagnostic.filename.as_deref(), Some("src/math.ject"));
        assert_eq!(diagnostic.line, Some(8));
        assert_eq!(diagnostic.column, Some(14));
    }
}
