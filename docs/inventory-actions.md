# Action inventory

This is the companion to [the SDK feature inventory](inventory-sdk.md). The historical native-app registry and the Rust dispatcher have different entry points. A row with only a parity-registry owner documents a native action. A Rust source path identifies a literal action reference or a dispatcher branch. Action availability still depends on its role, connection, input and firmware. See source paths under `crates/even-sdk/src` at `09bc6bb882c6cb784ed14bacde525220381fe07a`.

The prototype scans and connects to G2, opens one text page, receives one tap, then disconnects. A close action is available if needed to release that page. Tap delivery is an incoming event, so it has no outgoing action ID. The broader design keeps device-specific capabilities under G2 and R1.

The table contains 179 distinct rows. It includes all 154 parity IDs and 25 additional source IDs. The design classes are 4 Common, 109 G2, 32 R1 and 34 Excluded.

| Action ID | Design | Prototype | Scope or exclusion reason | Source owner |
| --- | --- | --- | --- | --- |
| `action.ai.g2-audio-start` | G2 | Later | Lens protocol or G2 app operation | `lib.rs` |
| `action.ai.g2-audio-stop` | G2 | Later | Lens protocol or G2 app operation | `lib.rs` |
| `action.ai.g2-even-ai-ask-mock` | Excluded | Excluded | Demo or injected behavior belongs in tooling | `even_ai.rs` |
| `action.ai.g2-even-ai-cancel-ask` | G2 | Later | Lens protocol or G2 app operation | `even_ai.rs` |
| `action.ai.g2-even-ai-cancel-capture` | G2 | Later | Lens protocol or G2 app operation | `even_ai.rs` |
| `action.ai.g2-even-ai-cancel-skill` | G2 | Later | Lens protocol or G2 app operation | `even_ai.rs` |
| `action.ai.g2-even-ai-capture-recent` | G2 | Later | Lens protocol or G2 app operation | `even_ai.rs` |
| `action.ai.g2-even-ai-confirm-skill` | G2 | Later | Lens protocol or G2 app operation | `even_ai.rs` |
| `action.ai.g2-even-ai-exit` | G2 | Later | Lens protocol or G2 app operation | `even_ai.rs` |
| `action.ai.g2-even-ai-home` | G2 | Later | Lens protocol or G2 app operation | `even_ai.rs` |
| `action.ai.g2-even-ai-initialize` | G2 | Later | Lens protocol or G2 app operation | `action_progress.rs`, `even_ai.rs` |
| `action.ai.g2-even-ai-request-history` | G2 | Later | Lens protocol or G2 app operation | `even_ai.rs` |
| `action.ai.g2-even-ai-reset-mic-pcm` | G2 | Later | Lens protocol or G2 app operation | `even_ai.rs` |
| `action.ai.g2-even-ai-select-agent` | G2 | Later | Lens protocol or G2 app operation | `even_ai.rs` |
| `action.ai.g2-even-ai-send-agent-menu` | G2 | Later | Lens protocol or G2 app operation | `even_ai.rs` |
| `action.ai.g2-even-ai-send-demo-skill` | Excluded | Excluded | Demo or injected behavior belongs in tooling | `even_ai.rs` |
| `action.ai.g2-even-ai-send-event` | G2 | Later | Lens protocol or G2 app operation | `even_ai.rs` |
| `action.ai.g2-even-ai-serve-local-history` | G2 | Later | Lens protocol or G2 app operation | `even_ai.rs` |
| `action.ai.g2-even-ai-set-auto-capture` | G2 | Later | Lens protocol or G2 app operation | `action_progress.rs`, `even_ai.rs` |
| `action.ai.g2-even-ai-set-local-history` | G2 | Later | Lens protocol or G2 app operation | `even_ai.rs` |
| `action.ai.g2-even-ai-set-voice-wake` | G2 | Later | Lens protocol or G2 app operation | `even_ai.rs` |
| `action.ai.g2-even-ai-simulate-hey-even` | Excluded | Excluded | Demo or injected behavior belongs in tooling | `even_ai.rs` |
| `action.ai.g2-even-ai-skill-timeout` | G2 | Later | Lens protocol or G2 app operation | `even_ai.rs` |
| `action.ai.g2-even-ai-start-capture` | G2 | Later | Lens protocol or G2 app operation | `even_ai.rs` |
| `action.ai.g2-even-ai-suggestion-confirm` | G2 | Later | Lens protocol or G2 app operation | `even_ai.rs` |
| `action.ai.g2-reset-mic-pcm` | G2 | Later | Lens protocol or G2 app operation | Host action from parity registry |
| `action.console.clear-logs` | Common | Later | Session discovery, status or diagnostics | `device_settings.rs`, `lib.rs` |
| `action.console.g2-even-hub-close` | G2 | Yes | Lens connection or EvenHub page lifecycle | `lib.rs` |
| `action.console.g2-even-hub-show` | G2 | Yes | Lens connection or EvenHub page lifecycle | `lib.rs` |
| `action.console.g2-even-hub-update` | G2 | Later | Lens connection or EvenHub page lifecycle | `device_settings.rs` |
| `action.console.g2-refresh-config` | G2 | Later | Lens protocol or G2 app operation | `device_settings.rs` |
| `action.console.g2-send-heartbeat-now` | G2 | Later | Lens protocol or G2 app operation | `lib.rs` |
| `action.console.g2-send-raw` | Excluded | Excluded | Direct characteristic writes belong to developer tooling | `device_settings.rs` |
| `action.console.ring-bind-to-glasses` | R1 | Later | Ring pairing, provisioning, health, or firmware | `ring.rs`, `ring/requests.rs` |
| `action.console.ring-read-config` | R1 | Later | Ring pairing, provisioning, health, or firmware | `ring.rs`, `ring/requests.rs` |
| `action.console.ring-read-firmware-version` | R1 | Later | Ring pairing, provisioning, health, or firmware | `lib.rs`, `ring/requests.rs` |
| `action.console.ring-send-raw` | Excluded | Excluded | Direct characteristic writes belong to developer tooling | `device_settings.rs` |
| `action.console.ring-start-hrv` | R1 | Later | Ring pairing, provisioning, health, or firmware | `lib.rs`, `ring/requests.rs` |
| `action.console.ring-time-sync` | R1 | Later | Ring pairing, provisioning, health, or firmware | `lib.rs`, `ring/requests.rs` |
| `action.dashboard.disconnect-g2` | G2 | Yes | Lens connection or EvenHub page lifecycle | Host action via `disconnect` |
| `action.dashboard.disconnect-ring` | R1 | Later | Ring connection lifecycle | Host action via `disconnect` |
| `action.dashboard.g2-retry-auth` | G2 | Later | Lens connection or EvenHub page lifecycle | `lib.rs` |
| `action.dashboard.g2-send-time-sync` | G2 | Later | Lens protocol or G2 app operation | `lib.rs` |
| `action.devices.cancel-offline-pairing` | R1 | Later | Cancel the ring ownership workflow spanning G2 and R1 | `ring.rs` |
| `action.devices.connect-g2` | G2 | Yes | Lens connection or EvenHub page lifecycle | Host action via `connect` |
| `action.devices.connect-ring` | R1 | Later | Ring connection lifecycle | Host action via `connect` |
| `action.devices.refresh-system-state` | Common | Later | Session discovery, status or diagnostics | Host action via `snapshot` |
| `action.devices.required-permissions` | Excluded | Excluded | Platform permission, settings or transport owner | Host action from parity registry |
| `action.devices.start-offline-pairing` | R1 | Later | Start the ring ownership workflow spanning G2 and R1 | `ring.rs` |
| `action.devices.start-scan` | Common | Yes | Session discovery, status or diagnostics | Host action via `start_scan` |
| `action.devices.stop-scan` | Common | Yes | Session discovery, status or diagnostics | Host action via `stop_scan` |
| `action.file.upload` | G2 | Later | Lens protocol or G2 app operation | `lib.rs` |
| `action.firmware.cancel` | G2 | Later | Lens protocol or G2 app operation | `lib.rs` |
| `action.firmware.g2-ota` | G2 | Later | Lens protocol or G2 app operation | `lib.rs` |
| `action.glassapps.clear-ota-state` | G2 | Later | Clear G2 OTA state | `lib.rs` |
| `action.glassapps.g2-audio-report-start` | G2 | Later | Lens protocol or G2 app operation | `glass_apps.rs` |
| `action.glassapps.g2-audio-report-stop` | G2 | Later | Lens protocol or G2 app operation | `glass_apps.rs` |
| `action.glassapps.g2-conversate-control` | G2 | Later | Lens protocol or G2 app operation | `glass_apps.rs` |
| `action.glassapps.g2-conversate-start` | G2 | Later | Lens protocol or G2 app operation | `glass_apps.rs` |
| `action.glassapps.g2-dashboard-ext-move-widget` | G2 | Later | Lens protocol or G2 app operation | `dashboard.rs` |
| `action.glassapps.g2-dashboard-ext-set-pos` | G2 | Later | Lens protocol or G2 app operation | `dashboard.rs` |
| `action.glassapps.g2-dashboard-ext-set-user-ext` | G2 | Later | Lens protocol or G2 app operation | `dashboard.rs` |
| `action.glassapps.g2-dashboard-ext-toggle-widget` | G2 | Later | Lens protocol or G2 app operation | `dashboard.rs` |
| `action.glassapps.g2-even-hub-cancel-image` | G2 | Later | Lens protocol or G2 app operation | `lib.rs` |
| `action.glassapps.g2-even-hub-rebuild-image` | G2 | Later | Lens protocol or G2 app operation | `lib.rs` |
| `action.glassapps.g2-even-hub-set-imu` | G2 | Later | Lens protocol or G2 app operation | `lib.rs` |
| `action.glassapps.g2-even-hub-show-bitmap` | G2 | Later | Lens protocol or G2 app operation | `lib.rs` |
| `action.glassapps.g2-even-hub-show-menu` | G2 | Later | Lens protocol or G2 app operation | `lib.rs` |
| `action.glassapps.g2-even-hub-show-sample-image` | G2 | Later | Lens protocol or G2 app operation | `lib.rs` |
| `action.glassapps.g2-firmware-update-latest` | G2 | Later | Lens protocol or G2 app operation | `lib.rs` |
| `action.glassapps.g2-navigation-arrive` | G2 | Later | Lens protocol or G2 app operation | `navigation.rs` |
| `action.glassapps.g2-navigation-recalc` | G2 | Later | Lens protocol or G2 app operation | `navigation.rs` |
| `action.glassapps.g2-navigation-start` | G2 | Later | Lens protocol or G2 app operation | `navigation.rs` |
| `action.glassapps.g2-navigation-stop` | G2 | Later | Lens protocol or G2 app operation | `navigation.rs` |
| `action.glassapps.g2-navigation-switch-transport` | G2 | Later | Update the lens navigation travel mode | `navigation.rs` |
| `action.glassapps.g2-note-close` | G2 | Later | Lens protocol or G2 app operation | `notes.rs` |
| `action.glassapps.g2-note-refresh` | G2 | Later | Lens protocol or G2 app operation | `notes.rs` |
| `action.glassapps.g2-note-simulate-detail-request` | Excluded | Excluded | Demo or injected behavior belongs in tooling | `notes.rs` |
| `action.glassapps.g2-note-simulate-draft-save` | Excluded | Excluded | Demo or injected behavior belongs in tooling | `notes.rs` |
| `action.glassapps.g2-note-simulate-list-request` | Excluded | Excluded | Demo or injected behavior belongs in tooling | `notes.rs` |
| `action.glassapps.g2-note-simulate-page-request` | Excluded | Excluded | Demo or injected behavior belongs in tooling | `notes.rs` |
| `action.glassapps.g2-preview-dashboard-ext-layout` | G2 | Later | Lens protocol or G2 app operation | `dashboard.rs` |
| `action.glassapps.g2-push-dashboard-demo` | Excluded | Excluded | Demo or injected behavior belongs in tooling | `dashboard.rs` |
| `action.glassapps.g2-push-health-snapshot` | G2 | Later | Lens protocol or G2 app operation | `glass_apps.rs` |
| `action.glassapps.g2-push-menu-info` | G2 | Later | Lens protocol or G2 app operation | `glass_apps.rs` |
| `action.glassapps.g2-push-notification-settings` | G2 | Later | Lens protocol or G2 app operation | `lib.rs` |
| `action.glassapps.g2-quicklist-add` | G2 | Later | Lens protocol or G2 app operation | `lib.rs` |
| `action.glassapps.g2-quicklist-sync` | G2 | Later | Lens protocol or G2 app operation | `glass_apps.rs`, `lib.rs` |
| `action.glassapps.g2-quicklist-toggle` | G2 | Later | Lens protocol or G2 app operation | `glass_apps.rs`, `lib.rs` |
| `action.glassapps.g2-request-dashboard-ext-info` | G2 | Later | Lens protocol or G2 app operation | `dashboard.rs` |
| `action.glassapps.g2-request-sync-info` | G2 | Later | Lens protocol or G2 app operation | `glass_apps.rs` |
| `action.glassapps.g2-retry-ring-bind` | R1 | Later | Retry ring ownership binding through the glasses | `ring.rs` |
| `action.glassapps.g2-send-onboarding` | G2 | Later | Lens protocol or G2 app operation | `glass_apps.rs` |
| `action.glassapps.g2-set-dashboard-auto-close` | G2 | Later | Lens protocol or G2 app operation | `device_settings.rs` |
| `action.glassapps.g2-set-language-index` | G2 | Later | Lens protocol or G2 app operation | `device_settings.rs` |
| `action.glassapps.g2-set-whitelist-disabled` | G2 | Later | Lens protocol or G2 app operation | `lib.rs` |
| `action.glassapps.g2-simulate-audio-report-end` | Excluded | Excluded | Demo or injected behavior belongs in tooling | `glass_apps.rs` |
| `action.glassapps.g2-teleprompt-control` | G2 | Later | Lens protocol or G2 app operation | `lib.rs` |
| `action.glassapps.g2-teleprompt-present` | G2 | Later | Lens protocol or G2 app operation | `glass_apps.rs` |
| `action.glassapps.g2-teleprompt-request-file-list` | G2 | Later | Lens protocol or G2 app operation | `glass_apps.rs`, `lib.rs` |
| `action.glassapps.g2-terminal-ask` | G2 | Later | Lens protocol or G2 app operation | `glass_apps.rs` |
| `action.glassapps.g2-terminal-close` | G2 | Later | Lens protocol or G2 app operation | `glass_apps.rs` |
| `action.glassapps.g2-terminal-open-demo` | Excluded | Excluded | Demo or injected behavior belongs in tooling | `glass_apps.rs` |
| `action.glassapps.g2-transcribe-control` | G2 | Later | Lens protocol or G2 app operation | `glass_apps.rs` |
| `action.glassapps.g2-transcribe-start` | G2 | Later | Lens protocol or G2 app operation | `glass_apps.rs` |
| `action.glassapps.g2-transcribe-stop` | G2 | Later | Lens protocol or G2 app operation | `glass_apps.rs` |
| `action.glassapps.g2-translate-control` | G2 | Later | Lens protocol or G2 app operation | `lib.rs`, `translate.rs` |
| `action.glassapps.g2-translate-mode-switch` | G2 | Later | Lens protocol or G2 app operation | `lib.rs` |
| `action.glassapps.g2-translate-send-result` | G2 | Later | Lens protocol or G2 app operation | `lib.rs` |
| `action.glassapps.g2-translate-set-language-pair` | G2 | Later | Lens protocol or G2 app operation | `lib.rs`, `translate.rs` |
| `action.glassapps.g2-upload-dashboard-ext-layout` | G2 | Later | Lens protocol or G2 app operation | `dashboard.rs` |
| `action.glassapps.go-more-raw-clear` | R1 | Later | Ring health data or update workflow with host ownership | Host action via `GoMoreRawStore::clear` |
| `action.glassapps.go-more-raw-export` | R1 | Later | Ring health data or update workflow with host ownership | Host action via `GoMoreRawStore::export_tsv` |
| `action.glassapps.go-more-ready-export` | R1 | Later | Ring health data or update workflow with host ownership | Host action via `go_more_observed_ready_json` |
| `action.glassapps.r1-firmware-update-latest` | R1 | Later | Ring health data or update workflow with host ownership | Host action via `R1FirmwareEntry / R1FirmwareTransfer` |
| `action.glassapps.r1-health-analyze-raw` | R1 | Later | Ring health data or update workflow with host ownership | Host action via `go_more_observed_health` |
| `action.glassapps.r1-health-force-awake-sleep` | R1 | Later | Ring pairing, provisioning, health, or firmware | `lib.rs`, `ring/requests.rs` |
| `action.glassapps.r1-health-heart-rate-stop` | R1 | Later | Ring pairing, provisioning, health, or firmware | `lib.rs`, `ring/requests.rs` |
| `action.glassapps.r1-health-heart-rate-test` | R1 | Later | Ring pairing, provisioning, health, or firmware | `lib.rs`, `ring/requests.rs` |
| `action.glassapps.r1-health-hrv-test` | R1 | Later | Ring pairing, provisioning, health, or firmware | `lib.rs`, `ring/requests.rs` |
| `action.glassapps.r1-health-request-daily` | R1 | Later | Ring pairing, provisioning, health, or firmware | `lib.rs`, `ring/requests.rs` |
| `action.glassapps.r1-health-request-history` | R1 | Later | Ring pairing, provisioning, health, or firmware | `ring.rs`, `ring/requests.rs` |
| `action.glassapps.r1-health-spo2-test` | R1 | Later | Ring pairing, provisioning, health, or firmware | `lib.rs`, `ring/requests.rs` |
| `action.glassapps.r1-health-sport-start` | R1 | Later | Ring pairing, provisioning, health, or firmware | `ring.rs`, `ring/requests.rs` |
| `action.glassapps.r1-health-sport-stop` | R1 | Later | Ring pairing, provisioning, health, or firmware | `ring.rs`, `ring/requests.rs` |
| `action.glassapps.r1-health-vivo-test` | R1 | Later | Ring pairing, provisioning, health, or firmware | `lib.rs`, `ring/requests.rs` |
| `action.glassapps.ring-activate-go-more-local` | R1 | Later | Ring pairing, provisioning, health, or firmware | `ring.rs`, `ring/requests.rs` |
| `action.glassapps.ring-request-go-more-status` | R1 | Later | Ring pairing, provisioning, health, or firmware | `lib.rs`, `ring/requests.rs` |
| `action.glassapps.ring-send-offline-algo-key` | R1 | Later | Ring pairing, provisioning, health, or firmware | `ring.rs`, `ring/requests.rs` |
| `action.glassapps.ring-set-go-more-pkey` | R1 | Later | Ring pairing, provisioning, health, or firmware | `ring.rs`, `ring/requests.rs` |
| `action.library.update-notes` | Excluded | Excluded | Host application owns its content and persistence | `hub/local.rs`, `lib.rs`, `notes.rs` |
| `action.library.update-quicklist` | Excluded | Excluded | Host application owns its content and persistence | `lib.rs` |
| `action.settings.g2-quick-restart` | G2 | Later | Lens protocol or G2 app operation | `action_progress.rs`, `lib.rs` |
| `action.settings.g2-refresh-config` | G2 | Later | Lens protocol or G2 app operation | `device_settings.rs` |
| `action.settings.g2-restore-factory` | G2 | Later | Lens protocol or G2 app operation | `action_progress.rs`, `lib.rs` |
| `action.settings.g2-send-ring-info` | G2 | Later | Lens protocol or G2 app operation | `ring.rs` |
| `action.settings.g2-set-app-page` | G2 | Later | Lens protocol or G2 app operation | `lib.rs` |
| `action.settings.g2-set-auto-brightness` | G2 | Later | Lens protocol or G2 app operation | `lib.rs` |
| `action.settings.g2-set-brightness` | G2 | Later | Lens protocol or G2 app operation | `lib.rs` |
| `action.settings.g2-set-dominant-hand` | G2 | Later | Lens protocol or G2 app operation | `lib.rs` |
| `action.settings.g2-set-head-up` | G2 | Later | Lens protocol or G2 app operation | `lib.rs` |
| `action.settings.g2-set-head-up-calibration` | G2 | Later | Lens protocol or G2 app operation | `lib.rs` |
| `action.settings.g2-set-shortcut-glasses` | G2 | Later | Lens protocol or G2 app operation | `lib.rs` |
| `action.settings.g2-set-shortcut-ring` | G2 | Later | Lens protocol or G2 app operation | `lib.rs` |
| `action.settings.g2-set-silent-mode` | G2 | Later | Lens protocol or G2 app operation | `lib.rs` |
| `action.settings.g2-set-universe` | G2 | Later | Lens protocol or G2 app operation | `lib.rs` |
| `action.settings.g2-set-wear-detection` | G2 | Later | Lens protocol or G2 app operation | `lib.rs` |
| `action.settings.g2-set-x-coordinate` | G2 | Later | Lens protocol or G2 app operation | `lib.rs` |
| `action.settings.g2-set-y-coordinate` | G2 | Later | Lens protocol or G2 app operation | `lib.rs` |
| `action.settings.g2-unpair-glasses` | G2 | Later | Lens protocol or G2 app operation | `ring.rs` |
| `action.settings.ring-unpair` | R1 | Later | Ring pairing, provisioning, health, or firmware | `action_progress.rs`, `ring.rs` |
| `action.tools.add-calendar-event` | Excluded | Excluded | Host application owns its content and persistence | `device_settings/local_tools.rs` |
| `action.tools.clear-recent-notifications` | Excluded | Excluded | Host owns its notification history | `lib.rs` |
| `action.tools.dismiss-notification` | Excluded | Excluded | Host owns its notification history | `lib.rs` |
| `action.tools.g2-add-whitelist-app` | G2 | Later | Lens protocol or G2 app operation | `lib.rs`, `notifications/capture.rs` |
| `action.tools.g2-remove-whitelist-app` | G2 | Later | Lens protocol or G2 app operation | `lib.rs`, `notifications/capture.rs` |
| `action.tools.g2-reset-whitelist-apps` | G2 | Later | Lens protocol or G2 app operation | `lib.rs`, `notifications/capture.rs` |
| `action.tools.g2-send-ring-info` | G2 | Later | Lens protocol or G2 app operation | `ring.rs` |
| `action.tools.g2-unpair-glasses` | G2 | Later | Lens protocol or G2 app operation | `ring.rs` |
| `action.tools.g2-unpair-ring` | R1 | Later | Release ring ownership through the glasses | `ring.rs` |
| `action.tools.g2-whitelist-apps` | Excluded | Excluded | Platform permission, settings or transport owner | Host action from parity registry |
| `action.tools.is-notification-listener-enabled` | Excluded | Excluded | Platform permission, settings or transport owner | Host action from parity registry |
| `action.tools.mock-add-note` | Excluded | Excluded | Example content and mock workflows belong to the host app | `device_settings/local_tools.rs` |
| `action.tools.mock-add-quick-item` | Excluded | Excluded | Example content and mock workflows belong to the host app | `device_settings/local_tools.rs` |
| `action.tools.mock-delete-note` | Excluded | Excluded | Example content and mock workflows belong to the host app | `device_settings/local_tools.rs` |
| `action.tools.mock-refresh-briefing` | Excluded | Excluded | Example content and mock workflows belong to the host app | `device_settings/local_tools.rs` |
| `action.tools.mock-show-briefing` | Excluded | Excluded | Example content and mock workflows belong to the host app | `device_settings/local_tools.rs` |
| `action.tools.mock-show-note` | Excluded | Excluded | Example content and mock workflows belong to the host app | `device_settings/local_tools.rs` |
| `action.tools.mock-show-quicklist` | Excluded | Excluded | Example content and mock workflows belong to the host app | `device_settings/local_tools.rs` |
| `action.tools.mock-toggle-quick-item` | Excluded | Excluded | Example content and mock workflows belong to the host app | `device_settings/local_tools.rs` |
| `action.tools.mock-translate` | Excluded | Excluded | Example content and mock workflows belong to the host app | `device_settings/local_tools.rs` |
| `action.tools.remove-calendar-event` | Excluded | Excluded | Host application owns its content and persistence | `device_settings/local_tools.rs` |
| `action.tools.ring-bind-to-glasses` | R1 | Later | Ring pairing, provisioning, health, or firmware | `ring.rs`, `ring/requests.rs` |
| `action.tools.send-sample-notification` | Excluded | Excluded | Demo or injected behavior belongs in tooling | `lib.rs`, `notifications/capture.rs` |
| `action.tools.send-text-to-glasses` | G2 | Yes | Create an EvenHub text page and await its acknowledgement | `device_settings.rs` |
| `action.tools.set-weather` | Excluded | Excluded | Host application owns its content and persistence | `device_settings/local_tools.rs` |
| `action.tools.start-ble-bridge` | Excluded | Excluded | Platform permission, settings or transport owner | Host action from parity registry |
| `action.tools.stop-ble-bridge` | Excluded | Excluded | Platform permission, settings or transport owner | Host action from parity registry |
| `action.tools.update-notification-prefs` | G2 | Later | Lens protocol or G2 app operation | `lib.rs`, `notifications/capture.rs` |
