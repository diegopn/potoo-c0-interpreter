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
