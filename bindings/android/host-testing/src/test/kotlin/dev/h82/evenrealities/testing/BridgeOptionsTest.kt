package dev.h82.evenrealities.testing

import dev.h82.evenrealities.testing.bindings.BridgeClock
import dev.h82.evenrealities.testing.bindings.BridgeOptions
import dev.h82.evenrealities.testing.bindings.TestException
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

class BridgeOptionsTest {
    @Test fun explicitHostOptionsAndObservationCrossJna() {
        val cache = System.getenv("EVEN_FIRMWARE_CACHE")?.takeIf { it.isNotEmpty() }
            ?: System.getProperty("user.home") + "/.cache/odd-realities/firmware"
        val root = cache.replace("\\", "\\\\").replace("\"", "\\\"") + "/r1/2.5.0.0005"
        EmulatorFixture("""{"r1App":"$root/application.bin","r1Dat":"$root/application.dat"}""").use { fixture ->
            assertThrows(TestException.Invalid::class.java) {
                fixture.startBridge(BridgeOptions(eventPageSize = 0u))
            }
            val startup = fixture.startBridge(BridgeOptions(clock = BridgeClock.HOST, eventPageSize = 2u))
            assertTrue(startup.contains("\"bind\":\"loopback\""))
            fixture.command("advance", """{"ms":25}""")
            fixture.bridgeService()
            assertEquals(25L, fixture.driveClock(null))
            assertEquals("[]", fixture.bridgeCommands())

            val evidence = fixture.bridgeEvidence(maxEvents = 1u)
            val cursor = Regex(""""lastEventSeq":(\d+)""").find(evidence)?.groupValues?.get(1)?.toULong()
                ?: error("Missing evidence cursor")
            assertTrue(cursor > 0uL)
            assertFalse(evidence.contains("\"token\":"))
            assertTrue(fixture.bridgeEvidence(since = cursor).contains("\"events\":[]"))
        }
    }
}
