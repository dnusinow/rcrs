//! Native callable and variable namespaces have independent lifetimes.
use rcrs::core::{Argument, Dialect, Shell};
use rcrs::data::Value;

#[test]
fn pinned_and_namespace_independent_callables_remain_live() {
    for dialect in [Dialect::Plan9Port, Dialect::Rakitzis] {
        let mut shell = Shell::new(dialect, "rcrs".into(), vec!["shell-arg".into()]);
        shell.set_structured_data(true);
        shell
            .run(
                br"
            name=first
            fn render { yield {{$name, $1}} }
            render=variable
            saved={ref render}
            records={{nested: {{$saved}}}}
            closure=lam{
                selected={get {{nested, 1}} $records}
                $selected $1
            }
            saved=(); records=()
            fn call-closure { $closure $1 }
        ",
            )
            .unwrap();
        let pin = shell.pin_function(b"render").unwrap();
        assert_eq!(shell.variable(b"render"), Some(vec!["variable".into()]));
        assert!(shell.functions().any(|name| name == b"render"));
        assert!(!shell.functions().any(|name| name == b"closure"));
        assert!(!shell.variables().any(|name| name == b"call-closure"));

        // The definition and the reference are retained across redefinition
        // and deletion, with active dynamic bindings for direct references.
        shell
            .run(b"name=second; fn render { yield replacement }; fn render")
            .unwrap();
        assert!(shell.pin_function(b"render").is_none());
        let argument = Argument::Word("two words".into());
        let pair = |name: &str| {
            Value::Vector(vec![
                Value::String(name.into()),
                Value::String("two words".into()),
            ])
        };
        assert_eq!(
            shell
                .run_pinned_function(&pin, b"render", vec![argument.clone()])
                .unwrap(),
            pair("second"),
        );
        drop(pin);
        assert_eq!(
            shell
                .run_function_value(b"call-closure", vec![argument.clone()])
                .unwrap(),
            pair("first")
        );

        // Host calls that produce a new callable must root that return value
        // during the entry's collection, so the host can bind it on return.
        shell.run(b"fn make { label=$1; yield lam{ yield {{$label, $1}} } }; fn invoke { $host_callback $1 }").unwrap();
        let returned = shell
            .run_function_value(b"make", vec![Argument::Word("retained".into())])
            .unwrap();
        shell.set_variable_arguments(b"host_callback", Some(vec![Argument::Value(returned)]));
        assert_eq!(
            shell
                .run_function_value(b"invoke", vec![argument.clone()])
                .unwrap(),
            pair("retained")
        );
        let pinned_factory = shell.pin_function(b"make").unwrap();
        shell.run(b"fn make").unwrap();
        let returned = shell
            .run_pinned_function(
                &pinned_factory,
                b"make",
                vec![Argument::Word("pinned".into())],
            )
            .unwrap();
        shell.set_variable_arguments(b"host_callback", Some(vec![Argument::Value(returned)]));
        assert_eq!(
            shell.run_function_value(b"invoke", vec![argument]).unwrap(),
            pair("pinned")
        );
        assert_eq!(shell.variable(b"1"), Some(vec!["shell-arg".into()]));
    }
}

#[test]
fn failed_callback_restores_arguments_variables_and_scope() {
    for dialect in [Dialect::Plan9Port, Dialect::Rakitzis] {
        let mut shell = Shell::new(dialect, "rcrs".into(), vec!["original".into()]);
        shell.set_structured_data(true);
        shell.run(b"value=caller; callback=lam{ value=inner; eval ')' }; fn call { value=temporary $callback inner }").unwrap();
        let zero = shell.variable(b"0");
        assert!(
            shell
                .run_function_value(b"call", vec![Argument::Word("outer".into())])
                .is_err()
        );
        assert_eq!(shell.variable(b"0"), zero);
        assert_eq!(shell.variable(b"1"), Some(vec!["original".into()]));
        assert_eq!(shell.variable(b"value"), Some(vec!["caller".into()]));

        shell
            .run(b"fn assign { observed=$1 }; assign 'actual word'")
            .unwrap();
        assert_eq!(
            shell.variable(b"observed"),
            Some(vec!["actual word".into()])
        );
        shell
            .run(b"fn fail { return 4 }; callback=lam{ value=inner; fail }; fn call { $callback }")
            .unwrap();
        assert_eq!(shell.run(b"call").unwrap(), 4);
        assert_eq!(shell.variable(b"value"), Some(vec!["caller".into()]));
        assert_eq!(shell.variable(b"1"), Some(vec!["original".into()]));
    }
}
