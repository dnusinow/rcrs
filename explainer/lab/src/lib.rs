use std::cell::RefCell;

use serde_json::{Value, json};

// The native CLI uses this special lexer path when loading an on-disk
// preferences profile. The browser only analyzes ordinary shell source.
mod data {
    pub fn native_dictionary_prefix(_bytes: &[u8]) -> Result<(Vec<()>, usize), String> {
        Err("configuration profiles are unavailable in the browser lab".into())
    }

    pub fn native_dictionary_prefix_versioned(
        _bytes: &[u8],
    ) -> Result<(Vec<()>, usize, bool), String> {
        Err("configuration profiles are unavailable in the browser lab".into())
    }
}

#[path = "../../../src/core/syntax.rs"]
#[allow(dead_code)]
mod syntax;

use syntax::Dialect;

mod classroom;
mod trace;

const CAPACITY: usize = 8192;
thread_local! {
    static INPUT: RefCell<[u8; CAPACITY]> = const { RefCell::new([0; CAPACITY]) };
    static OUTPUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

#[unsafe(no_mangle)]
extern "C" fn input_capacity() -> usize {
    CAPACITY
}

#[unsafe(no_mangle)]
extern "C" fn input_ptr() -> *mut u8 {
    INPUT.with(|input| input.as_ptr().cast())
}

#[unsafe(no_mangle)]
extern "C" fn output_ptr() -> *const u8 {
    OUTPUT.with(|output| output.borrow().as_ptr())
}

#[unsafe(no_mangle)]
extern "C" fn analyze(length: usize, options: u32) -> usize {
    let report = INPUT.with(|input| {
        input.borrow().get(..length).map_or_else(
            || json!({ "diagnostic": "Input exceeds the byte limit." }),
            |source| analyze_source(source, options),
        )
    });
    OUTPUT.with(|output| {
        let mut output = output.borrow_mut();
        *output = report.to_string().into_bytes();
        output.len()
    })
}

fn analyze_source(source: &[u8], options: u32) -> Value {
    let dialect = if options & 1 == 0 {
        Dialect::Plan9Port
    } else {
        Dialect::Rakitzis
    };
    let structured = options & 2 != 0;
    let execute = options & 4 != 0;
    let tokens = syntax::tokens_for_analysis(source, dialect, structured);
    let (command, errors) = syntax::parse_for_analysis(source, dialect, structured);
    let token_list = trace::tokens(source, &tokens);
    if let Some(error) = errors.first() {
        return json!({
            "tokens": token_list,
            "diagnostic": error.message,
            "span": [error.span.start, error.span.end],
            "incomplete": error.is_incomplete(),
        });
    }
    let mut report = json!({
        "tokens": token_list,
        "tree": trace::tree(source, &command),
    });
    if execute && structured {
        report["executionError"] = "Turn off structured syntax to use the classroom shell.".into();
    } else if execute {
        match classroom::run(&command, dialect) {
            Ok(output) => report["output"] = output.into(),
            Err(error) => report["executionError"] = error.into(),
        }
    }
    report
}
