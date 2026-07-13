//! Fixture-based device client for testing.
#![cfg(any(test, feature = "fixtures"))]

use std::collections::HashMap;
use std::time::Duration;

use async_trait::async_trait;
use parking_lot::Mutex;
use serde_json::Value;

use crate::device::DeviceClient;
use crate::device::DeviceError;

/// A DeviceClient that serves pre-recorded fixture responses keyed by xpath.
pub struct FixtureClient {
    fixtures: Mutex<HashMap<&'static str, Value>>,
    errors: Mutex<HashMap<&'static str, DeviceError>>,
    delays: Mutex<HashMap<&'static str, Duration>>,
}

impl FixtureClient {
    /// Create a FixtureClient that loads fixtures from the given directory.
    pub fn from_dir(dir: &std::path::Path) -> Result<Self, DeviceError> {
        let mut fixtures = HashMap::new();
        let mapping: &[(&str, &str)] = &[
            ("Device/DeviceInfo", "device_deviceinfo.json"),
            ("Device/Optical", "device_optical.json"),
            ("Device/Optical/G988", "device_optical_g988.json"),
            ("Device/Ethernet", "device_ethernet.json"),
            ("Device/Hosts", "device_hosts.json"),
            ("Device/PPP", "device_ppp.json"),
            ("Device/IP", "device_ip.json"),
            ("Device/DNS", "device_dns.json"),
            ("Device/NAT", "device_nat.json"),
            ("Device/DHCPv4", "device_dhcpv4.json"),
        ];

        for (xpath, filename) in mapping {
            let file_path = dir.join(filename);
            if file_path.exists() {
                let content = std::fs::read_to_string(&file_path).map_err(|e| {
                    DeviceError::Http(format!("read fixture {}: {e}", file_path.display()))
                })?;
                let value: Value = serde_json::from_str(&content)
                    .map_err(|_| DeviceError::Parse("malformed fixture JSON"))?;
                fixtures.insert(*xpath, value);
            }
        }

        Ok(Self {
            fixtures: Mutex::new(fixtures),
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

        // Clone value out of the lock
        let val = self.fixtures.lock().get(xpath).cloned();
        match val {
            Some(v) => Ok(v),
            None => Err(DeviceError::Http(format!("fixture missing for {xpath}"))),
        }
    }
}
