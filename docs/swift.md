# Swift

Run `testing/run.sh bindings` on macOS with Rust, Swift, Kotlin, a JDK and JNA.
The script builds the app crate and compiles this file with its generated Swift module.
Replace `single()` with `dual()` for the two-link fixture.

```swift
let device = single()
let tapped: Bool
do {
    try device.connect()
    try device.show(text: "Hello")
    tapped = try device.pollTap()
} catch {
    try device.disconnect()
    throw error
}
try device.disconnect()
precondition(tapped)
print("Swift tap")
```

The core exports SmartGlassesCapabilities, SmartGlassesError and
SmartGlassesInput. Compile EvenRealitiesCore.swift as a separate Swift
module against the same app library, as shown in [the runner](../testing/run.sh).
Use a qualified name such as `EvenRealitiesCore.SettingOption` when an
application defines a type with the same name.
