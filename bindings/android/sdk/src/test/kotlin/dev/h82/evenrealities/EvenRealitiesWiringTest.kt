package dev.h82.evenrealities

import dev.h82.evenrealities.bindings.BluetoothStatus
import dev.h82.evenrealities.bindings.DeviceRole
import dev.h82.evenrealities.bindings.LinkPhase
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.first
import org.junit.Assert.*
import org.junit.Test
import java.util.UUID
import java.util.concurrent.ConcurrentLinkedQueue
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

private const val WRITE_UUID = "00002760-08c2-11e1-9073-0e8ac72e5401"

/** A right lens on a clock that the test moves. */
private class ManualGatt(private val ready: Boolean? = true) : GattTransport {
    @Volatile var time = 1_000L
    @Volatile lateinit var listener: GattTransport.Listener
    val wakes = ConcurrentLinkedQueue<Pair<Long, () -> Unit>>()
    val writes = ConcurrentLinkedQueue<ByteArray>()
    private var generation = 0uL
    override fun nowMillis() = time
    override fun scheduleAt(atMillis: Long, action: () -> Unit): () -> Unit {
        val wake = atMillis to action
        wakes += wake
        return { wakes.remove(wake) }
    }
    override fun bluetoothReady() = ready
    override fun startScan(listener: GattTransport.Listener) {
        this.listener = listener
        listener.discovered("right", "Even G2_S21_R_0201", -40)
    }
    override fun stopScan() {}
    override fun connect(id: String, generation: ULong, listener: GattTransport.Listener) {
        this.generation = generation
        listener.connected(id, generation, 247)
    }
    override fun disconnect(id: String) = Unit
    override fun subscribe(id: String, characteristic: String) = listener.subscribed(id, generation, null)
    override fun discoveredGatt(id: String): Map<UUID, Set<UUID>> =
        mapOf(UUID.fromString("00002760-08c2-11e1-9073-0e8ac72e5450") to setOf(UUID.fromString(WRITE_UUID)))
    override fun write(id: String, characteristic: String, value: ByteArray, withResponse: Boolean) {
        writes += value.copyOf()
        listener.wrote(id, generation, null)
    }
    override fun close() = Unit
}

class EvenRealitiesWiringTest {
    @Test fun reportCarriesTheEnvironmentAndTheDiscoveredProfile() = runBlocking {
        val gatt = ManualGatt()
        EvenRealities(gatt).use { sdk ->
            assertEquals(BluetoothStatus.UNCHECKED, sdk.sessionReport.value.environment.bluetooth)
            sdk.startScan()
            withTimeout(5_000) { sdk.sessionReport.first { it.environment.bluetooth == BluetoothStatus.READY } }
            withTimeout(5_000) { sdk.snapshot.first { it.devices.isNotEmpty() } }
            sdk.connect(DeviceRole.G2_RIGHT, "right")
            val report = withTimeout(5_000) {
                sdk.sessionReport.first { value -> value.links.any { it.role == DeviceRole.G2_RIGHT && it.discoveredGatt != null } }
            }
            val service = requireNotNull(report.links.single { it.role == DeviceRole.G2_RIGHT }.discoveredGatt).single()
            assertEquals("00002760-08c2-11e1-9073-0e8ac72e5450", service.uuid)
            assertEquals(listOf(WRITE_UUID), service.characteristics)
        }
    }

    @Test fun blockedBluetoothIsReported() = runBlocking {
        EvenRealities(ManualGatt(ready = false)).use { sdk ->
            sdk.refreshBluetoothAccess()
            withTimeout(5_000) { sdk.sessionReport.first { it.environment.bluetooth == BluetoothStatus.BLOCKED } }
            Unit
        }
    }

    @Test fun secretsStayOutOfTheStateTheReportAndTheLog() = runBlocking {
        val gatt = ManualGatt()
        EvenRealities(gatt).use { sdk ->
            sdk.setRedactedSecrets(listOf("private-pairing-code"))
            sdk.startScan()
            withTimeout(5_000) { sdk.snapshot.first { it.devices.isNotEmpty() } }
            sdk.connect(DeviceRole.G2_RIGHT, "right")
            val link = withTimeout(5_000) { sdk.snapshot.first { state -> state.links.any { it.role == DeviceRole.G2_RIGHT && it.generation > 0uL && it.phase != LinkPhase.IDLE } } }
                .links.single { it.role == DeviceRole.G2_RIGHT }
            gatt.listener.disconnected("right", link.generation, "Bridge refused private-pairing-code")
            val state = withTimeout(5_000) { sdk.snapshot.first { it.toString().contains("Bridge refused") } }
            assertFalse(state.toString().contains("private-pairing-code"))
            assertFalse(sdk.sessionReport.value.toString().contains("private-pairing-code"))
            assertFalse(sdk.logs.value.toString().contains("private-pairing-code"))
        }
    }

    @Test fun sessionWaitsForItsNextDeadlineInsteadOfPolling() = runBlocking {
        val gatt = ManualGatt()
        EvenRealities(gatt).use { sdk ->
            sdk.evenAiSnapshot()
            assertEquals("An idle session has nothing to wait for", emptyList<Long>(), gatt.wakes.map { it.first })
            sdk.startScan()
            withTimeout(5_000) { sdk.snapshot.first { it.devices.isNotEmpty() } }
            sdk.connect(DeviceRole.G2_RIGHT, "right")
            // The first request to the lens has a reply limit.
            withTimeout(5_000) { while (gatt.writes.isEmpty()) delay(1) }
            sdk.evenAiSnapshot()
            val (due, wake) = gatt.wakes.single()
            assertTrue("The wait ends at a real deadline", due > gatt.time)
            gatt.time = due
            wake()
            sdk.evenAiSnapshot()
            // Work that the expired timer set free gets one more turn, and then the wait is a real one again.
            gatt.wakes.singleOrNull { it.first <= due }?.second?.invoke()
            sdk.evenAiSnapshot()
            assertTrue("The deadline must not stay due", gatt.wakes.none { it.first <= due })
        }
    }

    /** Compose disposes a screen, and so closes the session, while it holds a lock that its own collectors take. */
    @Test fun closeDoesNotWaitForACollectorThatNeedsTheCallersLock() {
        val sdk = EvenRealities(ManualGatt())
        val screen = Any()
        val collecting = CountDownLatch(1)
        val scope = CoroutineScope(Dispatchers.Unconfined + Job())
        scope.launch {
            sdk.snapshot.collect { state -> if (state.devices.isNotEmpty()) { collecting.countDown(); synchronized(screen) { } } }
        }
        val started = System.nanoTime()
        synchronized(screen) {
            sdk.startScan()
            assertTrue(collecting.await(5, TimeUnit.SECONDS))
            sdk.close()
        }
        assertTrue(TimeUnit.NANOSECONDS.toSeconds(System.nanoTime() - started) < 5)
        assertTrue(sdk.snapshot.value.closed)
        scope.cancel()
    }
}
