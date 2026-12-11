//! Console output from `fmt`, and the same spans and events recorded into a project file.
//!
//! `LOGWEAVER_LOG=info cargo run -p logweaver_tracing --example fmt_and_file -- app.wwt`

use std::error::Error;
use std::path::PathBuf;

use eventfull_core::{ProducerOwned, RunRecordOwned};
use eventfull_store::{CloseAs, ProjectOptions, RunFile, RunOptions};
use exact_units::Millis;
use logweaver::{Settings, Writer};
use logweaver_marks::{Draining, Filter};
use tracing_subscriber::layer::SubscriberExt;
use ww_version::{FullVersionOwned, VersionOwned};

fn main() -> Result<(), Box<dyn Error>> {
    let path = PathBuf::from(std::env::args_os().nth(1).ok_or("the project file to write")?);

    let subscriber = tracing_subscriber::registry()
        .with(tracing_subscriber::fmt::layer())
        .with(logweaver_tracing::layer());
    tracing::subscriber::set_global_default(subscriber)?;
    logweaver_marks::set_filter(Filter::from_env()?);

    let record = RunRecordOwned {
        producer: ProducerOwned {
            id: "fmt_and_file".into(),
            version: FullVersionOwned::new("example".into(), VersionOwned::new(0, 1, 0)),
            git_sha: String::new(),
        },
        settings: None,
        inputs: Vec::new(),
        covers: None,
        application: None,
        aliases: Vec::new(),
    };
    let options = logweaver::run_options(RunOptions::live());
    let run = RunFile::create(&path, ProjectOptions::deterministic(), &record, options)?;
    let draining = Draining::start(Writer::new(run, Settings::default())?, Millis::new(10))?;

    for piece in 0..3_u64 {
        let _read = tracing::info_span!("read", piece).entered();
        tracing::info!(bytes = 4096_u64, "read a piece");
    }

    let writer = draining.stop().map_err(|_panic| "the drain thread panicked")?;
    writer.finish()?.close(CloseAs::Closed)?;
    Ok(())
}
