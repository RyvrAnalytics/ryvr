//! The RYVR server and its commands.

use std::process::ExitCode;

fn main() -> ExitCode {
    app::configure().run()
}
