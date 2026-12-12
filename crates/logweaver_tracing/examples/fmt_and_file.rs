//! Console output from `fmt`, and the same spans and events recorded into a project file.
//!
//! `LOGWEAVER_LOG=info cargo run -p logweaver_tracing --example fmt_and_file -- app.wwt`

use std::error::Error;
use std::path::PathBuf;

use tracing_subscriber::layer::SubscriberExt;

fn main() -> Result<(), Box<dyn Error>> {
    let path = PathBuf::from(std::env::args_os().nth(1).ok_or("the project file to write")?);

    let subscriber = tracing_subscriber::registry()
        .with(tracing_subscriber::fmt::layer())
        .with(logweaver_tracing::layer());
    tracing::subscriber::set_global_default(subscriber)?;
    let logging = logweaver::start!(&path)?;

    for piece in 0..3_u64 {
        let _read = tracing::info_span!("read", piece).entered();
        tracing::info!(bytes = 4096_u64, "read a piece");
    }

    logging.finish()?;
    Ok(())
}
