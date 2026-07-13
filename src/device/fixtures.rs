//! Fixture-based device client for testing.
#![cfg(any(test, feature = "fixtures"))]

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use async_trait::async_trait;
use parking_lot::Mutex;
use serde_json::Value;

use crate::device::DeviceClient;
use crate::device::DeviceError;

/// A DeviceClient that serves pre-recorded fixture responses keyed by xpath.
pub struct FixtureClient {
    root: PathBuf,
    fixtures: Mutex<HashMap<&'static str, Value>>,
    errors: Mutex<HashMap<&'static str, DeviceError>>,
    delays: Mutex<HashMap<&'static str, Duration>>,
}

impl FixtureClient {
    /// Create a FixtureClient that serves fixtures from the given directory.
    pub fn from_dir(dir: &std::path::Path) -> Result<Self, DeviceError> {
        Ok(Self {
            root: dir.to_path_buf(),
            fixtures: Mutex::new(HashMap::new()),
            errors: Mutex::new(HashMap::new()),
            delays: Mutex::new(HashMap::new()),
        })
    }

    /// Override a fixture value at runtime.
    #[allow(dead_code)]
    pub fn with_value(&self, xpath: &'static str, value: Value) {
        self.fixtures.lock().insert(xpath, value);
    }

    /// Inject an error for a specific xpath.
    #[allow(dead_code)]
    pub fn with_error(&self, xpath: &'static str, error: DeviceError) {
        self.errors.lock().insert(xpath, error);
    }

    /// Inject a delay for a specific xpath.
    #[allow(dead_code)]
    pub fn with_delay(&self, xpath: &'static str, delay: Duration) {
        self.delays.lock().insert(xpath, delay);
    }
}

#[async_trait]
impl DeviceClient for FixtureClient {
    async fn get_value(&self, xpath: &'static str) -> Result<Value, DeviceError> {
        // Copy delay out of the lock before awaiting
        let delay = self.delays.lock().get(xpath).copied();
        if let Some(d) = delay {
            tokio::time::sleep(d).await;
        }

        // Clone error out of the lock
        let injected_err = self.errors.lock().get(xpath).cloned();
        if let Some(e) = injected_err {
            return Err(e);
        }

        // In-memory overrides take priority over files on disk.
        let override_value = self.fixtures.lock().get(xpath).cloned();
        if let Some(value) = override_value {
            return Ok(value);
        }

        let slug = xpath.to_lowercase().replace('/', "_");
        let file_path = self.root.join(format!("{slug}.json"));
        let content = match std::fs::read_to_string(&file_path) {
            Ok(content) => content,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(DeviceError::Http(format!("fixture missing for {xpath}")));
            }
            Err(error) => {
                return Err(DeviceError::Http(format!(
                    "read fixture {}: {error}",
                    file_path.display()
                )));
            }
        };

        serde_json::from_str(&content).map_err(|_| DeviceError::Parse("malformed fixture JSON"))
    }

    fn requires_tcp_probe(&self) -> bool {
        false
    }
}
