mod profile;
use growth_core::wire::{INVALID_INPUT, MAX_INPUT, payload, write_json};
use growth_core::{Adapter, Core, Input, schema};
use profile::Profile;
use serde_json::json;
use std::env;
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::ExitCode;

const USAGE: &str = "growth-core schema | profile-schema | init DB PROFILE | call DB PROFILE | restore DB PROFILE GENERATION REASON | mcp DB PROFILE (feature mcp)";
const RUN_ERROR: &str = "Request rejected. Check the input, permissions and current project state.";

fn main() -> ExitCode {
    match execute() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            let _ = writeln!(io::stderr().lock(), "{}", json!({"error":message}));
            ExitCode::FAILURE
        }
    }
}

fn execute() -> Result<(), &'static str> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let mut stdout = io::stdout().lock();
    let result = match args.as_slice() {
        [cmd] if cmd == "schema" => schema(),
        [cmd] if cmd == "profile-schema" => json!(schemars::schema_for!(Profile)),
        [cmd, db, path, rest @ ..] => {
            let profile = Profile::load(Path::new(path)).map_err(|_| "Invalid host profile.")?;
            let binding = serde_json::to_vec(&profile).map_err(|_| RUN_ERROR)?;
            let path = Path::new(db);
            if cmd == "init" && rest.is_empty() {
                Core::create_bound(path, &profile.setup, &binding)
                    .map_err(|_| "Could not initialize database.")?;
                json!({"initialized":true,"scope":profile.setup.scope})
            } else {
                let mut core = Core::open_bound(path, &profile.setup.scope, &binding)
                    .map_err(|_| "Could not open database with this host profile.")?;
                let (planner, runner, judge) = profile.components();
                let adapter = Adapter::new(&planner, &runner, &judge);
                match rest {
                    [generation, reason] if cmd == "restore" => core
                        .rollback(
                            generation
                                .to_str()
                                .ok_or(USAGE)?
                                .parse()
                                .map_err(|_| USAGE)?,
                            reason.to_str().ok_or(USAGE)?,
                        )
                        .map_err(|_| RUN_ERROR)?,
                    [] if cmd == "call" => {
                        let mut bytes = Vec::new();
                        io::stdin()
                            .lock()
                            .take(MAX_INPUT as u64 + 3)
                            .read_to_end(&mut bytes)
                            .map_err(|_| INVALID_INPUT)?;
                        if payload(&bytes).len() > MAX_INPUT {
                            return Err("Input exceeds 1 MiB.");
                        }
                        let input: Input =
                            serde_json::from_slice(&bytes).map_err(|_| INVALID_INPUT)?;
                        core.run(&adapter, input).map_err(|_| RUN_ERROR)?
                    }
                    #[cfg(feature = "mcp")]
                    [] if cmd == "mcp" => {
                        return growth_core::mcp::serve(io::stdin().lock(), &mut stdout, |input| {
                            core.run(&adapter, input).map_err(|_| RUN_ERROR)
                        })
                        .map_err(|_| "MCP transport failed.");
                    }
                    _ => return Err(USAGE),
                }
            }
        }
        _ => return Err(USAGE),
    };
    write_json(&mut stdout, &result).map_err(|_| "Could not write response.")
}
