# Swift

Run `bash scripts/bindings.sh` on macOS with Rust, Swift, Kotlin, a JDK and JNA.
The script builds the app crate and compiles this file with its generated Swift module.
Replace `single()` with `dual()` for the two-link fixture.

```swift
let device = single()
try device.connect()
try device.show(text: "Hello")
let tapped = try device.pollTap()
try device.disconnect()
precondition(tapped)
print("Swift tap")
```
