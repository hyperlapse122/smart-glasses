#!/usr/bin/env python3
"""Create the Apple action inventory from the pinned source's route catalog."""
import argparse
import json
import sys
import re
from pathlib import Path

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("routes", type=Path, help="example route catalog JSON")
parser.add_argument("destination_source", type=Path, help="example destination Swift source")
parser.add_argument("--live-evidence", type=Path, help="optional live action results JSON")
args = parser.parse_args()


def live_status(entry):
    limit = "" if entry["plan"] == "pass" else f"; same limit as the original matrix ({entry['plan']})"
    return f"Exercised on the simulator with real firmware{limit}"


routes = json.loads(args.routes.read_text())
source = args.destination_source.read_text()
support = source.split("private var supported: Bool {", 1)[1].split("var body: some View", 1)[0]
wired = set(re.findall(r'"(action\.[^"]+)"', support))
wired.update({
    "action.console.g2-send-raw", "action.console.ring-send-raw", "action.console.clear-logs",
    "action.glassapps.g2-quicklist-sync", "action.ai.g2-audio-start", "action.ai.g2-audio-stop",
    "action.ai.g2-reset-mic-pcm", "action.tools.mock-add-note", "action.tools.mock-delete-note",
    "action.tools.mock-show-note", "action.tools.mock-show-quicklist", "action.tools.mock-add-quick-item", "action.tools.mock-toggle-quick-item",
    "action.tools.send-text-to-glasses",
    "action.tools.mock-translate", "action.tools.mock-refresh-briefing", "action.tools.mock-show-briefing",
    "action.tools.g2-whitelist-apps", "action.tools.g2-reset-whitelist-apps",
    "action.devices.refresh-system-state",
    # The settings screens name these through their own rows.
    *(f"action.settings.g2-set-{name}" for name in (
        "auto-brightness", "dominant-hand", "head-up", "head-up-calibration",
        "shortcut-glasses", "shortcut-ring", "silent-mode", "wear-detection")),
})
tested = {
    "action.devices.start-scan": "Passed on simulator with firmware bridge",
    "action.devices.stop-scan": "Passed on simulator with firmware bridge",
    "action.devices.connect-g2": "Both lenses reached ready on simulator",
    "action.devices.connect-ring": "Ring reached ready on simulator",
    "action.settings.g2-set-brightness": "Simulator sent 80; matching firmware reply, ACK and observed value confirmed (evidence/settings-brightness.json)",
    "action.tools.send-sample-notification": "Simulator observed EvenHub request and response and SDK overlay; display pixels unverified (evidence/notification-overlay.json)",
    "action.glassapps.g2-teleprompt-present": "Simulator queued demo and emitted service 6 frames; rendering unverified (evidence/current-sdk-teleprompt.json)",
    "action.glassapps.g2-transcribe-start": "Simulator queued entered text and emitted service 10 frames; rendering unverified (evidence/current-sdk-teleprompt.json)",
    "action.devices.start-offline-pairing": "Simulator paired and bound; G2/R1 ready for 50,620 ms autonomous emulator time (evidence/mobile21-pairing-autonomous.json)",
    "action.glassapps.r1-health-analyze-raw": "Simulator analyzed 18 observed R1 frames, 0 health values applied; real measurement unverified (evidence/gomore-observed.json)",
}
platform_limits = {
    "action.tools.is-notification-listener-enabled": "Unsupported on iOS: the system does not grant access to other apps' notifications",
    "action.tools.start-ble-bridge": "Unsupported on iOS: the original ADB BLE bridge was Android-only",
    "action.tools.stop-ble-bridge": "Unsupported on iOS: the original ADB BLE bridge was Android-only",
}
# A full action matrix result replaces every older note. tools/parity/record.py writes it.
live = json.loads(args.live_evidence.read_text()) if args.live_evidence else {}
partial = {
    "action.devices.required-permissions": "Partial: requests Bluetooth system access and links to Settings; permission-denial recovery not verified on a device",
    "action.settings.g2-set-universe": "Partial: merges selected and observed format codes, preserves unknown values, and queues all five; device acknowledgement unverified",
    "action.tools.send-sample-notification": "Partial: simulator observed EvenHub request and response, SDK overlay; display pixels unverified (evidence/notification-overlay.json)",
    "action.tools.dismiss-notification": "Partial: simulator removed a restored local entry and requested dismissal; device response unverified",
    "action.tools.clear-recent-notifications": "Partial: clears locally and requests SDK clear; device response unverified",
    "action.glassapps.r1-firmware-update-latest": "Partial: pinned firmware picker and emulator-only native updater; Swift host transfer passed, simulator picker flow unverified",
    "action.glassapps.g2-push-notification-settings": "Partial: sends locally maintained whitelist; device result unverified",
    "action.glassapps.g2-set-whitelist-disabled": "Partial: sends selected setting; device response unverified",
    "action.glassapps.g2-retry-ring-bind": "Partial: queues shared binding retry; iOS physical pairing limitations apply",
    "action.glassapps.r1-health-sport-start": "Partial: SDK rejects the two known unsupported firmware versions; device response unverified",
    "action.glassapps.r1-health-sport-stop": "Partial: SDK rejects the two known unsupported firmware versions; device response unverified",
    "action.glassapps.ring-activate-go-more-local": "Partial: stores a supplied key only after matching ACK and may reapply it on reported need; automatic derivation and live flow unverified",
    "action.glassapps.ring-send-offline-algo-key": "Partial: supplied or saved key is sent securely; device acknowledgement and Keychain flow unverified",
    "action.glassapps.r1-health-analyze-raw": "Partial: analyzes retained observed frames with shared Rust code; live UI not verified",
    "action.glassapps.go-more-raw-export": "Partial: exports retained frames through iOS file exporter; live UI not verified",
    "action.glassapps.go-more-raw-clear": "Partial: clears protected RAW storage after confirmation; live UI not verified",
    "action.glassapps.go-more-ready-export": "Partial: exports shared observed-health JSON; live UI not verified",
    "action.tools.update-notification-prefs": "Partial: stores settings on the phone; device synchronization unverified",
    "action.devices.start-offline-pairing": "Simulator paired and bound; G2/R1 ready for 50,620 ms autonomous emulator time (evidence/mobile21-pairing-autonomous.json)",
    "action.devices.cancel-offline-pairing": "Partial: requests scan cancellation; device and recovery behavior unverified",
    "action.glassapps.g2-translate-set-language-pair": "Partial: simulator saved a pair and updated the SDK while offline; active translation and device response unverified",
    "action.glassapps.g2-push-health-snapshot": "Partial: queues explicit sample values; actual device display unverified",
    "action.glassapps.g2-push-menu-info": "Partial: queues a user-named item; actual device display unverified",
    "action.glassapps.g2-request-sync-info": "Partial: queues request; response handling unverified",
    "action.glassapps.g2-send-onboarding": "Partial: queues selected process; device response unverified",
    "action.console.ring-read-config": "Partial: queues the shared R1 request sequence; device response unverified",
    "action.settings.g2-send-ring-info": "Partial: queues shared SDK request; device response unverified",
    "action.tools.g2-send-ring-info": "Partial: queues shared SDK request; device response unverified",
    "action.glassapps.ring-set-go-more-pkey": "Partial: accepts a private key and queues SDK request; device response unverified",
    "action.console.ring-bind-to-glasses": "Partial: queues emulator bind; iOS does not expose Bluetooth addresses or bond controls",
    "action.tools.ring-bind-to-glasses": "Partial: queues emulator bind; iOS does not expose Bluetooth addresses or bond controls",
    "action.settings.ring-unpair": "Partial: shared SDK request and confirmation; iOS system unpair is unavailable",
    "action.tools.g2-unpair-ring": "Partial: shared SDK request and confirmation; iOS system unpair is unavailable",
    "action.settings.g2-unpair-glasses": "Partial: shared SDK request and confirmation; iOS system unpair is unavailable",
    "action.tools.g2-unpair-glasses": "Partial: shared SDK request and confirmation; iOS system unpair is unavailable",
    "action.glassapps.g2-quicklist-add": "Partial: persists and sends one-item request when ready; acknowledgement UI not implemented",
    "action.glassapps.g2-quicklist-toggle": "Partial: persists and queues the changed item with its index; device acknowledgement unverified",
    "action.glassapps.g2-teleprompt-request-file-list": "Partial: sends actual local script list; SDK handles page requests for the presented script, but multi-file selection and device rendering are unverified",
    "action.glassapps.g2-teleprompt-present": "Partial: queues selected saved script through the SDK; device presentation is unverified",
    "action.glassapps.g2-transcribe-start": "Partial: queues entered or phone-transcribed text; device presentation unverified",
    "action.glassapps.g2-transcribe-control": "Partial: queues selected control; device response unverified",
    "action.glassapps.g2-transcribe-stop": "Partial: queues stop; device response unverified",
    "action.glassapps.g2-conversate-start": "Partial: queues entered or phone-transcribed text; device conversation unverified",
    "action.glassapps.g2-conversate-control": "Partial: queues selected control; device response unverified",
    "action.glassapps.g2-terminal-open-demo": "Partial: queues user-provided agents; device response unverified",
    "action.glassapps.g2-terminal-ask": "Partial: provider answer is cancellable and queued; device session unverified",
    "action.glassapps.g2-terminal-close": "Partial: cancels inference and queues close; device response unverified",
    "action.glassapps.g2-audio-report-start": "Partial: queues user prompt; device response unverified",
    "action.glassapps.g2-audio-report-stop": "Partial: queues stop; device response unverified",
    "action.glassapps.g2-simulate-audio-report-end": "Partial: sends explicitly simulated result; resulting workflow unverified",
    "action.glassapps.g2-note-simulate-list-request": "Partial: queues a simulation using persisted notes; device response unverified",
    "action.glassapps.g2-note-simulate-detail-request": "Partial: queues selected note; device response unverified",
    "action.glassapps.g2-note-simulate-page-request": "Partial: queues selected page and note; device response unverified",
    "action.glassapps.g2-note-simulate-draft-save": "Partial: saves draft locally before simulation; device response unverified",
    "action.glassapps.g2-note-refresh": "Partial: queues a refresh using saved notes; device response unverified",
    "action.glassapps.g2-note-close": "Partial: queues close; device response unverified",
    "action.glassapps.g2-navigation-switch-transport": "Partial: queues original unverified mode codes; device response unverified",
    "action.glassapps.g2-push-dashboard-demo": "Partial: queues demo; device response unverified",
    "action.glassapps.g2-request-dashboard-ext-info": "Partial: queues request; device response unverified",
    "action.glassapps.g2-dashboard-ext-set-pos": "Partial: edits position through shared SDK; device response unverified",
    "action.glassapps.g2-dashboard-ext-toggle-widget": "Partial: edits widget through shared SDK; device response unverified",
    "action.glassapps.g2-dashboard-ext-move-widget": "Partial: edits widget order through shared SDK; device response unverified",
    "action.glassapps.g2-dashboard-ext-set-user-ext": "Partial: edits custom widget through shared SDK; device response unverified",
    "action.glassapps.g2-preview-dashboard-ext-layout": "Partial: queues preview; device response unverified",
    "action.glassapps.g2-upload-dashboard-ext-layout": "Partial: queues upload and shows shared transfer state; device result unverified",
    "action.console.clear-logs": "Partial: clears retained protocol events; source also cleared system and application logs",
    "action.dashboard.g2-retry-auth": "Partial: queues shared SDK authentication retry on a ready link; iOS device response unverified",
    "action.ai.g2-even-ai-set-voice-wake": "Partial: UI requests config and reads device config; live host wake tested, UI not tested",
    "action.ai.g2-even-ai-simulate-hey-even": "Partial: disabled for Renode as required; native UI and physical path unverified",
    "action.ai.g2-even-ai-send-event": "Partial: sends selected event; device acknowledgement not verified in UI",
    "action.ai.g2-even-ai-home": "Partial: queues home request; device UI result unverified",
    "action.ai.g2-even-ai-ask-mock": "Partial: inference, local history and SDK request wired; firmware question/reply UI unverified",
    "action.ai.g2-even-ai-send-agent-menu": "Partial: queues demo menu; device confirmation unverified",
    "action.ai.g2-even-ai-select-agent": "Partial: submits observed or requested demo agent; device response unverified",
    "action.ai.g2-even-ai-send-demo-skill": "Partial: queues demo skill; device result unverified",
    "action.ai.g2-even-ai-skill-timeout": "Partial: sends selected instance timeout; device response unverified",
    "action.ai.g2-even-ai-confirm-skill": "Partial: sends selected instance/actions; device response unverified",
    "action.ai.g2-even-ai-cancel-skill": "Partial: sends selected instance cancellation; device response unverified",
    "action.ai.g2-even-ai-suggestion-confirm": "Partial: sends suggestion ID; device response unverified",
    "action.ai.g2-even-ai-request-history": "Partial: correlates received page items; real device history flow unverified",
    "action.ai.g2-even-ai-serve-local-history": "Partial: passes persisted local turns to SDK; real device history flow unverified",
    "action.ai.g2-even-ai-exit": "Partial: requests exit and observes device control; real device exit flow unverified",
    "action.glassapps.g2-even-hub-show-menu": "Partial: accepts menu input and queues SDK transfer; device result unverified",
    "action.glassapps.g2-even-hub-show-sample-image": "Partial: queues SDK image transfer and displays ACK progress; device result unverified",
    "action.glassapps.g2-even-hub-show-bitmap": "Partial: selects photo, converts ARGB and queues transfer; device result unverified",
    "action.glassapps.g2-even-hub-rebuild-image": "Partial: requests rebuild of an acknowledged page; device result unverified",
    "action.glassapps.g2-firmware-update-latest": "Partial: accepts pinned user bundle and starts selected lens OTA; iOS end-to-end transfer unverified",
    "action.glassapps.clear-ota-state": "Partial: resets G2, R1 and acquisition jobs with stale-job fencing; native unit tests pass, live reset during transfers unverified",
}
live = {action["id"]: live_status(live[action["testID"]]) for route in routes for action in route["actions"] if action["testID"] in live}
tested.update(live)
wired.difference_update(partial)
lines = [
    "# Apple action coverage", "",
    "This tracks the 154 source action IDs. A wired action is not evidence of",
    "firmware parity. An exercised action ran in the app on the iPhone simulator with",
    "real firmware in Renode. `docs/migration/evidence/ios-live.json` names the frames,",
    "firmware states and controls that matched. Physical glasses and rings are unverified.", "",
    "| Source action | Screen | Current status |", "| --- | --- | --- |",
]
seen = set()
for route in routes:
    for action in route["actions"]:
        name = action["id"]
        if name in seen:
            raise ValueError(f"duplicate action: {name}")
        seen.add(name)
        status = tested.get(name, partial.get(name, platform_limits.get(name, "Wired; individual behavior not verified" if name in wired else "Unavailable or not yet implemented")))
        lines.append(f"| `{name}` | `{route['path']}` | {status} |")
if len(seen) != 154:
    raise ValueError(f"expected 154 actions, found {len(seen)}")
sys.stdout.write("\n".join(lines) + "\n")
exercised = seen & set(tested)
partially_wired = seen & set(partial) - exercised
fully_wired = seen & wired - exercised - partially_wired
platform_limited = seen & set(platform_limits) - exercised - partially_wired - fully_wired
print(f"Recorded {len(seen)} actions: {len(exercised)} exercised, {len(fully_wired)} wired without individual verification, {len(partially_wired)} partial, {len(platform_limited)} platform-limited, {len(seen - exercised - fully_wired - partially_wired - platform_limited)} unavailable", file=sys.stderr)
