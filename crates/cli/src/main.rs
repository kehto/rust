//! Installed `kehto` executable.

use kehto_cli::{ConformanceCliIo, KehtoRunner, run_kehto_cli};
use std::{env, io, process::ExitCode, sync::atomic::Ordering};

fn main() -> Result<ExitCode, Box<dyn std::error::Error>> {
    let arguments: Vec<_> = env::args_os()
        .skip(1)
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    let args: Vec<_> = arguments.iter().map(String::as_str).collect();
    let mut runner = KehtoRunner::new(env::current_exe()?);
    if args.contains(&"--ui") {
        let stopped = runner.shutdown_flag();
        ctrlc::set_handler(move || stopped.store(true, Ordering::Release))?;
    }
    let mut io = ConformanceCliIo {
        stdout: &mut io::stdout().lock(),
        stderr: &mut io::stderr().lock(),
    };
    Ok(ExitCode::from(run_kehto_cli(&args, &mut io, &mut runner)))
}
