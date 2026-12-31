package dev.h82.evenrealities.testing

import dev.h82.evenrealities.testing.bindings.TestException
import org.junit.Assert.assertTrue
import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Test
import java.net.HttpURLConnection
import java.net.URI

class EmulatorFixtureTest {
    @Test fun hostSessionAndControlShareFirmware() {
        EmulatorFixture("{\"g2DualFirmware\":true}").use { fixture ->
            val status = fixture.command("status")
            assertTrue("Expected Renode firmware execution", status.contains("\"backend\":\"renode\"") && status.contains("\"executes_firmware\":true"))
            val bridge = fixture.startBridge()
            val url = Regex("\"controlUrl\":\"([^\"]+)\"").find(bridge)?.groupValues?.get(1) ?: error("Missing test control URL")
            val token = Regex("\"controlToken\":\"([^\"]+)\"").find(bridge)?.groupValues?.get(1) ?: error("Missing test control token")
            val connection = URI.create("$url/command").toURL().openConnection() as HttpURLConnection
            try {
                connection.requestMethod = "POST"
                connection.setRequestProperty("Authorization", "Bearer $token")
                connection.setRequestProperty("Content-Type", "application/json")
                connection.doOutput = true
                connection.outputStream.use { it.write("{\"method\":\"status\",\"params\":{}}".toByteArray()) }
                val fromControl = connection.inputStream.bufferedReader().use { it.readText() }
                assertTrue("Control endpoint should see the same Renode session", fromControl.contains("\"backend\":\"renode\""))
            } finally { connection.disconnect() }
        }
    }
    @Test fun isolatedFixtureAdvancesExactlyAndRejectsUseAfterClose() {
        val cache = System.getenv("EVEN_FIRMWARE_CACHE")?.takeIf { it.isNotEmpty() }
            ?: System.getProperty("user.home") + "/.cache/odd-realities/firmware"
        val root = cache.replace("\\", "\\\\").replace("\"", "\\\"") + "/r1/2.5.0.0005"
        val fixture = EmulatorFixture(
            """{"seed":11,"r1App":"$root/application.bin","r1Dat":"$root/application.dat"}"""
        )
        fun time(json: String): Long = Regex("\"time_ms\"\\s*:\\s*(\\d+)").find(json)?.groupValues?.get(1)?.toLong()
            ?: error("Missing emulator time")
        fixture.use {
            val status = it.command("status")
            assertTrue(status.contains("\"backend\":\"renode\""))
            assertTrue(status.contains("\"executes_firmware\":true"))
            val booted = time(status)
            it.command("advance", "{\"ms\":100}")
            assertEquals(100L, time(it.command("status")) - booted)
            it.startBridge()
            val first = it.command("notification_faults", """{"delay-ms":30,"drop-every":2,"disconnect-after":3}""")
            assertTrue(first.contains(""""notifications":0"""))
            assertEquals(first, it.command("notification_fault_log"))
            assertThrows(TestException.Invalid::class.java) {
                it.command("notification_faults", """{"drop-every":0}""")
            }
            it.stopBridge()
            it.stopBridge()
            assertThrows(TestException.Invalid::class.java) {
                it.command("bridge_commands")
            }
            assertTrue(it.command("status").contains("\"backend\":\"renode\""))
            it.startBridge()
        }
        fixture.close()
        fixture.stopBridge()
        assertTrue("A closed fixture must reject commands", runCatching { fixture.command("status") }.isFailure)
    }
}
