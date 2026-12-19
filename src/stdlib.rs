use crate::interpreter::RuntimeError;
use crate::value::Value;
use serde::Serialize;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn integer_gcd(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

static SEED: AtomicU64 = AtomicU64::new(0);

thread_local! {
    static SCRIPT_ARGS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

fn collect_process_stream(
    mut stream: impl Read,
    max_bytes: Option<usize>,
    exceeded: &AtomicBool,
    cancelled: &AtomicBool,
) -> std::io::Result<Vec<u8>> {
    let mut output = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let count = stream.read(&mut chunk)?;
        if cancelled.load(Ordering::Relaxed) {
            return Ok(output);
        }
        if count == 0 {
            return Ok(output);
        }
        let allowed =
            max_bytes.map_or(count, |limit| limit.saturating_sub(output.len()).min(count));
        output.extend_from_slice(&chunk[..allowed]);
        if allowed < count {
            exceeded.store(true, Ordering::Relaxed);
            cancelled.store(true, Ordering::Relaxed);
            return Ok(output);
        }
    }
}

fn run_process_with_limits(
    mut command: Command,
    program: &str,
    timeout: Option<Duration>,
    max_output_bytes: Option<usize>,
) -> Result<Output, RuntimeError> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Give each invocation its own process group so an aborted shell cannot
        // leave background jobs running after Ject has returned an error.
        command.process_group(0);
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|error| RuntimeError {
        message: format!("run_process() failed to start '{program}': {error}"),
    })?;
    let stdout = child.stdout.take().expect("piped stdout");
    let stderr = child.stderr.take().expect("piped stderr");
    let exceeded = Arc::new(AtomicBool::new(false));
    let cancelled = Arc::new(AtomicBool::new(false));
    let stdout_exceeded = Arc::clone(&exceeded);
    let stderr_exceeded = Arc::clone(&exceeded);
    let stdout_cancelled = Arc::clone(&cancelled);
    let stderr_cancelled = Arc::clone(&cancelled);
    let stdout_reader = std::thread::spawn(move || {
        collect_process_stream(
            stdout,
            max_output_bytes,
            &stdout_exceeded,
            &stdout_cancelled,
        )
    });
    let stderr_reader = std::thread::spawn(move || {
        collect_process_stream(
            stderr,
            max_output_bytes,
            &stderr_exceeded,
            &stderr_cancelled,
        )
    });

    let started = Instant::now();
    let mut timed_out = false;
    let mut exit_status = None;
    let status = loop {
        if exceeded.load(Ordering::Relaxed) {
            terminate_process_tree(&mut child);
            break child.wait();
        }
        if exit_status.is_none() {
            match child.try_wait() {
                Ok(Some(status)) => exit_status = Some(status),
                Ok(None) => {}
                Err(error) => {
                    terminate_process_tree(&mut child);
                    break Err(error);
                }
            }
        }
        if let Some(status) = exit_status {
            if stdout_reader.is_finished() && stderr_reader.is_finished() {
                break Ok(status);
            }
        }
        if timeout.is_some_and(|limit| started.elapsed() >= limit) {
            timed_out = true;
            cancelled.store(true, Ordering::Relaxed);
            terminate_process_tree(&mut child);
            break child.wait();
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    .map_err(|error| RuntimeError {
        message: format!("run_process() failed while waiting for '{program}': {error}"),
    })?;

    // Descendants can inherit the child's pipe handles. On an abort, waiting for
    // readers to see EOF would turn a short timeout into an unbounded wait.
    if timed_out {
        return Err(RuntimeError {
            message: format!("run_process() timed out while running '{program}'"),
        });
    }
    if exceeded.load(Ordering::Relaxed) {
        return Err(RuntimeError {
            message: format!(
                "run_process() output limit of {} bytes per stream exceeded for '{program}'",
                max_output_bytes.unwrap_or(0)
            ),
        });
    }

    let stdout = stdout_reader
        .join()
        .map_err(|_| RuntimeError {
            message: "run_process() stdout reader failed".to_string(),
        })?
        .map_err(|error| RuntimeError {
            message: format!("run_process() failed to read stdout: {error}"),
        })?;
    let stderr = stderr_reader
        .join()
        .map_err(|_| RuntimeError {
            message: "run_process() stderr reader failed".to_string(),
        })?
        .map_err(|error| RuntimeError {
            message: format!("run_process() failed to read stderr: {error}"),
        })?;
    if exceeded.load(Ordering::Relaxed) {
        return Err(RuntimeError {
            message: format!(
                "run_process() output limit of {} bytes per stream exceeded for '{program}'",
                max_output_bytes.unwrap_or(0)
            ),
        });
    }
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

fn terminate_process_tree(child: &mut std::process::Child) {
    #[cfg(unix)]
    unsafe {
        // The child is the leader of the group created above. A negative PID
        // addresses that group and includes any descendants it spawned.
        libc::kill(-(child.id() as i32), libc::SIGKILL);
    }
    // This is also the non-Unix fallback and covers a failed group signal.
    let _ = child.kill();
}

/// Set the application arguments visible to `system.args()` on this interpreter thread.
pub fn set_script_args(args: &[String]) {
    SCRIPT_ARGS.with(|stored| *stored.borrow_mut() = args.to_vec());
}

/// Modules that are implemented only in Rust (`get_module` returns `Some`).
/// Every other import name should prefer `stdlib/<name>.ject` when present.
pub fn is_native_only_module(name: &str) -> bool {
    name == "base" || name.starts_with("@native/")
}

/// Create CorLib - Core Library (always available)
/// These are Rust primitives that CANNOT be written in Ject itself
pub fn create_corlib() -> HashMap<String, Value> {
    let mut corlib = HashMap::new();

    // ========== Type Inspection & Conversion ==========
    // These need Rust's internal type system access
    corlib.insert(
        "type_of".to_string(),
        Value::BuiltinFunction("type_of".to_string()),
    );
    corlib.insert(
        "to_int".to_string(),
        Value::BuiltinFunction("to_int".to_string()),
    );
    corlib.insert(
        "to_float".to_string(),
        Value::BuiltinFunction("to_float".to_string()),
    );
    corlib.insert(
        "to_string".to_string(),
        Value::BuiltinFunction("to_string".to_string()),
    );
    corlib.insert(
        "to_bool".to_string(),
        Value::BuiltinFunction("to_bool".to_string()),
    );

    // ========== Collection Primitives ==========
    // These need internal access to data structures
    corlib.insert("len".to_string(), Value::BuiltinFunction("len".to_string()));
    corlib.insert(
        "range".to_string(),
        Value::BuiltinFunction("range".to_string()),
    );
    corlib.insert(
        "push".to_string(),
        Value::BuiltinFunction("push".to_string()),
    );
    corlib.insert("pop".to_string(), Value::BuiltinFunction("pop".to_string()));

    // ========== Array Primitives ==========
    // These need internal array access
    corlib.insert("sum".to_string(), Value::BuiltinFunction("sum".to_string()));
    corlib.insert(
        "contains".to_string(),
        Value::BuiltinFunction("contains".to_string()),
    );
    corlib.insert(
        "index_of".to_string(),
        Value::BuiltinFunction("index_of".to_string()),
    );
    corlib.insert(
        "first".to_string(),
        Value::BuiltinFunction("first".to_string()),
    );
    corlib.insert(
        "last".to_string(),
        Value::BuiltinFunction("last".to_string()),
    );
    corlib.insert(
        "slice".to_string(),
        Value::BuiltinFunction("slice".to_string()),
    );
    corlib.insert(
        "sort".to_string(),
        Value::BuiltinFunction("sort".to_string()),
    );
    corlib.insert(
        "reverse".to_string(),
        Value::BuiltinFunction("reverse".to_string()),
    );
    corlib.insert(
        "unique".to_string(),
        Value::BuiltinFunction("unique".to_string()),
    );

    // ========== Higher-Order Functions ==========
    // These execute lambdas - need Rust interpreter access
    corlib.insert("map".to_string(), Value::BuiltinFunction("map".to_string()));
    corlib.insert(
        "filter".to_string(),
        Value::BuiltinFunction("filter".to_string()),
    );
    corlib.insert(
        "reduce".to_string(),
        Value::BuiltinFunction("reduce".to_string()),
    );

    // ========== Math Primitives ==========
    // These use Rust's std::f64 math - cannot be written in Ject
    corlib.insert("abs".to_string(), Value::BuiltinFunction("abs".to_string()));
    corlib.insert(
        "sqrt".to_string(),
        Value::BuiltinFunction("sqrt".to_string()),
    );
    corlib.insert("pow".to_string(), Value::BuiltinFunction("pow".to_string()));
    corlib.insert("sin".to_string(), Value::BuiltinFunction("sin".to_string()));
    corlib.insert("cos".to_string(), Value::BuiltinFunction("cos".to_string()));
    corlib.insert("tan".to_string(), Value::BuiltinFunction("tan".to_string()));
    corlib.insert(
        "floor".to_string(),
        Value::BuiltinFunction("floor".to_string()),
    );
    corlib.insert(
        "ceil".to_string(),
        Value::BuiltinFunction("ceil".to_string()),
    );
    corlib.insert(
        "round".to_string(),
        Value::BuiltinFunction("round".to_string()),
    );
    corlib.insert("min".to_string(), Value::BuiltinFunction("min".to_string()));
    corlib.insert("max".to_string(), Value::BuiltinFunction("max".to_string()));
    corlib.insert(
        "random".to_string(),
        Value::BuiltinFunction("random".to_string()),
    );
    corlib.insert(
        "random_int".to_string(),
        Value::BuiltinFunction("random_int".to_string()),
    );

    // ========== String Primitives ==========
    // These need internal string access
    corlib.insert(
        "upper".to_string(),
        Value::BuiltinFunction("upper".to_string()),
    );
    corlib.insert(
        "lower".to_string(),
        Value::BuiltinFunction("lower".to_string()),
    );
    corlib.insert(
        "trim".to_string(),
        Value::BuiltinFunction("trim".to_string()),
    );
    corlib.insert(
        "split".to_string(),
        Value::BuiltinFunction("split".to_string()),
    );
    corlib.insert(
        "join".to_string(),
        Value::BuiltinFunction("join".to_string()),
    );
    corlib.insert(
        "replace".to_string(),
        Value::BuiltinFunction("replace".to_string()),
    );
    corlib.insert(
        "char_at".to_string(),
        Value::BuiltinFunction("char_at".to_string()),
    );
    corlib.insert(
        "substring".to_string(),
        Value::BuiltinFunction("substring".to_string()),
    );
    corlib.insert(
        "repeat".to_string(),
        Value::BuiltinFunction("repeat".to_string()),
    );

    // ========== I/O Primitives ==========
    // These need system access
    corlib.insert(
        "input".to_string(),
        Value::BuiltinFunction("input".to_string()),
    );
    corlib.insert(
        "print".to_string(),
        Value::BuiltinFunction("print".to_string()),
    );
    corlib.insert(
        "read_file".to_string(),
        Value::BuiltinFunction("read_file".to_string()),
    );
    corlib.insert(
        "write_file".to_string(),
        Value::BuiltinFunction("write_file".to_string()),
    );
    corlib.insert(
        "append_file".to_string(),
        Value::BuiltinFunction("append_file".to_string()),
    );
    corlib.insert(
        "read_lines".to_string(),
        Value::BuiltinFunction("read_lines".to_string()),
    );
    corlib.insert(
        "file_exists".to_string(),
        Value::BuiltinFunction("file_exists".to_string()),
    );
    for name in ["is_file", "is_dir", "list_dir", "mkdir", "remove_file"] {
        corlib.insert(name.to_string(), Value::BuiltinFunction(name.to_string()));
    }

    // ========== Testing ==========
    corlib.insert(
        "assert".to_string(),
        Value::BuiltinFunction("assert".to_string()),
    );
    corlib.insert(
        "has_key".to_string(),
        Value::BuiltinFunction("has_key".to_string()),
    );
    corlib.insert(
        "delete".to_string(),
        Value::BuiltinFunction("delete".to_string()),
    );
    corlib.insert(
        "keys".to_string(),
        Value::BuiltinFunction("keys".to_string()),
    );
    corlib.insert(
        "values".to_string(),
        Value::BuiltinFunction("values".to_string()),
    );

    for name in [
        "unicode_alphabetic",
        "unicode_alphanumeric",
        "bootstrap_source",
        "bootstrap_binding_names",
        "bootstrap_warning",
    ] {
        corlib.insert(name.to_string(), Value::BuiltinFunction(name.to_string()));
    }

    // ========== Constants ==========
    corlib.insert("inf".to_string(), Value::Float(f64::INFINITY));
    corlib.insert("nan".to_string(), Value::Float(f64::NAN));

    corlib
}

/// Stable, sorted catalog used by the checker, language server, and introspection.
pub fn corlib_names() -> Vec<String> {
    let mut names: Vec<_> = create_corlib().into_keys().collect();
    names.sort();
    names
}

/// Stable, sorted catalog of the callable names available without an import.
pub fn corlib_function_names() -> Vec<String> {
    let mut names: Vec<_> = create_corlib()
        .into_iter()
        .filter_map(|(name, value)| matches!(value, Value::BuiltinFunction(_)).then_some(name))
        .collect();
    names.sort();
    names
}

/// Stable, sorted catalog of immutable values available without an import.
pub fn corlib_constant_names() -> Vec<String> {
    let mut names: Vec<_> = create_corlib()
        .into_iter()
        .filter_map(|(name, value)| (!matches!(value, Value::BuiltinFunction(_))).then_some(name))
        .collect();
    names.sort();
    names
}

pub fn corlib_constant_type(name: &str) -> Option<String> {
    create_corlib().get(name).and_then(|value| {
        (!matches!(value, Value::BuiltinFunction(_))).then(|| value.type_name().to_string())
    })
}

pub fn is_corlib_constant(name: &str) -> bool {
    corlib_constant_type(name).is_some()
}

pub fn is_corlib_function(name: &str) -> bool {
    create_corlib()
        .get(name)
        .is_some_and(|value| matches!(value, Value::BuiltinFunction(_)))
}

/// Get math module functions (import "math")
/// Advanced math functions NOT in CorLib - written in Ject
pub fn get_math_module() -> HashMap<String, Value> {
    let mut module = HashMap::new();

    // Advanced math (NOT in CorLib - written in Ject)
    module.insert("log".to_string(), Value::BuiltinFunction("log".to_string()));
    module.insert(
        "log10".to_string(),
        Value::BuiltinFunction("log10".to_string()),
    );
    module.insert("exp".to_string(), Value::BuiltinFunction("exp".to_string()));
    module.insert(
        "log2".to_string(),
        Value::BuiltinFunction("log2".to_string()),
    );
    module.insert("ln".to_string(), Value::BuiltinFunction("ln".to_string()));

    // Angle conversion
    module.insert(
        "degrees".to_string(),
        Value::BuiltinFunction("degrees".to_string()),
    );
    module.insert(
        "radians".to_string(),
        Value::BuiltinFunction("radians".to_string()),
    );
    module.insert(
        "deg_to_rad".to_string(),
        Value::BuiltinFunction("deg_to_rad".to_string()),
    );
    module.insert(
        "rad_to_deg".to_string(),
        Value::BuiltinFunction("rad_to_deg".to_string()),
    );

    // Advanced functions
    module.insert(
        "clamp".to_string(),
        Value::BuiltinFunction("clamp".to_string()),
    );
    module.insert(
        "sign".to_string(),
        Value::BuiltinFunction("sign".to_string()),
    );
    module.insert("gcd".to_string(), Value::BuiltinFunction("gcd".to_string()));
    module.insert("lcm".to_string(), Value::BuiltinFunction("lcm".to_string()));

    // Inverse trig (not in CorLib)
    module.insert(
        "asin".to_string(),
        Value::BuiltinFunction("asin".to_string()),
    );
    module.insert(
        "acos".to_string(),
        Value::BuiltinFunction("acos".to_string()),
    );
    module.insert(
        "atan".to_string(),
        Value::BuiltinFunction("atan".to_string()),
    );
    module.insert(
        "atan2".to_string(),
        Value::BuiltinFunction("atan2".to_string()),
    );

    // Hyperbolic (not in CorLib)
    module.insert(
        "sinh".to_string(),
        Value::BuiltinFunction("sinh".to_string()),
    );
    module.insert(
        "cosh".to_string(),
        Value::BuiltinFunction("cosh".to_string()),
    );
    module.insert(
        "tanh".to_string(),
        Value::BuiltinFunction("tanh".to_string()),
    );

    // Rounding variants
    module.insert(
        "round_to".to_string(),
        Value::BuiltinFunction("round_to".to_string()),
    );

    module
}

/// Get string module functions (import "string")
/// Advanced string functions NOT in CorLib - written in Ject
#[allow(dead_code)]
pub fn get_string_module() -> HashMap<String, Value> {
    let mut module = HashMap::new();

    // Advanced case conversion (NOT in CorLib)
    module.insert(
        "capitalize".to_string(),
        Value::BuiltinFunction("capitalize".to_string()),
    );
    module.insert(
        "title_case".to_string(),
        Value::BuiltinFunction("title_case".to_string()),
    );

    // Trimming variants
    module.insert(
        "trim_left".to_string(),
        Value::BuiltinFunction("trim_left".to_string()),
    );
    module.insert(
        "trim_right".to_string(),
        Value::BuiltinFunction("trim_right".to_string()),
    );

    // Padding
    module.insert(
        "pad_left".to_string(),
        Value::BuiltinFunction("pad_left".to_string()),
    );
    module.insert(
        "pad_right".to_string(),
        Value::BuiltinFunction("pad_right".to_string()),
    );
    module.insert(
        "pad_center".to_string(),
        Value::BuiltinFunction("pad_center".to_string()),
    );

    // Search and test (NOT in CorLib)
    module.insert(
        "starts_with".to_string(),
        Value::BuiltinFunction("starts_with".to_string()),
    );
    module.insert(
        "ends_with".to_string(),
        Value::BuiltinFunction("ends_with".to_string()),
    );
    module.insert(
        "contains_str".to_string(),
        Value::BuiltinFunction("contains_str".to_string()),
    );
    module.insert(
        "count".to_string(),
        Value::BuiltinFunction("count".to_string()),
    );
    module.insert(
        "find".to_string(),
        Value::BuiltinFunction("find".to_string()),
    );

    // Manipulation variants
    module.insert(
        "replace_all".to_string(),
        Value::BuiltinFunction("replace_all".to_string()),
    );
    module.insert(
        "replace_first".to_string(),
        Value::BuiltinFunction("replace_first".to_string()),
    );
    module.insert(
        "remove".to_string(),
        Value::BuiltinFunction("remove".to_string()),
    );
    module.insert(
        "repeat".to_string(),
        Value::BuiltinFunction("repeat".to_string()),
    );
    module.insert(
        "reverse_str".to_string(),
        Value::BuiltinFunction("reverse_str".to_string()),
    );

    // Extraction
    module.insert(
        "left".to_string(),
        Value::BuiltinFunction("left".to_string()),
    );
    module.insert(
        "right".to_string(),
        Value::BuiltinFunction("right".to_string()),
    );
    module.insert(
        "truncate".to_string(),
        Value::BuiltinFunction("truncate".to_string()),
    );

    // Analysis
    module.insert(
        "is_empty".to_string(),
        Value::BuiltinFunction("is_empty".to_string()),
    );
    module.insert(
        "is_numeric".to_string(),
        Value::BuiltinFunction("is_numeric".to_string()),
    );
    module.insert(
        "is_alpha".to_string(),
        Value::BuiltinFunction("is_alpha".to_string()),
    );
    module.insert(
        "is_alphanumeric".to_string(),
        Value::BuiltinFunction("is_alphanumeric".to_string()),
    );
    module.insert(
        "word_count".to_string(),
        Value::BuiltinFunction("word_count".to_string()),
    );
    module.insert(
        "sentence_count".to_string(),
        Value::BuiltinFunction("sentence_count".to_string()),
    );
    module.insert(
        "paragraph_count".to_string(),
        Value::BuiltinFunction("paragraph_count".to_string()),
    );
    module.insert(
        "lines".to_string(),
        Value::BuiltinFunction("lines".to_string()),
    );

    // Conversion utilities
    module.insert(
        "extract_numbers".to_string(),
        Value::BuiltinFunction("extract_numbers".to_string()),
    );
    module.insert(
        "to_char_codes".to_string(),
        Value::BuiltinFunction("to_char_codes".to_string()),
    );
    module.insert(
        "from_char_codes".to_string(),
        Value::BuiltinFunction("from_char_codes".to_string()),
    );

    // Formatting
    module.insert(
        "format".to_string(),
        Value::BuiltinFunction("format".to_string()),
    );
    module.insert(
        "escape".to_string(),
        Value::BuiltinFunction("escape".to_string()),
    );
    module.insert(
        "unescape".to_string(),
        Value::BuiltinFunction("unescape".to_string()),
    );
    module.insert(
        "wrap_text".to_string(),
        Value::BuiltinFunction("wrap_text".to_string()),
    );

    module
}

/// Get array module functions (import "array")
/// Advanced array functions NOT in CorLib - written in Ject
pub fn get_array_module() -> HashMap<String, Value> {
    let mut module = HashMap::new();

    // Aggregation (NOT in CorLib)
    module.insert("any".to_string(), Value::BuiltinFunction("any".to_string()));
    module.insert("all".to_string(), Value::BuiltinFunction("all".to_string()));
    module.insert(
        "average".to_string(),
        Value::BuiltinFunction("average".to_string()),
    );
    module.insert(
        "median".to_string(),
        Value::BuiltinFunction("median".to_string()),
    );

    // Search variants (NOT in CorLib)
    module.insert(
        "find".to_string(),
        Value::BuiltinFunction("find".to_string()),
    );
    module.insert(
        "count".to_string(),
        Value::BuiltinFunction("count".to_string()),
    );

    // Slicing variants
    module.insert(
        "slice".to_string(),
        Value::BuiltinFunction("slice".to_string()),
    );
    module.insert(
        "take".to_string(),
        Value::BuiltinFunction("take".to_string()),
    );
    module.insert(
        "drop".to_string(),
        Value::BuiltinFunction("drop".to_string()),
    );
    module.insert(
        "initial".to_string(),
        Value::BuiltinFunction("initial".to_string()),
    );
    module.insert(
        "rest".to_string(),
        Value::BuiltinFunction("rest".to_string()),
    );

    // Combination (NOT in CorLib)
    module.insert(
        "concat".to_string(),
        Value::BuiltinFunction("concat".to_string()),
    );
    module.insert("zip".to_string(), Value::BuiltinFunction("zip".to_string()));
    module.insert(
        "union".to_string(),
        Value::BuiltinFunction("union".to_string()),
    );
    module.insert(
        "intersection".to_string(),
        Value::BuiltinFunction("intersection".to_string()),
    );
    module.insert(
        "difference".to_string(),
        Value::BuiltinFunction("difference".to_string()),
    );

    // Transformation (NOT in CorLib)
    module.insert(
        "flatten".to_string(),
        Value::BuiltinFunction("flatten".to_string()),
    );
    module.insert(
        "chunk".to_string(),
        Value::BuiltinFunction("chunk".to_string()),
    );
    module.insert(
        "group_by".to_string(),
        Value::BuiltinFunction("group_by".to_string()),
    );
    module.insert(
        "partition".to_string(),
        Value::BuiltinFunction("partition".to_string()),
    );
    module.insert(
        "shuffle".to_string(),
        Value::BuiltinFunction("shuffle".to_string()),
    );
    module.insert(
        "rotate_left".to_string(),
        Value::BuiltinFunction("rotate_left".to_string()),
    );
    module.insert(
        "rotate_right".to_string(),
        Value::BuiltinFunction("rotate_right".to_string()),
    );

    // Modification
    module.insert(
        "insert_at".to_string(),
        Value::BuiltinFunction("insert_at".to_string()),
    );
    module.insert(
        "remove_at".to_string(),
        Value::BuiltinFunction("remove_at".to_string()),
    );
    module.insert(
        "without".to_string(),
        Value::BuiltinFunction("without".to_string()),
    );
    module.insert(
        "compact".to_string(),
        Value::BuiltinFunction("compact".to_string()),
    );
    module.insert(
        "compact_unique".to_string(),
        Value::BuiltinFunction("compact_unique".to_string()),
    );

    // Utilities
    module.insert(
        "enumerate".to_string(),
        Value::BuiltinFunction("enumerate".to_string()),
    );
    module.insert(
        "fill".to_string(),
        Value::BuiltinFunction("fill".to_string()),
    );
    module.insert(
        "range_arr".to_string(),
        Value::BuiltinFunction("range_arr".to_string()),
    );
    module.insert(
        "sample".to_string(),
        Value::BuiltinFunction("sample".to_string()),
    );
    module.insert(
        "sort_by".to_string(),
        Value::BuiltinFunction("sort_by".to_string()),
    );
    module.insert(
        "to_uarray".to_string(),
        Value::BuiltinFunction("to_uarray".to_string()),
    );
    module.insert(
        "to_array".to_string(),
        Value::BuiltinFunction("to_array".to_string()),
    );

    module
}

/// Get IO module functions (import "io")
pub fn get_io_module() -> HashMap<String, Value> {
    let mut module = HashMap::new();

    module.insert(
        "read_file".to_string(),
        Value::BuiltinFunction("read_file".to_string()),
    );
    module.insert(
        "write_file".to_string(),
        Value::BuiltinFunction("write_file".to_string()),
    );
    for name in [
        "file_exists",
        "is_file",
        "is_dir",
        "list_dir",
        "mkdir",
        "remove_file",
        "copy_file",
        "remove_dir",
        "read_bytes",
        "write_bytes",
    ] {
        module.insert(format!("_{name}"), Value::BuiltinFunction(name.to_string()));
    }

    module
}

/// Get JSON module functions (import "json")
pub fn get_json_module() -> HashMap<String, Value> {
    let mut module = HashMap::new();

    for name in ["parse_json", "to_json"] {
        module.insert(name.to_string(), Value::BuiltinFunction(name.to_string()));
        module.insert(format!("_{name}"), Value::BuiltinFunction(name.to_string()));
    }
    module.insert(
        "_to_json_pretty".to_string(),
        Value::BuiltinFunction("to_json_pretty".to_string()),
    );

    module
}

/// Get system module functions (import "system")
pub fn get_system_module() -> HashMap<String, Value> {
    let mut module = HashMap::new();

    module.insert("env".to_string(), Value::BuiltinFunction("env".to_string()));
    module.insert(
        "exit".to_string(),
        Value::BuiltinFunction("exit".to_string()),
    );
    module.insert(
        "args".to_string(),
        Value::BuiltinFunction("args".to_string()),
    );
    module.insert(
        "_args".to_string(),
        Value::BuiltinFunction("args".to_string()),
    );
    module.insert("cwd".to_string(), Value::BuiltinFunction("cwd".to_string()));
    module.insert(
        "_change_dir".to_string(),
        Value::BuiltinFunction("_change_dir".to_string()),
    );
    module.insert(
        "_run_process".to_string(),
        Value::BuiltinFunction("_run_process".to_string()),
    );
    module.insert("now".to_string(), Value::BuiltinFunction("now".to_string()));
    module.insert(
        "timestamp".to_string(),
        Value::BuiltinFunction("timestamp".to_string()),
    );
    module.insert(
        "sleep".to_string(),
        Value::BuiltinFunction("sleep".to_string()),
    );

    module
}

/// Get base conversion module (import "base")
pub fn get_base_module() -> HashMap<String, Value> {
    let mut module = HashMap::new();

    module.insert(
        "to_binary".to_string(),
        Value::BuiltinFunction("to_binary".to_string()),
    );
    module.insert(
        "to_octal".to_string(),
        Value::BuiltinFunction("to_octal".to_string()),
    );
    module.insert(
        "to_hex".to_string(),
        Value::BuiltinFunction("to_hex".to_string()),
    );
    module.insert(
        "from_binary".to_string(),
        Value::BuiltinFunction("from_binary".to_string()),
    );
    module.insert(
        "from_octal".to_string(),
        Value::BuiltinFunction("from_octal".to_string()),
    );
    module.insert(
        "from_hex".to_string(),
        Value::BuiltinFunction("from_hex".to_string()),
    );
    module.insert(
        "base_repr".to_string(),
        Value::BuiltinFunction("base_repr".to_string()),
    );
    module.insert(
        "from_base".to_string(),
        Value::BuiltinFunction("from_base".to_string()),
    );

    module
}

/// Pre-bind Rust builtins for `stdlib/<name>.ject` modules that would otherwise use
/// `export fn foo() return foo() end`, which recursively calls itself and overflows the stack.
/// Injected before export functions are registered so Ject facade functions can
/// call private `_name` aliases without recursively calling themselves. Only
/// explicit `export` declarations become part of a module's public API.
pub fn inject_module_file_builtins(module_stem: &str) -> HashMap<String, Value> {
    let builtins = match module_stem {
        "array" => {
            let m = get_array_module();
            ["to_uarray", "to_array"]
                .into_iter()
                .filter_map(|k| m.get(k).map(|v| (k.to_string(), v.clone())))
                .collect()
        }
        "datetime" => {
            let m = get_system_module();
            ["now", "timestamp", "sleep"]
                .into_iter()
                .filter_map(|k| m.get(k).map(|v| (k.to_string(), v.clone())))
                .collect()
        }
        "collections" => [
            "collection",
            "add_to",
            "remove_from",
            "has",
            "union",
            "intersect",
            "difference",
            "size",
            "is_subset",
            "is_superset",
            "clear_collection",
            "to_array",
        ]
        .into_iter()
        .map(|k| (k.to_string(), Value::BuiltinFunction(k.to_string())))
        .collect(),
        "io" => {
            let mut h = get_io_module();
            for k in ["append_file", "read_lines"] {
                h.insert(k.to_string(), Value::BuiltinFunction(k.to_string()));
            }
            let json = get_json_module();
            for name in ["parse_json", "to_json"] {
                if let Some(value) = json.get(name) {
                    h.insert(name.to_string(), value.clone());
                }
            }
            h
        }
        "http" => HashMap::from([
            (
                "_request".to_string(),
                Value::BuiltinFunction("http_request".to_string()),
            ),
            (
                "_download".to_string(),
                Value::BuiltinFunction("http_download".to_string()),
            ),
        ]),
        "json" => get_json_module(),
        "system" => {
            let mut h = get_system_module();
            for k in ["input", "exec", "file_exists", "is_file", "is_dir"] {
                h.insert(k.to_string(), Value::BuiltinFunction(k.to_string()));
            }
            h
        }
        "string" => ["to_char_codes", "from_char_codes", "word_count"]
            .into_iter()
            .map(|name| (name.to_owned(), Value::BuiltinFunction(name.to_owned())))
            .collect(),
        "math" => get_math_module(),
        "util" => [
            "type_of",
            "random",
            "random_int",
            "to_int",
            "to_float",
            "to_string",
            "to_bool",
        ]
        .into_iter()
        .map(|k| (k.to_string(), Value::BuiltinFunction(k.to_string())))
        .collect(),
        _ => HashMap::new(),
    };
    builtins
        .into_iter()
        .map(|(name, value)| {
            if name.starts_with('_') {
                (name, value)
            } else {
                (format!("_{name}"), value)
            }
        })
        .collect()
}

/// Get a module by name (for import system)
/// Returns `Some` only for native-only modules.
/// Modules such as `string`, `math`, and `array` load from `stdlib/*.ject` first.
pub fn get_module(name: &str) -> Option<HashMap<String, Value>> {
    let native_name = name.strip_prefix("@native/");
    match name {
        "base" => Some(get_base_module()),
        _ => native_name.and_then(crate::native::module_exports),
    }
}

const EMBEDDED_STDLIB: &[(&str, &str)] = &[
    ("math", include_str!("../stdlib/math.ject")),
    ("array", include_str!("../stdlib/array.ject")),
    ("string", include_str!("../stdlib/string.ject")),
    ("io", include_str!("../stdlib/io.ject")),
    ("http", include_str!("../stdlib/http.ject")),
    ("json", include_str!("../stdlib/json.ject")),
    ("system", include_str!("../stdlib/system.ject")),
    ("datetime", include_str!("../stdlib/datetime.ject")),
    ("util", include_str!("../stdlib/util.ject")),
    ("collections", include_str!("../stdlib/collections.ject")),
    ("color", include_str!("../stdlib/color.ject")),
    ("table", include_str!("../stdlib/table.ject")),
];

/// Embedded stdlib module source fallback.
/// This lets `import "system"` / `import "datetime"` work even when runtime cwd
/// does not contain a `stdlib/` folder (e.g. running installed `ject` globally).
pub fn embedded_stdlib_module_source(name: &str) -> Option<&'static str> {
    EMBEDDED_STDLIB
        .iter()
        .find_map(|&(module, source)| (name == module).then_some(source))
}

pub fn embedded_stdlib_module_names() -> impl Iterator<Item = &'static str> {
    EMBEDDED_STDLIB.iter().map(|&(name, _)| name)
}

/// JSON-friendly introspection for editors and CI drift checks.
pub fn introspect_native_kernel_json() -> String {
    let corlib_names = corlib_names();

    let native_modules = vec!["base"];
    let inject_module_stems = vec![
        "array",
        "collections",
        "datetime",
        "io",
        "http",
        "json",
        "math",
        "system",
        "util",
    ];

    serde_json::json!({
        "corlib": corlib_names,
        "native_modules": native_modules,
        "inject_module_stems": inject_module_stems,
    })
    .to_string()
}

/// Create the full StdLib (CorLib + all modules for backward compatibility)
/// DEPRECATED: New code should use modules via import instead
/// Note: This only includes CorLib + Rust-only modules (like "base")
/// Modules that exist as .ject files (math, string, array, etc.) are NOT included here
pub fn create_stdlib() -> HashMap<String, Value> {
    let mut stdlib = create_corlib();

    // Only include Rust-only modules (no .ject equivalent)
    // "base" module has no .ject file, so include it
    stdlib.extend(get_base_module());

    // Random (utility) - keep for backward compatibility
    stdlib.insert(
        "random".to_string(),
        Value::BuiltinFunction("random".to_string()),
    );

    stdlib
}

pub fn call_builtin_function(name: &str, args: Vec<Value>) -> Result<Value, RuntimeError> {
    std::env::set_var("RUST_BACKTRACE", "full");
    match name {
        "bootstrap_warning" => {
            let [Value::String(filename), Value::Integer(line), Value::Integer(column), Value::String(message)] =
                args.as_slice()
            else {
                return Err(RuntimeError {
                    message: "bootstrap_warning expects a filename, line, column, and message"
                        .into(),
                });
            };
            let diagnostic = crate::diagnostic::Diagnostic::warning(message.clone())
                .with_code("W2001".into())
                .with_filename(filename.clone())
                .with_location(
                    (*line).try_into().unwrap_or(1),
                    (*column).try_into().unwrap_or(1),
                );
            crate::diagnostic::DiagnosticRenderer::render_diagnostic(&diagnostic);
            Ok(Value::Nil)
        }
        "bootstrap_binding_names" => {
            let [Value::String(filename)] = args.as_slice() else {
                return Err(RuntimeError {
                    message: "bootstrap_binding_names expects a filename".into(),
                });
            };
            let stem = filename
                .strip_prefix("<embedded:")
                .and_then(|name| name.strip_suffix('>'))
                .or_else(|| {
                    std::path::Path::new(filename)
                        .file_stem()
                        .and_then(|name| name.to_str())
                })
                .unwrap_or_default();
            let mut names = corlib_names();
            names.extend(inject_module_file_builtins(stem).into_keys());
            names.sort();
            names.dedup();
            Ok(Value::array(names.into_iter().map(Value::String).collect()))
        }
        "bootstrap_source" => bootstrap_source(&args),
        "print" => print_values(&args, " ", "\n"),
        "http_request" => crate::http::request(args),
        "http_download" => crate::http::download(args),
        // Enhanced array functions
        "sort" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "sort() takes exactly 1 argument (array)".to_string(),
                });
            }
            match &args[0] {
                Value::Array(arr) => {
                    let mut new_arr = arr.borrow().clone();
                    new_arr.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                    Ok(Value::array(new_arr))
                }
                _ => Err(RuntimeError {
                    message: "sort() requires an array".to_string(),
                }),
            }
        }
        "reverse" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "reverse() takes exactly 1 argument (array)".to_string(),
                });
            }
            match &args[0] {
                Value::Array(arr) => {
                    let mut new_arr = arr.borrow().clone();
                    new_arr.reverse();
                    Ok(Value::array(new_arr))
                }
                _ => Err(RuntimeError {
                    message: "reverse() requires an array".to_string(),
                }),
            }
        }

        // Enhanced string functions
        "starts_with" => {
            if args.len() != 2 {
                return Err(RuntimeError {
                    message: "startswith() takes exactly 2 arguments (string, prefix)".to_string(),
                });
            }
            match (&args[0], &args[1]) {
                (Value::String(s), Value::String(prefix)) => Ok(Value::Bool(s.starts_with(prefix))),
                _ => Err(RuntimeError {
                    message: "startswith() requires two strings".to_string(),
                }),
            }
        }
        "ends_with" => {
            if args.len() != 2 {
                return Err(RuntimeError {
                    message: "endswith() takes exactly 2 arguments (string, suffix)".to_string(),
                });
            }
            match (&args[0], &args[1]) {
                (Value::String(s), Value::String(suffix)) => Ok(Value::Bool(s.ends_with(suffix))),
                _ => Err(RuntimeError {
                    message: "endswith() requires two strings".to_string(),
                }),
            }
        }

        // Base conversion functions
        "to_binary" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "to_binary() takes exactly 1 argument".to_string(),
                });
            }
            match &args[0] {
                Value::Integer(n) => Ok(Value::String(format!("{:b}", n))),
                _ => Err(RuntimeError {
                    message: "to_binary() requires an integer".to_string(),
                }),
            }
        }
        "from_binary" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "from_binary() takes exactly 1 argument (binary string)".to_string(),
                });
            }
            match &args[0] {
                Value::String(s) => match i64::from_str_radix(s, 2) {
                    Ok(num) => Ok(Value::Integer(num)),
                    Err(_) => Err(RuntimeError {
                        message: "Invalid binary string".to_string(),
                    }),
                },
                _ => Err(RuntimeError {
                    message: "from_binary() requires a binary string".to_string(),
                }),
            }
        }

        // Enhanced math functions
        "log" => {
            if args.len() != 2 {
                return Err(RuntimeError {
                    message: "log() takes exactly 2 arguments (value, base)".to_string(),
                });
            }
            let as_f64 = |v: &Value| -> Option<f64> {
                match v {
                    Value::Integer(i) => Some(*i as f64),
                    Value::Float(f) => Some(*f),
                    _ => None,
                }
            };
            match (as_f64(&args[0]), as_f64(&args[1])) {
                (Some(n), Some(base)) => {
                    if n <= 0.0 || base <= 0.0 {
                        return Err(RuntimeError {
                            message: "log() requires positive number and base".to_string(),
                        });
                    }
                    Ok(Value::Float(n.log(base)))
                }
                _ => Err(RuntimeError {
                    message: "log() requires two numbers".to_string(),
                }),
            }
        }
        "exp" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "exp() takes exactly 1 argument".to_string(),
                });
            }
            match &args[0] {
                Value::Float(n) => Ok(Value::Float(n.exp())),
                Value::Integer(n) => Ok(Value::Float((*n as f64).exp())),
                _ => Err(RuntimeError {
                    message: "exp() requires a number".to_string(),
                }),
            }
        }

        // Date/time functions
        "now" => {
            if !args.is_empty() {
                return Err(RuntimeError {
                    message: "now() takes no arguments".to_string(),
                });
            }
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("Time went backwards")
                .as_secs();
            Ok(Value::Integer(now as i64))
        }
        "timestamp" => {
            if !args.is_empty() {
                return Err(RuntimeError {
                    message: "timestamp() takes no arguments".to_string(),
                });
            }
            let ts = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("Time went backwards")
                .as_secs();
            Ok(Value::Integer(ts as i64))
        }
        "sleep" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "sleep() takes exactly 1 argument (milliseconds)".to_string(),
                });
            }
            let ms = match &args[0] {
                Value::Integer(n) if *n >= 0 => *n as u64,
                Value::Float(f) if *f >= 0.0 => *f as u64,
                _ => {
                    return Err(RuntimeError {
                        message: "sleep() requires a non-negative number".to_string(),
                    });
                }
            };
            std::thread::sleep(std::time::Duration::from_millis(ms));
            Ok(Value::Nil)
        }

        // Environment/system functions
        "env" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "env() takes exactly 1 argument (variable name)".to_string(),
                });
            }
            match &args[0] {
                Value::String(var) => match std::env::var(var) {
                    Ok(val) => Ok(Value::String(val)),
                    Err(_) => Ok(Value::Nil),
                },
                _ => Err(RuntimeError {
                    message: "env() requires a string variable name".to_string(),
                }),
            }
        }
        "abs" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "abs() takes exactly 1 argument".to_string(),
                });
            }
            match &args[0] {
                Value::Integer(n) => n
                    .checked_abs()
                    .map(Value::Integer)
                    .ok_or_else(|| RuntimeError::integer_overflow("abs()")),
                Value::Float(f) => Ok(Value::Float(f.abs())),
                _ => Err(RuntimeError {
                    message: "abs() requires a number".to_string(),
                }),
            }
        }
        "sqrt" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "sqrt() takes exactly 1 argument".to_string(),
                });
            }
            match &args[0] {
                Value::Integer(n) => {
                    if *n < 0 {
                        return Err(RuntimeError {
                            message: "sqrt() of negative number is undefined".to_string(),
                        });
                    }
                    Ok(Value::Float((*n as f64).sqrt()))
                }
                Value::Float(f) => {
                    if *f < 0.0 {
                        return Err(RuntimeError {
                            message: "sqrt() of negative number is undefined".to_string(),
                        });
                    }
                    Ok(Value::Float(f.sqrt()))
                }
                _ => Err(RuntimeError {
                    message: "sqrt() requires a number".to_string(),
                }),
            }
        }
        "pow" => {
            if args.len() != 2 {
                return Err(RuntimeError {
                    message: "pow() takes exactly 2 arguments".to_string(),
                });
            }
            match (&args[0], &args[1]) {
                (Value::Integer(base), Value::Integer(exp)) => {
                    // Check for 0^0
                    if *base == 0 && *exp == 0 {
                        return Err(RuntimeError {
                            message: "pow(): 0^0 is undefined".to_string(),
                        });
                    }
                    Ok(Value::Float((*base as f64).powf(*exp as f64)))
                }
                (Value::Float(base), Value::Integer(exp)) => {
                    // Check for 0^0
                    if *base == 0.0 && *exp == 0 {
                        return Err(RuntimeError {
                            message: "pow(): 0^0 is undefined".to_string(),
                        });
                    }
                    Ok(Value::Float(base.powf(*exp as f64)))
                }
                (Value::Integer(base), Value::Float(exp)) => {
                    // Check for 0^0
                    if *base == 0 && *exp == 0.0 {
                        return Err(RuntimeError {
                            message: "pow(): 0^0 is undefined".to_string(),
                        });
                    }
                    // Check for negative base with non-integer exponent
                    if *base < 0 && exp.fract() != 0.0 {
                        return Err(RuntimeError {
                            message: "pow(): negative base with non-integer exponent is undefined"
                                .to_string(),
                        });
                    }
                    Ok(Value::Float((*base as f64).powf(*exp)))
                }
                (Value::Float(base), Value::Float(exp)) => {
                    // Check for 0^0
                    if *base == 0.0 && *exp == 0.0 {
                        return Err(RuntimeError {
                            message: "pow(): 0^0 is undefined".to_string(),
                        });
                    }
                    // Check for negative base with non-integer exponent
                    if *base < 0.0 && exp.fract() != 0.0 {
                        return Err(RuntimeError {
                            message: "pow(): negative base with non-integer exponent is undefined"
                                .to_string(),
                        });
                    }
                    Ok(Value::Float(base.powf(*exp)))
                }
                _ => Err(RuntimeError {
                    message: "pow() requires two numbers".to_string(),
                }),
            }
        }
        "sin" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "sin() takes exactly 1 argument".to_string(),
                });
            }
            match &args[0] {
                Value::Integer(n) => Ok(Value::Float((*n as f64).sin())),
                Value::Float(f) => Ok(Value::Float(f.sin())),
                _ => Err(RuntimeError {
                    message: "sin() requires a number".to_string(),
                }),
            }
        }
        "cos" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "cos() takes exactly 1 argument".to_string(),
                });
            }
            match &args[0] {
                Value::Integer(n) => Ok(Value::Float((*n as f64).cos())),
                Value::Float(f) => Ok(Value::Float(f.cos())),
                _ => Err(RuntimeError {
                    message: "cos() requires a number".to_string(),
                }),
            }
        }
        "tan" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "tan() takes exactly 1 argument".to_string(),
                });
            }
            match &args[0] {
                Value::Integer(n) => Ok(Value::Float((*n as f64).tan())),
                Value::Float(f) => Ok(Value::Float(f.tan())),
                _ => Err(RuntimeError {
                    message: "tan() requires a number".to_string(),
                }),
            }
        }
        "floor" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "floor() takes exactly 1 argument".to_string(),
                });
            }
            match &args[0] {
                Value::Integer(n) => Ok(Value::Integer(*n)),
                Value::Float(f) => Ok(Value::Integer(f.floor() as i64)),
                _ => Err(RuntimeError {
                    message: "floor() requires a number".to_string(),
                }),
            }
        }
        "ceil" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "ceil() takes exactly 1 argument".to_string(),
                });
            }
            match &args[0] {
                Value::Integer(n) => Ok(Value::Integer(*n)),
                Value::Float(f) => Ok(Value::Integer(f.ceil() as i64)),
                _ => Err(RuntimeError {
                    message: "ceil() requires a number".to_string(),
                }),
            }
        }
        "round" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "round() takes exactly 1 argument".to_string(),
                });
            }
            match &args[0] {
                Value::Integer(n) => Ok(Value::Integer(*n)),
                Value::Float(f) => Ok(Value::Integer(f.round() as i64)),
                _ => Err(RuntimeError {
                    message: "round() requires a number".to_string(),
                }),
            }
        }
        "min" => {
            if args.is_empty() {
                return Err(RuntimeError {
                    message: "min() requires at least 1 argument".to_string(),
                });
            }
            let mut min_val = &args[0];
            for arg in &args[1..] {
                match (min_val, arg) {
                    (Value::Integer(a), Value::Integer(b)) => {
                        if b < a {
                            min_val = arg;
                        }
                    }
                    (Value::Float(a), Value::Float(b)) => {
                        if b < a {
                            min_val = arg;
                        }
                    }
                    (Value::Integer(a), Value::Float(b)) => {
                        if *b < (*a as f64) {
                            min_val = arg;
                        }
                    }
                    (Value::Float(a), Value::Integer(b)) => {
                        if (*b as f64) < *a {
                            min_val = arg;
                        }
                    }
                    _ => {
                        return Err(RuntimeError {
                            message: "min() requires all arguments to be numbers".to_string(),
                        })
                    }
                }
            }
            Ok(min_val.clone())
        }
        "read_file" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "read_file() takes exactly 1 argument, the file path".to_string(),
                });
            }
            if let Value::String(path) = &args[0] {
                match std::fs::read_to_string(path) {
                    Ok(contents) => Ok(Value::String(contents)),
                    Err(error) => Err(RuntimeError {
                        message: format!("read_file() failed for '{path}': {error}"),
                    }),
                }
            } else {
                Err(RuntimeError {
                    message: "read_file() requires a string file path".to_string(),
                })
            }
        }
        "write_file" => {
            if args.len() != 2 {
                return Err(RuntimeError {
                    message: "write_file() takes exactly 2 arguments, the file path and content"
                        .to_string(),
                });
            }
            if let (Value::String(path), Value::String(content)) = (&args[0], &args[1]) {
                match std::fs::write(path, content) {
                    Ok(_) => Ok(Value::Nil),
                    Err(error) => Err(RuntimeError {
                        message: format!("write_file() failed for '{path}': {error}"),
                    }),
                }
            } else {
                Err(RuntimeError {
                    message: "write_file() requires a string file path and content".to_string(),
                })
            }
        }
        "read_bytes" => {
            let [Value::String(path)] = args.as_slice() else {
                return Err(RuntimeError {
                    message: "read_bytes() requires one string path".to_string(),
                });
            };
            let bytes = std::fs::read(path).map_err(|error| RuntimeError {
                message: format!("read_bytes() failed for '{path}': {error}"),
            })?;
            Ok(Value::array(
                bytes
                    .into_iter()
                    .map(|byte| Value::Integer(i64::from(byte)))
                    .collect(),
            ))
        }
        "write_bytes" => {
            let [Value::String(path), Value::Array(values)] = args.as_slice() else {
                return Err(RuntimeError {
                    message: "write_bytes() requires a string path and an array of bytes"
                        .to_string(),
                });
            };
            let values = values.borrow();
            let mut bytes = Vec::with_capacity(values.len());
            for (index, value) in values.iter().enumerate() {
                let Value::Integer(number) = value else {
                    return Err(RuntimeError {
                        message: format!(
                            "write_bytes() item {index} must be an integer from 0 to 255"
                        ),
                    });
                };
                let byte = u8::try_from(*number).map_err(|_| RuntimeError {
                    message: format!("write_bytes() item {index} must be an integer from 0 to 255"),
                })?;
                bytes.push(byte);
            }
            std::fs::write(path, bytes).map_err(|error| RuntimeError {
                message: format!("write_bytes() failed for '{path}': {error}"),
            })?;
            Ok(Value::Nil)
        }
        "max" => {
            if args.is_empty() {
                return Err(RuntimeError {
                    message: "max() requires at least 1 argument".to_string(),
                });
            }
            let mut max_val = &args[0];
            for arg in &args[1..] {
                match (max_val, arg) {
                    (Value::Integer(a), Value::Integer(b)) => {
                        if b > a {
                            max_val = arg;
                        }
                    }
                    (Value::Float(a), Value::Float(b)) => {
                        if b > a {
                            max_val = arg;
                        }
                    }
                    (Value::Integer(a), Value::Float(b)) => {
                        if *b > (*a as f64) {
                            max_val = arg;
                        }
                    }
                    (Value::Float(a), Value::Integer(b)) => {
                        if (*b as f64) > *a {
                            max_val = arg;
                        }
                    }
                    _ => {
                        return Err(RuntimeError {
                            message: "max() requires all arguments to be numbers".to_string(),
                        })
                    }
                }
            }
            Ok(max_val.clone())
        }
        "len" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "len() takes exactly 1 argument".to_string(),
                });
            }
            match &args[0] {
                Value::Array(arr) => Ok(Value::Integer(arr.borrow().len() as i64)),
                Value::String(s) => Ok(Value::Integer(s.chars().count() as i64)),
                _ => Err(RuntimeError {
                    message: "len() requires an array or string".to_string(),
                }),
            }
        }
        "sum" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "sum() takes exactly 1 argument".to_string(),
                });
            }
            match &args[0] {
                Value::Array(arr) => {
                    let arr = arr.borrow();
                    let mut sum = 0.0;
                    let mut is_int = true;
                    for val in arr.iter() {
                        match val {
                            Value::Integer(n) => sum += *n as f64,
                            Value::Float(f) => {
                                sum += f;
                                is_int = false;
                            }
                            _ => {
                                return Err(RuntimeError {
                                    message: "sum() requires an array of numbers".to_string(),
                                })
                            }
                        }
                    }
                    if is_int && sum.fract() == 0.0 {
                        Ok(Value::Integer(sum as i64))
                    } else {
                        Ok(Value::Float(sum))
                    }
                }
                _ => Err(RuntimeError {
                    message: "sum() requires an array".to_string(),
                }),
            }
        }
        "map" => {
            // map is implemented specially in the interpreter to support lambdas
            // This is a fallback that just returns the array
            if args.len() != 2 {
                return Err(RuntimeError {
                    message: "map() takes exactly 2 arguments (array, function)".to_string(),
                });
            }
            match &args[0] {
                // arr.clone() is already the right Rc<RefCell<...>> -- this stub just
                // hands back the same array unchanged, the real logic lives in the
                // interpreter's higher-order-function dispatch.
                Value::Array(arr) => Ok(Value::Array(arr.clone())),
                _ => Err(RuntimeError {
                    message: "map() requires an array".to_string(),
                }),
            }
        }
        "filter" => {
            // filter is implemented specially in the interpreter to support lambdas
            if args.len() != 2 {
                return Err(RuntimeError {
                    message: "filter() takes exactly 2 arguments (array, function)".to_string(),
                });
            }
            match &args[0] {
                Value::Array(arr) => Ok(Value::Array(arr.clone())),
                _ => Err(RuntimeError {
                    message: "filter() requires an array".to_string(),
                }),
            }
        }
        "reduce" => {
            // reduce is implemented specially in the interpreter to support lambdas
            if args.len() != 3 {
                return Err(RuntimeError {
                    message: "reduce() takes exactly 3 arguments (array, function, initial)"
                        .to_string(),
                });
            }
            match &args[0] {
                Value::Array(_arr) => Ok(args[2].clone()),
                _ => Err(RuntimeError {
                    message: "reduce() requires an array".to_string(),
                }),
            }
        }
        "upper" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "upper() takes exactly 1 argument".to_string(),
                });
            }
            match &args[0] {
                Value::String(s) => Ok(Value::String(s.to_uppercase())),
                _ => Err(RuntimeError {
                    message: "upper() requires a string".to_string(),
                }),
            }
        }
        "lower" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "lower() takes exactly 1 argument".to_string(),
                });
            }
            match &args[0] {
                Value::String(s) => Ok(Value::String(s.to_lowercase())),
                _ => Err(RuntimeError {
                    message: "lower() requires a string".to_string(),
                }),
            }
        }
        "trim" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "trim() takes exactly 1 argument".to_string(),
                });
            }
            match &args[0] {
                Value::String(s) => Ok(Value::String(s.trim().to_string())),
                _ => Err(RuntimeError {
                    message: "trim() requires a string".to_string(),
                }),
            }
        }
        "split" => {
            if args.len() != 2 {
                return Err(RuntimeError {
                    message: "split() takes exactly 2 arguments (string to split and delimiter)"
                        .to_string(),
                });
            }

            match (&args[0], &args[1]) {
                (Value::String(s), Value::String(delim)) => {
                    let parts: Vec<_> = if delim.is_empty() {
                        // Split into individual characters
                        s.chars().map(|c| Value::String(c.to_string())).collect()
                    } else {
                        s.split(delim.as_str())
                            .map(|part| Value::String(part.to_string()))
                            .collect()
                    };
                    Ok(Value::array(parts))
                }
                _ => Err(RuntimeError {
                    message: "split() requires a string and a string delimiter".to_string(),
                }),
            }
        }
        "join" => {
            if args.len() != 2 {
                return Err(RuntimeError {
                    message: "join() takes exactly 2 arguments (array to join and delimiter)"
                        .to_string(),
                });
            }

            match (&args[0], &args[1]) {
                (Value::Array(strings), Value::String(delim)) => {
                    let joined = strings
                        .borrow()
                        .iter()
                        .map(|v| match v {
                            Value::String(s) => s.clone(),
                            _ => v.to_string(),
                        })
                        .collect::<Vec<String>>()
                        .join(delim);
                    Ok(Value::String(joined))
                }
                _ => Err(RuntimeError {
                    message: "join() requires an array and a string delimiter".to_string(),
                }),
            }
        }
        "replace" => {
            if args.len() != 3 {
                return Err(RuntimeError {
                    message: "replace() takes exactly 3 arguments (original string, pattern, replacement)".to_string(),
                });
            }

            match (&args[0], &args[1], &args[2]) {
                (Value::String(original), Value::String(pattern), Value::String(replacement)) => {
                    let replaced = original.replace(pattern, replacement);
                    Ok(Value::String(replaced))
                }
                _ => Err(RuntimeError {
                    message: "replace() requires three string arguments".to_string(),
                }),
            }
        }
        "repeat" => {
            if args.len() != 2 {
                return Err(RuntimeError {
                    message: "repeat() takes exactly 2 arguments (string and count)".to_string(),
                });
            }

            match (&args[0], &args[1]) {
                (Value::String(s), Value::Integer(n)) => {
                    if *n < 0 {
                        return Err(RuntimeError {
                            message: "repeat() count cannot be negative".to_string(),
                        });
                    }
                    let repeated = s.repeat(*n as usize);
                    Ok(Value::String(repeated))
                }
                _ => Err(RuntimeError {
                    message: "repeat() requires a string and an integer".to_string(),
                }),
            }
        }
        "type_of" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "type_of() takes exactly 1 argument".to_string(),
                });
            }
            Ok(Value::String(args[0].type_name().to_string()))
        }
        "push" => {
            if args.len() != 2 {
                return Err(RuntimeError {
                    message: "push() takes exactly 2 arguments (array and value)".to_string(),
                });
            }
            match &args[0] {
                Value::Array(arr) => {
                    arr.borrow_mut().push(args[1].clone());
                    Ok(args[0].clone())
                }
                _ => Err(RuntimeError {
                    message: "push() requires an array as first argument".to_string(),
                }),
            }
        }
        "pop" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "pop() takes exactly 1 argument (array)".to_string(),
                });
            }
            match &args[0] {
                Value::Array(arr) => {
                    if arr.borrow().is_empty() {
                        return Err(RuntimeError {
                            message: "pop() cannot pop from empty array".to_string(),
                        });
                    }
                    let popped = arr.borrow_mut().pop().unwrap();
                    Ok(popped)
                }
                _ => Err(RuntimeError {
                    message: "pop() requires an array".to_string(),
                }),
            }
        }
        "parse_json" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "parse_json() takes exactly 1 argument (JSON string)".to_string(),
                });
            }
            if let Value::String(json_str) = &args[0] {
                match serde_json::from_str::<serde_json::Value>(json_str) {
                    Ok(json_value) => Ok(json_to_ject_value(json_value)),
                    Err(e) => Err(RuntimeError {
                        message: format!("Failed to parse JSON: {}", e),
                    }),
                }
            } else {
                Err(RuntimeError {
                    message: "parse_json() requires a string argument".to_string(),
                })
            }
        }
        "to_json" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "to_json() takes exactly 1 argument".to_string(),
                });
            }
            match ject_value_to_json(&args[0]) {
                Ok(json_value) => match serde_json::to_string(&json_value) {
                    Ok(json_str) => Ok(Value::String(json_str)),
                    Err(e) => Err(RuntimeError {
                        message: format!("Failed to serialize to JSON: {}", e),
                    }),
                },
                Err(e) => Err(e),
            }
        }
        "to_json_pretty" => {
            let [value, Value::Integer(indent)] = args.as_slice() else {
                return Err(RuntimeError {
                    message: "to_json_pretty() requires a value and integer indent".to_string(),
                });
            };
            let indent = usize::try_from(*indent)
                .ok()
                .filter(|indent| *indent <= 16)
                .ok_or_else(|| RuntimeError {
                    message: "to_json_pretty() indent must be from 0 to 16".to_string(),
                })?;
            let json = ject_value_to_json(value)?;
            let spaces = vec![b' '; indent];
            let formatter = serde_json::ser::PrettyFormatter::with_indent(&spaces);
            let mut output = Vec::new();
            let mut serializer = serde_json::Serializer::with_formatter(&mut output, formatter);
            json.serialize(&mut serializer)
                .map_err(|error| RuntimeError {
                    message: format!("to_json_pretty() failed: {error}"),
                })?;
            String::from_utf8(output)
                .map(Value::String)
                .map_err(|error| RuntimeError {
                    message: format!("to_json_pretty() produced invalid UTF-8: {error}"),
                })
        }
        "char_at" => {
            if args.len() != 2 {
                return Err(RuntimeError {
                    message: "char_at() takes exactly 2 arguments (string and index)".to_string(),
                });
            }
            match (&args[0], &args[1]) {
                (Value::String(s), Value::Integer(idx)) => {
                    let chars: Vec<char> = s.chars().collect();
                    let index = *idx as usize;
                    if index < chars.len() {
                        Ok(Value::String(chars[index].to_string()))
                    } else {
                        Err(RuntimeError {
                            message: "String index out of bounds".to_string(),
                        })
                    }
                }
                _ => Err(RuntimeError {
                    message: "char_at() requires a string and an integer index".to_string(),
                }),
            }
        }
        "substring" => {
            match args.len() {
                2 => {
                    // substring(string, start) - from start to end
                    match (&args[0], &args[1]) {
                        (Value::String(s), Value::Integer(start)) => {
                            let chars: Vec<char> = s.chars().collect();
                            let start_idx = *start as usize;
                            if start_idx <= chars.len() {
                                let result: String = chars[start_idx..].iter().collect();
                                Ok(Value::String(result))
                            } else {
                                Ok(Value::String(String::new()))
                            }
                        }
                        _ => Err(RuntimeError {
                            message: "substring() requires a string and integer indices"
                                .to_string(),
                        }),
                    }
                }
                3 => {
                    // substring(string, start, end)
                    match (&args[0], &args[1], &args[2]) {
                        (Value::String(s), Value::Integer(start), Value::Integer(end)) => {
                            let chars: Vec<char> = s.chars().collect();
                            let start_idx = (*start as usize).min(chars.len());
                            let end_idx = (*end as usize).min(chars.len());
                            if start_idx <= end_idx {
                                let result: String = chars[start_idx..end_idx].iter().collect();
                                Ok(Value::String(result))
                            } else {
                                Ok(Value::String(String::new()))
                            }
                        }
                        _ => Err(RuntimeError {
                            message: "substring() requires a string and integer indices"
                                .to_string(),
                        }),
                    }
                }
                _ => Err(RuntimeError {
                    message: "substring() takes 2 or 3 arguments".to_string(),
                }),
            }
        }
        "range" => {
            match args.len() {
                1 => {
                    // range(n) -> [0, 1, 2, ..., n-1]
                    match &args[0] {
                        Value::Integer(n) => {
                            let mut result = Vec::new();
                            for i in 0..*n {
                                result.push(Value::Integer(i));
                            }
                            Ok(Value::array(result))
                        }
                        _ => Err(RuntimeError {
                            message: "range() requires an integer".to_string(),
                        }),
                    }
                }
                2 => {
                    // range(start, end) -> [start, start+1, ..., end-1]
                    match (&args[0], &args[1]) {
                        (Value::Integer(start), Value::Integer(end)) => {
                            let mut result = Vec::new();
                            for i in *start..*end {
                                result.push(Value::Integer(i));
                            }
                            Ok(Value::array(result))
                        }
                        _ => Err(RuntimeError {
                            message: "range() requires integers".to_string(),
                        }),
                    }
                }
                3 => {
                    // range(start, end, step) -> [start, start+step, start+2*step, ...]
                    match (&args[0], &args[1], &args[2]) {
                        (Value::Integer(start), Value::Integer(end), Value::Integer(step)) => {
                            if *step == 0 {
                                return Err(RuntimeError {
                                    message: "range() step cannot be zero".to_string(),
                                });
                            }
                            let mut result = Vec::new();
                            let mut current = *start;
                            if *step > 0 {
                                while current < *end {
                                    result.push(Value::Integer(current));
                                    current =
                                        current.checked_add(*step).ok_or_else(|| RuntimeError {
                                            message: "range() integer overflow".to_string(),
                                        })?;
                                }
                            } else {
                                while current > *end {
                                    result.push(Value::Integer(current));
                                    current =
                                        current.checked_add(*step).ok_or_else(|| RuntimeError {
                                            message: "range() integer overflow".to_string(),
                                        })?;
                                }
                            }
                            Ok(Value::array(result))
                        }
                        _ => Err(RuntimeError {
                            message: "range() requires integers".to_string(),
                        }),
                    }
                }
                _ => Err(RuntimeError {
                    message: "range() takes 1, 2, or 3 arguments".to_string(),
                }),
            }
        }
        "random" => {
            if !args.is_empty() {
                return Err(RuntimeError {
                    message: "random() takes no arguments".to_string(),
                });
            }
            // Generate a random float between 0.0 and 1.0
            use std::collections::hash_map::DefaultHasher;
            use std::hash::{Hash, Hasher};
            use std::time::{SystemTime, UNIX_EPOCH};

            let mut hasher = DefaultHasher::new();
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
                .hash(&mut hasher);
            let hash = hasher.finish();
            let random_val = (hash as f64) / (u64::MAX as f64);
            Ok(Value::Float(random_val))
        }

        // Array functions
        "first" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "first() takes exactly 1 argument (array)".to_string(),
                });
            }
            match &args[0] {
                Value::Array(arr) => {
                    let arr = arr.borrow();
                    if arr.is_empty() {
                        Ok(Value::Nil)
                    } else {
                        Ok(arr[0].clone())
                    }
                }
                _ => Err(RuntimeError {
                    message: "first() requires an array".to_string(),
                }),
            }
        }
        "last" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "last() takes exactly 1 argument (array)".to_string(),
                });
            }
            match &args[0] {
                Value::Array(arr) => {
                    let arr = arr.borrow();
                    if arr.is_empty() {
                        Ok(Value::Nil)
                    } else {
                        Ok(arr[arr.len() - 1].clone())
                    }
                }
                _ => Err(RuntimeError {
                    message: "last() requires an array".to_string(),
                }),
            }
        }
        "take" => {
            if args.len() != 2 {
                return Err(RuntimeError {
                    message: "take() takes exactly 2 arguments (array, count)".to_string(),
                });
            }
            match (&args[0], &args[1]) {
                (Value::Array(arr), Value::Integer(n)) => {
                    let arr = arr.borrow();
                    let count = (*n).max(0) as usize;
                    let count = count.min(arr.len());
                    Ok(Value::array(arr[..count].to_vec()))
                }
                _ => Err(RuntimeError {
                    message: "take() requires an array and an integer".to_string(),
                }),
            }
        }
        "zip" => {
            if args.len() != 2 {
                return Err(RuntimeError {
                    message: "zip() takes exactly 2 arguments (array1, array2)".to_string(),
                });
            }
            match (&args[0], &args[1]) {
                (Value::Array(arr1), Value::Array(arr2)) => {
                    let arr1 = arr1.borrow();
                    let arr2 = arr2.borrow();
                    let min_len = arr1.len().min(arr2.len());
                    let zipped: Vec<Value> = arr1
                        .iter()
                        .zip(arr2.iter())
                        .take(min_len)
                        .map(|(a, b)| Value::array(vec![a.clone(), b.clone()]))
                        .collect();
                    Ok(Value::array(zipped))
                }
                _ => Err(RuntimeError {
                    message: "zip() requires two arrays".to_string(),
                }),
            }
        }
        "enumerate" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "enumerate() takes exactly 1 argument (array)".to_string(),
                });
            }
            match &args[0] {
                Value::Array(arr) => {
                    let enumerated: Vec<Value> = arr
                        .borrow()
                        .iter()
                        .enumerate()
                        .map(|(i, v)| Value::array(vec![Value::Integer(i as i64), v.clone()]))
                        .collect();
                    Ok(Value::array(enumerated))
                }
                _ => Err(RuntimeError {
                    message: "enumerate() requires an array".to_string(),
                }),
            }
        }
        "unique" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "unique() takes exactly 1 argument (array)".to_string(),
                });
            }
            match &args[0] {
                Value::Array(arr) => {
                    let mut seen = Vec::new();
                    let mut unique = Vec::new();
                    for item in arr.borrow().iter() {
                        if !seen.contains(item) {
                            seen.push(item.clone());
                            unique.push(item.clone());
                        }
                    }
                    Ok(Value::array(unique))
                }
                _ => Err(RuntimeError {
                    message: "unique() requires an array".to_string(),
                }),
            }
        }
        "to_uarray" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "to_uarray() takes exactly 1 argument (array)".to_string(),
                });
            }
            match &args[0] {
                Value::Array(arr) => {
                    // Convert array to unique array (deduplicate)
                    let mut seen = std::collections::HashSet::new();
                    let mut unique = Vec::new();
                    for item in arr.borrow().iter() {
                        let key = item.to_string();
                        if !seen.contains(&key) {
                            seen.insert(key);
                            unique.push(item.clone());
                        }
                    }
                    Ok(Value::UniqueArray(unique))
                }
                Value::UniqueArray(uarr) => {
                    // Already a unique array, return copy
                    Ok(Value::UniqueArray(uarr.clone()))
                }
                _ => Err(RuntimeError {
                    message: "to_uarray() requires an array".to_string(),
                }),
            }
        }
        "contains" => {
            if args.len() != 2 {
                return Err(RuntimeError {
                    message: "contains() takes exactly 2 arguments (array, value)".to_string(),
                });
            }
            match (&args[0], &args[1]) {
                (Value::Array(arr), value) => Ok(Value::Bool(arr.borrow().contains(value))),
                _ => Err(RuntimeError {
                    message: "contains() requires an array and a value".to_string(),
                }),
            }
        }
        "index_of" => {
            if args.len() != 2 {
                return Err(RuntimeError {
                    message: "index_of() takes exactly 2 arguments (array, value)".to_string(),
                });
            }
            match (&args[0], &args[1]) {
                (Value::Array(arr), value) => Ok(Value::Integer(
                    arr.borrow()
                        .iter()
                        .position(|x| x == value)
                        .map_or(-1, |i| i as i64),
                )),
                _ => Err(RuntimeError {
                    message: "index_of() requires an array and a value".to_string(),
                }),
            }
        }
        "slice" => {
            if args.len() != 3 {
                return Err(RuntimeError {
                    message: "slice() takes exactly 3 arguments (array, start, end)".to_string(),
                });
            }
            match (&args[0], &args[1], &args[2]) {
                (Value::Array(arr), Value::Integer(start), Value::Integer(end)) => {
                    let arr = arr.borrow();
                    let start = *start as usize;
                    let end = (*end as usize).min(arr.len());
                    if start <= end {
                        Ok(Value::array(arr[start..end].to_vec()))
                    } else {
                        Err(RuntimeError {
                            message: "slice() start index must be less than or equal to end index"
                                .to_string(),
                        })
                    }
                }
                _ => Err(RuntimeError {
                    message: "slice() requires an array and two integers".to_string(),
                }),
            }
        }
        "title_case" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "title_case() takes exactly 1 argument (string)".to_string(),
                });
            }
            match &args[0] {
                Value::String(s) => {
                    let titled: String = s
                        .split_whitespace()
                        .map(|word| {
                            let mut chars = word.chars();
                            if let Some(first) = chars.next() {
                                first.to_uppercase().collect::<String>() + chars.as_str()
                            } else {
                                String::new()
                            }
                        })
                        .collect::<Vec<_>>()
                        .join(" ");
                    Ok(Value::String(titled))
                }
                _ => Err(RuntimeError {
                    message: "title_case() requires a string".to_string(),
                }),
            }
        }
        "count" => {
            if args.len() != 2 {
                return Err(RuntimeError {
                    message: "count() takes exactly 2 arguments (string, substring)".to_string(),
                });
            }
            match (&args[0], &args[1]) {
                (Value::String(s), Value::String(sub)) => {
                    Ok(Value::Integer(s.matches(sub).count() as i64))
                }
                _ => Err(RuntimeError {
                    message: "count() requires two strings".to_string(),
                }),
            }
        }
        "lines" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "lines() takes exactly 1 argument (string)".to_string(),
                });
            }
            match &args[0] {
                Value::String(s) => {
                    let lines: Vec<Value> = s
                        .lines()
                        .map(|line| Value::String(line.to_string()))
                        .collect();
                    Ok(Value::array(lines))
                }
                _ => Err(RuntimeError {
                    message: "lines() requires a string".to_string(),
                }),
            }
        }
        "gcd" => {
            if args.len() != 2 {
                return Err(RuntimeError {
                    message: "gcd() takes exactly 2 arguments (int, int)".to_string(),
                });
            }
            match (&args[0], &args[1]) {
                (Value::Integer(a), Value::Integer(b)) => {
                    let magnitude = integer_gcd(a.unsigned_abs(), b.unsigned_abs());
                    i64::try_from(magnitude)
                        .map(Value::Integer)
                        .map_err(|_| RuntimeError::integer_overflow("gcd()"))
                }
                _ => Err(RuntimeError {
                    message: "gcd() requires two integers".to_string(),
                }),
            }
        }
        "lcm" => {
            if args.len() != 2 {
                return Err(RuntimeError {
                    message: "lcm() takes exactly 2 arguments (int, int)".to_string(),
                });
            }
            match (&args[0], &args[1]) {
                (Value::Integer(a), Value::Integer(b)) => {
                    let (a, b) = (a.unsigned_abs(), b.unsigned_abs());
                    if a == 0 || b == 0 {
                        return Ok(Value::Integer(0));
                    }
                    (a / integer_gcd(a, b))
                        .checked_mul(b)
                        .and_then(|value| i64::try_from(value).ok())
                        .map(Value::Integer)
                        .ok_or_else(|| RuntimeError::integer_overflow("lcm()"))
                }
                _ => Err(RuntimeError {
                    message: "lcm() requires two integers".to_string(),
                }),
            }
        }
        "is_prime" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "is_prime() takes exactly 1 argument (int)".to_string(),
                });
            }
            match &args[0] {
                Value::Integer(n) => {
                    if *n <= 1 {
                        return Ok(Value::Bool(false));
                    }
                    for i in 2..=((*n as f64).sqrt() as i64) {
                        if *n % i == 0 {
                            return Ok(Value::Bool(false));
                        }
                    }
                    Ok(Value::Bool(true))
                }
                _ => Err(RuntimeError {
                    message: "is_prime() requires an integer".to_string(),
                }),
            }
        }
        "to_octal" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "to_octal() takes exactly 1 argument (int)".to_string(),
                });
            }
            match &args[0] {
                Value::Integer(n) => Ok(Value::String(format!("{:o}", n))),
                _ => Err(RuntimeError {
                    message: "to_octal() requires an integer".to_string(),
                }),
            }
        }
        "from_octal" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "from_octal() takes exactly 1 argument (string)".to_string(),
                });
            }
            match &args[0] {
                Value::String(s) => match i64::from_str_radix(s, 8) {
                    Ok(num) => Ok(Value::Integer(num)),
                    Err(_) => Err(RuntimeError {
                        message: "Invalid octal string".to_string(),
                    }),
                },
                _ => Err(RuntimeError {
                    message: "from_octal() requires a string".to_string(),
                }),
            }
        }
        "to_hex" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "to_hex() takes exactly 1 argument (int)".to_string(),
                });
            }
            match &args[0] {
                Value::Integer(n) => Ok(Value::String(format!("{:x}", n))),
                _ => Err(RuntimeError {
                    message: "to_hex() requires an integer".to_string(),
                }),
            }
        }
        "from_hex" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "from_hex() takes exactly 1 argument (string)".to_string(),
                });
            }
            match &args[0] {
                Value::String(s) => match i64::from_str_radix(s, 16) {
                    Ok(num) => Ok(Value::Integer(num)),
                    Err(_) => Err(RuntimeError {
                        message: "Invalid hexadecimal string".to_string(),
                    }),
                },
                _ => Err(RuntimeError {
                    message: "from_hex() requires a string".to_string(),
                }),
            }
        }
        "base_repr" => {
            if args.len() != 2 {
                return Err(RuntimeError {
                    message: "base_repr() takes exactly 2 arguments (int, base)".to_string(),
                });
            }
            match (&args[0], &args[1]) {
                (Value::Integer(n), Value::Integer(base)) => {
                    if !(*base == 2 || *base == 8 || *base == 10 || *base == 16) {
                        return Err(RuntimeError {
                            message: "base_repr() supports only base 2, 8, 10, or 16".to_string(),
                        });
                    }
                    let representation = match *base {
                        2 => format!("{:b}", n),
                        8 => format!("{:o}", n),
                        10 => n.to_string(),
                        16 => format!("{:x}", n),
                        _ => unreachable!(),
                    };
                    Ok(Value::String(representation))
                }
                _ => Err(RuntimeError {
                    message: "base_repr() requires an integer and a base".to_string(),
                }),
            }
        }
        "from_base" => {
            if args.len() != 2 {
                return Err(RuntimeError {
                    message: "from_base() takes exactly 2 arguments (string, base)".to_string(),
                });
            }
            match (&args[0], &args[1]) {
                (Value::String(s), Value::Integer(base)) => {
                    match i64::from_str_radix(s, *base as u32) {
                        Ok(num) => Ok(Value::Integer(num)),
                        Err(_) => Err(RuntimeError {
                            message: format!("Invalid string for base {}", base).to_string(),
                        }),
                    }
                }
                _ => Err(RuntimeError {
                    message: "from_base() requires a string and a base".to_string(),
                }),
            }
        }
        "drop" => {
            if args.len() != 2 {
                return Err(RuntimeError {
                    message: "drop() takes exactly 2 arguments (array, count)".to_string(),
                });
            }
            match (&args[0], &args[1]) {
                (Value::Array(arr), Value::Integer(n)) => {
                    let arr = arr.borrow();
                    let count = (*n).max(0) as usize;
                    let count = count.min(arr.len());
                    Ok(Value::array(arr[count..].to_vec()))
                }
                _ => Err(RuntimeError {
                    message: "drop() requires an array and an integer".to_string(),
                }),
            }
        }
        "concat" => {
            if args.len() != 2 {
                return Err(RuntimeError {
                    message: "concat() takes exactly 2 arguments (array, array)".to_string(),
                });
            }
            match (&args[0], &args[1]) {
                (Value::Array(arr1), Value::Array(arr2)) => {
                    let mut result = arr1.borrow().clone();
                    result.extend(arr2.borrow().iter().cloned());
                    Ok(Value::array(result))
                }
                _ => Err(RuntimeError {
                    message: "concat() requires two arrays".to_string(),
                }),
            }
        }
        "flatten" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "flatten() takes exactly 1 argument (array)".to_string(),
                });
            }
            match &args[0] {
                Value::Array(arr) => {
                    let mut result = Vec::new();
                    for item in arr.borrow().iter() {
                        match item {
                            Value::Array(inner) => result.extend(inner.borrow().iter().cloned()),
                            _ => result.push(item.clone()),
                        }
                    }
                    Ok(Value::array(result))
                }
                _ => Err(RuntimeError {
                    message: "flatten() requires an array".to_string(),
                }),
            }
        }

        // String functions
        "capitalize" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "capitalize() takes exactly 1 argument".to_string(),
                });
            }
            match &args[0] {
                Value::String(s) => {
                    let mut chars: Vec<char> = s.chars().collect();
                    if !chars.is_empty() {
                        chars[0] = chars[0].to_uppercase().next().unwrap_or(chars[0]);
                        for character in chars.iter_mut().skip(1) {
                            *character = character.to_lowercase().next().unwrap_or(*character);
                        }
                    }
                    Ok(Value::String(chars.into_iter().collect()))
                }
                _ => Err(RuntimeError {
                    message: "capitalize() requires a string".to_string(),
                }),
            }
        }
        "is_empty" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "is_empty() takes exactly 1 argument".to_string(),
                });
            }
            match &args[0] {
                Value::String(s) => Ok(Value::Bool(s.is_empty())),
                Value::Array(arr) => Ok(Value::Bool(arr.borrow().is_empty())),
                _ => Ok(Value::Bool(false)),
            }
        }
        "is_numeric" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "is_numeric() takes exactly 1 argument".to_string(),
                });
            }
            match &args[0] {
                Value::String(s) => Ok(Value::Bool(s.parse::<f64>().is_ok())),
                Value::Integer(_) | Value::Float(_) => Ok(Value::Bool(true)),
                _ => Ok(Value::Bool(false)),
            }
        }
        "word_count" => match args.as_slice() {
            [Value::String(text)] => Ok(Value::Integer(text.split_whitespace().count() as i64)),
            _ => Err(RuntimeError {
                message: "word_count() requires exactly one string".into(),
            }),
        },
        "to_char_codes" => match args.as_slice() {
            [Value::String(text)] => Ok(Value::array(
                text.chars()
                    .map(|ch| Value::Integer(i64::from(u32::from(ch))))
                    .collect(),
            )),
            _ => Err(RuntimeError {
                message: "to_char_codes() requires exactly one string".into(),
            }),
        },
        "from_char_codes" => {
            let decode = |codes: &[Value]| {
                let mut text = String::new();
                for (index, value) in codes.iter().enumerate() {
                    let character = match value {
                        Value::Integer(code) => u32::try_from(*code).ok().and_then(char::from_u32),
                        _ => None,
                    }.ok_or_else(|| RuntimeError {
                        message: format!(
                            "from_char_codes() entry at index {index} must be a Unicode scalar integer"
                        ),
                    })?;
                    text.push(character);
                }
                Ok(Value::String(text))
            };
            match args.as_slice() {
                [Value::Array(codes)] => decode(&codes.borrow()),
                [Value::UniqueArray(codes)] => decode(codes),
                _ => Err(RuntimeError {
                    message: "from_char_codes() requires exactly one array".into(),
                }),
            }
        }
        "unicode_alphabetic" | "unicode_alphanumeric" => match args.as_slice() {
            [Value::String(text)] => {
                let predicate = if name == "unicode_alphabetic" {
                    char::is_alphabetic
                } else {
                    char::is_alphanumeric
                };
                Ok(Value::Bool(!text.is_empty() && text.chars().all(predicate)))
            }
            _ => Err(RuntimeError {
                message: format!("{name}() requires exactly one string"),
            }),
        },
        "is_alpha" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "is_alpha() takes exactly 1 argument".to_string(),
                });
            }
            match &args[0] {
                Value::String(s) => Ok(Value::Bool(s.chars().all(|c| c.is_alphabetic()))),
                _ => Ok(Value::Bool(false)),
            }
        }

        // Type conversion functions
        "to_int" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "to_int() takes exactly 1 argument".to_string(),
                });
            }
            match &args[0] {
                Value::Integer(n) => Ok(Value::Integer(*n)),
                Value::Float(f) => Ok(Value::Integer(*f as i64)),
                Value::String(s) => {
                    // Trim whitespace and try parsing
                    let trimmed = s.trim();
                    // Try parsing as integer first
                    if let Ok(n) = trimmed.parse::<i64>() {
                        Ok(Value::Integer(n))
                    } else if let Ok(f) = trimmed.parse::<f64>() {
                        // If it's a float string, floor it
                        Ok(Value::Integer(f.floor() as i64))
                    } else {
                        Err(RuntimeError {
                            message: format!("Cannot convert '{}' to integer", s),
                        })
                    }
                }
                Value::Bool(b) => Ok(Value::Integer(if *b { 1 } else { 0 })),
                _ => Err(RuntimeError {
                    message: format!("Cannot convert {} to integer", args[0].type_name()),
                }),
            }
        }
        "to_float" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "to_float() takes exactly 1 argument".to_string(),
                });
            }
            match &args[0] {
                Value::Integer(n) => Ok(Value::Float(*n as f64)),
                Value::Float(f) => Ok(Value::Float(*f)),
                Value::String(s) => {
                    // Trim whitespace and try parsing
                    let trimmed = s.trim();
                    match trimmed.parse::<f64>() {
                        Ok(f) => Ok(Value::Float(f)),
                        Err(_) => Err(RuntimeError {
                            message: format!("Cannot convert '{}' to float", s),
                        }),
                    }
                }
                _ => Err(RuntimeError {
                    message: format!("Cannot convert {} to float", args[0].type_name()),
                }),
            }
        }
        "to_string" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "to_string() takes exactly 1 argument".to_string(),
                });
            }
            Ok(Value::String(args[0].display()))
        }
        "to_bool" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "to_bool() takes exactly 1 argument".to_string(),
                });
            }
            match &args[0] {
                Value::Bool(b) => Ok(Value::Bool(*b)),
                Value::Integer(n) => Ok(Value::Bool(*n != 0)),
                Value::Float(f) => Ok(Value::Bool(*f != 0.0)),
                Value::String(s) => {
                    match s.to_lowercase().as_str() {
                        "true" | "1" | "yes" | "on" => Ok(Value::Bool(true)),
                        "false" | "0" | "no" | "off" | "" => Ok(Value::Bool(false)),
                        _ => Ok(Value::Bool(true)), // Non-empty strings are truthy by default
                    }
                }
                Value::Nil => Ok(Value::Bool(false)),
                _ => Ok(Value::Bool(args[0].is_truthy())),
            }
        }

        // Math functions
        "sign" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "sign() takes exactly 1 argument".to_string(),
                });
            }
            match &args[0] {
                Value::Integer(n) => Ok(Value::Integer(if *n > 0 {
                    1
                } else if *n < 0 {
                    -1
                } else {
                    0
                })),
                Value::Float(f) => Ok(Value::Integer(if *f > 0.0 {
                    1
                } else if *f < 0.0 {
                    -1
                } else {
                    0
                })),
                _ => Err(RuntimeError {
                    message: "sign() requires a number".to_string(),
                }),
            }
        }
        "factorial" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "factorial() takes exactly 1 argument".to_string(),
                });
            }
            match &args[0] {
                Value::Integer(n) => {
                    if *n < 0 {
                        return Err(RuntimeError {
                            message: "factorial() requires a non-negative integer".to_string(),
                        });
                    }
                    let mut result = 1i64;
                    for i in 1..=*n {
                        result = result
                            .checked_mul(i)
                            .ok_or_else(|| RuntimeError::integer_overflow("factorial()"))?;
                    }
                    Ok(Value::Integer(result))
                }
                _ => Err(RuntimeError {
                    message: "factorial() requires an integer".to_string(),
                }),
            }
        }
        "random_int" => {
            if args.len() != 2 {
                return Err(RuntimeError {
                    message: "random_int() takes exactly 2 arguments (min, max)".to_string(),
                });
            }
            match (&args[0], &args[1]) {
                (Value::Integer(min), Value::Integer(max)) => {
                    if min >= max {
                        return Err(RuntimeError {
                            message: "random_int() min must be less than max".to_string(),
                        });
                    }
                    let seed = SEED.fetch_add(1, Ordering::Relaxed);
                    let range = (*max as i128 - *min as i128) as u64;
                    let hash = seed.wrapping_mul(1103515245).wrapping_add(12345) % range;
                    let result = (*min as i128 + hash as i128) as i64;
                    Ok(Value::Integer(result))
                }
                _ => Err(RuntimeError {
                    message: "random_int() requires two integers".to_string(),
                }),
            }
        }

        // I/O functions
        "println" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "println() takes exactly 1 argument".to_string(),
                });
            }
            println!("{}", args[0]);
            Ok(Value::Nil)
        }
        "append_file" => {
            if args.len() != 2 {
                return Err(RuntimeError {
                    message: "append_file() takes exactly 2 arguments (path, content)".to_string(),
                });
            }
            match (&args[0], &args[1]) {
                (Value::String(path), Value::String(content)) => {
                    use std::io::Write;
                    let mut file = std::fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(path)
                        .map_err(|e| RuntimeError {
                            message: format!("append_file() failed to open file: {}", e),
                        })?;
                    file.write_all(content.as_bytes())
                        .map_err(|e| RuntimeError {
                            message: format!("append_file() failed to write: {}", e),
                        })?;
                    Ok(Value::Nil)
                }
                _ => Err(RuntimeError {
                    message: "append_file() requires two strings (path, content)".to_string(),
                }),
            }
        }
        "read_lines" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "read_lines() takes exactly 1 argument (path)".to_string(),
                });
            }
            match &args[0] {
                Value::String(path) => {
                    let content = std::fs::read_to_string(path).map_err(|e| RuntimeError {
                        message: format!("read_lines() failed to read file: {}", e),
                    })?;
                    let lines = content
                        .lines()
                        .map(|line| Value::String(line.to_string()))
                        .collect();
                    Ok(Value::array(lines))
                }
                _ => Err(RuntimeError {
                    message: "read_lines() requires a string path".to_string(),
                }),
            }
        }

        // File system functions
        "file_exists" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "file_exists() takes exactly 1 argument (path)".to_string(),
                });
            }
            match &args[0] {
                Value::String(path) => Ok(Value::Bool(std::path::Path::new(path).exists())),
                _ => Err(RuntimeError {
                    message: "file_exists() requires a string path".to_string(),
                }),
            }
        }
        "is_file" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "is_file() takes exactly 1 argument (path)".to_string(),
                });
            }
            match &args[0] {
                Value::String(path) => Ok(Value::Bool(std::path::Path::new(path).is_file())),
                _ => Err(RuntimeError {
                    message: "is_file() requires a string path".to_string(),
                }),
            }
        }
        "is_dir" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "is_dir() takes exactly 1 argument (path)".to_string(),
                });
            }
            match &args[0] {
                Value::String(path) => Ok(Value::Bool(std::path::Path::new(path).is_dir())),
                _ => Err(RuntimeError {
                    message: "is_dir() requires a string path".to_string(),
                }),
            }
        }
        "list_dir" => {
            let [Value::String(path)] = args.as_slice() else {
                return Err(RuntimeError {
                    message: "list_dir() requires one string path".to_string(),
                });
            };
            let entries = std::fs::read_dir(path).map_err(|error| RuntimeError {
                message: format!("list_dir() failed for '{path}': {error}"),
            })?;
            let mut names = Vec::new();
            for entry in entries {
                let entry = entry.map_err(|error| RuntimeError {
                    message: format!("list_dir() failed for '{path}': {error}"),
                })?;
                let name = entry.file_name().into_string().map_err(|_| RuntimeError {
                    message: format!(
                        "list_dir() found a non-UTF-8 filename in '{path}'; Ject paths must be UTF-8"
                    ),
                })?;
                names.push(name);
            }
            names.sort();
            Ok(Value::array(names.into_iter().map(Value::String).collect()))
        }
        "mkdir" => {
            let [Value::String(path)] = args.as_slice() else {
                return Err(RuntimeError {
                    message: "mkdir() requires one string path".to_string(),
                });
            };
            std::fs::create_dir_all(path).map_err(|error| RuntimeError {
                message: format!("mkdir() failed for '{path}': {error}"),
            })?;
            Ok(Value::Nil)
        }
        "remove_file" => {
            let [Value::String(path)] = args.as_slice() else {
                return Err(RuntimeError {
                    message: "remove_file() requires one string path".to_string(),
                });
            };
            std::fs::remove_file(path).map_err(|error| RuntimeError {
                message: format!("remove_file() failed for '{path}': {error}"),
            })?;
            Ok(Value::Nil)
        }
        "copy_file" => {
            let [Value::String(source), Value::String(destination)] = args.as_slice() else {
                return Err(RuntimeError {
                    message: "copy_file() requires string source and destination paths".to_string(),
                });
            };
            let mut input = std::fs::File::open(source).map_err(|error| RuntimeError {
                message: format!("copy_file() failed to open '{source}': {error}"),
            })?;
            let permissions = input
                .metadata()
                .map_err(|error| RuntimeError {
                    message: format!("copy_file() failed to inspect '{source}': {error}"),
                })?
                .permissions();
            let mut output = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(destination)
                .map_err(|error| RuntimeError {
                    message: format!(
                        "copy_file() failed to create '{destination}' without overwriting it: {error}"
                    ),
                })?;
            match std::io::copy(&mut input, &mut output) {
                Ok(bytes) => {
                    drop(output);
                    if let Err(error) = std::fs::set_permissions(destination, permissions) {
                        let _ = std::fs::remove_file(destination);
                        return Err(RuntimeError {
                            message: format!(
                                "copy_file() failed to preserve permissions on '{destination}': {error}"
                            ),
                        });
                    }
                    let bytes = match i64::try_from(bytes) {
                        Ok(bytes) => bytes,
                        Err(_) => {
                            let _ = std::fs::remove_file(destination);
                            return Err(RuntimeError {
                                message: "copy_file() copied more bytes than Ject can represent"
                                    .to_string(),
                            });
                        }
                    };
                    Ok(Value::Integer(bytes))
                }
                Err(error) => {
                    drop(output);
                    let _ = std::fs::remove_file(destination);
                    Err(RuntimeError {
                        message: format!(
                            "copy_file() failed from '{source}' to '{destination}': {error}"
                        ),
                    })
                }
            }
        }
        "remove_dir" => {
            let [Value::String(path), Value::Bool(recursive)] = args.as_slice() else {
                return Err(RuntimeError {
                    message: "remove_dir() requires a string path and boolean recursive flag"
                        .to_string(),
                });
            };
            let result = if *recursive {
                std::fs::remove_dir_all(path)
            } else {
                std::fs::remove_dir(path)
            };
            result.map_err(|error| RuntimeError {
                message: format!("remove_dir() failed for '{path}': {error}"),
            })?;
            Ok(Value::Nil)
        }

        "contains_str" => {
            if args.len() != 2 {
                return Err(RuntimeError {
                    message: "contains_str() takes exactly 2 arguments (string, substring)"
                        .to_string(),
                });
            }
            match (&args[0], &args[1]) {
                (Value::String(s), Value::String(sub)) => Ok(Value::Bool(s.contains(sub))),
                _ => Err(RuntimeError {
                    message: "contains_str() requires two strings".to_string(),
                }),
            }
        }
        "has_key" => {
            if args.len() != 2 {
                return Err(RuntimeError {
                    message: "has_key() takes exactly 2 arguments (dictionary, key)".to_string(),
                });
            }
            match (&args[0], &args[1]) {
                (Value::Dictionary(dict), Value::String(key)) => {
                    Ok(Value::Bool(dict.borrow().contains_key(key)))
                }
                _ => Err(RuntimeError {
                    message: "has_key() requires (dictionary, string)".to_string(),
                }),
            }
        }
        "delete" => {
            if args.len() != 2 {
                return Err(RuntimeError {
                    message: "delete() takes exactly 2 arguments (dictionary, key)".to_string(),
                });
            }
            match (&args[0], &args[1]) {
                (Value::Dictionary(dict), Value::String(key)) => {
                    let mut new_dict = dict.borrow().clone();
                    new_dict.remove(key);
                    Ok(Value::dictionary(new_dict))
                }
                _ => Err(RuntimeError {
                    message: "delete() requires (dictionary, string)".to_string(),
                }),
            }
        }
        "keys" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "keys() takes exactly 1 argument (dictionary)".to_string(),
                });
            }
            match &args[0] {
                Value::Dictionary(dict) => {
                    let mut keys: Vec<String> = dict.borrow().keys().cloned().collect();
                    keys.sort();
                    Ok(Value::array(keys.into_iter().map(Value::String).collect()))
                }
                _ => Err(RuntimeError {
                    message: "keys() requires a dictionary".to_string(),
                }),
            }
        }
        "values" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "values() takes exactly 1 argument (dictionary)".to_string(),
                });
            }
            match &args[0] {
                Value::Dictionary(dict) => {
                    // Deterministic order by sorting keys first.
                    let dict = dict.borrow();
                    let mut keys: Vec<String> = dict.keys().cloned().collect();
                    keys.sort();
                    let vals = keys
                        .into_iter()
                        .filter_map(|k| dict.get(&k).cloned())
                        .collect();
                    Ok(Value::array(vals))
                }
                _ => Err(RuntimeError {
                    message: "values() requires a dictionary".to_string(),
                }),
            }
        }
        "pad_left" => {
            if args.len() != 3 {
                return Err(RuntimeError {
                    message: "pad_left() takes exactly 3 arguments (string, length, padding)"
                        .to_string(),
                });
            }
            match (&args[0], &args[1], &args[2]) {
                (Value::String(s), Value::Integer(len), Value::String(pad)) => {
                    let target_len = *len as usize;
                    if s.len() >= target_len {
                        Ok(Value::String(s.clone()))
                    } else {
                        let pad_count = target_len - s.len();
                        let padding = pad.repeat(pad_count);
                        Ok(Value::String(format!("{}{}", padding, s)))
                    }
                }
                _ => Err(RuntimeError {
                    message: "pad_left() requires a string, integer length, and padding string"
                        .to_string(),
                }),
            }
        }
        "pad_right" => {
            if args.len() != 3 {
                return Err(RuntimeError {
                    message: "pad_right() takes exactly 3 arguments (string, length, padding)"
                        .to_string(),
                });
            }
            match (&args[0], &args[1], &args[2]) {
                (Value::String(s), Value::Integer(len), Value::String(pad)) => {
                    let target_len = *len as usize;
                    if s.len() >= target_len {
                        Ok(Value::String(s.clone()))
                    } else {
                        let pad_count = target_len - s.len();
                        let padding = pad.repeat(pad_count);
                        Ok(Value::String(format!("{}{}", s, padding)))
                    }
                }
                _ => Err(RuntimeError {
                    message: "pad_right() requires a string, integer length, and padding string"
                        .to_string(),
                }),
            }
        }
        "reverse_str" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "reverse_str() takes exactly 1 argument (string)".to_string(),
                });
            }
            match &args[0] {
                Value::String(s) => {
                    let reversed: String = s.chars().rev().collect();
                    Ok(Value::String(reversed))
                }
                _ => Err(RuntimeError {
                    message: "reverse_str() requires a string".to_string(),
                }),
            }
        }
        "assert" => {
            if args.is_empty() || args.len() > 2 {
                return Err(RuntimeError {
                    message: "assert() takes 1 or 2 arguments (condition, optional message)"
                        .to_string(),
                });
            }
            let condition = &args[0];
            if !condition.is_truthy() {
                let message = if args.len() == 2 {
                    match &args[1] {
                        Value::String(msg) => msg.clone(),
                        _ => "Assertion failed".to_string(),
                    }
                } else {
                    "Assertion failed".to_string()
                };
                return Err(RuntimeError { message });
            }
            Ok(Value::Nil)
        }

        // Collection functions
        "collection" => {
            // Creates a new empty collection or from array/string arguments
            let mut set = std::collections::HashSet::new();
            for arg in args {
                match arg {
                    Value::Array(arr) => {
                        for item in arr.borrow().iter() {
                            set.insert(item.to_string());
                        }
                    }
                    _ => {
                        set.insert(arg.to_string());
                    }
                }
            }
            Ok(Value::Collection(set))
        }
        "add_to" => {
            if args.len() != 2 {
                return Err(RuntimeError {
                    message: "add_to() takes exactly 2 arguments (collection, item)".to_string(),
                });
            }
            match &args[0] {
                Value::Collection(set) => {
                    let mut new_set = set.clone();
                    new_set.insert(args[1].to_string());
                    Ok(Value::Collection(new_set))
                }
                _ => Err(RuntimeError {
                    message: "add_to() requires a collection as first argument".to_string(),
                }),
            }
        }
        "remove_from" => {
            if args.len() != 2 {
                return Err(RuntimeError {
                    message: "remove_from() takes exactly 2 arguments (collection, item)"
                        .to_string(),
                });
            }
            match &args[0] {
                Value::Collection(set) => {
                    let mut new_set = set.clone();
                    new_set.remove(&args[1].to_string());
                    Ok(Value::Collection(new_set))
                }
                _ => Err(RuntimeError {
                    message: "remove_from() requires a collection as first argument".to_string(),
                }),
            }
        }
        "has" => {
            if args.len() != 2 {
                return Err(RuntimeError {
                    message: "has() takes exactly 2 arguments (collection, item)".to_string(),
                });
            }
            match &args[0] {
                Value::Collection(set) => Ok(Value::Bool(set.contains(&args[1].to_string()))),
                _ => Err(RuntimeError {
                    message: "has() requires a collection as first argument".to_string(),
                }),
            }
        }
        "union" => {
            if args.len() != 2 {
                return Err(RuntimeError {
                    message: "union() takes exactly 2 arguments (collection1, collection2)"
                        .to_string(),
                });
            }
            match (&args[0], &args[1]) {
                (Value::Collection(set1), Value::Collection(set2)) => {
                    let union_set: std::collections::HashSet<String> =
                        set1.union(set2).cloned().collect();
                    Ok(Value::Collection(union_set))
                }
                _ => Err(RuntimeError {
                    message: "union() requires two collections".to_string(),
                }),
            }
        }
        "intersect" => {
            if args.len() != 2 {
                return Err(RuntimeError {
                    message: "intersect() takes exactly 2 arguments (collection1, collection2)"
                        .to_string(),
                });
            }
            match (&args[0], &args[1]) {
                (Value::Collection(set1), Value::Collection(set2)) => {
                    let intersection_set: std::collections::HashSet<String> =
                        set1.intersection(set2).cloned().collect();
                    Ok(Value::Collection(intersection_set))
                }
                _ => Err(RuntimeError {
                    message: "intersect() requires two collections".to_string(),
                }),
            }
        }
        "difference" => {
            if args.len() != 2 {
                return Err(RuntimeError {
                    message: "difference() takes exactly 2 arguments (collection1, collection2)"
                        .to_string(),
                });
            }
            match (&args[0], &args[1]) {
                (Value::Collection(set1), Value::Collection(set2)) => {
                    let difference_set: std::collections::HashSet<String> =
                        set1.difference(set2).cloned().collect();
                    Ok(Value::Collection(difference_set))
                }
                _ => Err(RuntimeError {
                    message: "difference() requires two collections".to_string(),
                }),
            }
        }
        "size" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "size() takes exactly 1 argument (collection)".to_string(),
                });
            }
            match &args[0] {
                Value::Collection(set) => Ok(Value::Integer(set.len() as i64)),
                Value::Array(arr) => Ok(Value::Integer(arr.borrow().len() as i64)),
                Value::String(s) => Ok(Value::Integer(s.chars().count() as i64)),
                Value::Dictionary(dict) => Ok(Value::Integer(dict.borrow().len() as i64)),
                _ => Err(RuntimeError {
                    message: "size() requires a collection, array, string, or dictionary"
                        .to_string(),
                }),
            }
        }
        "is_subset" => {
            if args.len() != 2 {
                return Err(RuntimeError {
                    message: "is_subset() takes exactly 2 arguments (collection1, collection2)"
                        .to_string(),
                });
            }
            match (&args[0], &args[1]) {
                (Value::Collection(set1), Value::Collection(set2)) => {
                    Ok(Value::Bool(set1.is_subset(set2)))
                }
                _ => Err(RuntimeError {
                    message: "is_subset() requires two collections".to_string(),
                }),
            }
        }
        "is_superset" => {
            if args.len() != 2 {
                return Err(RuntimeError {
                    message: "is_superset() takes exactly 2 arguments (collection1, collection2)"
                        .to_string(),
                });
            }
            match (&args[0], &args[1]) {
                (Value::Collection(set1), Value::Collection(set2)) => {
                    Ok(Value::Bool(set1.is_superset(set2)))
                }
                _ => Err(RuntimeError {
                    message: "is_superset() requires two collections".to_string(),
                }),
            }
        }
        "clear_collection" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "clear_collection() takes exactly 1 argument (collection)".to_string(),
                });
            }
            match &args[0] {
                Value::Collection(_) => Ok(Value::Collection(std::collections::HashSet::new())),
                _ => Err(RuntimeError {
                    message: "clear_collection() requires a collection".to_string(),
                }),
            }
        }
        "to_array" => {
            if args.is_empty() || args.len() > 2 {
                return Err(RuntimeError {
                    message:
                        "to_array() takes 1 or 2 arguments (collection/string, optional delimiter)"
                            .to_string(),
                });
            }
            match &args[0] {
                Value::Collection(set) => {
                    if args.len() == 2 {
                        return Err(RuntimeError {
                            message: "to_array() delimiter parameter only works with strings"
                                .to_string(),
                        });
                    }
                    let mut items: Vec<String> = set.iter().cloned().collect();
                    items.sort(); // Sort for consistent output
                    let values: Vec<Value> = items.into_iter().map(Value::String).collect();
                    Ok(Value::array(values))
                }
                Value::UniqueArray(uarr) => {
                    // Convert unique array to regular array
                    if args.len() == 2 {
                        return Err(RuntimeError {
                            message: "to_array() delimiter parameter only works with strings"
                                .to_string(),
                        });
                    }
                    Ok(Value::array(uarr.clone()))
                }
                Value::String(s) => {
                    if args.len() == 2 {
                        // to_array(string, delimiter) - split by delimiter
                        match &args[1] {
                            Value::String(delimiter) => {
                                if delimiter.is_empty() {
                                    // Empty delimiter means split into characters (same as 1-arg version)
                                    let chars: Vec<Value> =
                                        s.chars().map(|c| Value::String(c.to_string())).collect();
                                    Ok(Value::array(chars))
                                } else {
                                    // Split by delimiter
                                    let parts: Vec<Value> = s
                                        .split(delimiter)
                                        .map(|part| Value::String(part.to_string()))
                                        .collect();
                                    Ok(Value::array(parts))
                                }
                            }
                            _ => Err(RuntimeError {
                                message: "to_array() delimiter must be a string".to_string(),
                            }),
                        }
                    } else {
                        // to_array(string) - split into characters
                        let chars: Vec<Value> =
                            s.chars().map(|c| Value::String(c.to_string())).collect();
                        Ok(Value::array(chars))
                    }
                }
                _ => Err(RuntimeError {
                    message: "to_array() requires a collection, unique array, or string"
                        .to_string(),
                }),
            }
        }

        "input" => {
            let prompt = if !args.is_empty() {
                match &args[0] {
                    Value::String(s) => s.clone(),
                    _ => "".to_string(),
                }
            } else {
                "".to_string()
            };

            if !prompt.is_empty() {
                print!("{}", prompt);
                use std::io::Write;
                std::io::stdout().flush().unwrap();
            }

            let mut line = String::new();
            match std::io::stdin().read_line(&mut line) {
                Ok(_) => Ok(Value::String(line.trim_end().to_string())),
                Err(_) => Ok(Value::String("".to_string())),
            }
        }

        "exec" => {
            if args.len() != 1 {
                return Err(RuntimeError {
                    message: "exec() takes exactly 1 argument (command)".to_string(),
                });
            }
            match &args[0] {
                Value::String(cmd) => {
                    use std::process::Command;
                    let output = if cfg!(target_os = "windows") {
                        Command::new("cmd").args(["/C", cmd]).output()
                    } else {
                        Command::new("sh").args(["-c", cmd]).output()
                    };

                    match output {
                        Ok(output) => {
                            let stdout = String::from_utf8_lossy(&output.stdout);
                            Ok(Value::String(stdout.trim_end().to_string()))
                        }
                        Err(e) => Err(RuntimeError {
                            message: format!("Failed to execute command: {}", e),
                        }),
                    }
                }
                _ => Err(RuntimeError {
                    message: "exec() requires a string command".to_string(),
                }),
            }
        }

        "exit" => {
            let code = if !args.is_empty() {
                match &args[0] {
                    Value::Integer(n) => *n as i32,
                    Value::Float(f) => *f as i32,
                    _ => 0,
                }
            } else {
                0
            };
            std::process::exit(code);
        }
        "args" => {
            let argv = SCRIPT_ARGS
                .with(|stored| stored.borrow().iter().cloned().map(Value::String).collect());
            Ok(Value::array(argv))
        }
        "cwd" => {
            let cwd = std::env::current_dir().map_err(|e| RuntimeError {
                message: format!("cwd() failed: {}", e),
            })?;
            Ok(Value::String(cwd.to_string_lossy().to_string()))
        }
        "_change_dir" => {
            let [Value::String(path)] = args.as_slice() else {
                return Err(RuntimeError {
                    message: "change_dir() requires one string path".to_string(),
                });
            };
            std::env::set_current_dir(path).map_err(|error| RuntimeError {
                message: format!("change_dir() failed for '{path}': {error}"),
            })?;
            Ok(Value::Nil)
        }
        "_run_process" => {
            if !(1..=5).contains(&args.len()) {
                return Err(RuntimeError {
                    message: "run_process() takes a program, optional argument array, directory, timeout, and output limit".to_string(),
                });
            }
            let Value::String(program) = &args[0] else {
                return Err(RuntimeError {
                    message: "run_process() requires a string program".to_string(),
                });
            };
            if program.is_empty() {
                return Err(RuntimeError {
                    message: "run_process() requires a nonempty program".to_string(),
                });
            }
            let mut command = Command::new(program);
            if let Some(arguments) = args.get(1) {
                let Value::Array(arguments) = arguments else {
                    return Err(RuntimeError {
                        message: "run_process() arguments must be an array of strings".to_string(),
                    });
                };
                for argument in arguments.borrow().iter() {
                    let Value::String(argument) = argument else {
                        return Err(RuntimeError {
                            message: "run_process() arguments must be an array of strings"
                                .to_string(),
                        });
                    };
                    command.arg(argument);
                }
            }
            if let Some(directory) = args.get(2) {
                match directory {
                    Value::Nil => {}
                    Value::String(directory) => {
                        command.current_dir(directory);
                    }
                    _ => {
                        return Err(RuntimeError {
                            message: "run_process() directory must be a string path or nil"
                                .to_string(),
                        });
                    }
                }
            }
            let timeout = match args.get(3) {
                None | Some(Value::Nil) => None,
                Some(Value::Integer(milliseconds)) if *milliseconds > 0 => {
                    Some(Duration::from_millis(*milliseconds as u64))
                }
                _ => {
                    return Err(RuntimeError {
                        message: "run_process() timeout must be a positive integer in milliseconds or nil".to_string(),
                    });
                }
            };
            let max_output_bytes = match args.get(4) {
                None => Some(16 * 1024 * 1024),
                Some(Value::Nil) => None,
                Some(Value::Integer(limit)) => Some(usize::try_from(*limit).map_err(|_| {
                    RuntimeError {
                        message: "run_process() output limit must be a nonnegative integer or nil"
                            .to_string(),
                    }
                })?),
                _ => {
                    return Err(RuntimeError {
                        message: "run_process() output limit must be a nonnegative integer or nil"
                            .to_string(),
                    });
                }
            };
            let output = run_process_with_limits(command, program, timeout, max_output_bytes)?;
            Ok(Value::dictionary(HashMap::from([
                (
                    "stdout".to_string(),
                    Value::String(String::from_utf8_lossy(&output.stdout).into_owned()),
                ),
                (
                    "stderr".to_string(),
                    Value::String(String::from_utf8_lossy(&output.stderr).into_owned()),
                ),
                ("success".to_string(), Value::Bool(output.status.success())),
                (
                    "status".to_string(),
                    output
                        .status
                        .code()
                        .map_or(Value::Nil, |code| Value::Integer(i64::from(code))),
                ),
            ])))
        }

        _ => Err(RuntimeError {
            message: format!("Unknown builtin function: {}", name),
        }),
    }
}

// Helper function to convert serde_json::Value to Ject Value
fn json_to_ject_value(json_value: serde_json::Value) -> Value {
    match json_value {
        serde_json::Value::Null => Value::Nil,
        serde_json::Value::Bool(b) => Value::Bool(b),
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Value::Integer(i)
            } else if let Some(f) = n.as_f64() {
                Value::Float(f)
            } else {
                Value::Nil // Fallback for weird numbers
            }
        }
        serde_json::Value::String(s) => Value::String(s),
        serde_json::Value::Array(arr) => {
            let ject_array: Vec<Value> = arr.into_iter().map(json_to_ject_value).collect();
            Value::array(ject_array)
        }
        serde_json::Value::Object(obj) => {
            let fields: HashMap<String, Value> = obj
                .into_iter()
                .map(|(key, value)| (key, json_to_ject_value(value)))
                .collect();
            Value::dictionary(fields)
        }
    }
}

// Helper function to convert Ject Value to serde_json::Value
fn ject_value_to_json(ject_value: &Value) -> Result<serde_json::Value, RuntimeError> {
    ject_value_to_json_inner(ject_value, 0, &mut HashSet::new())
}

const MAX_JSON_DEPTH: usize = 128;

fn ject_value_to_json_inner(
    ject_value: &Value,
    depth: usize,
    active_containers: &mut HashSet<(u8, usize)>,
) -> Result<serde_json::Value, RuntimeError> {
    if depth > MAX_JSON_DEPTH {
        return Err(RuntimeError {
            message: format!("JSON conversion exceeds the maximum depth of {MAX_JSON_DEPTH}"),
        });
    }
    match ject_value {
        Value::StructInstance {
            struct_name,
            fields,
        } => {
            // Convert struct to JSON object
            let mut json_obj = serde_json::Map::new();
            json_obj.insert(
                "_type".to_string(),
                serde_json::Value::String(struct_name.clone()),
            );
            for (key, value) in fields {
                json_obj.insert(
                    key.clone(),
                    ject_value_to_json_inner(value, depth + 1, active_containers)?,
                );
            }
            Ok(serde_json::Value::Object(json_obj))
        }
        Value::StructDefinition { name, fields } => {
            // Convert struct definition to JSON
            let mut json_obj = serde_json::Map::new();
            json_obj.insert(
                "_type".to_string(),
                serde_json::Value::String("struct_definition".to_string()),
            );
            json_obj.insert("name".to_string(), serde_json::Value::String(name.clone()));
            let fields_array: Vec<serde_json::Value> = fields
                .iter()
                .map(|f| serde_json::Value::String(f.clone()))
                .collect();
            json_obj.insert("fields".to_string(), serde_json::Value::Array(fields_array));
            Ok(serde_json::Value::Object(json_obj))
        }
        Value::Nil => Ok(serde_json::Value::Null),
        Value::Bool(b) => Ok(serde_json::Value::Bool(*b)),
        Value::Integer(i) => Ok(serde_json::Value::Number((*i).into())),
        Value::Float(f) => {
            if let Some(n) = serde_json::Number::from_f64(*f) {
                Ok(serde_json::Value::Number(n))
            } else {
                Err(RuntimeError {
                    message: "Invalid float value for JSON conversion".to_string(),
                })
            }
        }
        Value::String(s) => Ok(serde_json::Value::String(s.clone())),
        Value::Array(arr) => {
            let identity = (0, std::rc::Rc::as_ptr(arr) as usize);
            if !active_containers.insert(identity) {
                return Err(RuntimeError {
                    message: "Cannot convert cyclic array to JSON".to_string(),
                });
            }
            let json_array: Result<Vec<serde_json::Value>, RuntimeError> = arr
                .borrow()
                .iter()
                .map(|value| ject_value_to_json_inner(value, depth + 1, active_containers))
                .collect();
            active_containers.remove(&identity);
            match json_array {
                Ok(json_arr) => Ok(serde_json::Value::Array(json_arr)),
                Err(e) => Err(e),
            }
        }
        Value::UniqueArray(arr) => {
            // UniqueArray converts to regular JSON array
            let json_array: Result<Vec<serde_json::Value>, RuntimeError> = arr
                .iter()
                .map(|value| ject_value_to_json_inner(value, depth + 1, active_containers))
                .collect();
            match json_array {
                Ok(json_arr) => Ok(serde_json::Value::Array(json_arr)),
                Err(e) => Err(e),
            }
        }
        Value::Dictionary(dict) => {
            let identity = (1, std::rc::Rc::as_ptr(dict) as usize);
            if !active_containers.insert(identity) {
                return Err(RuntimeError {
                    message: "Cannot convert cyclic dictionary to JSON".to_string(),
                });
            }
            let mut json_obj = serde_json::Map::new();
            for (key, value) in dict.borrow().iter() {
                let json_value = match ject_value_to_json_inner(value, depth + 1, active_containers)
                {
                    Ok(value) => value,
                    Err(error) => {
                        active_containers.remove(&identity);
                        return Err(error);
                    }
                };
                json_obj.insert(key.clone(), json_value);
            }
            active_containers.remove(&identity);
            Ok(serde_json::Value::Object(json_obj))
        }
        Value::Collection(set) => {
            let json_array: Vec<serde_json::Value> = set
                .iter()
                .map(|s| serde_json::Value::String(s.clone()))
                .collect();
            Ok(serde_json::Value::Array(json_array))
        }
        Value::Function { .. }
        | Value::ModuleFunction { .. }
        | Value::Lambda { .. }
        | Value::BuiltinFunction(_)
        | Value::ModuleObject(_) => Err(RuntimeError {
            message: "Cannot convert function to JSON".to_string(),
        }),
        Value::Error(msg) => {
            let mut json_obj = serde_json::Map::new();
            json_obj.insert(
                "_type".to_string(),
                serde_json::Value::String("error".to_string()),
            );
            json_obj.insert(
                "message".to_string(),
                serde_json::Value::String(msg.clone()),
            );
            Ok(serde_json::Value::Object(json_obj))
        }
        Value::Native(_) | Value::NativeFunction { .. } => Err(RuntimeError {
            message: "Cannot convert this native value to JSON".to_string(),
        }),
    }
}

pub(crate) fn print_values(
    args: &[Value],
    separator: &str,
    ending: &str,
) -> Result<Value, RuntimeError> {
    use std::io::Write;
    let output = args
        .iter()
        .map(Value::display)
        .collect::<Vec<_>>()
        .join(separator);
    write!(std::io::stdout().lock(), "{output}{ending}").map_err(|error| RuntimeError {
        message: format!("print: {error}"),
    })?;
    Ok(Value::Nil)
}

/// Resolve or read a source unit without invoking the lexer, parser, or linter.
pub(crate) fn private_native_import_message(backend: &str) -> String {
    format!("native backend '{backend}' is private; import its public package instead")
}

fn bootstrap_source(args: &[Value]) -> Result<Value, RuntimeError> {
    use crate::module_resolver::{ModuleIdentity, ModuleResolver};
    let read = || -> Result<Value, String> {
        use std::path::Path;

        let (anchor, import) = match args {
            [Value::String(anchor), Value::Nil] => (Path::new(anchor).to_path_buf(), None),
            [Value::String(anchor), Value::String(import)] => {
                (Path::new(anchor).to_path_buf(), Some(import))
            }
            [Value::String(source), Value::Nil, Value::String(manifest)] => {
                let directory = Path::new(manifest).parent().unwrap_or_else(|| Path::new(""));
                (directory.join(source), None)
            }
            _ => return Err("bootstrap_source expects a path, an import name or nil, and an optional graph manifest path for source files".into()),
        };
        if import.map(String::as_str) == Some("base") {
            let exports = get_base_module()
                .into_keys()
                .map(|name| (name, Value::Nil))
                .collect();
            return Ok(Value::dictionary(HashMap::from([(
                "exports".into(),
                Value::dictionary(exports),
            )])));
        }
        let path = anchor.canonicalize().map_err(|e| e.to_string())?;
        let (identity, anchor, stem, source) = if let Some(import) = import {
            if let Some(backend) = import.strip_prefix("@native/") {
                let owner = crate::package::discover(&path)
                    .map_err(|_| private_native_import_message(backend))?;
                if owner.name != backend
                    || owner.native.is_none()
                    || owner.entry.canonicalize().ok().as_ref() != Some(&path)
                {
                    return Err(private_native_import_message(backend));
                }
                return Ok(Value::dictionary(HashMap::from([
                    ("backend".into(), Value::String(backend.into())),
                    (
                        "checksum".into(),
                        Value::String(crate::package::package_checksum(&owner)?),
                    ),
                ])));
            }
            let resolved = ModuleResolver::for_path(&path)
                .resolve(import)
                .map_err(|e| e.to_string())?;
            let identity = resolved.identity.cache_key();
            let (anchor, stem) = match resolved.identity {
                ModuleIdentity::File(file) => {
                    let stem = file
                        .file_stem()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned();
                    (file, stem)
                }
                ModuleIdentity::Embedded(name) => (resolved.directory, name),
            };
            (identity, anchor, stem, resolved.source)
        } else {
            let project = if args.len() == 2 {
                if path.is_dir() {
                    crate::package::discover(&path).map(Some)
                } else {
                    crate::package::discover_optional(&path)
                }
                .map_err(|error| {
                    format!("Bootstrap unlocated check error: package graph: {error}")
                })?
            } else {
                None
            };
            if let Some(project) = &project {
                crate::package::dependency_projects(project).map_err(|error| {
                    format!("Bootstrap unlocated check error: package graph: {error}")
                })?;
            }
            let entry = if path.is_dir() {
                project
                    .map(|project| project.entry)
                    .ok_or_else(|| format!("module source must be a file: {}", path.display()))?
            } else {
                path
            };
            let entry = entry.canonicalize().map_err(|e| e.to_string())?;
            let source = std::fs::read_to_string(&entry).map_err(|e| e.to_string())?;
            let stem = entry
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            (entry.to_string_lossy().into_owned(), entry, stem, source)
        };
        Ok(Value::dictionary(HashMap::from([
            ("identity".into(), Value::String(identity)),
            (
                "anchor".into(),
                Value::String(anchor.to_string_lossy().into_owned()),
            ),
            ("stem".into(), Value::String(stem)),
            ("source".into(), Value::String(source)),
        ])))
    };
    read().map_err(|message| RuntimeError { message })
}
