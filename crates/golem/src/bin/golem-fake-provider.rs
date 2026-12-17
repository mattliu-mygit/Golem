//! `golem-fake-provider serve`: the execution providers' fake provider, which tests name as a
//! provider's command in the config, with its state in `$FAKE_PROVIDER_STATE`. It serves the
//! contract with each environment as a folder on the Mac. `scripts/build-release` ships only
//! `golem`, never this.

use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args != ["serve"] {
        eprintln!("usage: golem-fake-provider serve");
        return ExitCode::from(2);
    }
    let Some(state) = std::env::var_os("FAKE_PROVIDER_STATE") else {
        eprintln!("golem-fake-provider: set FAKE_PROVIDER_STATE to the folder for its state");
        return ExitCode::from(2);
    };
    match execution_provider::fake::serve(Path::new(&state)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("golem-fake-provider: {e}");
            ExitCode::FAILURE
        }
    }
}
