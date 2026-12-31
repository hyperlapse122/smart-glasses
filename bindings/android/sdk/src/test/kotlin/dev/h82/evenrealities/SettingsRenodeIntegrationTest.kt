package dev.h82.evenrealities

import dev.h82.evenrealities.bindings.DeviceRole
import dev.h82.evenrealities.bindings.LinkPhase
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.first
import okhttp3.OkHttpClient
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.RequestBody.Companion.toRequestBody
import okhttp3.Request
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.Test
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executors
import java.util.concurrent.ScheduledFuture
import java.util.concurrent.TimeUnit

internal class HostBridgeRuntime : BridgeRuntime {
    private val client = OkHttpClient.Builder().pingInterval(15, TimeUnit.SECONDS).build()
    val openCount = java.util.concurrent.atomic.AtomicInteger()
    private val scheduler = Executors.newSingleThreadScheduledExecutor()
    private val tasks = ConcurrentHashMap<Runnable, ScheduledFuture<*>>()
    override fun open(request: Request, listener: WebSocketListener): WebSocket { openCount.incrementAndGet(); return client.newWebSocket(request, listener) }
    override fun schedule(task: Runnable, delayMs: Long) { tasks[task] = scheduler.schedule({ tasks.remove(task); task.run() }, delayMs, TimeUnit.MILLISECONDS) }
    override fun cancel(task: Runnable) { tasks.remove(task)?.cancel(false) }
    override fun now(): Long = System.currentTimeMillis()
    override fun close() { tasks.values.forEach { it.cancel(false) }; tasks.clear(); scheduler.shutdownNow(); client.dispatcher.executorService.shutdown(); client.connectionPool.evictAll() }
}

/** Requires an explicitly started private Renode fixture; ordinary unit runs skip it. */
class SettingsRenodeIntegrationTest {
    @Test fun threeConcurrentSettingsReturnTheirOwnFirmwareAcknowledgements() = runBlocking {
        val url = System.getenv("EVEN_TEST_PRIVATE_BRIDGE_URL")
        val token = System.getenv("EVEN_TEST_PRIVATE_BRIDGE_TOKEN")
        assumeTrue("Explicit private Renode fixture not configured", !url.isNullOrBlank() && !token.isNullOrBlank())
        val transport = EmulatorGattTransport(requireNotNull(url), requireNotNull(token), HostBridgeRuntime())
        EvenRealities(transport).use { sdk ->
            sdk.startScan()
            withTimeout(60_000) { sdk.snapshot.first { it.devices.any { device -> device.role == DeviceRole.G2_RIGHT } } }
            sdk.connect(DeviceRole.G2_RIGHT, "g2_r")
            withTimeout(90_000) { sdk.snapshot.first { it.links.any { link -> link.role == DeviceRole.G2_RIGHT && link.phase == LinkPhase.READY } } }
            val results = withTimeout(90_000) {
                coroutineScope {
                    val brightness = async { sdk.applySetting("action.settings.g2-set-brightness", """{"level":81}""") }
                    val silent = async { sdk.applySetting("action.settings.g2-set-silent-mode", """{"enabled":true}""") }
                    val wear = async { sdk.applySetting("action.settings.g2-set-wear-detection", """{"enabled":false}""") }
                    listOf(brightness.await(), silent.await(), wear.await())
                }
            }
            assertTrue(results.all { it.ok })
            assertEquals(setOf("G2_BRIGHTNESS_TX", "G2_SILENT_TX", "G2_WEAR_TX"), results.map { it.label }.toSet())
            val state = withTimeout(10_000) { sdk.deviceSettings.first { !it.pending && it.brightness == 81uL && it.silentMode == true && it.wearDetection == false } }
            assertFalse(state.pending)
        }
        Unit
    }
    @Test fun threePeersStayReadyDuringIndependentRingAndG2Operations() = runBlocking {
        val url = System.getenv("EVEN_TEST_PRIVATE_BRIDGE_URL")
        val token = System.getenv("EVEN_TEST_PRIVATE_BRIDGE_TOKEN")
        assumeTrue("Explicit private Renode fixture not configured", !url.isNullOrBlank() && !token.isNullOrBlank())
        val runtime = HostBridgeRuntime()
        val transport = EmulatorGattTransport(requireNotNull(url), requireNotNull(token), runtime)
        assertEquals(0, runtime.openCount.get()); assertEquals(EmulatorCapabilities(), transport.capabilities.value)
        EvenRealities(transport).use { sdk ->
            val roles = setOf(DeviceRole.G2_RIGHT, DeviceRole.G2_LEFT, DeviceRole.R1)
            sdk.startScan()
            val discovered = withTimeout(60_000) { sdk.snapshot.first { snap -> snap.devices.map { it.role }.toSet().containsAll(roles) } }
            assertEquals(1, runtime.openCount.get())
            assertEquals("Even G2_S21_R_0201", discovered.devices.first { it.role == DeviceRole.G2_RIGHT }.name)
            assertEquals("Even G2_S21_L_0201", discovered.devices.first { it.role == DeviceRole.G2_LEFT }.name)
            assertEquals("EVEN R1_000101", discovered.devices.first { it.role == DeviceRole.R1 }.name)
            sdk.connect(DeviceRole.G2_RIGHT, "g2_r"); sdk.connect(DeviceRole.G2_LEFT, "g2_l"); sdk.connect(DeviceRole.R1, "r1")
            withTimeout(90_000) { sdk.snapshot.first { snap -> snap.links.filter { it.phase == LinkPhase.READY }.map { it.role }.toSet().containsAll(roles) } }
            val connections = transport.connections.value
            assertEquals("02:45:76:00:02:01", connections["g2_r"]?.address)
            assertEquals("02:45:76:00:02:02", connections["g2_l"]?.address)
            assertEquals("02:45:76:00:01:01", connections["r1"]?.address)
            assertTrue(connections.values.all { it.connected && it.capabilities.backend == "renode" && it.capabilities.executesFirmware })
            assertTrue(transport.diagnostics.value.isEmpty())
            val ringReply = async(start = CoroutineStart.UNDISPATCHED) { withTimeout(45_000) { sdk.traffic.first { it.role == DeviceRole.R1 && it.direction == "rx" } } }
            val g2 = async { sdk.applySetting("action.settings.g2-set-brightness", """{"level":81}""") }
            sdk.submitAction("action.console.ring-time-sync")
            assertTrue(withTimeout(60_000) { g2.await() }.ok)
            assertTrue(ringReply.await().data.isNotEmpty())
            val final = withTimeout(45_000) { sdk.snapshot.first { snap -> snap.links.filter { it.phase == LinkPhase.READY }.map { it.role }.toSet().containsAll(roles) } }
            assertTrue(final.links.any { it.role == DeviceRole.R1 && it.timeSynced })
        }
        Unit
    }
    @Test fun firmwareGlassesMicrophoneCaptureProducesPcm() = runBlocking {
        val url = System.getenv("EVEN_TEST_PRIVATE_BRIDGE_URL")
        val token = System.getenv("EVEN_TEST_PRIVATE_BRIDGE_TOKEN")
        val control = System.getenv("EVEN_TEST_PRIVATE_CONTROL_URL")
        val controlToken = System.getenv("EVEN_TEST_PRIVATE_CONTROL_TOKEN")
        assumeTrue("Explicit private Renode control fixture not configured", listOf(url, token, control, controlToken).all { !it.isNullOrBlank() })
        val transport = EmulatorGattTransport(requireNotNull(url), requireNotNull(token), HostBridgeRuntime())
        EvenRealities(transport).use { sdk ->
            sdk.startScan()
            withTimeout(60_000) { sdk.snapshot.first { s -> s.devices.map { it.role }.containsAll(listOf(DeviceRole.G2_RIGHT, DeviceRole.G2_LEFT)) } }
            sdk.connect(DeviceRole.G2_RIGHT, "g2_r"); sdk.connect(DeviceRole.G2_LEFT, "g2_l")
            withTimeout(90_000) { sdk.snapshot.first { s -> s.links.filter { it.phase == LinkPhase.READY }.map { it.role }.containsAll(listOf(DeviceRole.G2_RIGHT, DeviceRole.G2_LEFT)) } }
            // Silent mode outlives a link, and the firmware launches no app while it is on. The settings test above
            // cannot undo it: the firmware applies ON only once the display is off, after an OFF sent right behind it.
            assertTrue(withTimeout(90_000) { sdk.applySetting("action.settings.g2-set-silent-mode", """{"enabled":false}""") }.ok)
            sdk.submitAction("action.ai.g2-even-ai-start-capture", """{"durationMs":4000}""")
            withTimeout(45_000) {
                while (true) {
                    val state = org.json.JSONObject(sdk.evenAiSnapshot())
                    if (state.getJSONObject("mic").optBoolean("armed")) break
                    assertTrue("The microphone did not start: $state", state.isNull("error"))
                    delay(100)
                }
            }
            val pcm = org.json.JSONArray(); repeat(800) { pcm.put(0).put(36).put(0).put(220) }
            val payload = org.json.JSONObject().put("lens", "left").put("path", "i2s0").put("format", "pcm16le").put("clear", true).put("data", pcm)
            val body = org.json.JSONObject().put("method", "inject").put("params", org.json.JSONObject().put("device", "g2").put("kind", "mic_pcm").put("payload", payload)).toString()
            withContext(Dispatchers.IO) {
                val request = okhttp3.Request.Builder().url(requireNotNull(control).trimEnd('/') + "/command")
                    .header("Authorization", "Bearer " + requireNotNull(controlToken))
                    .post(body.toRequestBody("application/json".toMediaType())).build()
                OkHttpClient.Builder().callTimeout(45, TimeUnit.SECONDS).build().newCall(request).execute().use { assertTrue("Control injection failed", it.isSuccessful) }
            }
            val result = withTimeout(45_000) {
                while (true) {
                    val state = org.json.JSONObject(sdk.evenAiSnapshot())
                    if (state.getJSONObject("mic").optBoolean("captureReady")) break
                    assertTrue("The capture ended without audio: $state", state.isNull("error"))
                    delay(100)
                }
                sdk.takeEvenAiCapture()
            }
            assertTrue("Firmware microphone did not yield decoded PCM", result != null && result.isNotEmpty())
            assertNull(sdk.takeEvenAiCapture())
        }
    }

}
