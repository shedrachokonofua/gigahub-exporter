//! Error classification vocabulary.
//!
//! Every layer error type exposes `fn class(&self) -> ErrorClass`.

/// Bounded error-class vocabulary for the `result`/`error_class` metric labels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorClass {
    Ok,
    Auth,
    Timeout,
    Http,
    Parse,
    Session,
    Config,
}

impl ErrorClass {
    /// Maps each variant to its `&'static str` representation.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            ErrorClass::Ok => "ok",
            ErrorClass::Auth => "auth",
            ErrorClass::Timeout => "timeout",
            ErrorClass::Http => "http",
            ErrorClass::Parse => "parse",
            ErrorClass::Session => "session",
            ErrorClass::Config => "config",
        }
    }
}
