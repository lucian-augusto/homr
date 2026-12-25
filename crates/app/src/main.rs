//! homr: keep your dotfiles in one git repository and link the ones you
//! want into place.
//!
//! The binary only reads the process's arguments and environment and runs
//! the app, which is the `homr` library.

use std::io;
use std::process::ExitCode;

fn main() -> ExitCode {
    let env = homr::Env::from_process();
    let code = homr::run(
        std::env::args_os(),
        &env,
        &mut io::stdout().lock(),
        &mut io::stderr().lock(),
    );
    ExitCode::from(code)
}
