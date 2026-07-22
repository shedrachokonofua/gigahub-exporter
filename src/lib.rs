#![forbid(unsafe_code)]

/// GigaHub exporter — Prometheus metrics for the Bell GigaHub (Sagemcom F@st 5690).
pub mod check;
pub mod cli;
pub mod clock;
pub mod collectors;
pub mod config;
pub mod device;
pub mod domain;
pub mod error;
pub mod outputs;
pub mod runtime;
