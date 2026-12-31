use std::io;

use potoo_c0_interpreter::{
    CheckOptions, DiagnosticKind, RunOptions, RuntimeHost, Source, parse, run,
};

#[test]
fn run_returns_the_integer_from_main() {
    let result = run("int main() { return 42; }", &mut Vec::new()).unwrap();

    assert_eq!(result, 42);
}

#[test]
fn function_calls_and_while_loops_compute_the_expected_result() {
    let source = r#"int square(int value) {
    return value * value;
}

int main() {
    int i = 0;
    int total = 0;
    while (i < 3) {
        total = total + square(i);
        i = i + 1;
    }
    return total;
}"#;

    let result = run(source, &mut Vec::new()).unwrap();

    assert_eq!(result, 5);
}

#[test]
fn conio_output_is_written_to_the_supplied_buffer() {
    let source = r#"#use <conio>
int main() {
    println("Bonjour");
    return 0;
}"#;
    let mut output = Vec::new();

    let result = run(source, &mut output).unwrap();

    assert_eq!(result, 0);
    assert_eq!(output, b"Bonjour\n");
}

#[test]
fn conio_integer_and_boolean_output_keep_their_exact_format() {
    let source = r#"#use <conio>
int main() {
    printint(0);
    printint(-2147483647 - 1);
    printbool(true);
    printbool(false);
    return 0;
}"#;
    let mut output = Vec::new();

    run(source, &mut output).unwrap();

    assert_eq!(output, b"0-2147483648truefalse");
}

#[test]
fn heap_collection_preserves_live_links_and_collects_unreachable_cycles() {
    let source = r#"struct node {
    int value;
    struct node* next;
};

int main() {
    struct node* head = NULL;
    int i = 0;
    while (i < 1024) {
        struct node* node = alloc(struct node);
        node->value = i;
        node->next = head;
        head = node;
        i = i + 1;
    }

    int cycles = 0;
    while (cycles < 1024) {
        {
            struct node* cycle = alloc(struct node);
            cycle->next = cycle;
        }
        cycles = cycles + 1;
    }
    return head->value + head->next->value;
}"#;

    assert_eq!(run(source, &mut Vec::new()).unwrap(), 2045);
}

#[test]
fn dropping_a_large_live_heap_does_not_recurse_through_pointer_chains() {
    let source = r#"struct node {
    int value;
    struct node* next;
};

int main() {
    struct node* head = NULL;
    int i = 0;
    while (i < 250000) {
        struct node* node = alloc(struct node);
        node->value = i;
        node->next = head;
        head = node;
        i = i + 1;
    }
    return head->value;
}"#;

    assert_eq!(run(source, &mut Vec::new()).unwrap(), 249999);
}

#[test]
fn array_access_outside_its_length_returns_a_runtime_diagnostic() {
    let source = r#"int main() {
    int[] values = alloc_array(int, 1);
    return values[1];
}"#;

    let diagnostic = run(source, &mut Vec::new()).unwrap_err();

    assert_eq!(diagnostic.kind, DiagnosticKind::Runtime);
    assert_eq!(diagnostic.location.line, 3);
}

#[test]
fn dynamic_contract_checks_run_when_enabled() {
    struct BufferHost;

    impl RuntimeHost for BufferHost {
        fn write(&mut self, _bytes: &[u8]) -> io::Result<()> {
            Ok(())
        }
    }

    let source = r#"int positive(int value)
//@requires value > 0;
{
    return value;
}

int main() {
    return positive(0);
}"#;
    let parsed = parse([Source::new("contract.c0", source)], &[], &mut ()).unwrap();
    let checked = parsed.check(CheckOptions::default()).unwrap();
    let diagnostic = checked
        .run(
            &mut BufferHost,
            RunOptions {
                check_contracts: true,
            },
        )
        .unwrap_err();

    assert_eq!(diagnostic.kind, DiagnosticKind::Runtime);
    assert!(diagnostic.message.contains("precondition failed"));
}

#[test]
fn dropping_a_linked_list_before_program_exit_does_not_recurse() {
    let source = r#"struct node { struct node* next; };
int main() {
    struct node* head = NULL;
    int i = 0;
    while (i < 30000) {
        struct node* node = alloc(struct node);
        node->next = head;
        head = node;
        i = i + 1;
    }
    head = NULL;
    return i;
}"#;
    assert_eq!(run(source, &mut Vec::new()).unwrap(), 30000);
}

#[test]
fn deep_sources_report_diagnostics_on_a_limited_stack() {
    const CHILD: &str = "POTOO_C0_LIMITED_STACK";
    if std::env::var_os(CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "deep_sources_report_diagnostics_on_a_limited_stack",
            ])
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "child failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(|| {
            let cases = [
                format!("int main() {{ return {}1{}; }}", "(".repeat(10_000), ")".repeat(10_000)),
                format!("int main() {{ return 1{}; }}", "+1".repeat(10_000)),
                format!("int main() {{ return {}1; }}", "~".repeat(10_000)),
                format!("int main() {{ int{} x; return 0; }}", "*".repeat(10_000)),
                format!("int main() {{ {} return 0; {} }}", "{".repeat(10_000), "}".repeat(10_000)),
                "int f(int n) { if (n == 0) return 0; return f(n-1); } int main() { return f(200); }".to_owned(),
            ];
            for source in cases {
                let error = run(&source, &mut Vec::new()).expect_err("deep source must be rejected");
                assert!(error.message.contains("limit exceeded"), "{error}");
            }
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn runtime_nesting_runs_on_a_small_stack() {
    const CHILD: &str = "POTOO_C0_SMALL_RUNTIME_STACK";
    if std::env::var_os(CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "runtime_nesting_runs_on_a_small_stack"])
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "child failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    struct Host;
    impl RuntimeHost for Host {
        fn write(&mut self, _bytes: &[u8]) -> io::Result<()> {
            Ok(())
        }
    }

    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            let source = "int f(int n) { if (n == 0) return 0; return 1 + f(n - 1); } \
                          int main() { return f(120); }";
            assert_eq!(run(source, &mut Vec::new()).unwrap(), 120);
            let error = run(&source.replace("f(120)", "f(200)"), &mut Vec::new()).unwrap_err();
            assert_eq!(error.kind, DiagnosticKind::Runtime);
            assert!(error.message.contains("call depth limit exceeded"));
            assert_eq!(error.call_stack.len(), 128);
            assert_eq!(error.call_stack.last().unwrap().function, "main");
        })
        .unwrap()
        .join()
        .unwrap();

    let mut expression = "f(n - 1)".to_owned();
    for _ in 0..24 {
        expression = format!("1 + ({expression})");
    }
    let source = format!(
        "int f(int n) {{ if (n == 0) return 0; return {expression}; }} \
         int main() {{ return f(80); }}"
    );
    let parsed = parse([Source::new("small-stack.c0", source)], &[], &mut ()).unwrap();
    let checked = parsed.check(CheckOptions::default()).unwrap();
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(512 * 1024)
            .spawn_scoped(scope, || checked.run(&mut Host, RunOptions::default()))
            .unwrap()
            .join()
            .unwrap()
    })
    .map(|result| assert_eq!(result, 1920))
    .unwrap();

    let mut source = "struct S0 { int value; };".to_owned();
    for index in 1..2000 {
        source.push_str(&format!(
            "struct S{index} {{ struct S{} value; }};",
            index - 1
        ));
    }
    source.push_str("int main() { struct S1999* p = alloc(struct S1999); return 0; }");
    let parsed = parse([Source::new("nested-structs.c0", source)], &[], &mut ()).unwrap();
    let checked = parsed.check(CheckOptions::default()).unwrap();
    std::thread::scope(|scope| {
        let result = std::thread::Builder::new()
            .stack_size(512 * 1024)
            .spawn_scoped(scope, || checked.run(&mut Host, RunOptions::default()))
            .unwrap()
            .join()
            .unwrap()
            .unwrap();
        assert_eq!(result, 0);
    });
}

#[test]
fn declarations_in_repeated_nested_scopes_preserve_values() {
    let source = r#"int main() {
        int initial = 1;
        int result = 0;
        int i = 0;
        while (i < 3) {
            int value = i + 2;
            { int inner = value * 2; result = result + inner; }
            i = i + 1;
        }
        return result + initial;
    }"#;
    assert_eq!(run(source, &mut Vec::new()).unwrap(), 19);
}

#[test]
fn repeated_scopes_keep_sibling_names_separate() {
    let source = "int main() { int total=0; int i=0; while(i<3) { { int same_name=1; total=total+same_name; } { int same_name=10; total=total+same_name; } i=i+1; } return total; }";
    assert_eq!(run(source, &mut Vec::new()).unwrap(), 33);
}
