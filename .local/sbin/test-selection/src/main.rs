mod assessment;
mod git;
mod process;
mod syntax;
mod targets;

use self::assessment::run;
use std::process::ExitCode;

type SelectionResult<T> = std::result::Result<T, String>;

fn main() -> ExitCode {
    match run() {
        Ok(value) => {
            println!("{}", ::serde_json::to_string_pretty(&value).unwrap());
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("test selection: {error}");
            ExitCode::FAILURE
        }
    }
}
