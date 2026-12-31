# Session reference tests

Run `cargo test -p session-tests` to exercise the pinned session engine
without firmware. These are host tests for the reference API. They do not
prove that the new driver implements the same behavior. A ported test
closes only the test row in the ledger.

Each test keeps its original function name from even-sdk/tests at
09bc6bb882c6cb784ed14bacde525220381fe07a. The support module supplies
synthetic responses and explicit time. Its scope is the SDK host boundary.
It is never linked into the device simulator.

| Target | Coverage |
| --- | --- |
| session_parity | Discovery, generation tracking, pairing, clocks and diagnostics |
| g2_link | MTU limits, pending requests, correlation and redaction |
| device_settings | Validation, writes, acknowledgements, timeouts and ring identity |
| notifications | Preferences, ingestion, overlays and file transfer |
| g2_app_source_dashboard | Dashboard layout acknowledgement ordering |
| g2_app_source_packets | Packet fields, image tiling and health payloads |
| g2_app_source_regressions | Acknowledgements, retries, persistence and failures |
| glass_owner_parity | Microphone setup, conversation, image reconnect and redaction |
| local_hub | Local data, image preparation and publication |
| terminal | Session switching, reply ordering and lifecycle |
| health_history | Measurements, presentation and storage with synthetic frames |
| port_extras | Identity, activity decoding and bounded history |
