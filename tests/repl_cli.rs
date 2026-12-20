use std::io::Write;
use std::process::{Command, Stdio};

// Rustyline may print fallback prompts for piped input with TERM=dumb.
fn output_lines(stdout: &str) -> impl Iterator<Item = &str> {
    stdout.lines().map(|mut line| {
        while let Some(rest) = line
            .strip_prefix(">> ")
            .or_else(|| line.strip_prefix(".. "))
        {
            line = rest;
        }
        line
    })
}

fn repl(source: &str) -> (String, String) {
    repl_in(source, std::path::Path::new(env!("CARGO_MANIFEST_DIR")))
}

fn repl_in(source: &str, cwd: &std::path::Path) -> (String, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ject"))
        .arg("repl")
        .current_dir(cwd)
        .env("JECT_REPL_HISTORY", "")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(source.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    (
        String::from_utf8(output.stdout)
            .unwrap()
            .replace("\r\n", "\n"),
        String::from_utf8(output.stderr)
            .unwrap()
            .replace("\r\n", "\n"),
    )
}

#[test]
fn repl_recovers_from_command_and_binding_typos() {
    let (out, err) = repl(concat!(
        "let total = 42\n",
        ":restor nowhere\n",
        ":help :exlpain\n",
        ":inspect toatl\n",
        "total\n",
    ));
    assert!(err.contains("Try :restore or :help restore."), "{err}");
    assert!(err.contains("Try :help explain."), "{err}");
    assert!(err.contains("Try :inspect total."), "{err}");
    assert!(output_lines(&out).any(|line| line == "42"), "{out}");
}

#[test]
fn targeted_help_explains_commands_without_dispatching_them() {
    let (out, err) = repl(concat!(
        "let keep = 42\n",
        ":help\n",
        ":help :restore\n",
        ":help reset\n",
        ":help keys\n",
        ":help nonsuch\n",
        "keep\n"
    ));
    assert!(err.contains("Unknown help topic"), "{err}");
    assert!(out.contains("Type :help COMMAND for examples"), "{out}");
    assert!(out.contains("Usage: :restore PATH"), "{out}");
    assert!(out.contains("may repeat side effects"), "{out}");
    assert!(out.contains("Usage: :reset"), "{out}");
    assert!(!out.contains("Session reset."), "{out}");
    assert!(out.contains("Ctrl+O / Alt+Enter add a line"), "{out}");
    assert!(output_lines(&out).any(|line| line == "42"), "{out}");
}

#[test]
fn multiline_is_parser_driven_and_definitions_are_persistent() {
    let (out, err) = repl("fn inc(x)\n\n# blank lines are legal\nreturn x+1\nend\ninc(41)\n1 +\n2\n(\n40+2\n)\n:type inc\nexit\n");
    assert!(err.is_empty(), "{err}");
    assert_eq!(out.matches("42\n").count(), 2, "{out}");
    assert!(out.contains("3\n"), "{out}");
    assert!(out.contains("inc: function"), "{out}");
}

#[test]
fn rejected_definitions_do_not_leak_into_lint_state() {
    let (out, err) =
        repl("let live = 42\nlet ghost = undefined_input\nghost\n:type ghost\nlive\n:reset\nlive\nexit\n");
    for name in ["undefined_input", "ghost", "live"] {
        assert!(
            err.contains(&format!("undefined variable `{name}`")),
            "{err}"
        );
    }
    assert!(err.contains("No binding named \"ghost\""), "{err}");
    assert!(
        out.contains("42\n") && out.contains("Session reset."),
        "{out}"
    );
}

#[test]
fn malformed_input_is_reported_without_consuming_the_next_command() {
    let (out, err) = repl("let =\n42\n@\n43\nexit\n");
    assert!(out.contains("42\n") && out.contains("43\n"), "{out}");
    assert!(
        err.contains("Expected identifier") && err.contains("Unexpected character"),
        "{err}"
    );
}

#[test]
fn runtime_error_preserves_prior_bindings_without_remembering_unreached_signatures() {
    let (out, err) = repl("fn f(x) return x end\nlet kept = 42; throw \"stop\"; fn f(x,y) return x end\nf(kept)\nexit\n");
    assert!(
        err.contains("Uncaught error") && !err.contains("missing required argument"),
        "{err}"
    );
    assert!(out.contains("42\n"), "{out}");
}

#[test]
fn inspection_resolves_live_members_without_evaluating_expressions() {
    let (out, err) = repl("import \"math\" as m\nlet cfg = {ui: {size: 42}}\n:inspect m.gcd\n:type cfg.ui.size\n:inspect cfg.ui.size\n:inspect m.gcd(10, 5)\n:inspect cfg.ui.unknown\n");
    assert!(out.contains("m.gcd: function = fn("), "{out}");
    assert!(out.contains("cfg.ui.size: integer = 42"), "{out}");
    assert!(err.contains("Use a binding or member name"), "{err}");
    assert!(err.contains("No binding or member matches"), "{err}");
}

#[test]
fn inspect_lists_typed_members_and_accepts_literal_selectors_only() {
    let (out, err) = repl(concat!(
        "let rows = [{name: \"Ada\", score: 42}]\n",
        "let info = {\"a.b\": rows}\n",
        ":inspect rows[0].name\n",
        ":type info[\"a.b\"][0].score\n",
        ":members rows[0]\n",
        ":members rows\n",
        ":bindings ro\n",
        ":inspect rows[1]\n",
        ":inspect rows[0+0]\n",
        ":inspect info[\"missing\"]\n",
    ));
    assert!(out.contains("rows[0].name: string = \"Ada\""), "{out}");
    assert!(out.contains("info[\"a.b\"][0].score: integer"), "{out}");
    assert!(
        out.contains("  \"name\": string\n  \"score\": integer"),
        "{out}"
    );
    assert!(out.contains("  [0]: dictionary"), "{out}");
    assert!(
        out.contains("rows: array") && !out.contains("info: dictionary"),
        "{out}"
    );
    assert!(
        err.contains("No binding or member matches \"rows[1]\""),
        "{err}"
    );
    assert!(err.contains("Use a binding or member name"), "{err}");
    assert!(
        err.contains("No binding or member matches \"info["),
        "{err}"
    );
}

struct Scratch(std::path::PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "ject repl journal {}-{id}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn import_discovery_works_from_a_project_subdirectory_without_loading_modules() {
    let root = Scratch::new();
    let app = root.0.join("app");
    let dep = root.0.join("dep");
    let nested = app.join("nested");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::create_dir(&dep).unwrap();
    std::fs::write(
        app.join("Ject.toml"),
        "[package]\nname = \"app\"\nentry = \"main.ject\"\n[dependencies]\nanswer-lib = { path = \"../dep\" }\n",
    )
    .unwrap();
    std::fs::write(app.join("main.ject"), "").unwrap();
    std::fs::write(
        dep.join("Ject.toml"),
        "[package]\nname = \"answer-lib\"\nentry = \"lib.ject\"\n",
    )
    .unwrap();
    std::fs::write(
        dep.join("lib.ject"),
        "print \"module loaded\"\nexport const answer = 42\n",
    )
    .unwrap();
    let (out, err) = repl_in(
        ":imports ans\n:imports ma\n:imports missing\n:reset\n:imports ans\nimport {answer} from \"answer-lib\"\nanswer\nexit\n",
        &nested,
    );
    assert!(err.is_empty(), "{err}");
    assert_eq!(out.matches("  import \"answer-lib\"\n").count(), 2, "{out}");
    assert!(out.contains("  import \"math\"\n"), "{out}");
    assert!(out.contains("No named imports match \"missing\"."), "{out}");
    assert_eq!(out.matches("module loaded\n").count(), 1, "{out}");
    assert!(
        output_lines(&out)
            .zip(output_lines(&out).skip(1))
            .any(|pair| pair == ("module loaded", "42")),
        "{out}"
    );
    let (outside, err) = repl_in(":imports ans\nexit\n", &root.0);
    assert!(err.is_empty(), "{err}");
    assert!(
        outside.contains("No named imports match \"ans\"."),
        "{outside}"
    );
}

#[test]
fn journal_replays_multiline_cells_and_ignores_truncated_final_record() {
    let root = Scratch::new();
    let (out, err) = repl_in(
        concat!(
            ":record \"my experiment.jrep\"\n",
            "# comment only\n",
            "let scale = 7\n",
            "fn apply(n)\n\nreturn scale * n\nend\n",
            "let bad = unknown_name\n",
            ":stop\nexit\n",
        ),
        &root.0,
    );
    assert!(out.contains("2 completed cells"), "{out}");
    assert!(err.contains("unknown_name"), "{err}");
    let file = root.0.join("my experiment.jrep");
    let recorded = std::fs::read_to_string(&file).unwrap();
    assert_eq!(recorded.lines().count(), 3, "{recorded}");
    assert!(!recorded.contains("unknown_name"), "{recorded}");
    let mut append = std::fs::OpenOptions::new()
        .append(true)
        .open(&file)
        .unwrap();
    append.write_all(b"\"incomplete \xc3").unwrap();
    drop(append);
    let (out, err) = repl_in(":restore my experiment.jrep\napply(6)\nexit\n", &root.0);
    assert!(
        err.contains("Ignoring an incomplete final journal entry"),
        "{err}"
    );
    assert!(
        out.contains("Restored 2 completed cells.") && out.contains("42\n"),
        "{out}"
    );
}

#[test]
fn journal_never_overwrites_and_validates_every_cell_before_running() {
    let root = Scratch::new();
    let file = root.0.join("owned.jrep");
    let original = concat!(
        "{\"format\":\"ject-repl\",\"version\":1}\n",
        "\"print(777)\"\n",
        "\"let =\"\n",
    );
    std::fs::write(&file, original).unwrap();
    let (out, err) = repl_in(":record owned.jrep\n:restore owned.jrep\nexit\n", &root.0);
    assert!(
        err.contains("Cannot record session") && err.contains("No cells ran."),
        "{err}"
    );
    assert!(!out.contains("777"), "{out}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), original);
    let (out, err) = repl_in(
        "let retained = 42\n:restore owned.jrep\nretained\nexit\n",
        &root.0,
    );
    assert!(
        err.contains("current session was not changed") && out.contains("42\n"),
        "{out}\n{err}"
    );
}

#[test]
fn runtime_error_stops_recording_before_the_session_can_diverge() {
    let root = Scratch::new();
    let (_, err) = repl_in(":record failure.jrep\nlet retained = 42\nthrow \"stop\"; let phantom = 99\nlet later = 1\nexit\n", &root.0);
    assert!(
        err.contains("Recording stopped after a runtime error"),
        "{err}"
    );
    let recorded = std::fs::read_to_string(root.0.join("failure.jrep")).unwrap();
    assert!(
        recorded.contains("retained")
            && !recorded.contains("phantom")
            && !recorded.contains("later"),
        "{recorded}"
    );
}

#[test]
fn check_uses_live_bindings_without_running_imports_or_changing_the_session() {
    let root = Scratch::new();
    std::fs::write(
        root.0.join("offset.ject"),
        "print \"module initialized\"\nexport const offset = 1\n",
    )
    .unwrap();
    std::fs::write(
        root.0.join("draft program.ject"),
        "import {offset} from \"./offset.ject\"\nlet proposed = tracked + offset\nprint proposed\n",
    )
    .unwrap();
    std::fs::write(root.0.join("bad.ject"), "let invalid = missing_name\n").unwrap();
    let (out, err) = repl_in(
        ":record check.jrep\nlet tracked = 41\n:check \"draft program.ject\"\n:check bad.ject\n:type proposed\n:history proposed\ntracked\n:stop\n:load \"draft program.ject\"\nexit\n",
        &root.0,
    );
    assert!(
        out.contains("Checked \"draft program.ject\". Nothing ran."),
        "{out}"
    );
    assert!(
        err.contains("bad.ject") && err.contains("missing_name"),
        "{err}"
    );
    assert!(err.contains("No binding named \"proposed\""), "{err}");
    assert!(out.contains("No matching history entries."), "{out}");
    assert!(
        out.contains("Recording stopped (2 completed cells)"),
        "{out}"
    );
    assert_eq!(out.matches("module initialized\n").count(), 1, "{out}");
    assert!(out.contains("module initialized\n42\n"), "{out}");
    let journal = std::fs::read_to_string(root.0.join("check.jrep")).unwrap();
    assert!(
        !journal.contains("proposed") && !journal.contains("missing_name"),
        "{journal}"
    );
}

#[test]
fn load_evaluates_in_live_scope_and_journal_keeps_a_copy_not_a_path() {
    let root = Scratch::new();
    let nested = root.0.join("examples");
    std::fs::create_dir(&nested).unwrap();
    let source = nested.join("starter file.ject");
    std::fs::write(root.0.join("maths.ject"), "export const offset = 2\n").unwrap();
    std::fs::write(
        &source,
        "import {offset} from \"./maths.ject\"\nfn answer() return factor + offset end\n",
    )
    .unwrap();
    let (out, err) = repl_in(
        ":record saved.jrep\nlet factor = 40\n:load \"examples/starter file.ject\"\n:history maths\nanswer()\n:stop\nexit\n",
        &root.0,
    );
    assert!(err.is_empty(), "{err}");
    assert!(
        out.contains("Loaded \"examples/starter file.ject\"."),
        "{out}"
    );
    assert!(out.contains("No matching history entries."), "{out}");
    assert!(out.contains("42\n"), "{out}");
    std::fs::remove_file(source).unwrap();
    let (out, err) = repl_in(":restore saved.jrep\nanswer()\nexit\n", &root.0);
    assert!(err.is_empty(), "{err}");
    assert!(out.contains("Restored 3 completed cells."), "{out}");
    assert_eq!(out.matches("42\n").count(), 2, "{out}");
}

#[test]
fn load_does_not_run_invalid_or_oversized_source() {
    let root = Scratch::new();
    std::fs::write(root.0.join("parse.ject"), "print 777\nlet =\n").unwrap();
    std::fs::write(root.0.join("lint.ject"), "print 888\nmissing_name\n").unwrap();
    std::fs::write(root.0.join("large.ject"), "#é".repeat(100_000)).unwrap();
    let (out, err) = repl_in(
        "let retained = 42\n:load parse.ject\n:load lint.ject\n:load large.ject\n:load .\nretained\nexit\n",
        &root.0,
    );
    assert!(
        err.contains("parse.ject") && err.contains("missing_name"),
        "{err}"
    );
    assert!(
        err.contains("source exceeds 256 KiB") && err.contains("regular source file"),
        "{err}"
    );
    assert!(!out.contains("777\n") && !out.contains("888\n"), "{out}");
    assert!(out.contains("42\n"), "{out}");
}

#[test]
fn show_previews_numbered_history_without_evaluating_it() {
    let (out, err) = repl(concat!(
        "fn visited()\n",
        "    print \"ran once\"\n",
        "\n",
        "end\n",
        "visited()\n",
        ":show 2\n",
        ":show 1\n",
        ":show 42\n",
        ":history ran once\n",
        "exit\n",
    ));
    assert!(
        out.contains("  1 | fn visited()\n  2 |     print \"ran once\"\n  3 | \n  4 | end\n"),
        "{out}"
    );
    assert_eq!(
        output_lines(&out)
            .filter(|&line| line == "ran once")
            .count(),
        1,
        "{out}"
    );
    assert!(err.contains("Usage: :show NUMBER"), "{err}");
    assert!(out.contains("   2  fn visited()"), "{out}");
}

#[test]
fn show_bounds_unicode_preview_and_escapes_bidi_controls() {
    let value = "é".repeat(9000);
    let (out, err) = repl(&format!(
        "let large = \"{value}\"\n:show 1\nlet bidi = \"a\u{202e}b\"\n:show 1\nexit\n"
    ));
    assert!(err.is_empty(), "{err}");
    assert!(out.contains("Preview truncated. Use :save 1 PATH"), "{out}");
    assert!(out.contains(r#"let bidi = "a\u{202e}b""#), "{out}");
    assert!(!out.contains(&value), "the long value was not truncated");
}

#[test]
fn save_exports_selected_multiline_cells_in_order_without_running_them() {
    let root = Scratch::new();
    let (out, err) = repl_in(
        concat!(
            "let factor = 7\n",
            "fn résultat(x)\n\n    return factor * x\nend\n",
            "print résultat(6)\n",
            "  let private = \"not exported\"\n",
            ":save 3,99,1 invalid.ject\n",
            ":save 3,2,1 \"résultat demo.ject\"\n",
            ":save 1 \"résultat demo.ject\"\n",
        ),
        &root.0,
    );
    assert_eq!(
        output_lines(&out).filter(|&line| line == "42").count(),
        1,
        "{out}"
    );
    assert!(out.contains("Saved 3 cells"), "{out}");
    assert!(err.contains("invalid history number"), "{err}");
    assert!(err.contains("already exists"), "{err}");
    assert!(!root.0.join("invalid.ject").exists());
    let saved = root.0.join("résultat demo.ject");
    assert_eq!(
        std::fs::read_to_string(&saved).unwrap(),
        concat!(
            "let factor = 7\n\n",
            "fn résultat(x)\n\n    return factor * x\nend\n\n",
            "print résultat(6)\n",
        )
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(saved.metadata().unwrap().permissions().mode() & 0o077, 0);
    }
    let script = Command::new(env!("CARGO_BIN_EXE_ject"))
        .arg(&saved)
        .current_dir(&root.0)
        .output()
        .unwrap();
    assert!(script.status.success(), "{:?}", script.stderr);
    assert_eq!(String::from_utf8_lossy(&script.stdout).trim(), "42");
}

#[test]
fn evaluation_displays_actionable_warnings_without_rejecting_the_cell() {
    let (out, err) = repl(concat!(
        "fn answer()\n",
        "    let spare = 0\n",
        "    return 42\n",
        "end\n",
        "answer()\n",
        "exit\n",
    ));
    assert!(err.contains("unused variable `spare`"), "{err}");
    assert!(err.contains("prefix its name"), "{err}");
    assert!(err.contains("^^^^^"), "{err}");
    assert!(output_lines(&out).any(|line| line == "42"), "{out}");
}

#[test]
fn load_reports_checker_errors_at_the_source_path() {
    let root = Scratch::new();
    std::fs::write(root.0.join("broken.ject"), "# first line\nmissing_name\n").unwrap();

    let (_, err) = repl_in(":load broken.ject\nexit\n", &root.0);

    assert!(err.contains("\"broken.ject\":2:"), "{err}");
    assert!(err.contains("missing_name"), "{err}");
}

#[test]
fn explain_describes_codes_without_changing_live_bindings() {
    let (out, err) = repl(concat!(
        "let total = 42\n",
        ":help explain\n",
        ":explain e2001\n",
        ":explain W2001\n",
        ":explain NOT_A_CODE\n",
        "total\n",
        "exit\n",
    ));
    assert!(out.contains("Usage: :explain CODE"), "{out}");
    assert!(
        out.contains("E2001: The checker rejected the source"),
        "{out}"
    );
    assert!(
        out.contains("W2001: The checker found a potential issue"),
        "{out}"
    );
    assert!(err.contains("No REPL explanation available"), "{err}");
    assert!(output_lines(&out).any(|line| line == "42"), "{out}");
}

#[test]
fn assignments_keep_live_mutability_when_a_cell_shadows_builtins() {
    let (out, err) = repl(concat!(
        "let inf = 1\n",
        "inf = 42\n",
        "inf\n",
        "let len = 2\n",
        "len = 43\n",
        "len\n",
        "exit\n",
    ));
    assert!(!err.contains("error["), "{err}");
    assert!(err.contains("warning[W2001]: variable `len`"), "{err}");
    assert!(output_lines(&out).any(|line| line == "42"), "{out}");
    assert!(output_lines(&out).any(|line| line == "43"), "{out}");
}

#[test]
fn typo_suggestions_appear_after_the_source_excerpt() {
    let (_, err) = repl("let name = 1\nnaem\nexit\n");
    let heading = err.find("undefined variable `naem`").unwrap();
    let source = err.find("| naem").unwrap();
    let help = err.find("= help: did you mean `name`?").unwrap();
    assert!(heading < source && source < help, "{err}");
    assert!(err[source..help].contains("| ^^^^"), "{err}");
}

#[test]
fn typo_suggestions_prefer_case_only_corrections_to_partial_builtin_names() {
    let (_, err) = repl("let fileName = 1\nFilename\nexit\n");
    assert!(err.contains("= help: did you mean `fileName`?"), "{err}");
}

#[test]
fn field_access_failure_has_a_specific_explanation() {
    let (out, err) = repl(concat!(
        "fn get_field(x) return x.nope end\n",
        "get_field(5)\n",
        ":explain E3009\n",
    ));
    assert!(
        err.contains("error[E3009]: Cannot access field 'nope' on integer"),
        "{err}"
    );
    assert!(err.contains("check the value before the dot"), "{err}");
    assert!(
        out.contains("E3009: Field access requires a dictionary, struct, or module"),
        "{out}"
    );
}

#[test]
fn runtime_error_shows_source_from_the_defining_cell() {
    let (_, err) = repl(
        "fn fail(x)\n    return x.nope\nend\nfn outer(x)\n    return fail(x)\nend\nouter(5)\n",
    );
    assert!(err.contains("<cell 1>:2:12"), "{err}");
    assert!(err.contains("return x.nope"), "{err}");
    assert!(err.contains("^^^^^^"), "{err}");
    let inner = err.find("at fail").unwrap();
    let inner_call = err.find("called from <cell 2>:2:12").unwrap();
    let outer = err.find("at outer").unwrap();
    let outer_call = err.find("called from <cell 3>:1:1").unwrap();
    assert!(
        inner < inner_call && inner_call < outer && outer < outer_call,
        "{err}"
    );
}

#[test]
fn frames_can_be_revisited_until_a_successful_cell() {
    let (out, _) = repl(concat!(
        "fn explode(x) return x.nope end\n",
        "explode(5)\n",
        ":frames\n",
        "41 + 1\n",
        ":frames\n",
    ));
    let frame = out.find("at explode").unwrap();
    let call = out.find("called from <cell 2>:1:1").unwrap();
    let empty = out.find("No runtime call stack is available.").unwrap();
    assert!(frame < call && call < empty, "{out}");
}

#[test]
fn locals_show_the_innermost_failed_named_call() {
    let (out, _) = repl(concat!(
        "fn explode(x) return x.nope end\n",
        "fn outer(y) return explode(y) end\n",
        "outer(5)\n",
        ":locals\n",
        ":forget\n",
        ":locals\n",
    ));
    assert!(out.contains("x: integer = 5"), "{out}");
    assert!(!out.contains("y: integer"), "{out}");
    assert!(
        out.contains("No failed call locals are available."),
        "{out}"
    );
}

#[test]
fn frame_selects_outer_call_locals() {
    let (out, err) = repl(concat!(
        "fn explode(x) return x.nope end\n",
        "fn outer(y) return explode(y + 1) end\n",
        "outer(5)\n",
        ":frames\n",
        ":locals\n",
        ":frame 2\n",
        ":locals\n",
        ":frame 0\n",
    ));
    assert!(out.contains("* 1  explode"), "{out}");
    assert!(out.contains("  2  outer"), "{out}");
    assert!(out.contains("x: integer = 6"), "{out}");
    assert!(out.contains("Selected frame 2 (outer)"), "{out}");
    assert!(out.contains("y: integer = 5"), "{out}");
    assert!(err.contains("No such saved frame"), "{err}");
}
