# Native interaction guidance

> Historical source reference. Commands, paths, version claims, and results describe the archived checkout.
> Adapted from EvenRealities and Odd Realities contributors, [09bc6bb](https://github.com/hyperlapse122/even-realities/tree/09bc6bb882c6cb784ed14bacde525220381fe07a), source path `docs/migration/design.md`. Original prose is [CC BY 4.0](../LICENSE-DOCS). This import updates links and may omit upstream material.

Use the source application's screen and action contract. Keep native navigation, accessibility, motion and recovery behavior on the platform. The guidance below informed design choices. It is independent of the verification results.

| Deft reference | Application |
| --- | --- |
| [wshobson/mobile-android-design](https://usedeft.dev/skills/wshobson/mobile-android-design) | Use Compose navigation and platform controls for common device tasks. |
| [kemiljk/android-native-ui](https://usedeft.dev/skills/kemiljk/android-native-ui) | Keep Android permissions and hardware interactions consistent with system behavior. |
| [wshobson/mobile-ios-design](https://usedeft.dev/skills/wshobson/mobile-ios-design) | Use SwiftUI navigation and native controls for the iOS example. |
| [nexu-io/apple-hig](https://usedeft.dev/skills/nexu-io/apple-hig) | Align system dialogs and touch targets with Apple conventions. |
| [dimillian/swiftui-ui-patterns](https://usedeft.dev/skills/dimillian/swiftui-ui-patterns) | Keep observable device state separate from view presentation. |
| [wshobson/accessibility-compliance](https://usedeft.dev/skills/wshobson/accessibility-compliance) | Give transport state and controls accessible names and non-color cues. |
| [pbakaus/typeset](https://usedeft.dev/skills/pbakaus/typeset) | Make logs and device values readable at different text sizes. |
| [pbakaus/layout](https://usedeft.dev/skills/pbakaus/layout) | Group frequent actions near the state they change. |
| [jakubkrehel/better-colors](https://usedeft.dev/skills/jakubkrehel/better-colors) | Keep success and failure text legible on system backgrounds. |
| [pbakaus/animate](https://usedeft.dev/skills/pbakaus/animate) | Limit motion to changes in interface state. |
| [emilkowalski/apple-design](https://usedeft.dev/skills/emilkowalski/apple-design) | Use platform conventions for selection and disclosure. |
| [jakubkrehel/better-interface](https://usedeft.dev/skills/jakubkrehel/better-interface) | Keep destinations and actions visually distinct. |
| [wshobson/interaction-design](https://usedeft.dev/skills/wshobson/interaction-design) | Show pending, failed and completed operations explicitly. |
| [pbakaus/harden](https://usedeft.dev/skills/pbakaus/harden) | Plan for denied permissions, disconnects and empty lists. |
| [pbakaus/adapt](https://usedeft.dev/skills/pbakaus/adapt) | Allow navigation and form content to fit narrow screens. |
| [jakubkrehel/better-writing](https://usedeft.dev/skills/jakubkrehel/better-writing) | Use specific wording for unavailable features and recovery actions. |
