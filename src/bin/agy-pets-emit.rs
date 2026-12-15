use std::path::PathBuf;

use agy_pets::ipc::emitter::{run_emit, EmitOptions};
use agy_pets::ipc::protocol::resolve_socket_path;

#[derive(Debug, PartialEq, Eq)]
enum EmitAction {
    Help,
    Emit {
        socket_path: Option<PathBuf>,
        no_auto_start: bool,
        config_path: Option<PathBuf>,
    },
}

fn main() {
    match parse_args(std::env::args().skip(1)) {
        Ok(EmitAction::Help) => {
            println!("{}", usage_text());
        }
        Ok(EmitAction::Emit {
            socket_path,
            no_auto_start,
            config_path,
        }) => {
            run_emit(&EmitOptions {
                socket_path: resolve_socket_path(socket_path.as_deref()),
                allow_auto_start: !no_auto_start,
                config_path,
            });
        }
        Err(err) => {
            eprintln!("warning: agy-pets-emit: {err}");
            println!("{{}}");
        }
    }
}

fn parse_args<I>(args: I) -> Result<EmitAction, String>
where
    I: Iterator<Item = String>,
{
    let mut iter = args;
    let mut socket_path: Option<PathBuf> = None;
    let mut no_auto_start = false;
    let mut config_path: Option<PathBuf> = None;

    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(EmitAction::Help),
            "--socket" => {
                let path = iter
                    .next()
                    .ok_or_else(|| "--socket requires a path".to_string())?;
                socket_path = Some(PathBuf::from(path));
            }
            "--config" => {
                let path = iter
                    .next()
                    .ok_or_else(|| "--config requires a path".to_string())?;
                config_path = Some(PathBuf::from(path));
            }
            "--no-auto-start" => {
                no_auto_start = true;
            }
            other => {
                return Err(format!("unexpected argument '{other}'"));
            }
        }
    }

    Ok(EmitAction::Emit {
        socket_path,
        no_auto_start,
        config_path,
    })
}

fn usage_text() -> &'static str {
    "\
agy-pets-emit — Ultra-fast Antigravity lifecycle hook emitter

USAGE:
    agy-pets-emit [--socket <PATH>] [--config <PATH>] [--no-auto-start]
    agy-pets-emit --help

OPTIONS:
    --socket <PATH>    Override Unix domain socket path (default: ~/.cache/agy-pets/ipc.sock)
    --config <PATH>    Override config.toml path (default: ~/.config/agy-pets/config.toml)
    --no-auto-start    Do not auto-start agy-pets daemon if it is not running"
}

#[cfg(test)]
mod tests {
    use super::*;

    fn to_args(items: &[&str]) -> std::vec::IntoIter<String> {
        items
            .iter()
            .map(|s| (*s).to_string())
            .collect::<Vec<_>>()
            .into_iter()
    }

    #[test]
    fn parses_emit_cli_flags() {
        assert_eq!(
            parse_args(to_args(&[])).unwrap(),
            EmitAction::Emit {
                socket_path: None,
                no_auto_start: false,
                config_path: None,
            }
        );

        assert_eq!(
            parse_args(to_args(&[
                "--socket",
                "/tmp/fast.sock",
                "--config",
                "/tmp/cfg.toml",
                "--no-auto-start"
            ]))
            .unwrap(),
            EmitAction::Emit {
                socket_path: Some(PathBuf::from("/tmp/fast.sock")),
                no_auto_start: true,
                config_path: Some(PathBuf::from("/tmp/cfg.toml")),
            }
        );

        assert_eq!(parse_args(to_args(&["--help"])).unwrap(), EmitAction::Help);
        assert!(parse_args(to_args(&["--unknown"])).is_err());
        assert!(parse_args(to_args(&["--socket"])).is_err());
        assert!(parse_args(to_args(&["--config"])).is_err());
    }
}
