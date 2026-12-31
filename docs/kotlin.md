# Kotlin

Run `testing/run.sh bindings` on macOS. Set JNA_JAR to your JNA jar if it is
outside the Gradle cache. The JVM loads the app library through JNA.
Change only `single()` to `dual()` for the two-link fixture.

```kotlin
import uniffi.glasses_app.*
fun main() {
    single().use { device ->
        try {
            device.connect()
            device.show("Hello")
            check(device.pollTap())
            println("Kotlin tap")
        } finally {
            device.disconnect()
        }
    }
}
```

The [sample app](../testing/app/consumer/src/lib.rs) retries a transport
failure during cleanup once. The driver only retries links that remain open.
If cleanup still fails, keep the device and finish closing it before reconnecting.

Pass [bindgen.toml](../testing/app/bindgen.toml) to the generator with
`--config`. Set `cdylib_name` under `[crates.even_sdk.bindings.kotlin]`
to the app library name without a prefix or extension. This directs the
Even bindings to the same library as the common types.
For offline compilation, set `JNA_JAR` and `COROUTINES_JAR` to local
JNA 5.18.1 and kotlinx-coroutines-core-jvm 1.10.2 jars.
