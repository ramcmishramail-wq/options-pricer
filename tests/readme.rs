//! The command output shown in the README must be what the tool prints.

use std::process::Command;

#[test]
fn readme_output_is_current() {
    let readme = include_str!("../README.md");
    let mut checked = 0;
    for block in readme.split("```console\n").skip(1) {
        let block = block.split("```").next().unwrap();
        let (command, expected) = block.split_once('\n').unwrap();
        let Some(arguments) = command.strip_prefix("$ optpricer ") else {
            continue;
        };
        let output = Command::new(env!("CARGO_BIN_EXE_optpricer"))
            .args(arguments.split_whitespace())
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .output()
            .unwrap();
        assert_eq!(String::from_utf8(output.stdout).unwrap(), expected);
        checked += 1;
    }
    assert!(checked > 0);
}
