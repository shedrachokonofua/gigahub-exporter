//! Unit tests for all six collectors mapping, validation, and encoding.

#![allow(clippy::unwrap_used, clippy::expect_used)]
#![cfg(all(test, feature = "fixtures"))]

use std::sync::Arc;
use std::time::Duration;

use gigahub_exporter::clock::SystemClock;
use gigahub_exporter::collectors::device_info::DeviceInfoCollector;
use gigahub_exporter::collectors::ethernet::EthernetCollector;
use gigahub_exporter::collectors::gpon::GponCollector;
use gigahub_exporter::collectors::hosts::HostsCollector;
use gigahub_exporter::collectors::optical::OpticalCollector;
use gigahub_exporter::collectors::selfview::SelfViewCollector;
use gigahub_exporter::collectors::{Collector, CollectorCtx};
use gigahub_exporter::device::fixtures::FixtureClient;
use gigahub_exporter::outputs::prometheus::SelfMetrics;
use prometheus_client::registry::Registry;
use serde_json::json;

fn setup_ctx() -> (CollectorCtx, Arc<FixtureClient>, Registry) {
    let fixture_dir = std::path::Path::new("tests/fixtures");
    let client = Arc::new(FixtureClient::from_dir(fixture_dir).unwrap());
    let mut registry = Registry::default();
    let self_metrics = Arc::new(SelfMetrics::new(&mut registry));
    let ctx = CollectorCtx {
        client: client.clone(),
        clock: Arc::new(SystemClock),
        metrics: self_metrics,
        observations: None,
        instance: Arc::from("fixture"),
    };
    (ctx, client, registry)
}
#[tokio::test]
async fn test_build_collectors_factory() {
    // Construct a config with device_info and gpon enabled, and optical disabled
    let toml = r#"
[server]
state_directory = "/tmp/gh"

[device]
address = "192.168.2.1"

[auth]
method = "sha512"
username_file = "/tmp/u"

password_file = "/tmp/p"

[collectors.device_info]
enabled = true

[collectors.optical]
enabled = false

[collectors.gpon]
enabled = true

[collectors.ethernet]
enabled = false

[collectors.hosts]
enabled = false

[collectors.selfview]
enabled = false
"#;
    let mut parser_registry = Registry::default();
    // We parse the toml using gigahub_exporter::config::load
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(&path, toml).unwrap();
    let config = gigahub_exporter::config::load(&path).unwrap();

    let mut registry = Registry::default();
    let session_age = Arc::new(arc_swap::ArcSwapOption::empty());
    let clock = Arc::new(SystemClock);
    let collectors =
        gigahub_exporter::collectors::build_collectors(&config, &mut registry, session_age, clock);

    // Assert name/count
    assert_eq!(collectors.len(), 2);
    assert_eq!(collectors[0].name(), "device_info");
    assert_eq!(collectors[1].name(), "gpon");

    // Render registry before any collector run to verify absence semantics
    let mut encoded = String::new();
    prometheus_client::encoding::text::encode(&mut encoded, &registry).unwrap();
    assert!(!encoded.contains("gigahub_device_info"));
    assert!(!encoded.contains("gigahub_gpon_operational"));

    // Run collectors and verify only enabled family metrics appear
    let client = Arc::new(FixtureClient::from_dir(std::path::Path::new("tests/fixtures")).unwrap());
    let self_metrics = Arc::new(SelfMetrics::new(&mut parser_registry));
    let ctx = CollectorCtx {
        client,
        clock: Arc::new(SystemClock),
        metrics: self_metrics,
        observations: None,
        instance: Arc::from("fixture"),
    };

    for col in &collectors {
        col.run_cycle(&ctx).await.unwrap();
    }

    let mut encoded_after = String::new();
    prometheus_client::encoding::text::encode(&mut encoded_after, &registry).unwrap();
    assert!(encoded_after.contains("gigahub_device_info"));
    assert!(encoded_after.contains("gigahub_gpon_operational"));
    assert!(!encoded_after.contains("gigahub_optical_up"));
}

// ---------------------------------------------------------------------------
// 1. Device Info Collector Tests
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_device_info_collector_success() {
    let (ctx, _, mut registry) = setup_ctx();
    let collector = DeviceInfoCollector::new(Duration::from_secs(300), Duration::from_secs(30));

    collector.run_cycle(&ctx).await.unwrap();
    registry.register_collector(Box::new(collector.clone()));

    let mut encoded = String::new();
    prometheus_client::encoding::text::encode(&mut encoded, &registry).unwrap();

    assert!(encoded.contains("# HELP gigahub_device Device identity information"));
    assert!(encoded.contains("# TYPE gigahub_device info"));
    assert!(encoded.contains("gigahub_device_info{model=\"5690\",model_number=\"SagemcomFast5689E_Bell\",firmware=\"2.14.2\",hardware_version=\"unknown\"} 1"));
    assert!(encoded.contains("# HELP gigahub_device_uptime_seconds Device uptime in seconds"));
    assert!(encoded.contains("# TYPE gigahub_device_uptime_seconds gauge"));
    assert!(encoded.contains("gigahub_device_uptime_seconds 4579200"));
    assert!(
        encoded.contains("# HELP gigahub_device_reboots Device-reported cumulative reboot count")
    );
    assert!(encoded.contains("# TYPE gigahub_device_reboots counter"));
    assert!(encoded.contains("gigahub_device_reboots_total 30"));
    assert!(
        encoded.contains("# HELP gigahub_device_crashes Device-reported cumulative crash count")
    );
    assert!(encoded.contains("# TYPE gigahub_device_crashes counter"));
    assert!(encoded.contains("gigahub_device_crashes_total 0"));
    assert!(encoded.contains("# HELP gigahub_device_memory_bytes Device memory in bytes"));
    assert!(encoded.contains("# TYPE gigahub_device_memory_bytes gauge"));
    assert!(encoded.contains("gigahub_device_memory_bytes{state=\"total\"} 1062207488"));
    assert!(encoded.contains("gigahub_device_memory_bytes{state=\"free\"} 470810624"));
}

#[tokio::test]
async fn test_device_info_collector_missing_required_field_fails() {
    let (ctx, client, _) = setup_ctx();
    client.with_value(
        "Device/DeviceInfo",
        json!({
            "ModelName": "5690",
            "UpTime": 100
        }),
    );
    let collector = DeviceInfoCollector::new(Duration::from_secs(300), Duration::from_secs(30));
    let err = collector.run_cycle(&ctx).await.unwrap_err();
    assert_eq!(err.class(), gigahub_exporter::error::ErrorClass::Parse);
}

// ---------------------------------------------------------------------------
// 2. Optical Collector Tests
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_optical_collector_success() {
    let (ctx, _, mut registry) = setup_ctx();
    let collector = OpticalCollector::new(Duration::from_secs(30), Duration::from_secs(30));

    collector.run_cycle(&ctx).await.unwrap();
    registry.register_collector(Box::new(collector.clone()));

    let mut encoded = String::new();
    prometheus_client::encoding::text::encode(&mut encoded, &registry).unwrap();

    assert!(encoded.contains("# HELP gigahub_optical_up Optical interface state"));
    assert!(encoded.contains("# TYPE gigahub_optical_up gauge"));
    assert!(encoded.contains("gigahub_optical_up 1.0"));
    assert!(encoded.contains("# HELP gigahub_optical_rx_power_dbm Optical receive power"));
    assert!(encoded.contains("# TYPE gigahub_optical_rx_power_dbm gauge"));
    assert!(encoded.contains("gigahub_optical_rx_power_dbm -22.518"));
    assert!(encoded.contains("# HELP gigahub_optical_tx_power_dbm Optical transmit power"));
    assert!(encoded.contains("# TYPE gigahub_optical_tx_power_dbm gauge"));
    assert!(encoded.contains("gigahub_optical_tx_power_dbm 4.61"));
    assert!(
        encoded.contains("# HELP gigahub_optical_temperature_celsius Optical module temperature")
    );
    assert!(encoded.contains("# TYPE gigahub_optical_temperature_celsius gauge"));
    assert!(encoded.contains("gigahub_optical_temperature_celsius 40.472"));
    assert!(encoded.contains("# HELP gigahub_optical_voltage_volts Optical module voltage"));
    assert!(encoded.contains("# TYPE gigahub_optical_voltage_volts gauge"));
    assert!(encoded.contains("gigahub_optical_voltage_volts 3.2903"));
    assert!(
        encoded
            .contains("# HELP gigahub_optical_bias_current_milliamps Optical module bias current")
    );
    assert!(encoded.contains("# TYPE gigahub_optical_bias_current_milliamps gauge"));
    assert!(encoded.contains("gigahub_optical_bias_current_milliamps 16.926"));
    assert!(encoded.contains("# HELP gigahub_optical_alarm_state Optical alarm state"));
    assert!(encoded.contains("# TYPE gigahub_optical_alarm_state gauge"));
    assert!(encoded.contains("gigahub_optical_alarm_state{state=\"none\"} 1.0"));
    assert!(encoded.contains("gigahub_optical_alarm_state{state=\"other\"} 0.0"));
    assert!(encoded.contains("# HELP gigahub_optical_bytes Optical bytes"));
    assert!(encoded.contains("# TYPE gigahub_optical_bytes counter"));
    assert!(encoded.contains("gigahub_optical_bytes_total{direction=\"sent\"} 1234567890"));
    assert!(encoded.contains("gigahub_optical_bytes_total{direction=\"received\"} 9876543210"));
    assert!(encoded.contains("# HELP gigahub_optical_packets Optical packets"));
    assert!(encoded.contains("# TYPE gigahub_optical_packets counter"));
    assert!(encoded.contains("gigahub_optical_packets_total{direction=\"sent\"} 100000"));
    assert!(encoded.contains("gigahub_optical_packets_total{direction=\"received\"} 200000"));
    assert!(encoded.contains("# HELP gigahub_optical_errors Optical errors"));
    assert!(encoded.contains("# TYPE gigahub_optical_errors counter"));
    assert!(encoded.contains("gigahub_optical_errors_total{direction=\"sent\"} 0"));
    assert!(encoded.contains("gigahub_optical_errors_total{direction=\"received\"} 0"));
    assert!(encoded.contains("# HELP gigahub_optical_discards Optical received discards"));
    assert!(encoded.contains("# TYPE gigahub_optical_discards counter"));
    assert!(encoded.contains("gigahub_optical_discards_total{reason=\"checksum\"} 0"));
    assert!(encoded.contains("gigahub_optical_discards_total{reason=\"sequence_number\"} 0"));
    assert!(encoded.contains("# HELP gigahub_optical_cast_packets Optical cast packets"));
    assert!(encoded.contains("# TYPE gigahub_optical_cast_packets counter"));
    assert!(
        encoded.contains(
            "gigahub_optical_cast_packets_total{cast=\"unicast\",direction=\"sent\"} 95000"
        )
    );
    assert!(encoded.contains(
        "gigahub_optical_cast_packets_total{cast=\"unicast\",direction=\"received\"} 190000"
    ));
    assert!(encoded.contains(
        "gigahub_optical_cast_packets_total{cast=\"multicast\",direction=\"sent\"} 1000"
    ));
    assert!(encoded.contains(
        "gigahub_optical_cast_packets_total{cast=\"multicast\",direction=\"received\"} 5000"
    ));
    assert!(encoded.contains(
        "gigahub_optical_cast_packets_total{cast=\"broadcast\",direction=\"sent\"} 4000"
    ));
    assert!(encoded.contains(
        "gigahub_optical_cast_packets_total{cast=\"broadcast\",direction=\"received\"} 5000"
    ));
    assert!(
        encoded
            .contains("# HELP gigahub_optical_last_change_seconds Optical last interface change")
    );
    assert!(encoded.contains("# TYPE gigahub_optical_last_change_seconds gauge"));
    assert!(encoded.contains("gigahub_optical_last_change_seconds 100.0"));
    assert!(
        encoded.contains("# HELP gigahub_optical_last_stats_reset Optical statistics reset value")
    );
    assert!(encoded.contains("# TYPE gigahub_optical_last_stats_reset gauge"));
    assert!(encoded.contains("gigahub_optical_last_stats_reset 1000.0"));
    assert!(encoded.contains("# HELP gigahub_gem_bytes GEM port bytes"));
    assert!(encoded.contains("# TYPE gigahub_gem_bytes counter"));
    assert!(
        encoded.contains("gigahub_gem_bytes_total{gem_port=\"1024\",direction=\"sent\"} 100000")
    );
    assert!(
        encoded
            .contains("gigahub_gem_bytes_total{gem_port=\"1024\",direction=\"received\"} 200000")
    );
    assert!(encoded.contains("# HELP gigahub_gem_packets GEM port packets"));
    assert!(encoded.contains("# TYPE gigahub_gem_packets counter"));
    assert!(
        encoded.contains("gigahub_gem_packets_total{gem_port=\"1024\",direction=\"sent\"} 500")
    );
    assert!(
        encoded.contains("gigahub_gem_packets_total{gem_port=\"1024\",direction=\"received\"} 600")
    );
    assert!(encoded.contains("# HELP gigahub_gem_discarded_packets Discarded GEM port packets"));
    assert!(encoded.contains("# TYPE gigahub_gem_discarded_packets counter"));
    assert!(
        encoded.contains(
            "gigahub_gem_discarded_packets_total{gem_port=\"1024\",direction=\"sent\"} 0"
        )
    );
    assert!(encoded.contains(
        "gigahub_gem_discarded_packets_total{gem_port=\"1024\",direction=\"received\"} 0"
    ));
    assert!(encoded.contains("# HELP gigahub_tcont_gem_packets_sent T-CONT GEM packets sent"));
    assert!(encoded.contains("# TYPE gigahub_tcont_gem_packets_sent counter"));
    assert!(encoded.contains("gigahub_tcont_gem_packets_sent_total{tcont=\"16384\"} 3500"));
    assert!(encoded.contains("# HELP gigahub_rogue_onu_ok Rogue ONU status"));
    assert!(encoded.contains("# TYPE gigahub_rogue_onu_ok gauge"));
    assert!(encoded.contains("gigahub_rogue_onu_ok 1.0"));
    assert!(encoded.contains("# HELP gigahub_rogue_onu_count Rogue ONU count"));
    assert!(encoded.contains("# TYPE gigahub_rogue_onu_count gauge"));
    assert!(encoded.contains("gigahub_rogue_onu_count 0.0"));
    assert!(encoded.contains("# HELP gigahub_catv_on CATV state"));
    assert!(encoded.contains("# TYPE gigahub_catv_on gauge"));
    assert!(encoded.contains("gigahub_catv_on 0.0"));
    assert!(encoded.contains("# HELP gigahub_catv_alarm_state CATV alarm state"));
    assert!(encoded.contains("# TYPE gigahub_catv_alarm_state gauge"));
    assert!(encoded.contains("gigahub_catv_alarm_state{state=\"none\"} 1.0"));
    assert!(encoded.contains("gigahub_catv_alarm_state{state=\"other\"} 0.0"));
    assert!(encoded.contains("# HELP gigahub_optical_sfp_info Supported optical module"));
    assert!(encoded.contains("# TYPE gigahub_optical_sfp_info gauge"));
    assert!(encoded.contains("gigahub_optical_sfp_info{vendor=\"MACOM\",type=\"GPON\"} 1.0"));
    assert!(encoded.contains("gigahub_optical_sfp_info{vendor=\"MACOM\",type=\"XGSPON\"} 1.0"));
}

#[tokio::test]
async fn test_optical_collector_cardinality_caps() {
    let (ctx, client, mut registry) = setup_ctx();
    // Build 18 GEM ports (from ID 1000 to 1017) and 5 T-CONTs (from AllocId 16000 to 16004)
    let mut gem_ports = Vec::new();
    for i in 0..18 {
        gem_ports.push(json!({
            "Id": 1000 + i,
            "Index": i,
            "TcontIndex": 0,
            "FlowType": "OMCI",
            "Direction": "BIDIRECTION",
            "BytesSent": 1000,
            "BytesReceived": 2000,
            "PacketsSent": 10,
            "PacketsReceived": 20,
            "DiscardedPacketsSent": 0,
            "DiscardedPacketsReceived": 0
        }));
    }
    let mut tconts = Vec::new();
    for i in 0..5 {
        tconts.push(json!({
            "AllocId": 16000 + i,
            "GemPacketsSent": 100,
            "Index": i
        }));
    }

    client.with_value(
        "Device/Optical",
        json!({
            "Interfaces": [{
                "Name": "veip0",
                "Alias": "OPTICAL0",
                "Status": "UP",
                "OpticalSignalLevel": -22518,
                "TransmitOpticalLevel": 4610,
                "Temperature": 40472,
                "Voltage": 3290300,
                "BIASCurrent": 16926,
                "Alarm": "NONE",
                "Stats": {
                    "BytesSent": 100,
                    "BytesReceived": 100,
                    "PacketsSent": 10,
                    "PacketsReceived": 10,
                    "ErrorsSent": 0,
                    "ErrorsReceived": 0,
                    "DiscardChecksumReceived": 0,
                    "DiscardSequenceNumberReceived": 0,
                    "UnicastPacketsSent": 10,
                    "UnicastPacketsReceived": 10,
                    "MulticastPacketsSent": 0,
                    "MulticastPacketsReceived": 0,
                    "BroadcastPacketsSent": 0,
                    "BroadcastPacketsReceived": 0
                },
                "PonStats": {
                    "GemPorts": gem_ports,
                    "Tconts": tconts
                },
                "LastStatsReset": 1000
            }]
        }),
    );

    let collector = OpticalCollector::new(Duration::from_secs(30), Duration::from_secs(30));
    collector.run_cycle(&ctx).await.unwrap();
    registry.register_collector(Box::new(collector.clone()));

    let mut encoded = String::new();
    prometheus_client::encoding::text::encode(&mut encoded, &registry).unwrap();

    // Verify it contains exactly the lowest 16 GEM ports (1000..=1015) and excludes 1016, 1017
    assert!(encoded.contains("gem_port=\"1000\""));
    assert!(encoded.contains("gem_port=\"1015\""));
    assert!(!encoded.contains("gem_port=\"1016\""));
    assert!(!encoded.contains("gem_port=\"1017\""));

    // Verify it contains exactly the lowest 4 T-CONTs (16000..=16003) and excludes 16004
    assert!(encoded.contains("tcont=\"16000\""));
    assert!(encoded.contains("tcont=\"16003\""));
    assert!(!encoded.contains("tcont=\"16004\""));
}

#[tokio::test]
async fn test_optical_collector_link_down() {
    let (ctx, client, mut registry) = setup_ctx();
    client.with_value(
        "Device/Optical",
        json!({
            "Interfaces": [
                {
                    "Name": "veip0",
                    "Status": "DOWN"
                }
            ]
        }),
    );
    let collector = OpticalCollector::new(Duration::from_secs(30), Duration::from_secs(30));
    collector.run_cycle(&ctx).await.unwrap();
    registry.register_collector(Box::new(collector.clone()));

    let mut encoded = String::new();
    prometheus_client::encoding::text::encode(&mut encoded, &registry).unwrap();
    assert!(encoded.contains("gigahub_optical_up 0.0"));
}

#[tokio::test]
async fn test_optical_collector_malformed_fails() {
    let (ctx, client, _) = setup_ctx();
    client.with_value(
        "Device/Optical",
        json!({
            "Interfaces": [
                {
                    "Name": "veip0",
                    "Status": "UP"
                }
            ]
        }),
    );
    let collector = OpticalCollector::new(Duration::from_secs(30), Duration::from_secs(30));
    let err = collector.run_cycle(&ctx).await.unwrap_err();
    assert_eq!(err.class(), gigahub_exporter::error::ErrorClass::Parse);
}

// ---------------------------------------------------------------------------
// 3. GPON Collector Tests
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_gpon_collector_success() {
    let (ctx, _, mut registry) = setup_ctx();
    let collector = GponCollector::new(Duration::from_secs(30), Duration::from_secs(30));

    collector.run_cycle(&ctx).await.unwrap();
    registry.register_collector(Box::new(collector.clone()));

    let mut encoded = String::new();
    prometheus_client::encoding::text::encode(&mut encoded, &registry).unwrap();

    assert!(
        encoded
            .contains("# HELP gigahub_gpon_operational Whether GPON is operational (1=yes, 0=no).")
    );
    assert!(encoded.contains("# TYPE gigahub_gpon_operational gauge"));
    assert!(encoded.contains("gigahub_gpon_operational 1"));
    assert!(
        encoded.contains(
            "# HELP gigahub_gpon_state_info Current GPON operational state and ONU mode."
        )
    );
    assert!(encoded.contains("# TYPE gigahub_gpon_state_info gauge"));
    assert!(
        encoded.contains("gigahub_gpon_state_info{state=\"operational\",onu_mode=\"rg_veip\"} 1")
    );
}

#[tokio::test]
async fn test_gpon_collector_malformed_fails() {
    let (ctx, client, _) = setup_ctx();
    client.with_value(
        "Device/Optical/G988",
        json!({
            "OnuMode": "RG_VEIP"
        }),
    );
    let collector = GponCollector::new(Duration::from_secs(30), Duration::from_secs(30));
    let err = collector.run_cycle(&ctx).await.unwrap_err();
    assert_eq!(err.class(), gigahub_exporter::error::ErrorClass::Parse);
}

// ---------------------------------------------------------------------------
// 4. Ethernet Collector Tests
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_ethernet_collector_success() {
    let (ctx, _, mut registry) = setup_ctx();
    let collector = EthernetCollector::new(
        Duration::from_secs(30),
        Duration::from_secs(30),
        "eth4".to_string(),
    );

    collector.run_cycle(&ctx).await.unwrap();
    registry.register_collector(Box::new(collector.clone()));

    let mut encoded = String::new();
    prometheus_client::encoding::text::encode(&mut encoded, &registry).unwrap();

    assert!(
        encoded.contains("# HELP gigahub_ethernet_status Ethernet interface operational status")
    );
    assert!(encoded.contains("# TYPE gigahub_ethernet_status gauge"));
    assert!(encoded.contains("gigahub_ethernet_status{interface=\"eth4\",state=\"up\"} 1"));
    assert!(
        encoded
            .contains("# HELP gigahub_ethernet_enabled Whether the Ethernet interface is enabled")
    );
    assert!(encoded.contains("# TYPE gigahub_ethernet_enabled gauge"));
    assert!(encoded.contains("gigahub_ethernet_enabled{interface=\"eth4\"} 1"));
    assert!(encoded.contains(
        "# HELP gigahub_ethernet_speed_mbps Current Ethernet interface bit rate in Mbps"
    ));
    assert!(encoded.contains("# TYPE gigahub_ethernet_speed_mbps gauge"));
    assert!(encoded.contains("gigahub_ethernet_speed_mbps{interface=\"eth4\"} 10000"));
    assert!(
        encoded.contains("# HELP gigahub_ethernet_duplex_state Ethernet interface duplex state")
    );
    assert!(encoded.contains("# TYPE gigahub_ethernet_duplex_state gauge"));
    assert!(
        encoded.contains("gigahub_ethernet_duplex_state{interface=\"eth4\",duplex=\"full\"} 1")
    );
    assert!(
        encoded.contains("# HELP gigahub_ethernet_cable_status Ethernet interface cable status")
    );
    assert!(encoded.contains("# TYPE gigahub_ethernet_cable_status gauge"));
    assert!(encoded.contains("gigahub_ethernet_cable_status{interface=\"eth4\",status=\"ok\"} 1"));
    assert!(encoded.contains(
        "# HELP gigahub_ethernet_handoff Whether the Ethernet interface is the configured handoff"
    ));
    assert!(encoded.contains("# TYPE gigahub_ethernet_handoff gauge"));
    assert!(encoded.contains("gigahub_ethernet_handoff{interface=\"eth4\"} 1"));
    assert!(encoded.contains(
        "gigahub_ethernet_bytes_total{interface=\"eth4\",direction=\"sent\"} 5000000000"
    ));
}

#[tokio::test]
async fn test_ethernet_collector_empty_list_fails() {
    let (ctx, client, _) = setup_ctx();
    client.with_value(
        "Device/Ethernet",
        json!({
            "Interfaces": []
        }),
    );
    let collector = EthernetCollector::new(
        Duration::from_secs(30),
        Duration::from_secs(30),
        "eth4".to_string(),
    );
    let err = collector.run_cycle(&ctx).await.unwrap_err();
    assert_eq!(err.class(), gigahub_exporter::error::ErrorClass::Parse);
}

#[tokio::test]
async fn test_ethernet_collector_malformed_fails() {
    let (ctx, client, _) = setup_ctx();
    client.with_value(
        "Device/Ethernet",
        json!({
            "Interfaces": [
                {
                    "Name": "eth4"
                }
            ]
        }),
    );
    let collector = EthernetCollector::new(
        Duration::from_secs(30),
        Duration::from_secs(30),
        "eth4".to_string(),
    );
    let err = collector.run_cycle(&ctx).await.unwrap_err();
    assert_eq!(err.class(), gigahub_exporter::error::ErrorClass::Parse);
}

// ---------------------------------------------------------------------------
// 5. Hosts Collector Tests
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_hosts_collector_success() {
    let (ctx, _, mut registry) = setup_ctx();
    let collector = HostsCollector::new(Duration::from_secs(300), Duration::from_secs(30));

    collector.run_cycle(&ctx).await.unwrap();
    registry.register_collector(Box::new(collector.clone()));

    let mut encoded = String::new();
    prometheus_client::encoding::text::encode(&mut encoded, &registry).unwrap();
    assert!(encoded.contains("# HELP gigahub_hosts_total Number of hosts reported by the gateway"));
    assert!(encoded.contains("# TYPE gigahub_hosts_total gauge"));
    assert!(encoded.contains("gigahub_hosts_total 3"));
    assert!(
        encoded
            .contains("# HELP gigahub_hosts_active Number of active hosts reported by the gateway")
    );
    assert!(encoded.contains("# TYPE gigahub_hosts_active gauge"));
    assert!(encoded.contains("gigahub_hosts_active 2"));
    assert!(encoded.contains("# HELP gigahub_hosts_by_source Number of hosts by address source"));
    assert!(encoded.contains("# TYPE gigahub_hosts_by_source gauge"));
    assert!(encoded.contains("gigahub_hosts_by_source{source=\"dhcp\"} 2"));
    assert!(
        encoded
            .contains("# HELP gigahub_hosts_by_interface_type Number of hosts by interface type")
    );
    assert!(encoded.contains("# TYPE gigahub_hosts_by_interface_type gauge"));
    assert!(encoded.contains("gigahub_hosts_by_interface_type{interface_type=\"wifi\"} 1"));
    assert!(
        encoded.contains("gigahub_hosts_active_by_interface_type{interface_type=\"ethernet\"} 2")
    );
    assert!(encoded.contains("gigahub_hosts_active_by_interface_type{interface_type=\"wifi\"} 0"));
}

#[tokio::test]
async fn test_hosts_collector_empty_list_succeeds() {
    let (ctx, client, mut registry) = setup_ctx();
    client.with_value("Device/Hosts", json!({"Hosts": []}));
    let collector = HostsCollector::new(Duration::from_secs(300), Duration::from_secs(30));
    collector.run_cycle(&ctx).await.unwrap();
    registry.register_collector(Box::new(collector.clone()));

    let mut encoded = String::new();
    prometheus_client::encoding::text::encode(&mut encoded, &registry).unwrap();
    assert!(encoded.contains("gigahub_hosts_total 0"));
}

#[tokio::test]
async fn test_hosts_collector_malformed_fails() {
    let (ctx, client, _) = setup_ctx();
    // Missing PhysAddress (mac)
    client.with_value(
        "Device/Hosts",
        json!({
            "Hosts": [
                {
                    "HostName": "broken-host",
                    "IPAddress": "192.168.2.100"
                }
            ]
        }),
    );
    let collector = HostsCollector::new(Duration::from_secs(300), Duration::from_secs(30));
    let err = collector.run_cycle(&ctx).await.unwrap_err();
    assert_eq!(err.class(), gigahub_exporter::error::ErrorClass::Parse);
}

// ---------------------------------------------------------------------------
// 6. Selfview Collector Tests
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_selfview_collector_success() {
    let (ctx, _, mut registry) = setup_ctx();
    let collector = SelfViewCollector::new(Duration::from_secs(120), Duration::from_secs(90));

    collector.run_cycle(&ctx).await.unwrap();
    registry.register_collector(Box::new(collector.clone()));

    let mut encoded = String::new();
    prometheus_client::encoding::text::encode(&mut encoded, &registry).unwrap();

    assert!(encoded.contains("# HELP gigahub_ppp_up Whether the PPP session is connected"));
    assert!(encoded.contains("# TYPE gigahub_ppp_up gauge"));
    assert!(encoded.contains("gigahub_ppp_up 1.0"));
    assert!(encoded.contains("# HELP gigahub_dns_servers Number of configured DNS servers"));
    assert!(encoded.contains("# TYPE gigahub_dns_servers gauge"));
    assert!(encoded.contains("gigahub_dns_servers 2.0"));
    assert!(encoded.contains("# HELP gigahub_dhcp_pool_size DHCP pool address capacity"));
    assert!(encoded.contains("# TYPE gigahub_dhcp_pool_size gauge"));
    assert!(encoded.contains("gigahub_dhcp_pool_size{pool=\"lan-pool\"} 254.0"));
}

#[tokio::test]
async fn test_selfview_collector_partial_success() {
    let (ctx, client, mut registry) = setup_ctx();
    client.with_error("Device/IP", gigahub_exporter::device::DeviceError::Timeout);
    client.with_error("Device/NAT", gigahub_exporter::device::DeviceError::Timeout);

    let collector = SelfViewCollector::new(Duration::from_secs(120), Duration::from_secs(90));
    collector.run_cycle(&ctx).await.unwrap();
    registry.register_collector(Box::new(collector.clone()));

    let mut encoded = String::new();
    prometheus_client::encoding::text::encode(&mut encoded, &registry).unwrap();

    assert!(encoded.contains("gigahub_ppp_up 1.0"));
    assert!(!encoded.contains("gigahub_ip_interface_up"));
}

#[tokio::test]
async fn test_selfview_collector_malformed_fails() {
    let (ctx, client, _) = setup_ctx();

    // Make the first source (Device/PPP) fail with Parse error due to missing envelope/decoy checks
    client.with_value("Device/PPP", json!({}));

    // Fail all other sources so the failure of Device/PPP propagates
    client.with_error("Device/IP", gigahub_exporter::device::DeviceError::Timeout);
    client.with_error("Device/DNS", gigahub_exporter::device::DeviceError::Timeout);
    client.with_error("Device/NAT", gigahub_exporter::device::DeviceError::Timeout);
    client.with_error(
        "Device/DHCPv4",
        gigahub_exporter::device::DeviceError::Timeout,
    );

    let collector = SelfViewCollector::new(Duration::from_secs(120), Duration::from_secs(90));
    let err = collector.run_cycle(&ctx).await.unwrap_err();
    assert_eq!(err.class(), gigahub_exporter::error::ErrorClass::Parse);
}

#[tokio::test]
async fn test_selfview_collector_all_failures_fails() {
    let (ctx, client, _) = setup_ctx();
    client.with_error("Device/PPP", gigahub_exporter::device::DeviceError::Timeout);
    client.with_error("Device/IP", gigahub_exporter::device::DeviceError::Timeout);
    client.with_error("Device/DNS", gigahub_exporter::device::DeviceError::Timeout);
    client.with_error("Device/NAT", gigahub_exporter::device::DeviceError::Timeout);
    client.with_error(
        "Device/DHCPv4",
        gigahub_exporter::device::DeviceError::Timeout,
    );

    let collector = SelfViewCollector::new(Duration::from_secs(120), Duration::from_secs(90));
    let err = collector.run_cycle(&ctx).await.unwrap_err();
    assert_eq!(err.class(), gigahub_exporter::error::ErrorClass::Timeout);
}
