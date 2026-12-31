package dev.h82.evenrealities.consumer

import dev.h82.evenrealities.testing.EmulatorFixture
import org.junit.Assert.assertTrue
import org.junit.Test

class ConsumerTest {
    @Test fun startsFirmwareFromLocalJar() {
        EmulatorFixture().use { fixture ->
            val status = fixture.command("status")
            assertTrue("Bundled native library must run firmware on Renode", status.contains("\"backend\":\"renode\"") && status.contains("\"executes_firmware\":true"))
        }
    }
}
