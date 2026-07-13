# Collector fixtures

Field names and nesting are **verified** against a live Bell GigaHub (Sagemcom
F@st 5690, firmware 2.14.2, captured 2026-07-13). Each `device_*.json` is the
bare `parameters.value` subtree **after** the exporter unwraps the xpath's
trailing segment (see `device::protocol::parse_get_value_reply`) — the same
shape a collector deserializes.

Values are sanitized, stable synthetic representatives (MAC addresses,
hostnames, serial numbers, client IPs, and PPP credentials are fake), chosen so
the collector unit tests assert fixed expected numbers. Structure, field names,
nesting, and wire quirks match the device:

- Large byte counters (`Optical.Stats.BytesSent`, `Ethernet.Stats.BytesSent`,
  `GemPorts[].BytesSent`) are JSON **strings**, decoded via `u64_flex`.
- `Device/Hosts` is an object; the host table is its `Hosts` array.
- `GemPorts[].TcontIndex` may be `-1` (unbound GEM port).
- PPP uptime is the interface `LastChange`; the session id is `PPPoE.SessionID`.
- DHCP pool size is derived from the `MinAddress`..`MaxAddress` range; leases are
  the count of `Clients[]` with `Active == true`.
- DNS servers live under `DNS.Client.Servers[]`; SFP identity is `VendorName`/`Type`.

`wire_*_reply.json` hold full `logIn`/`getValue` reply envelopes (reply-level
`XMO_REQUEST_NO_ERR` / `16777216` plus action-level `XMO_NO_ERR` / `16777238`).
