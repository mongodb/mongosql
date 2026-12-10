pub mod catalog;
pub mod metrics;
pub mod service;
pub use service::{PanicHandlingTranslateSqlService, TranslateSqlService};

pub mod trace;
pub mod version;

#[allow(clippy::double_must_use)]
pub mod translator {
    tonic::include_proto!("translator.v1");
}

pub mod logger {
    use std::env;
    use time::{UtcOffset, macros::format_description};
    use tracing::Level;
    use tracing_subscriber::{filter::EnvFilter, fmt::time::OffsetTime};

    /// Initializes the global logger, with timestamps in local time.
    ///
    /// The local UTC offset is determined once, when the logger starts, and falls back to UTC if
    /// it cannot be determined. It does not follow DST changes in a long-running process. Call
    /// this before starting any threads (see main.rs).
    pub fn init_logger() {
        let log_level_str = env::var("LOG_LEVEL").unwrap_or_else(|_| "info".into());
        let log_level = log_level_str.parse::<Level>().unwrap_or(Level::INFO);
        let env_filter = EnvFilter::new(log_level_str);
        let offset = UtcOffset::current_local_offset().unwrap_or(UtcOffset::UTC);

        tracing_subscriber::fmt()
            .with_env_filter(env_filter)
            .with_target(true)
            .with_timer(OffsetTime::new(
                offset,
                format_description!("[year]-[month]-[day] [hour]:[minute]:[second]"),
            ))
            .init();

        tracing::info!("Logger initialized with level: {}", log_level);
    }
}
