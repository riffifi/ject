#[cfg(test)]
mod tests {
    use crate::lexer::Lexer;
    use crate::linter::Linter;
    use crate::parser::Parser;
    use std::fs;

    fn lint(input: &str) -> (Vec<String>, Vec<String>) {
        lint_at(input, None)
    }

    fn lint_at(input: &str, source_path: Option<&std::path::Path>) -> (Vec<String>, Vec<String>) {
        let mut lexer = Lexer::new(input);
        let located_tokens = lexer.tokenize_with_positions();
        let tokens: Vec<_> = located_tokens.into_iter().map(|lt| lt.token).collect();
        let mut parser = Parser::new_simple(tokens);
        let statements = parser.parse().unwrap();

        let mut linter = Linter::new();
        if let Some(path) = source_path {
            linter = linter.with_source_path(path);
        }
        let (diagnostics, _) = linter.lint(&statements);

        let errors: Vec<String> = diagnostics
            .iter()
            .filter(|d| d.level == crate::diagnostic::DiagnosticLevel::Error)
            .map(|d| match &d.help {
                Some(help) => format!("{}\n{help}", d.message),
                None => d.message.clone(),
            })
            .collect();

        let warnings: Vec<String> = diagnostics
            .iter()
            .filter(|d| d.level == crate::diagnostic::DiagnosticLevel::Warning)
            .map(|d| d.message.clone())
            .collect();

        (errors, warnings)
    }

    #[test]
    fn relative_import_signatures_resolve_from_the_source_file() {
        let root = std::env::temp_dir().join(format!(
            "ject-linter-relative-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        fs::create_dir_all(&root).unwrap();
        let main = root.join("main.ject");
        fs::write(
            root.join("helper.ject"),
            "export fn combine(left, right)\nend\n",
        )
        .unwrap();
        let source = "import \"./helper\" as helper\nhelper.combine(1)";
        fs::write(&main, source).unwrap();
        let mut lexer = Lexer::new(source);
        let tokens = lexer
            .tokenize_with_positions()
            .into_iter()
            .map(|token| token.token)
            .collect();
        let statements = Parser::new_simple(tokens).parse().unwrap();
        let mut linter = Linter::new().with_source_path(&main);
        let (diagnostics, _) = linter.lint(&statements);

        assert!(diagnostics.iter().any(|diagnostic| {
            diagnostic
                .message
                .contains("missing required argument `right`")
        }));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn missing_module_is_an_import_error() {
        let source = "import \"./definitely_missing\" as missing";
        let mut lexer = Lexer::new(source);
        let positioned = lexer.tokenize_with_positions();
        let tokens = positioned.iter().map(|token| token.token.clone()).collect();
        let statements = Parser::new_simple(tokens).parse().unwrap();
        let mut linter = Linter::new().with_tokens_and_source(
            positioned
                .into_iter()
                .map(|token| (token.token, token.position))
                .collect(),
            source.into(),
        );
        let (diagnostics, has_errors) = linter.lint(&statements);

        assert!(has_errors);
        assert!(diagnostics.iter().any(|diagnostic| {
            diagnostic.code.as_deref() == Some("E3101")
                && diagnostic
                    .message
                    .contains("module './definitely_missing' not found")
                && diagnostic.line == Some(1)
        }));
    }

    #[test]
    fn missing_selective_export_is_an_import_error() {
        let root = std::env::temp_dir().join(format!(
            "ject-linter-export-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("helper.ject"), "export present = 1").unwrap();
        let main = root.join("main.ject");
        let source = "import {absent} from \"./helper\"\nprint absent";
        fs::write(&main, source).unwrap();
        let mut lexer = Lexer::new(source);
        let positioned = lexer.tokenize_with_positions();
        let tokens = positioned.iter().map(|token| token.token.clone()).collect();
        let statements = Parser::new_simple(tokens).parse().unwrap();
        let mut linter = Linter::new()
            .with_tokens_and_source(
                positioned
                    .into_iter()
                    .map(|token| (token.token, token.position))
                    .collect(),
                source.into(),
            )
            .with_source_path(&main);
        let (diagnostics, has_errors) = linter.lint(&statements);

        assert!(has_errors);
        assert!(diagnostics.iter().any(|diagnostic| {
            diagnostic.code.as_deref() == Some("E3101")
                && diagnostic.message.contains("does not export 'absent'")
        }));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn private_native_backend_is_not_treated_as_a_source_module() {
        let (errors, warnings) = lint(
            "import {window, run} from \"@native/jgui\"\nexport fn app()\n    return window(\"Demo\")\nend",
        );
        assert!(errors.is_empty(), "unexpected errors: {errors:?}");
        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
    }

    #[test]
    fn module_functions_are_not_implicit_globals() {
        let (errors, _) = lint("gcd(6, 3)");
        assert!(
            errors
                .iter()
                .any(|error| error.contains("undefined variable `gcd`")),
            "unexpected errors: {errors:?}"
        );

        let (errors, _) = lint("print sin(0)");
        assert!(
            errors.is_empty(),
            "CorLib function was rejected: {errors:?}"
        );
    }

    // ========== Unused Variable Tests ==========

    #[test]
    fn test_unused_variable_warning() {
        let (_, warnings) = lint("let x = 42");
        assert!(warnings
            .iter()
            .any(|w| w.contains("unused") && w.contains("x")));
    }

    #[test]
    fn binding_warnings_point_to_the_declaration_that_caused_them() {
        let source = "let value = 1\nif true then\n    let value = 2\nend\n";
        let mut lexer = Lexer::new(source);
        let tokens = lexer
            .tokenize_with_positions()
            .into_iter()
            .map(|token| (token.token, token.position))
            .collect::<Vec<_>>();
        let statements = Parser::new(tokens.clone()).parse().unwrap();
        let (diagnostics, _) = Linter::new()
            .with_tokens_and_source(tokens, source.into())
            .lint(&statements);
        let mut lines = diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.message == "unused variable `value`")
            .map(|diagnostic| diagnostic.line.unwrap())
            .collect::<Vec<_>>();
        lines.sort_unstable();
        assert_eq!(lines, vec![1, 3]);

        let source = "let value = 1\nlet value = 2\n";
        let mut lexer = Lexer::new(source);
        let tokens = lexer
            .tokenize_with_positions()
            .into_iter()
            .map(|token| (token.token, token.position))
            .collect::<Vec<_>>();
        let statements = Parser::new(tokens.clone()).parse().unwrap();
        let (diagnostics, _) = Linter::new()
            .with_tokens_and_source(tokens, source.into())
            .lint(&statements);
        assert!(diagnostics.iter().any(|diagnostic| {
            diagnostic.message.contains("already declared") && diagnostic.line == Some(2)
        }));
        assert!(diagnostics.iter().any(|diagnostic| {
            diagnostic.message == "unused variable `value`" && diagnostic.line == Some(2)
        }));
    }

    #[test]
    fn test_exported_api_is_not_reported_unused() {
        let (errors, warnings) = lint(
            r#"
export VERSION = "1.0.0"
export DISPLAY_VERSION = VERSION
export fn greet(name)
    return "Hello, $name from " + DISPLAY_VERSION
end
"#,
        );
        assert!(errors.is_empty(), "unexpected errors: {errors:?}");
        assert!(
            warnings.is_empty(),
            "exported API was considered unused: {warnings:?}"
        );
    }

    #[test]
    fn test_used_variable_no_warning() {
        let (_, warnings) = lint(
            r#"
let x = 42
print x
"#,
        );
        assert!(!warnings
            .iter()
            .any(|w| w.contains("unused") && w.contains("x")));
    }

    #[test]
    fn constants_are_checked_for_use_and_assignment() {
        let (errors, warnings) = lint("const answer = 42\nprint answer");
        assert!(errors.is_empty(), "unexpected errors: {errors:?}");
        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");

        for source in [
            "const answer = 42\nanswer = 43",
            "const values = [1]\nvalues[0] = 2",
            "const answer = 42\nanswer++",
        ] {
            let (errors, _) = lint(source);
            assert!(
                errors
                    .iter()
                    .any(|error| error.contains("immutable binding")),
                "{source}: {errors:?}"
            );
        }
    }

    #[test]
    fn redeclaration_updates_binding_mutability() {
        let (errors, warnings) = lint("const value = 1\nlet value = 2\nvalue = 3");
        assert!(errors.is_empty(), "unexpected errors: {errors:?}");
        assert!(warnings
            .iter()
            .any(|warning| warning.contains("already declared")));

        let (errors, warnings) = lint("let value = 1\nconst value = 2\nvalue = 3");
        assert!(errors
            .iter()
            .any(|error| error.contains("immutable binding")));
        assert!(warnings
            .iter()
            .any(|warning| warning.contains("already declared")));
    }

    #[test]
    fn test_underscore_variable_no_warning() {
        let (_, warnings) = lint(
            r#"
let _unused = 42
"#,
        );
        // Variables starting with _ should not trigger warnings
        assert!(!warnings.iter().any(|w| w.contains("unused")));
    }

    #[test]
    fn test_multiple_unused_variables() {
        let (_, warnings) = lint(
            r#"
let x = 1
let y = 2
let z = 3
print x
"#,
        );
        // y and z should trigger warnings
        assert!(warnings
            .iter()
            .any(|w| w.contains("unused") && w.contains("y")));
        assert!(warnings
            .iter()
            .any(|w| w.contains("unused") && w.contains("z")));
    }

    // ========== Undefined Variable Tests ==========

    #[test]
    fn test_undefined_variable_error() {
        let (errors, _) = lint("print undefined_var");
        assert!(errors
            .iter()
            .any(|e| e.contains("undefined") || e.contains("undeclared")));
    }

    #[test]
    fn test_undefined_variable_in_expression() {
        let (errors, _) = lint("let y = x + 1");
        assert!(errors
            .iter()
            .any(|e| e.contains("undefined") || e.contains("undeclared")));
    }

    #[test]
    fn test_undefined_function_call() {
        let (errors, _) = lint("undefined_fn()");
        assert!(errors
            .iter()
            .any(|e| e.contains("undefined") || e.contains("undeclared")));
    }

    #[test]
    fn test_defined_variable_no_error() {
        let (errors, _) = lint(
            r#"
let x = 42
print x
"#,
        );
        assert!(!errors.iter().any(|e| e.contains("undefined")));
    }

    #[test]
    fn test_defined_function_no_error() {
        let (errors, _) = lint(
            r#"
fn test()
    print "hello"
end
test()
"#,
        );
        assert!(!errors.iter().any(|e| e.contains("undefined")));
    }

    // ========== Variable Shadowing Tests ==========

    #[test]
    fn test_variable_shadowing_warning() {
        let (_, warnings) = lint(
            r#"
let x = 10
let x = 20
"#,
        );
        assert!(warnings
            .iter()
            .any(|w| w.contains("already declared") || w.contains("shadow")));
    }

    #[test]
    fn test_function_redeclaration_warning() {
        let (_, warnings) = lint(
            r#"
fn test()
    print "first"
end

fn test()
    print "second"
end
"#,
        );
        assert!(warnings.iter().any(|w| w.contains("already defined")));
    }

    #[test]
    fn exported_function_may_share_a_builtin_name() {
        let (errors, warnings) = lint(
            r#"
export fn sum(values)
    return values
end
"#,
        );
        assert!(errors.is_empty());
        assert!(!warnings
            .iter()
            .any(|warning| warning.contains("already defined")));
    }

    // ========== Scope Tests ==========

    #[test]
    fn test_function_scope() {
        let (errors, _) = lint(
            r#"
fn test()
    let x = 42
end
print x
"#,
        );
        // x should be undefined outside function
        assert!(errors
            .iter()
            .any(|e| e.contains("undefined") || e.contains("undeclared")));
    }

    #[test]
    fn test_if_scope() {
        let (errors, _) = lint(
            r#"
if true then
    let x = 42
    print x
end
"#,
        );
        // x should be accessible within if block
        assert!(!errors.iter().any(|e| e.contains("undefined")));
    }

    #[test]
    fn test_for_loop_scope() {
        let (errors, _) = lint(
            r#"
for i in 1..10 do
    print i
end
"#,
        );
        // i should be accessible within loop
        assert!(!errors.iter().any(|e| e.contains("undefined")));
    }

    #[test]
    fn loop_variable_used_in_arithmetic_is_not_unused() {
        let (errors, warnings) = lint(
            "export fn series(x)\n    let total = 0\n    for i in 1..30 do\n        total = total + x * (2 * i - 1) / (2 * i + 1)\n    end\n    return total\nend",
        );
        assert!(errors.is_empty(), "{errors:?}");
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[test]
    fn math_stdlib_has_no_unused_bindings() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("stdlib/math.ject");
        let (errors, warnings) = lint_at(include_str!("../../stdlib/math.ject"), Some(&path));
        assert!(errors.is_empty(), "{errors:?}");
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[test]
    fn every_standard_module_passes_the_checker_as_its_real_file() {
        for name in [
            "math",
            "array",
            "string",
            "io",
            "http",
            "json",
            "system",
            "datetime",
            "util",
            "collections",
            "color",
            "table",
        ] {
            let source = crate::stdlib::embedded_stdlib_module_source(name).unwrap();
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("stdlib")
                .join(format!("{name}.ject"));
            let (errors, warnings) = lint_at(source, Some(&path));
            assert!(errors.is_empty(), "{name}: {errors:?}");
            assert!(warnings.is_empty(), "{name}: {warnings:?}");
        }
    }

    #[test]
    fn test_nested_scope_access() {
        let (errors, _) = lint(
            r#"
let outer = 10
fn test()
    print outer
end
test()
"#,
        );
        // Should be able to access outer scope
        assert!(!errors.iter().any(|e| e.contains("undefined")));
    }

    // ========== Assignment Tests ==========

    #[test]
    fn test_assignment_to_undeclared() {
        let (errors, _) = lint("x = 42");
        assert!(errors
            .iter()
            .any(|e| e.contains("undeclared") || e.contains("assign")));
    }

    #[test]
    fn test_assignment_to_declared() {
        let (errors, _) = lint(
            r#"
let x = 10
x = 42
"#,
        );
        assert!(!errors.iter().any(|e| e.contains("undeclared")));
    }

    // ========== Return Statement Tests ==========

    #[test]
    fn test_return_outside_function() {
        let (errors, _) = lint("return 42");
        assert!(errors
            .iter()
            .any(|e| e.contains("return") && e.contains("outside")));
    }

    #[test]
    fn return_outside_function_points_to_each_return_keyword() {
        let source = "fn valid()\n    return 1\nend\nreturn 2\nreturn\n";
        let mut lexer = Lexer::new(source);
        let tokens = lexer
            .tokenize_with_positions()
            .into_iter()
            .map(|token| (token.token, token.position))
            .collect::<Vec<_>>();
        let statements = Parser::new(tokens.clone()).parse().unwrap();
        let (diagnostics, _) = Linter::new()
            .with_tokens_and_source(tokens, source.into())
            .lint(&statements);
        let lines = diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.message == "`return` outside of function")
            .map(|diagnostic| diagnostic.line)
            .collect::<Vec<_>>();
        assert_eq!(lines, vec![Some(4), Some(5)]);
    }

    #[test]
    fn test_return_inside_function() {
        let (errors, _) = lint(
            r#"
fn test()
    return 42
end
"#,
        );
        assert!(!errors.iter().any(|e| e.contains("outside")));
    }

    #[test]
    fn test_return_inside_if_in_function() {
        let (errors, _) = lint(
            r#"
fn test()
    if true then
        return 42
    end
end
"#,
        );
        assert!(!errors.iter().any(|e| e.contains("outside")));
    }

    // ========== Built-in Function Tests ==========

    #[test]
    fn test_builtin_function_no_error() {
        let (errors, _) = lint(
            r#"
print abs(-42)
print sqrt(16)
print len([1, 2, 3])
print upper("hello")
"#,
        );
        assert!(!errors.iter().any(|e| e.contains("undefined")));
    }

    #[test]
    fn core_functions_are_known_immutable_bindings() {
        let (errors, _) = lint("len = 3");
        assert!(
            errors
                .iter()
                .any(|error| error.contains("immutable binding `len`")),
            "unexpected errors: {errors:?}"
        );
        assert!(
            !errors.iter().any(|error| error.contains("undeclared")),
            "built-in should be a known binding: {errors:?}"
        );

        let (errors, _) = lint("let measure = len\nprint measure([1, 2])");
        assert!(errors.is_empty(), "unexpected errors: {errors:?}");
    }

    #[test]
    fn math_constants_require_an_import() {
        let (missing, _) = lint("print PI\nprint E");
        assert!(missing.iter().any(|error| error.contains("PI")));
        assert!(missing.iter().any(|error| error.contains("E")));

        let (errors, _) = lint(
            r#"
import {PI, E} from "math"
print PI
print E
"#,
        );
        assert!(!errors.iter().any(|e| e.contains("undefined")));
    }

    #[test]
    fn imported_math_constants_are_immutable() {
        let (errors, _) = lint("import {PI} from \"math\"\nPI = 3");
        assert!(errors
            .iter()
            .any(|error| error.contains("immutable binding")));
    }

    #[test]
    fn exported_math_constants_do_not_redeclare_core_bindings() {
        let (errors, warnings) = lint("export const PI = 3.14\nexport const E = 2.71");
        assert!(errors.is_empty(), "{errors:?}");
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[test]
    fn special_float_constants_are_known_and_immutable() {
        let (errors, warnings) = lint("assert(inf > 1)\nassert(nan != nan)");
        assert!(errors.is_empty(), "{errors:?}");
        assert!(warnings.is_empty(), "{warnings:?}");

        for source in ["inf = 3", "nan = 2"] {
            let (errors, _) = lint(source);
            assert!(
                errors
                    .iter()
                    .any(|error| error.contains("immutable binding")),
                "{source}: {errors:?}"
            );
        }
    }

    // ========== Import Tests ==========

    #[test]
    fn test_imported_variable_no_error() {
        let (errors, _) = lint(
            r#"
import {PHI} from "math"
print PHI
"#,
        );
        assert!(errors.is_empty(), "unexpected errors: {errors:?}");
    }

    #[test]
    fn unaliased_import_does_not_warn_for_every_available_export() {
        let (errors, warnings) = lint(
            r#"
import "math"
print PI
"#,
        );
        assert!(errors.is_empty(), "unexpected errors: {errors:?}");
        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
    }

    #[test]
    fn imported_names_cannot_be_reassigned() {
        for source in [
            "import \"math\" as math\nmath = 1",
            "import {PHI} from \"math\"\nPHI = 1",
        ] {
            let (errors, _) = lint(source);
            assert!(
                errors
                    .iter()
                    .any(|error| error.contains("immutable binding")),
                "{source}: {errors:?}"
            );
        }
    }

    // ========== Complex Programs ==========

    #[test]
    fn test_complex_program_no_errors() {
        let (errors, _) = lint(
            r#"
struct Point { x, y }

fn distance(p1, p2)
    let dx = p2.x - p1.x
    let dy = p2.y - p1.y
    return sqrt(dx * dx + dy * dy)
end

let origin = new Point { x: 0, y: 0 }
let point = new Point { x: 3, y: 4 }
let dist = distance(origin, point)
print "Distance: " + dist
"#,
        );
        // Should have no errors (might have unused warnings)
        assert!(!errors.iter().any(|e| e.contains("undefined")));
    }

    #[test]
    fn test_program_with_multiple_issues() {
        let (errors, warnings) = lint(
            r#"
let x = 10
let y = 20
let z = undefined_var

fn test()
    return return_value
end

return 42
"#,
        );
        // Should have multiple errors
        assert!(!errors.is_empty());
        // Should have unused variable warnings
        assert!(!warnings.is_empty());
    }

    // ========== Edge Cases ==========

    #[test]
    fn test_empty_program() {
        let (errors, warnings) = lint("");
        assert!(errors.is_empty());
        assert!(warnings.is_empty());
    }

    #[test]
    fn test_comments_only() {
        let (errors, warnings) = lint("# Just a comment");
        assert!(errors.is_empty());
        assert!(warnings.is_empty());
    }

    #[test]
    fn test_lambda_parameters() {
        let (errors, _) = lint(
            r#"
let add = lambda(a, b) -> a + b
print add(2, 3)
"#,
        );
        // Lambda parameters should be recognized
        assert!(!errors.iter().any(|e| e.contains("undefined")));
    }

    #[test]
    fn test_function_parameters() {
        let (errors, _) = lint(
            r#"
fn greet(name)
    print "Hello, " + name
end
greet("World")
"#,
        );
        // Function parameters should be recognized
        assert!(!errors.iter().any(|e| e.contains("undefined")));
    }

    #[test]
    fn test_function_default_parameters() {
        let (errors, _) = lint(
            r#"
fn greet(name="World")
    print "Hello, " + name
end
greet()
"#,
        );
        // Default parameters should be handled
        assert!(!errors.iter().any(|e| e.contains("undefined")));
    }

    #[test]
    fn test_selective_import_preserves_function_signature() {
        let (errors, _) = lint(
            r#"
import {clamp} from "math"
clamp(10)
"#,
        );
        assert!(errors
            .iter()
            .any(|error| error.contains("missing required argument `min_val`")));
    }

    #[test]
    fn test_module_alias_call_uses_exported_signature() {
        let (errors, _) = lint(
            r#"
import "math" as math
math.clamp(10)
"#,
        );
        assert!(errors
            .iter()
            .any(|error| error.contains("missing required argument `min_val`")));
    }

    #[test]
    fn test_match_expression() {
        let (errors, _) = lint(
            r#"
let x = 2
match x
    1 -> print "one"
    2 -> print "two"
    _ -> print "other"
end
"#,
        );
        assert!(!errors.iter().any(|e| e.contains("undefined")));
    }

    #[test]
    fn match_guard_resolves_its_pattern_binding() {
        let (errors, _) =
            lint("let value = 2\nmatch value\n    n when n > 0 -> n\n    _ -> 0\nend");
        assert!(errors.is_empty(), "unexpected errors: {errors:?}");
    }

    #[test]
    fn test_try_catch() {
        let (errors, _) = lint(
            r#"
try
    risky_operation()
catch err
    print err
end
"#,
        );
        // err should be recognized in catch block
        // risky_operation will be undefined though
        assert!(errors.iter().any(|e| e.contains("undefined")));
    }

    #[test]
    fn test_array_comprehension_like() {
        let (errors, _) = lint(
            r#"
let numbers = [1, 2, 3, 4, 5]
let doubled = map(numbers, lambda(n) -> n * 2)
print doubled
"#,
        );
        assert!(!errors.iter().any(|e| e.contains("undefined")));
    }

    #[test]
    fn test_list_comprehension_variable_usage_no_false_unused() {
        let (errors, warnings) = lint(
            r#"
let arr = [i for i in 1..101]
let new_arr = [elem for elem in arr if elem % 2 == 1]
print new_arr
"#,
        );
        assert!(!errors.iter().any(|e| e.contains("undefined")));
        assert!(!warnings.iter().any(|w| w.contains("unused variable `arr`")));
    }

    #[test]
    fn test_recursive_function() {
        let (errors, _) = lint(
            r#"
fn factorial(n)
    if n <= 1 then
        return 1
    else
        return n * factorial(n - 1)
    end
end
print factorial(5)
"#,
        );
        // factorial should be recognized as defined
        assert!(!errors.iter().any(|e| e.contains("undefined")));
    }

    #[test]
    fn test_mutual_recursion() {
        let (errors, _) = lint(
            r#"
fn is_even(n)
    if n == 0 then
        return true
    else
        return is_odd(n - 1)
    end
end

fn is_odd(n)
    if n == 0 then
        return false
    else
        return is_even(n - 1)
    end
end

print is_even(10)
"#,
        );
        assert!(
            errors.is_empty(),
            "mutual recursion should lint: {errors:?}"
        );
    }

    #[test]
    fn forward_function_calls_use_the_declared_signature() {
        let (errors, _) = lint(
            r#"
fn first()
    return later(1)
end

fn later(left, right)
    return left + right
end
"#,
        );
        assert!(errors
            .iter()
            .any(|error| error.contains("missing required argument `right`")));
    }

    #[test]
    fn exported_functions_can_refer_to_later_exports() {
        let (errors, _) = lint(
            r#"
export fn odd(n)
    if n == 0 then return false end
    return even(n - 1)
end

export fn even(n)
    if n == 0 then return true end
    return odd(n - 1)
end
"#,
        );
        assert!(
            errors.is_empty(),
            "export recursion should lint: {errors:?}"
        );
    }

    // ========== Suggestion Tests ==========

    #[test]
    fn test_similar_variable_suggestion() {
        let (errors, _) = lint(
            r#"
let my_variable = 42
print my_variabl
"#,
        );
        // Should suggest my_variable
        assert!(errors
            .iter()
            .any(|e| e.contains("my_variable") || e.contains("similar")));
    }

    #[test]
    fn unique_name_suggestion_includes_a_positioned_edit() {
        let source = "let count_total = 42\ncount_totla + 1";
        let tokens: Vec<_> = Lexer::new(source)
            .tokenize_with_positions()
            .into_iter()
            .map(|token| (token.token, token.position))
            .collect();
        let statements = Parser::new(tokens.clone()).parse().unwrap();
        let (diagnostics, _) = Linter::new()
            .with_tokens_and_source(tokens, source.into())
            .lint_repl(&statements);
        let edit = diagnostics
            .iter()
            .find_map(|diagnostic| diagnostic.edit.as_ref())
            .unwrap();
        assert_eq!(edit.span, crate::diagnostic::SourceSpan::new(2, 1, 11));
        assert_eq!(edit.original, "count_totla");
        assert_eq!(edit.replacement, "count_total");
    }

    #[test]
    fn test_function_name_suggestion() {
        let (errors, _) = lint(
            r#"
fn calculate_sum()
    return 42
end
calculate_sums()
"#,
        );
        // Should suggest calculate_sum
        assert!(errors
            .iter()
            .any(|e| e.contains("calculate_sum") || e.contains("similar")));
    }

    // ========== REPL Linting Tests ==========

    #[test]
    fn test_repl_lint_maintains_state() {
        let mut lexer = Lexer::new("let x = 42");
        let located_tokens = lexer.tokenize_with_positions();
        let tokens: Vec<_> = located_tokens.into_iter().map(|lt| lt.token).collect();
        let mut parser = Parser::new_simple(tokens);
        let statements = parser.parse().unwrap();

        let mut linter = Linter::new();
        let (_, has_errors) = linter.lint_repl(&statements);
        assert!(!has_errors);

        // Now use x in a second statement
        let mut lexer = Lexer::new("print x");
        let located_tokens = lexer.tokenize_with_positions();
        let tokens: Vec<_> = located_tokens.into_iter().map(|lt| lt.token).collect();
        let mut parser = Parser::new_simple(tokens);
        let statements = parser.parse().unwrap();

        let (_, has_errors) = linter.lint_repl(&statements);
        // Should not have errors because x was defined earlier
        assert!(!has_errors);
    }
}
