package dev.h82.evenrealities

import dev.h82.evenrealities.bindings.SessionSnapshot
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.first
import org.junit.Assert.*
import org.junit.Test
import java.util.concurrent.CopyOnWriteArrayList

private class ScanOnlyGatt : GattTransport {
    lateinit var listener: GattTransport.Listener
    override fun startScan(listener: GattTransport.Listener) { this.listener = listener }
    override fun stopScan() {}
    override fun connect(id: String, generation: ULong, listener: GattTransport.Listener) = error("not used")
    override fun disconnect(id: String) {}
    override fun subscribe(id: String, characteristic: String) = error("not used")
    override fun write(id: String, characteristic: String, value: ByteArray, withResponse: Boolean) = error("not used")
    override fun close() {}
}

class SnapshotPublicationTest {
    @Test fun consumersSeeEachNewSnapshotOnceUntilTheyStopCollecting() = runBlocking {
        val transport = ScanOnlyGatt()
        EvenRealities(transport).use { sdk ->
            val initial = sdk.snapshot.value
            assertFalse(initial.scanning); assertTrue(initial.devices.isEmpty())
            val seen = CopyOnWriteArrayList<SessionSnapshot>()
            val collector = launch(Dispatchers.Unconfined, CoroutineStart.UNDISPATCHED) { sdk.snapshot.collect { seen += it } }
            assertEquals(listOf(initial), seen)

            sdk.startScan(); withTimeout(5_000) { sdk.snapshot.first { it.scanning } }
            transport.listener.discovered("left", "Even G2_S21_L_0201", -40)
            val found = withTimeout(5_000) { sdk.snapshot.first { it.devices.size == 1 } }
            // The same advertisement publishes an equal snapshot. The next change proves that it was processed.
            transport.listener.discovered("left", "Even G2_S21_L_0201", -40)
            transport.listener.discovered("right", "Even G2_S21_R_0202", -41)
            val both = withTimeout(5_000) { sdk.snapshot.first { it.devices.size == 2 } }
            withTimeout(5_000) { while (both !in seen) yield() }
            assertEquals(1, seen.count { it == found })
            seen.zipWithNext().forEach { (before, after) -> assertNotEquals("published an unchanged snapshot", before, after) }
            // Later work does not change a snapshot that a consumer already holds.
            assertFalse(initial.scanning); assertTrue(initial.devices.isEmpty()); assertEquals(1, found.devices.size)

            collector.cancelAndJoin()
            val count = seen.size
            sdk.stopScan(); withTimeout(5_000) { sdk.snapshot.first { !it.scanning } }
            assertEquals(count, seen.size)
        }
    }
}
