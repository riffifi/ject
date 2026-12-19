#[cfg(test)]
mod tests {
    use crate::interpreter::Interpreter;
    use crate::lexer::Lexer;
    use crate::parser::Parser;

    fn run(input: &str) -> Result<(), String> {
        let mut lexer = Lexer::new(input);
        let located_tokens = lexer.tokenize_with_positions();
        let tokens: Vec<_> = located_tokens.into_iter().map(|lt| lt.token).collect();
        let mut parser = Parser::new_simple(tokens);
        let statements = parser.parse().map_err(|e| e.message)?;

        let mut interpreter = Interpreter::new();
        interpreter.interpret(&statements).map_err(|e| e.message)?;

        Ok(())
    }

    #[test]
    fn integer_host_helpers_handle_extreme_inputs() {
        use crate::stdlib::call_builtin_function;
        use crate::value::Value::Integer;
        for (name, args) in [
            ("abs", vec![Integer(i64::MIN)]),
            ("gcd", vec![Integer(i64::MIN), Integer(0)]),
            ("lcm", vec![Integer(i64::MAX), Integer(2)]),
            ("factorial", vec![Integer(21)]),
        ] {
            assert!(
                call_builtin_function(name, args)
                    .unwrap_err()
                    .message
                    .contains("Integer overflow"),
                "{name}"
            );
        }
        for (name, a, b, expected) in [
            ("gcd", i64::MIN, -1, 1),
            ("gcd", i64::MIN, 2, 2),
            ("gcd", 0, 0, 0),
            ("lcm", 0, 0, 0),
            ("lcm", i64::MIN, 0, 0),
            ("lcm", i64::MAX, i64::MAX, i64::MAX),
            ("lcm", -6, 8, 24),
        ] {
            assert_eq!(
                call_builtin_function(name, vec![Integer(a), Integer(b)]).unwrap(),
                Integer(expected),
                "{name}"
            );
        }
        assert_eq!(
            call_builtin_function("factorial", vec![Integer(20)]).unwrap(),
            Integer(2432902008176640000)
        );
        for (min, max) in [(i64::MIN, i64::MAX), (i64::MIN, 0), (0, i64::MAX)] {
            for _ in 0..64 {
                let Integer(value) =
                    call_builtin_function("random_int", vec![Integer(min), Integer(max)]).unwrap()
                else {
                    panic!("expected an integer");
                };
                assert!(value >= min && value < max);
            }
        }
    }

    // ========== Math Functions Tests ==========

    #[test]
    fn test_abs_integer() {
        let result = run("assert(abs(-42) == 42, \"abs(-42) should be 42\")");
        assert!(result.is_ok());
    }

    #[test]
    fn test_abs_float() {
        let result = run("assert(abs(-3.14) == 3.14, \"abs(-3.14) should be 3.14\")");
        assert!(result.is_ok());
    }

    #[test]
    fn test_abs_positive() {
        let result = run("assert(abs(42) == 42, \"abs(42) should be 42\")");
        assert!(result.is_ok());
    }

    #[test]
    fn test_sqrt() {
        let result = run("assert(sqrt(16) == 4.0, \"sqrt(16) should be 4.0\")");
        assert!(result.is_ok());
    }

    #[test]
    fn test_sqrt_perfect_square() {
        let result = run("assert(sqrt(25) == 5.0, \"sqrt(25) should be 5.0\")");
        assert!(result.is_ok());
    }

    #[test]
    fn test_pow() {
        let result = run("assert(pow(2, 8) == 256.0, \"pow(2, 8) should be 256.0\")");
        assert!(result.is_ok());
    }

    #[test]
    fn test_pow_float_exponent() {
        let result = run("assert(pow(4, 0.5) == 2.0, \"pow(4, 0.5) should be 2.0\")");
        assert!(result.is_ok());
    }

    #[test]
    fn test_sin() {
        let result = run("assert(sin(0) == 0.0, \"sin(0) should be 0.0\")");
        assert!(result.is_ok());
    }

    #[test]
    fn test_cos() {
        let result = run("assert(cos(0) == 1.0, \"cos(0) should be 1.0\")");
        assert!(result.is_ok());
    }

    #[test]
    fn test_tan() {
        let result = run("assert(tan(0) == 0.0, \"tan(0) should be 0.0\")");
        assert!(result.is_ok());
    }

    #[test]
    fn test_floor() {
        let result = run("assert(floor(3.7) == 3, \"floor(3.7) should be 3\")");
        assert!(result.is_ok());
    }

    #[test]
    fn test_ceil() {
        let result = run("assert(ceil(3.2) == 4, \"ceil(3.2) should be 4\")");
        assert!(result.is_ok());
    }

    #[test]
    fn test_round() {
        let result = run("assert(round(3.5) == 4, \"round(3.5) should be 4\")");
        assert!(result.is_ok());
    }

    #[test]
    fn test_min() {
        let result = run("assert(min(5, 3, 8, 1, 9) == 1, \"min should be 1\")");
        assert!(result.is_ok());
    }

    #[test]
    fn test_max() {
        let result = run("assert(max(5, 3, 8, 1, 9) == 9, \"max should be 9\")");
        assert!(result.is_ok());
    }

    #[test]
    fn test_sum() {
        let result = run("assert(sum([1, 2, 3, 4, 5]) == 15, \"sum should be 15\")");
        assert!(result.is_ok());
    }

    #[test]
    fn test_sum_empty_array() {
        let result = run("assert(sum([]) == 0, \"sum of empty array should be 0\")");
        assert!(result.is_ok());
    }

    #[test]
    fn array_rotations_and_range_steps() {
        let result = run(r#"
import "array" as arrays
let items = [1, 2, 3]
assert(arrays.rotate_left(items, -1) == [3, 1, 2])
assert(arrays.rotate_right(items, -4) == [2, 3, 1])
assert(arrays.rotate_right(items, 1) == [3, 1, 2])
assert(arrays.rotate_right([], -1) == [])
assert(items == [1, 2, 3])
assert(arrays.range_arr(3, 0, -1) == [3, 2, 1])
assert(arrays.range_arr(0, 1, 0.25) == [0, 0.25, 0.5, 0.75])
let max_int = 9223372036854775807
let min_int = -max_int - 1
assert(arrays.range_arr(max_int - 1, max_int, 2) == [max_int - 1])
assert(arrays.range_arr(min_int + 1, min_int, -2) == [min_int + 1])
let rejected = 0
for args in [[3, 0, 0], [1e20, 2e20, 1], [0, inf, 1]]
    try
        arrays.range_arr(args[0], args[1], args[2])
    catch _error
        rejected = rejected + 1
    end
end
assert(rejected == 3)
"#);
        assert!(result.is_ok(), "{result:?}");
    }

    #[test]
    fn test_len_array() {
        let result = run("assert(len([1, 2, 3, 4, 5]) == 5, \"len should be 5\")");
        assert!(result.is_ok());
    }

    #[test]
    fn test_len_string() {
        let result = run("assert(len(\"hello\") == 5, \"len should be 5\")");
        assert!(result.is_ok());
    }

    #[test]
    fn test_len_empty() {
        let result = run("assert(len(\"\") == 0, \"len should be 0\")");
        assert!(result.is_ok());
    }

    // ========== Array Functions Tests ==========

    #[test]
    fn test_push() {
        let result = run(r#"
let arr = [1, 2, 3]
arr = push(arr, 4)
assert(len(arr) == 4, "len should be 4")
assert(arr[3] == 4, "last element should be 4")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_pop() {
        let result = run(r#"
let arr = [1, 2, 3]
let last = pop(arr)
assert(last == 3, "popped value should be 3")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_map() {
        let result = run(r#"
let numbers = [1, 2, 3, 4, 5]
let doubled = map(numbers, lambda(n) -> n * 2)
assert(len(doubled) == 5, "length should be 5")
assert(doubled[0] == 2, "first element should be 2")
assert(doubled[4] == 10, "last element should be 10")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_filter() {
        let result = run(r#"
let numbers = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10]
let evens = filter(numbers, lambda(n) -> n % 2 == 0)
assert(len(evens) == 5, "should have 5 even numbers")
assert(evens[0] == 2, "first even should be 2")
assert(evens[4] == 10, "last even should be 10")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_reduce() {
        let result = run(r#"
let numbers = [1, 2, 3, 4, 5]
let sum = reduce(numbers, lambda(acc, n) -> acc + n, 0)
assert(sum == 15, "sum should be 15")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_reduce_with_initial() {
        let result = run(r#"
let numbers = [1, 2, 3]
let product = reduce(numbers, lambda(acc, n) -> acc * n, 1)
assert(product == 6, "product should be 6")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_sort_numbers() {
        let result = run(r#"
let numbers = [5, 2, 8, 1, 9, 3]
let sorted = sort(numbers)
assert(sorted[0] == 1, "first should be 1")
assert(sorted[5] == 9, "last should be 9")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_reverse() {
        let result = run(r#"
let arr = [1, 2, 3, 4, 5]
let reversed = reverse(arr)
assert(reversed[0] == 5, "first should be 5")
assert(reversed[4] == 1, "last should be 1")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_unique() {
        let result = run(r#"
let arr = [1, 2, 2, 3, 3, 3, 4]
let unique_arr = unique(arr)
assert(len(unique_arr) == 4, "should have 4 unique elements")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_contains() {
        let result = run(r#"
let arr = [1, 2, 3, 4, 5]
assert(contains(arr, 3) == true, "should contain 3")
assert(contains(arr, 10) == false, "should not contain 10")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_index_of() {
        let result = run(r#"
let arr = [10, 20, 30, 40, 50]
assert(index_of(arr, 30) == 2, "index of 30 should be 2")
assert(index_of(arr, 100) == -1, "index of missing should be -1")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_slice() {
        let result = run(r#"
let arr = [1, 2, 3, 4, 5]
let sliced = slice(arr, 1, 4)
assert(len(sliced) == 3, "slice length should be 3")
assert(sliced[0] == 2, "first element should be 2")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_first() {
        let result = run(r#"
let arr = [10, 20, 30]
assert(first(arr) == 10, "first should be 10")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_last() {
        let result = run(r#"
let arr = [10, 20, 30]
assert(last(arr) == 30, "last should be 30")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_concat() {
        let result = run(r#"
import "array"
let arr1 = [1, 2, 3]
let arr2 = [4, 5, 6]
let result = concat(arr1, arr2)
assert(len(result) == 6, "length should be 6")
assert(result[3] == 4, "fourth element should be 4")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_flatten() {
        let result = run(r#"
import "array"
let nested = [[1, 2], [3, 4], [5, 6]]
let flat = flatten(nested)
assert(len(flat) == 6, "length should be 6")
assert(flat[0] == 1, "first should be 1")
assert(flat[5] == 6, "last should be 6")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_enumerate() {
        let result = run(r#"
import "array"
let arr = ["a", "b", "c"]
let enumerated = enumerate(arr)
assert(len(enumerated) == 3, "length should be 3")
assert(enumerated[0][0] == 0, "first index should be 0")
assert(enumerated[0][1] == "a", "first value should be a")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_any() {
        let result = run(r#"
import "array"
let numbers = [1, 2, 3, 4, 5]
assert(any(numbers, lambda(n) -> n > 3) == true, "some numbers are > 3")
assert(any(numbers, lambda(n) -> n > 10) == false, "no numbers are > 10")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_all() {
        let result = run(r#"
import "array"
let numbers = [2, 4, 6, 8]
assert(all(numbers, lambda(n) -> n % 2 == 0) == true, "all are even")
assert(all(numbers, lambda(n) -> n > 5) == false, "not all are > 5")
"#);
        assert!(result.is_ok());
    }

    // ========== String Functions Tests ==========

    #[test]
    fn test_upper() {
        let result = run(r#"
assert(upper("hello") == "HELLO", "should be uppercase")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_lower() {
        let result = run(r#"
assert(lower("HELLO") == "hello", "should be lowercase")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_trim() {
        let result = run(r#"
assert(trim("  hello  ") == "hello", "should trim whitespace")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_split() {
        let result = run(r#"
let csv = "apple,banana,cherry"
let fruits = split(csv, ",")
assert(len(fruits) == 3, "should have 3 fruits")
assert(fruits[0] == "apple", "first should be apple")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_join() {
        let result = run(r#"
let fruits = ["apple", "banana", "cherry"]
let joined = join(fruits, ", ")
assert(joined == "apple, banana, cherry", "should join with separator")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_replace() {
        let result = run(r#"
let text = "Hello Python"
let fixed = replace(text, "Python", "Ject")
assert(fixed == "Hello Ject", "should replace Python with Ject")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_starts_with() {
        let result = run(r#"
import "string"
assert(starts_with("Hello World", "Hello") == true, "should start with Hello")
assert(starts_with("Hello World", "World") == false, "should not start with World")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_ends_with() {
        let result = run(r#"
import "string"
assert(ends_with("Hello World", "World") == true, "should end with World")
assert(ends_with("Hello World", "Hello") == false, "should not end with Hello")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_repeat() {
        let result = run(r#"
assert(repeat("ab", 3) == "ababab", "should repeat 3 times")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_reverse_str() {
        let result = run(r#"
import "string"
assert(reverse_str("hello") == "olleh", "should reverse string")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_contains_str() {
        let result = run(r#"
import "string"
assert(contains_str("Hello World", "World") == true, "should contain World")
assert(contains_str("Hello World", "Python") == false, "should not contain Python")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_char_at() {
        let result = run(r#"
import "string"
assert(char_at("hello", 0) == "h", "first char should be h")
assert(char_at("hello", 4) == "o", "last char should be o")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_substring() {
        let result = run(r#"
import "string"
assert(substring("hello", 1, 4) == "ell", "should extract substring")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_capitalize() {
        let result = run(r#"
import "string"
assert(capitalize("hello") == "Hello", "should capitalize first letter")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_is_empty() {
        let result = run(r#"
import "string"
assert(is_empty("") == true, "empty string should be empty")
assert(is_empty("hello") == false, "non-empty string should not be empty")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_is_numeric() {
        let result = run(r#"
import "string"
assert(is_numeric("123") == true, "numeric string should be numeric")
assert(is_numeric("abc") == false, "alpha string should not be numeric")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_is_alpha() {
        let result = run(r#"
import "string"
assert(is_alpha("abc") == true, "alpha string should be alpha")
assert(is_alpha("123") == false, "numeric string should not be alpha")
"#);
        assert!(result.is_ok());
    }

    // ========== Type Conversion Tests ==========

    #[test]
    fn test_to_int() {
        let result = run(r#"
assert(to_int("42") == 42, "should convert string to int")
assert(to_int(3.7) == 3, "should convert float to int")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_to_float() {
        let result = run(r#"
assert(to_float("3.14") == 3.14, "should convert string to float")
assert(to_float(42) == 42.0, "should convert int to float")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_to_string() {
        let result = run(r#"
assert(to_string(42) == "42", "should convert int to string")
assert(to_string(3.14) == "3.14", "should convert float to string")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_to_bool() {
        let result = run(r#"
assert(to_bool(true) == true, "true should be true")
assert(to_bool(false) == false, "false should be false")
assert(to_bool(0) == false, "0 should be false")
assert(to_bool(1) == true, "1 should be true")
"#);
        assert!(result.is_ok());
    }

    // ========== Base Conversion Tests ==========

    #[test]
    fn test_to_binary() {
        let result = run(r#"
import "base"
assert(to_binary(42) == "101010", "42 in binary")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_from_binary() {
        let result = run(r#"
import "base"
assert(from_binary("101010") == 42, "binary to decimal")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_to_hex() {
        let result = run(r#"
import "base"
assert(to_hex(255) == "ff", "255 in hex")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_from_hex() {
        let result = run(r#"
import "base"
assert(from_hex("ff") == 255, "hex to decimal")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_to_octal() {
        let result = run(r#"
import "base"
assert(to_octal(64) == "100", "64 in octal")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_from_octal() {
        let result = run(r#"
import "base"
assert(from_octal("100") == 64, "octal to decimal")
"#);
        assert!(result.is_ok());
    }

    // ========== Utility Functions Tests ==========

    #[test]
    fn test_type_of() {
        let result = run(r#"
assert(type_of(42) == "integer", "int type")
assert(type_of(3.14) == "float", "float type")
assert(type_of("hello") == "string", "string type")
assert(type_of(true) == "boolean", "bool type")
assert(type_of(nil) == "nil", "nil type")
assert(type_of([1, 2, 3]) == "array", "array type")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_range_function() {
        let result = run(r#"
let r = range(1, 6)
assert(len(r) == 5, "range length should be 5")
assert(r[0] == 1, "first should be 1")
assert(r[4] == 5, "last should be 5")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_random() {
        let result = run(r#"
let r = random()
assert(r >= 0 and r < 1, "random should be in [0, 1)")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_random_int() {
        let result = run(r#"
let r = random_int(1, 10)
assert(r >= 1 and r <= 10, "random_int should be in range")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_assert_true() {
        let result = run(r#"
assert(true == true, "true should equal true")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_assert_false() {
        let result = run(r#"
assert(2 + 2 == 4, "math should work")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_assert_failure() {
        let result = run(r#"
assert(2 + 2 == 5, "this should fail")
"#);
        assert!(result.is_err());
    }

    // ========== Constants Tests ==========

    #[test]
    fn test_pi_constant() {
        let result = run(r#"
import "math" as math
assert(math.PI > 3.14 and math.PI < 3.15, "PI should be approximately 3.14")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_e_constant() {
        let result = run(r#"
import "math" as math
assert(math.E > 2.71 and math.E < 2.72, "E should be approximately 2.71")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn corlib_catalog_derives_functions_and_constants_from_runtime_values() {
        use std::collections::HashSet;

        let all = crate::stdlib::corlib_names()
            .into_iter()
            .collect::<HashSet<_>>();
        let functions = crate::stdlib::corlib_function_names()
            .into_iter()
            .collect::<HashSet<_>>();
        let constants = crate::stdlib::corlib_constant_names()
            .into_iter()
            .collect::<HashSet<_>>();
        assert!(functions.is_disjoint(&constants));
        assert_eq!(
            functions.union(&constants).cloned().collect::<HashSet<_>>(),
            all
        );
        assert_eq!(constants, HashSet::from(["inf".into(), "nan".into()]));
        assert_eq!(
            crate::stdlib::corlib_constant_type("inf").as_deref(),
            Some("float")
        );
        assert_eq!(crate::stdlib::corlib_constant_type("len"), None);
    }

    #[test]
    fn math_functions_see_their_module_constants() {
        let result = run(r#"
import "math" as math
assert(abs(math.deg_to_rad(180) - math.PI) < 0.000001, "angle conversion uses math.PI")
assert(math.sinh(0) == 0, "hyperbolic functions use math.E")
"#);
        assert!(result.is_ok(), "{result:?}");
    }

    #[test]
    fn math_inverse_trig_handles_quadrants_and_boundaries() {
        let result = run(r#"
import "math" as math
assert(abs(math.atan(2) - 1.1071487177940904) < 0.000001, "atan outside unit interval")
assert(abs(math.atan(1) - math.PI / 4) < 0.000001, "atan at one")
assert(abs(math.atan(-2) + 1.1071487177940904) < 0.000001, "negative atan")
assert(abs(math.asin(0.9) - 1.1197695149986342) < 0.000001, "asin near boundary")
assert(abs(math.acos(-0.9) - 2.6905658417935308) < 0.000001, "acos near boundary")
assert(abs(math.atan2(1, -1) - 3 * math.PI / 4) < 0.000001, "atan2 upper left")
assert(abs(math.atan2(-1, -1) + 3 * math.PI / 4) < 0.000001, "atan2 lower left")
assert(math.asin(2) == nil, "asin outside real domain")
assert(math.acos(-2) == nil, "acos outside real domain")
assert(math.asin(nan) != math.asin(nan), "asin propagates NaN")
assert(math.acos(nan) != math.acos(nan), "acos propagates NaN")
assert(math.atan2(nan, nan) != math.atan2(nan, nan), "atan2 propagates NaN")
"#);
        assert!(result.is_ok(), "{result:?}");
    }

    #[test]
    fn math_median_and_roots_handle_integer_inputs() {
        let result = run(r#"
import "math" as math
import "array" as array
assert(math.median([3, 1, 2]) == 2, "math odd median")
assert(math.median([4, 1, 3, 2]) == 2.5, "math even median")
assert(array.median([3, 1, 2]) == 2, "array odd median")
assert(array.median([4, 1, 3, 2]) == 2.5, "array even median")
assert(abs(math.nth_root(-8, 3) + 2) < 0.000001, "negative odd root")
assert(math.nth_root(-8, 2) == nil, "negative even root")
assert(math.nth_root(8, 0) == nil, "zero-degree root")
"#);
        assert!(result.is_ok(), "{result:?}");
    }

    #[test]
    fn math_integer_domain_helpers_reject_fractional_inputs() {
        let result = run(r#"
import "math" as math
assert(math.factorial(2.5) == nil, "fractional factorial")
assert(math.factorial_iter(2.5) == nil, "fractional iterative factorial")
assert(math.is_prime(2.5) == false, "fractional prime")
assert(math.primes_up_to(2.5) == [], "fractional sieve limit")
assert(math.fibonacci(2.5) == nil, "fractional Fibonacci index")
assert(math.is_power_of_2(0.5) == false, "fractional power of two")
assert(math.nth_root(8, 2.5) == nil, "fractional root degree")
assert(math.permutations(5, 2.5) == nil, "fractional permutation count")
assert(math.combinations(5, 2.5) == nil, "fractional combination count")
assert(math.factorial(5) == 120, "integer factorial remains valid")
assert(math.factorial(20) == 2432902008176640000, "largest i64 factorial")
assert(math.factorial_iter(20) == 2432902008176640000, "iterative factorial boundary")
assert(math.fibonacci(7) == 13, "integer Fibonacci remains valid")
assert(math.fibonacci(92) == 7540113804746346429, "largest i64 Fibonacci")
assert(math.factorial(21) == nil, "factorial outside integer range")
assert(math.factorial_iter(21) == nil, "iterative factorial outside integer range")
assert(math.fibonacci(93) == nil, "Fibonacci outside integer range")
assert(math.permutations(21, 1) == nil, "permutations outside factorial range")
assert(math.combinations(21, 1) == nil, "combinations outside factorial range")
"#);
        assert!(result.is_ok(), "{result:?}");
    }

    // ========== Edge Cases ==========

    #[test]
    fn test_nested_function_calls() {
        let result = run(r#"
let result = sqrt(pow(abs(-16), 2))
assert(result == 16.0, "nested functions should work")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_chained_string_methods() {
        let result = run(r#"
import "string"
let text = "  HELLO  "
let result = lower(trim(text))
assert(result == "hello", "chained methods should work")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_array_of_arrays() {
        let result = run(r#"
import "array"
let matrix = [[1, 2], [3, 4], [5, 6]]
let flat = flatten(matrix)
assert(sum(flat) == 21, "sum of flattened matrix should be 21")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_higher_order_functions() {
        let result = run(r#"
let numbers = [1, 2, 3, 4, 5]
let result = reduce(map(filter(numbers, lambda(n) -> n % 2 != 0), lambda(n) -> n * n), lambda(a, b) -> a + b, 0)
assert(result == 35, "sum of squares of odd numbers should be 35")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_dictionary_helpers() {
        let result = run(r#"
let d = {a: 1, b: 2}
assert(has_key(d, "a") == true, "has_key should find key")
let d2 = delete(d, "a")
assert(has_key(d2, "a") == false, "delete should remove key")
assert(len(keys(d2)) == 1, "keys should return one key")
assert(len(values(d2)) == 1, "values should return one value")
"#);
        assert!(result.is_ok());
    }

    #[test]
    fn test_read_lines() {
        let path = std::env::temp_dir().join(format!("ject-read-lines-{}.txt", std::process::id()));
        let quoted = serde_json::to_string(&path).unwrap();
        let result = run(&format!(
            r#"
let path = {quoted}
write_file(path, "a\nb\nc")
let lines = read_lines(path)
assert(len(lines) == 3, "read_lines should return 3 lines")
"#
        ));
        let _ = std::fs::remove_file(path);
        assert!(result.is_ok(), "{result:?}");
    }

    #[test]
    fn test_append_file() {
        let path =
            std::env::temp_dir().join(format!("ject-append-file-{}.txt", std::process::id()));
        let quoted = serde_json::to_string(&path).unwrap();
        let result = run(&format!(
            r#"
let path = {quoted}
write_file(path, "hello")
append_file(path, " world")
let text = read_file(path)
assert(text == "hello world", "append_file should append content")
"#
        ));
        let _ = std::fs::remove_file(path);
        assert!(result.is_ok(), "{result:?}");
    }

    #[test]
    fn test_directory_primitives_work_from_core_and_io_module() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!("ject-fs-test-{unique}"));
        std::fs::create_dir(&directory).unwrap();
        let path = directory.to_string_lossy().replace('\\', "/");
        let script = format!(
            r#"
import "io" as io
io.mkdir("{path}/nested/deep")
io.mkdir("{path}/nested/deep")
assert(io.is_dir("{path}/nested/deep"), "mkdir should create parent directories")
write_file("{path}/b.txt", "b")
write_file("{path}/a.txt", "a")
assert(io.file_exists("{path}/a.txt"), "file_exists should find a file")
assert(is_file("{path}/a.txt"), "is_file should be a real core builtin")
assert(is_dir("{path}/nested"), "is_dir should be a real core builtin")
let names = io.list_dir("{path}")
assert(names[0] == "a.txt" and names[1] == "b.txt" and names[2] == "nested", "list_dir should return sorted names")
assert(len(list_dir("{path}")) == 3, "list_dir should be a real core builtin")
io.remove_file("{path}/b.txt")
assert(not file_exists("{path}/b.txt"), "remove_file should remove only the named file")
"#
        );
        let result = run(&script);
        std::fs::remove_dir_all(&directory).unwrap();
        assert!(result.is_ok(), "{result:?}");
    }

    #[test]
    fn test_directory_primitives_report_errors() {
        let result = run("import \"io\" as io\nio.list_dir(42)");
        assert!(result.unwrap_err().contains("string path"));
        let result = run("import \"io\" as io\nio.remove_file(42)");
        assert!(result.unwrap_err().contains("string path"));
    }

    #[test]
    fn io_copies_without_clobbering_and_removes_directories_explicitly() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory =
            std::env::temp_dir().join(format!("ject-fs-lifecycle-{}-{unique}", std::process::id()));
        std::fs::create_dir(&directory).unwrap();
        let path = directory.to_string_lossy().replace('\\', "/");
        let script = format!(
            r#"
import "io" as io
import "string" as string
io.write_file("{path}/source.txt", "hello")
let copied = io.copy_file("{path}/source.txt", "{path}/copy.txt")
assert(copied == 5, "copy_file should return its byte count")
assert(io.read_file("{path}/copy.txt") == "hello", "copy_file changed the data")

try
    io.copy_file("{path}/source.txt", "{path}/copy.txt")
    assert(false, "copy_file must not overwrite an existing destination")
catch error
    assert(string.contains_str(error, "without overwriting"), "copy_file should explain no-clobber behavior")
end
assert(io.read_file("{path}/copy.txt") == "hello", "failed copy clobbered the destination")

io.mkdir("{path}/empty")
io.remove_dir("{path}/empty")
assert(not io.file_exists("{path}/empty"), "remove_dir should remove an empty directory")
io.mkdir("{path}/tree/nested")
io.write_file("{path}/tree/nested/item.txt", "data")
try
    io.remove_dir("{path}/tree")
    assert(false, "non-recursive remove_dir must reject a non-empty directory")
catch error
    assert(string.contains_str(error, "remove_dir() failed"), "remove_dir should preserve the OS error")
end
io.remove_dir("{path}/tree", true)
assert(not io.file_exists("{path}/tree"), "recursive remove_dir should remove the tree")
"#
        );
        let result = run(&script);
        std::fs::remove_dir_all(&directory).unwrap();
        assert!(result.is_ok(), "{result:?}");
    }

    #[test]
    #[cfg(unix)]
    fn list_dir_rejects_names_that_cannot_be_reopened_from_ject() {
        use std::os::unix::ffi::OsStrExt;

        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!("ject-nonutf8-test-{unique}"));
        std::fs::create_dir(&directory).unwrap();
        let name = std::ffi::OsStr::from_bytes(b"invalid-\xff");
        if let Err(error) = std::fs::write(directory.join(name), b"data") {
            std::fs::remove_dir(&directory).unwrap();
            assert_eq!(error.raw_os_error(), Some(libc::EILSEQ));
            return;
        }
        let result = run(&format!(
            "import \"io\" as io\nio.list_dir(\"{}\")",
            directory.display()
        ));
        std::fs::remove_dir_all(&directory).unwrap();
        assert!(result.unwrap_err().contains("non-UTF-8 filename"));
    }

    #[test]
    fn test_binary_file_round_trip_and_validation() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory =
            std::env::temp_dir().join(format!("ject-bytes-test-{}-{unique}", std::process::id()));
        std::fs::create_dir(&directory).unwrap();
        let file = directory.join("data.bin");
        let path = file.to_string_lossy().replace('\\', "/");
        let script = format!(
            r#"
import "io" as io
io.write_bytes("{path}", [0, 10, 127, 128, 255])
let data = io.read_bytes("{path}")
assert(len(data) == 5, "binary length changed")
assert(data[0] == 0 and data[3] == 128 and data[4] == 255, "binary values changed")
"#
        );
        let result = run(&script);
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(std::fs::read(&file).unwrap(), [0, 10, 127, 128, 255]);

        for invalid in ["-1", "256", "2.5", "\"text\""] {
            let script = format!("import \"io\" as io\nio.write_bytes(\"{path}\", [1, {invalid}])");
            let error = run(&script).unwrap_err();
            assert!(error.contains("item 1"), "{error}");
            assert_eq!(
                std::fs::read(&file).unwrap(),
                [0, 10, 127, 128, 255],
                "invalid input must not overwrite the file"
            );
        }

        let result = run(&format!(
            "import \"io\" as io\nio.write_bytes(\"{path}\", [])\nassert(len(io.read_bytes(\"{path}\")) == 0, \"empty file should round trip\")"
        ));
        assert!(result.is_ok(), "{result:?}");
        assert!(std::fs::read(&file).unwrap().is_empty());
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn test_binary_file_errors_include_path() {
        let result = run("import \"io\" as io\nio.write_bytes(42, [])");
        assert!(result.unwrap_err().contains("string path"));
        let result = run("import \"io\" as io\nio.read_bytes(42)");
        assert!(result.unwrap_err().contains("string path"));
        let missing = std::env::temp_dir().join(format!(
            "ject-missing-bytes-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path = missing.to_string_lossy().replace('\\', "/");
        let result = run(&format!("import \"io\" as io\nio.read_bytes(\"{path}\")"));
        let error = result.unwrap_err();
        assert!(error.contains(&path), "{error}");
    }

    #[test]
    fn test_json_objects_round_trip_as_dictionaries() {
        let result = run(r#"
import "json" as json
import "string" as string
let decoded = json.parse_json("{\"outer\":{\"items\":[1,2],\"enabled\":true}}")
assert(type_of(decoded) == "dictionary", "JSON objects must become dictionaries")
assert(decoded.outer.items[1] == 2, "nested JSON data changed")
assert(json.json_get(decoded, "outer.enabled") == true, "JSON paths must work")
assert(json.is_valid_json("null"), "JSON null is valid")
assert(not json.is_valid_json("{broken"), "invalid JSON must return false")
let encoded = json.to_json(decoded)
assert(json.parse_json(encoded).outer.items[0] == 1, "JSON must round trip")
let pretty = json.to_json_pretty({outer: {item: 1}}, 4)
assert(string.contains_str(pretty, "\n    \"outer\": {"), "pretty JSON should use four spaces")
assert(string.contains_str(pretty, "\n        \"item\": 1"), "nested indent should grow")
"#);
        assert!(result.is_ok(), "{result:?}");
        let invalid = run("import \"json\" as json\njson.to_json_pretty({a: 1}, -1)");
        assert!(invalid.unwrap_err().contains("indent must be from 0 to 16"));
    }

    #[test]
    fn json_conversion_rejects_cycles_and_excessive_depth() {
        for (source, expected) in [
            (
                "let value = {}\nvalue.self = value\njson.to_json(value)",
                "cyclic dictionary",
            ),
            (
                "let value = [nil]\nvalue[0] = value\njson.to_json_pretty(value)",
                "cyclic array",
            ),
        ] {
            let result = run(&format!("import \"json\" as json\n{source}"));
            let error = result.unwrap_err();
            assert!(error.contains(expected), "{error}");
        }

        let result = run(r#"
import "json" as json
let shared = {value: 1}
let encoded = json.to_json({left: shared, right: shared})
let decoded = json.parse_json(encoded)
assert(decoded.left.value == 1 and decoded.right.value == 1, "shared values are not cycles")
"#);
        assert!(result.is_ok(), "{result:?}");

        let result = run(r#"
import "json" as json
let root = {}
let current = root
for _ in 0..140 do
    current.next = {}
    current = current.next
end
json.to_json(root)
"#);
        assert!(result.unwrap_err().contains("maximum depth"));
    }

    fn serve_http_once(status: &str, body: &[u8]) -> (String, std::thread::JoinHandle<Vec<u8>>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/test", listener.local_addr().unwrap());
        let status = status.to_string();
        let body = body.to_vec();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                .unwrap();
            let mut request = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                let count = stream.read(&mut chunk).unwrap();
                assert!(count > 0, "client closed before sending its request");
                request.extend_from_slice(&chunk[..count]);
                if let Some(end) = request.windows(4).position(|part| part == b"\r\n\r\n") {
                    let headers = String::from_utf8_lossy(&request[..end]);
                    let content_length = headers
                        .lines()
                        .filter_map(|line| line.split_once(':'))
                        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                        .and_then(|(_, value)| value.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    if request.len() >= end + 4 + content_length {
                        break;
                    }
                }
            }
            let headers = format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nX-Reply: ready\r\nConnection: close\r\n\r\n",
                body.len()
            );
            stream.write_all(headers.as_bytes()).unwrap();
            stream.write_all(&body).unwrap();
            request
        });
        (url, server)
    }

    fn http_download_directory(label: &str) -> std::path::PathBuf {
        use std::time::{SystemTime, UNIX_EPOCH};

        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory =
            std::env::temp_dir().join(format!("ject-http-{label}-{}-{unique}", std::process::id()));
        std::fs::create_dir(&directory).unwrap();
        directory
    }

    #[test]
    fn test_http_returns_non_success_responses() {
        let (url, server) = serve_http_once("404 Not Found", b"missing");
        let script = format!(
            r#"
import "http" as http
let response = http.get("{url}")
assert(response.status == 404, "status should be preserved")
assert(response.elapsed_ms >= 0, "HTTP duration should be measured in milliseconds")
assert(response.success == false, "404 is not success")
assert(response.text == "missing", "error body should be available")
assert(response.headers["x-reply"] == "ready", "response header missing")
assert(len(response.bytes) == 7, "response bytes missing")
"#
        );
        let result = run(&script);
        assert!(result.is_ok(), "{result:?}");
        let request = server.join().unwrap();
        assert!(request.starts_with(b"GET /test HTTP/1.1\r\n"));
    }

    #[test]
    fn test_http_sends_and_receives_binary_data() {
        let (url, server) = serve_http_once("201 Created", &[0, 255, 13]);
        let script = format!(
            r#"
import "http" as http
let response = http.post("{url}", [0, 255, 10], {{"X-Mode": "binary"}})
assert(response.status == 201 and response.success, "successful status missing")
assert(response.bytes[0] == 0 and response.bytes[1] == 255 and response.bytes[2] == 13, "response bytes changed")
"#
        );
        let result = run(&script);
        assert!(result.is_ok(), "{result:?}");
        let request = server.join().unwrap();
        let end = request
            .windows(4)
            .position(|part| part == b"\r\n\r\n")
            .unwrap();
        assert!(request.starts_with(b"POST /test HTTP/1.1\r\n"));
        assert_eq!(&request[end + 4..], &[0, 255, 10]);
        assert!(String::from_utf8_lossy(&request[..end])
            .to_ascii_lowercase()
            .contains("x-mode: binary"));
    }

    #[test]
    fn test_http_rejects_invalid_requests_before_transport() {
        for (source, expected) in [
            ("http.get(\"file:///tmp/data\")", "URL must start"),
            ("http.request(\"GET BAD\", \"http://localhost\")", "method"),
            (
                "http.get(\"http://localhost\", {\"X-Test\": 42})",
                "string value",
            ),
            ("http.post(\"http://localhost\", [256])", "body item 0"),
            ("http.get(\"http://localhost\", {}, 0)", "positive integer"),
        ] {
            let result = run(&format!("import \"http\" as http\n{source}"));
            let error = result.unwrap_err();
            assert!(error.contains(expected), "{source}: {error}");
        }
    }

    #[test]
    fn test_http_rejects_oversized_response_bodies() {
        let body = vec![b'x'; 16 * 1024 * 1024 + 1];
        let (url, server) = serve_http_once("200 OK", &body);
        let result = run(&format!("import \"http\" as http\nhttp.get(\"{url}\")"));
        let error = result.unwrap_err();
        assert!(error.contains("exceeds the 16777216 byte limit"), "{error}");
        server.join().unwrap();
    }

    #[test]
    fn http_respects_per_request_response_budget() {
        let (url, server) = serve_http_once("200 OK", b"hello");
        let result = run(&format!(
            "import \"http\" as http\nhttp.get(\"{url}\", max_response_bytes=4)"
        ));
        assert!(result.unwrap_err().contains("4 byte limit"));
        server.join().unwrap();

        let (url, server) = serve_http_once("200 OK", b"hello");
        let result = run(&format!(
            "import \"http\" as http\nlet response = http.get(\"{url}\", max_response_bytes=5)\nassert(response.text == \"hello\", \"exact response budget\")"
        ));
        assert!(result.is_ok(), "{result:?}");
        server.join().unwrap();

        for limit in [-1, 16 * 1024 * 1024 + 1] {
            let result = run(&format!(
                "import \"http\" as http\nhttp.get(\"http://localhost\", max_response_bytes={limit})"
            ));
            assert!(result.unwrap_err().contains("response limit"));
        }
    }

    #[test]
    fn http_timeout_covers_a_stalled_response_body() {
        use std::io::{Read, Write};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/slow", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                .unwrap();
            let mut request = [0u8; 1024];
            let count = stream.read(&mut request).unwrap();
            assert!(request[..count].starts_with(b"GET /slow HTTP/1.1"));
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nh")
                .unwrap();
            std::thread::sleep(std::time::Duration::from_millis(500));
        });
        let started = std::time::Instant::now();
        let result = run(&format!(
            "import \"http\" as http\nhttp.get(\"{url}\", timeout_ms=75)"
        ));
        let elapsed = started.elapsed();
        let error = result.unwrap_err();
        assert!(
            error.contains("failed to read") || error.contains("failed for"),
            "{error}"
        );
        assert!(
            elapsed < std::time::Duration::from_millis(350),
            "{elapsed:?}"
        );
        server.join().unwrap();
    }

    #[test]
    fn http_download_streams_exact_bytes_and_metadata() {
        let directory = http_download_directory("success");
        let destination = directory.join("response.bin");
        let ject_path = destination.to_string_lossy().replace('\\', "/");
        let (url, server) = serve_http_once("206 Partial Content", &[0, 1, 127, 255]);
        let result = run(&format!(
            r#"
import "http" as http
let response = http.download("{url}", "{ject_path}", max_bytes=4)
assert(response.status == 206 and response.success, "download status missing")
assert(response.bytes_written == 4, "download byte count missing")
assert(response.path == "{ject_path}", "download path changed")
assert(response.headers["x-reply"] == "ready", "download headers missing")
"#
        ));
        assert!(result.is_ok(), "{result:?}");
        server.join().unwrap();
        assert_eq!(std::fs::read(&destination).unwrap(), [0, 1, 127, 255]);
        assert_eq!(std::fs::read_dir(&directory).unwrap().count(), 1);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn http_download_removes_partial_files_over_the_limit() {
        let directory = http_download_directory("limit");
        let destination = directory.join("response.bin");
        let ject_path = destination.to_string_lossy().replace('\\', "/");
        let (url, server) = serve_http_once("200 OK", b"too large");
        let result = run(&format!(
            "import \"http\" as http\nhttp.download(\"{url}\", \"{ject_path}\", max_bytes=4)"
        ));
        let error = result.unwrap_err();
        assert!(error.contains("exceeds the 4 byte limit"), "{error}");
        server.join().unwrap();
        assert!(!destination.exists());
        assert_eq!(std::fs::read_dir(&directory).unwrap().count(), 0);
        std::fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn http_download_removes_partial_files_after_a_body_timeout() {
        use std::io::{Read, Write};

        let directory = http_download_directory("timeout");
        let destination = directory.join("response.bin");
        let ject_path = destination.to_string_lossy().replace('\\', "/");
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/slow", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0_u8; 1024];
            let count = stream.read(&mut request).unwrap();
            assert!(request[..count].starts_with(b"GET /slow HTTP/1.1"));
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nh")
                .unwrap();
            std::thread::sleep(std::time::Duration::from_millis(500));
        });
        let result = run(&format!(
            "import \"http\" as http\nhttp.download(\"{url}\", \"{ject_path}\", timeout_ms=75)"
        ));
        let error = result.unwrap_err();
        assert!(error.contains("failed to read"), "{error}");
        server.join().unwrap();
        assert!(!destination.exists());
        assert_eq!(std::fs::read_dir(&directory).unwrap().count(), 0);
        std::fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn http_download_never_overwrites_an_existing_path() {
        let directory = http_download_directory("existing");
        let destination = directory.join("response.bin");
        std::fs::write(&destination, b"keep me").unwrap();
        let ject_path = destination.to_string_lossy().replace('\\', "/");
        let result = run(&format!(
            "import \"http\" as http\nhttp.download(\"http://127.0.0.1:1\", \"{ject_path}\")"
        ));
        let error = result.unwrap_err();
        assert!(error.contains("will not overwrite"), "{error}");
        assert_eq!(std::fs::read(&destination).unwrap(), b"keep me");
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn http_download_rejects_invalid_arguments_before_transport() {
        for (source, expected) in [
            (
                "http.download(\"file:///tmp/data\", \"out.bin\")",
                "URL must start",
            ),
            (
                "http.download(\"http://localhost\", \"out.bin\", timeout_ms=0)",
                "positive integer",
            ),
            (
                "http.download(\"http://localhost\", \"out.bin\", max_bytes=-1)",
                "zero or greater",
            ),
            (
                "http.download(\"http://localhost\", \"out.bin\", {\"X-Test\": 42})",
                "string value",
            ),
        ] {
            let result = run(&format!("import \"http\" as http\n{source}"));
            let error = result.unwrap_err();
            assert!(error.contains(expected), "{source}: {error}");
        }
    }

    #[test]
    fn test_inject_system_module_includes_private_exec_primitive() {
        let m = crate::stdlib::inject_module_file_builtins("system");
        assert!(
            m.contains_key("_exec") && !m.contains_key("exec"),
            "unexpected exec primitives: {:?}",
            m.keys().collect::<Vec<_>>()
        );
    }

    #[test]
    fn test_import_system_alias_exposes_exec() {
        let result = run(r#"
import "system" as s
assert(type_of(s.exec) == "function", "system facade should export exec")
"#);
        assert!(result.is_ok(), "{:?}", result);
    }

    #[test]
    #[cfg(unix)]
    fn test_run_process_returns_output_and_failure_status() {
        let result = run(r#"
import "system" as system
let output = system.run_process("sh", ["-c", "printf hello; printf warning >&2; exit 7"])
assert(output.stdout == "hello", "stdout should be preserved")
assert(output.stderr == "warning", "stderr should be preserved")
assert(output.status == 7, "exit status should be preserved")
assert(output.success == false, "failed exit should not be success")
let literal = system.run_process("printf", ["%s", "hello; echo unexpected"])
assert(literal.stdout == "hello; echo unexpected", "arguments must not be interpreted by a shell")
assert(literal.success == true, "successful exit should be success")
"#);
        assert!(result.is_ok(), "{result:?}");
    }

    #[test]
    fn test_run_process_rejects_bad_arguments() {
        let result = run("import \"system\" as system\nsystem.run_process(42)");
        assert!(result.unwrap_err().contains("string program"));
        let result = run("import \"system\" as system\nsystem.run_process(\"echo\", [2])");
        assert!(result.unwrap_err().contains("array of strings"));
    }

    #[test]
    #[cfg(unix)]
    fn run_process_enforces_output_limit() {
        let result = run(
            "import \"system\" as system\nsystem.run_process(\"printf\", [\"abcdef\"], nil, nil, 4)",
        );
        assert!(result.unwrap_err().contains("output limit"));

        let result = run(
            "import \"system\" as system\nlet output = system.run_process(\"printf\", [\"abcd\"], max_output_bytes=4)\nassert(output.stdout == \"abcd\", \"exact limit should succeed\")",
        );
        assert!(result.is_ok(), "{result:?}");

        let result = run(
            "import \"system\" as system\nsystem.run_process(\"sh\", [\"-c\", \"printf abcdef >&2\"], nil, nil, 4)",
        );
        assert!(result.unwrap_err().contains("output limit"));

        let start = std::time::Instant::now();
        let result = run(
            "import \"system\" as system\nsystem.run_process(\"sh\", [\"-c\", \"while :; do printf x; done\"], nil, nil, 4)",
        );
        assert!(result.unwrap_err().contains("output limit"));
        assert!(start.elapsed() < std::time::Duration::from_secs(1));
    }

    #[test]
    #[cfg(unix)]
    fn run_process_times_out_and_rejects_invalid_limits() {
        let start = std::time::Instant::now();
        let result = run(
            "import \"system\" as system\nsystem.run_process(\"sleep\", [\"2\"], timeout_ms=40)",
        );
        assert!(result.unwrap_err().contains("timed out"));
        assert!(start.elapsed() < std::time::Duration::from_secs(1));

        let start = std::time::Instant::now();
        let result = run(
            "import \"system\" as system\nsystem.run_process(\"sh\", [\"-c\", \"sleep 2 &\"], nil, 40)",
        );
        assert!(result.unwrap_err().contains("timed out"));
        assert!(start.elapsed() < std::time::Duration::from_secs(1));

        let start = std::time::Instant::now();
        let result = run(
            "import \"system\" as system\nsystem.run_process(\"sh\", [\"-c\", \"sleep 2\"], nil, 40)",
        );
        assert!(result.unwrap_err().contains("timed out"));
        assert!(start.elapsed() < std::time::Duration::from_secs(1));

        let result =
            run("import \"system\" as system\nsystem.run_process(\"printf\", [\"x\"], nil, 0)");
        assert!(result.unwrap_err().contains("timeout"));
        let result = run(
            "import \"system\" as system\nsystem.run_process(\"printf\", [\"x\"], nil, nil, -1)",
        );
        assert!(result.unwrap_err().contains("output limit"));
    }

    #[test]
    #[cfg(unix)]
    fn run_process_timeout_terminates_descendants() {
        let marker =
            std::env::temp_dir().join(format!("ject-process-descendant-{}", std::process::id()));
        let _ = std::fs::remove_file(&marker);
        let script = format!(
            "import \"system\" as system\nsystem.run_process(\"sh\", [\"-c\", \"(sleep 0.2; touch {}) & wait\"], timeout_ms=40)",
            marker.display()
        );
        let result = run(&script);
        assert!(result.unwrap_err().contains("timed out"));
        std::thread::sleep(std::time::Duration::from_millis(350));
        assert!(
            !marker.exists(),
            "a descendant survived the process timeout"
        );
    }

    #[test]
    fn test_system_host_primitives_are_private() {
        let result = run("import \"system\" as system\nsystem._run_process");
        assert!(result.unwrap_err().contains("not found in module"));
    }

    #[test]
    fn test_native_only_module_flags() {
        assert!(!crate::stdlib::is_native_only_module("jnum"));
        assert!(!crate::stdlib::is_native_only_module("jgui"));
        assert!(crate::stdlib::is_native_only_module("@native/jnum"));
        assert!(crate::stdlib::is_native_only_module("@native/jgui"));
        assert!(crate::stdlib::is_native_only_module("base"));
        assert!(!crate::stdlib::is_native_only_module("math"));
        assert!(!crate::stdlib::is_native_only_module("string"));
    }

    #[test]
    fn extracted_native_libraries_require_dependencies() {
        let result = run("import \"jnum\" as numbers");
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("not found"));
    }

    #[test]
    fn test_private_native_backend_cannot_be_imported_directly() {
        let result = run("import \"@native/jnum\" as implementation");
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("private"));
    }

    #[test]
    fn test_math_module_log_uses_its_source_facade() {
        let result = run(r#"
import "math" as m
assert(m.log(100.0, 10.0) == 2.0, "log base 10")
"#);
        assert!(result.is_ok(), "{:?}", result);
    }

    #[test]
    fn standard_module_facades_call_private_host_primitives() {
        let result = run(r#"
import "array" as arrays
import "collections" as collections
import "datetime" as datetime
import "io" as io
import "util" as util

let unique = arrays.to_uarray([1, 1, 2])
assert(arrays.to_array(unique) == [1, 2], "array conversion facade")
let set = collections.collection([1, 2])
assert(collections.has(set, 2), "collection facade")
assert(type_of(datetime.now()) == "integer", "datetime facade")
assert(io.parse_json("{\"value\":3}").value == 3, "I/O JSON facade")
assert(util.to_int("4") == 4, "utility conversion facade")
"#);
        assert!(result.is_ok(), "{result:?}");
    }

    #[test]
    fn string_character_codes_round_trip_unicode() {
        let result = run(r#"
import "string" as text
import "array" as arrays
let codes = [67, 97, 102, 233, 128512, 0]
assert(text.to_char_codes("Café😀\u0000") == codes)
assert(text.from_char_codes(codes) == "Café😀\u0000")
assert(text.to_char_codes("") == [])
assert(text.from_char_codes([]) == "")
assert(text.from_char_codes(arrays.to_uarray([65, 66])) == "AB")
for invalid in [-1, 55296, 1114112, 1.5, "65"]
    let rejected = false
    try
        text.from_char_codes([65, invalid])
    catch err
        rejected = text.contains_str(err, "index 1")
    end
    assert(rejected, "invalid scalar must fail at its array index")
end
"#);
        assert!(result.is_ok(), "{result:?}");
    }

    #[test]
    fn test_string_module_loads_from_stdlib_ject() {
        let result = run(r#"
import "string" as s
assert(s.capitalize("hello") == "Hello", "capitalize from stdlib/string.ject")
"#);
        assert!(result.is_ok(), "{:?}", result);
    }

    #[test]
    fn word_count_handles_unicode_whitespace() {
        let result = run(r#"
import "string" as text
assert(text.word_count("  Café\t東京\r\nworld\u00a0again ") == 4)
assert(text.word_count("\n\t\u2003") == 0)
assert(text.word_count("") == 0)
"#);
        assert!(result.is_ok(), "{result:?}");
    }

    #[test]
    fn extract_numbers_ignores_standalone_punctuation() {
        let result = run(r#"
import "string" as text
assert(text.extract_numbers("Draft - latency 12.5 ms. Change -.75.") == [12.5, -0.75])
assert(text.extract_numbers("... - . -.") == [])
assert(text.extract_numbers("Range 1-2; then -3 and .5") == [1.0, 2.0, -3.0, 0.5])
assert(text.extract_numbers("Value 42.") == [42.0])
"#);
        assert!(result.is_ok(), "{result:?}");
    }

    #[test]
    fn table_reports_malformed_row_widths() {
        let result = run(r#"
import "table" as table
import "string" as text
assert(table.render(["Name"], [["Ada"]]) == "+------+\n| Name |\n+------+\n| Ada  |\n+------+")
for invalid in [[], [1, 2]]
    let rejected = false
    try
        table.render(["Name"], [["Ada"], invalid])
    catch error
        rejected = text.contains_str(error, "table row 1 must have 1 cells")
    end
    assert(rejected)
end
"#);
        assert!(result.is_ok(), "{result:?}");
    }

    #[test]
    fn lerp_preserves_finite_values_between_opposite_endpoints() {
        let result = run(r#"
import "math" as math
assert(math.lerp(-1e308, 1e308, 0.5) == 0.0)
assert(math.lerp(1e308, -1e308, 0.5) == 0.0)
assert(math.lerp(-1e308, 1e308, 0) == -1e308)
assert(math.lerp(-1e308, 1e308, 1) == 1e308)
assert(math.lerp(2, 4, 2) == 6)
assert(math.lerp(-4, 8, 0.25) == -1.0)
assert(math.inverse_lerp(-1e308, 1e308, -5e307) == 0.25)
assert(math.inverse_lerp(1e308, -1e308, 0) == 0.5)
assert(math.inverse_lerp(-1e308, 1e308, 1e308) == 1.0)
assert(math.remap(0, -1e308, 1e308, 0, 10) == 5.0)
"#);
        assert!(result.is_ok(), "{result:?}");
    }

    #[test]
    fn test_introspect_emits_json() {
        let j = crate::stdlib::introspect_native_kernel_json();
        assert!(j.contains("native_modules"));
        assert!(!j.contains("jnum"));
        assert!(j.contains("corlib"));
    }

    #[test]
    fn standard_module_host_primitives_stay_private_behind_source_facades() {
        let mut mismatches = Vec::new();
        for stem in [
            "array",
            "collections",
            "datetime",
            "io",
            "http",
            "json",
            "math",
            "system",
            "util",
        ] {
            let source = crate::stdlib::embedded_stdlib_module_source(stem).unwrap();
            let interface = crate::module_interface::ModuleInterface::parse(source).unwrap();
            let mut invalid = crate::stdlib::inject_module_file_builtins(stem)
                .into_keys()
                .filter(|name| {
                    let Some(public_name) = name.strip_prefix('_') else {
                        return true;
                    };
                    interface.export(public_name).is_none()
                })
                .collect::<Vec<_>>();
            invalid.sort();
            if !invalid.is_empty() {
                mismatches.push(format!("{stem}: {invalid:?}"));
            }
        }
        assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
    }
}
