import uniffi.glasses_app.dual
import uniffi.glasses_app.single
import uniffi.smart_glasses_core.SmartGlassesCapabilities
import uniffi.unrelated.Capabilities
import uniffi.unrelated.unrelatedCapabilities

fun main() {
    check(dev.h82.evenrealities.bindings.parseLanguageCode("42") == 42uL)
    val greeting: Capabilities = unrelatedCapabilities()
    check(greeting.text == "unrelated crate says hello")

    val cases = listOf(
        ::single to SmartGlassesCapabilities(320u, 160u, false),
        ::dual to SmartGlassesCapabilities(576u, 288u, true),
    )
    for ((factory, expected) in cases) {
        val device = factory()
        device.use { check(it.capabilities() == expected) }
        documentedExample(factory)
    }

    println("Kotlin: both drivers and the unrelated crate passed")
}
