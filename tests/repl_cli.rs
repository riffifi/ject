use std::io::Write;
use std::process::{Command, Stdio};

fn repl(source: &str) -> (String, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ject"))
        .arg("repl")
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
