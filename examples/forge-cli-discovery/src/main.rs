use serde_json::Value;
use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

const USAGE: &str = "Usage: check-forge --forge-exe <path> | check-forge <path> | set FORGE_EXE";
const TIMEOUT: Duration = Duration::from_secs(5);
const MAX_REPLY_BYTES: u64 = 4 * 1024 * 1024;

pub fn check(args: &[OsString]) -> Result<(), String> {
    let path = executable_arg(args, std::env::var_os("FORGE_EXE"))?;
    let exe = Path::new(&path);
    let capabilities = discover(exe, "capabilities", "bittrace.forge.capabilities.v1")?;
    for (name, schema) in [
        ("agent-workflow", "bittrace.forge.agent_interface.v1"),
        ("agent-schema", "bittrace.forge.agent_schemas.v1"),
    ] {
        let advertised = capabilities["commands"].as_array().is_some_and(|commands| {
            commands
                .iter()
                .any(|command| command.as_str() == Some(name))
        });
        if !advertised {
            return Err(format!(
                "This Forge build did not advertise {name}. Check the selected executable and release."
            ));
        }
        discover(exe, name, schema)?;
    }
    println!("Native Forge discovery passed (capabilities, agent-workflow, agent-schema).");
    Ok(())
}

fn executable_arg(args: &[OsString], env_path: Option<OsString>) -> Result<OsString, String> {
    let explicit_path = match args {
        [] => env_path,
        [path] if !path.to_string_lossy().starts_with("--") => Some(path.clone()),
        [flag, path] if flag == OsStr::new("--forge-exe") => Some(path.clone()),
        _ => None,
    };
    explicit_path
        .filter(|path| !path.is_empty())
        .ok_or_else(|| USAGE.to_owned())
}

pub(crate) fn discover(exe: &Path, name: &str, schema: &str) -> Result<Value, String> {
    let mut child = Command::new(exe)
        .arg(name)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|error| {
            format!(
                "Could not launch {}: {error}. Check --forge-exe or FORGE_EXE.",
                exe.display()
            )
        })?;
    let stdout = child.stdout.take().expect("stdout configured as piped");
    let (sender, receiver) = mpsc::channel();
    // The capabilities document is larger than a pipe buffer. Drain while the
    // process runs and bound both retained bytes and time spent awaiting EOF.
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let result = stdout.take(MAX_REPLY_BYTES + 1).read_to_end(&mut bytes);
        let _ = sender.send(result.map(|_| bytes));
    });
    let deadline = Instant::now() + TIMEOUT;
    let timeout = || {
        format!(
            "Forge {name} exceeded {} seconds. Check that the selected build runs locally.",
            TIMEOUT.as_secs()
        )
    };
    let result = (|| {
        let bytes = receiver
            .recv_timeout(TIMEOUT)
            .map_err(|error| match error {
                mpsc::RecvTimeoutError::Timeout => timeout(),
                mpsc::RecvTimeoutError::Disconnected => {
                    format!("Forge {name} output reader stopped.")
                }
            })?
            .map_err(|error| format!("Could not read Forge {name} output: {error}"))?;
        if bytes.len() as u64 > MAX_REPLY_BYTES {
            return Err(format!(
                "Forge {name} exceeded the {MAX_REPLY_BYTES}-byte discovery reply limit."
            ));
        }
        loop {
            match child
                .try_wait()
                .map_err(|error| format!("Could not wait for Forge {name}: {error}"))?
            {
                Some(status) if status.success() => return parse_reply(&bytes, name, schema),
                Some(status) => {
                    return Err(format!(
                        "Forge {name} failed ({status}). Check the executable and its diagnostic output."
                    ));
                }
                None if Instant::now() >= deadline => return Err(timeout()),
                None => thread::sleep(Duration::from_millis(5)),
            }
        }
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

fn parse_reply(bytes: &[u8], name: &str, schema: &str) -> Result<Value, String> {
    let value: Value = serde_json::from_slice(bytes)
        .map_err(|error| format!("Invalid JSON from Forge {name}: {error}"))?;
    if value["schema_version"].as_str() != Some(schema) {
        return Err(format!(
            "Unexpected Forge {name} reply. Expected schema_version {schema}."
        ));
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flag_and_positional_path_override_environment() {
        let fallback = Some(OsString::from("fallback"));
        for args in [vec!["selected"], vec!["--forge-exe", "selected"]] {
            let args: Vec<_> = args.into_iter().map(OsString::from).collect();
            assert_eq!(
                executable_arg(&args, fallback.clone()).unwrap(),
                OsStr::new("selected")
            );
        }
        assert_eq!(
            executable_arg(&[], fallback).unwrap(),
            OsStr::new("fallback")
        );
        assert!(executable_arg(&["--forge-exe".into()], None).is_err());
        assert!(executable_arg(&["".into()], None).is_err());
    }

    #[test]
    fn discovery_requires_valid_json_and_top_level_schema() {
        let name = "capabilities";
        let schema = "bittrace.forge.capabilities.v1";
        assert!(
            parse_reply(
                br#"{"schema_version":"bittrace.forge.capabilities.v1"}"#,
                name,
                schema
            )
            .is_ok()
        );
        for bytes in [
            &b"{invalid}"[..],
            br#"{"schema_version":"error","message":"bittrace.forge.capabilities.v1"}"#,
            br#"{"nested":{"schema_version":"bittrace.forge.capabilities.v1"}}"#,
        ] {
            assert!(parse_reply(bytes, name, schema).is_err());
        }
    }
}

fn main() -> std::process::ExitCode {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    match check(&args) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            std::process::ExitCode::FAILURE
        }
    }
}
