# Kotlin

Run `bash scripts/bindings.sh` on macOS. Set JNA_JAR to your JNA jar if it is
outside the Gradle cache. The JVM loads the app library through JNA.
Change only `single()` to `dual()` for the two-link fixture.

```kotlin
import uniffi.glasses_app.*
fun main() {
    val device = single()
    device.connect()
    try {
        device.show("Hello")
        check(device.pollTap())
        println("Kotlin tap")
    } finally {
        device.disconnect()
    }
}
```
