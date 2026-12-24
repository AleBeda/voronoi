mod config;
mod render;
mod ui;
mod voronoi;

use clap::Parser;
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;

fn main() -> ExitCode {
    let result = if std::env::args_os().len() == 1 {
        ui::run()
    } else {
        let config = config::Config::parse();
        render::export(&config, &AtomicBool::new(false), |path| {
            if let Some(path) = path {
                println!("{}", path.display());
            }
        })
    };
    if let Err(message) = result {
        eprintln!("error: {message}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
