use std::{env, ffi::OsStr, path::Path, process::ExitCode};

fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let verified = match args.as_slice() {
        [request] => bittrace_lunar_lander::evaluator::build_package(Path::new(request)),
        [flag, candidate, destination] if flag == OsStr::new("--freeze") => {
            bittrace_lunar_lander::evaluator::freeze_policy(
                Path::new(candidate),
                Path::new(destination),
            )
        }
        _ => {
            eprintln!(
                "Usage: forge-package <frozen-export-request.json>\n       forge-package --freeze <selected-policy.json> <new-directory>"
            );
            return ExitCode::FAILURE;
        }
    };
    match verified {
        Ok(descriptor) => {
            println!("{}", descriptor.display());
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("Forge package: {error}");
            ExitCode::FAILURE
        }
    }
}
