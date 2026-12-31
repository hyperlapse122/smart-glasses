package dev.h82.evenrealities

import dev.h82.evenrealities.bindings.DeviceRole
import dev.h82.evenrealities.bindings.LinkPhase
import dev.h82.evenrealities.bindings.SdkException
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.async
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.Assert.*
import org.junit.Test
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit

private data class Operation(val kind: String, val id: String, val generation: ULong, val characteristic: String, val bytes: ByteArray = byteArrayOf())
private class QueuedGatt(override val executesFirmware: Boolean = false) : GattTransport {
    lateinit var listener: GattTransport.Listener
    val operations = LinkedBlockingQueue<Operation>()
    var readCompletion: ((ByteArray?, GattOperationException?) -> Unit)? = null
    var mtuCompletion: ((Int?, GattOperationException?) -> Unit)? = null
    var generation = 0uL
    val disconnects = java.util.concurrent.atomic.AtomicInteger()
    @Volatile var failNextDisconnect = false
    override fun startScan(listener: GattTransport.Listener) { this.listener = listener; listener.discovered("left", "Even G2_S21_L_0201", -40) }
    override fun stopScan() {}
    override fun connect(id: String, generation: ULong, listener: GattTransport.Listener) { this.generation = generation; listener.connected(id, generation, 100) }
    override fun disconnect(id: String) {
        disconnects.incrementAndGet()
        if (failNextDisconnect) { failNextDisconnect = false; error("private cleanup detail") }
        listener.disconnected(id, generation, null)
    }
    override fun connectFirmware(id: String, profile: FirmwareProfile, generation: ULong, listener: GattTransport.Listener) {
        this.listener = listener; this.generation = generation
        operations.put(Operation("firmware-connect", id, generation, profile.name))
    }
    override fun subscribe(id: String, characteristic: String) { operations.put(Operation("subscribe", id, generation, characteristic)) }
    override fun read(id: String, characteristic: String, completion: (ByteArray?, GattOperationException?) -> Unit) {
        readCompletion = completion; operations.put(Operation("read", id, generation, characteristic))
    }
    override fun requestMtu(id: String, mtu: Int, completion: (Int?, GattOperationException?) -> Unit) {
        mtuCompletion = completion; operations.put(Operation("mtu", id, generation, "", byteArrayOf(mtu.toByte())))
    }
    override fun discoveredGatt(id: String): Map<java.util.UUID, Set<java.util.UUID>> = mapOf(
        java.util.UUID.fromString("00002760-08c2-11e1-9073-0e8ac72e5450") to
            setOf(java.util.UUID.fromString("00002760-08c2-11e1-9073-0e8ac72e5401")),
    )
    override fun write(id: String, characteristic: String, value: ByteArray, withResponse: Boolean) { operations.put(Operation("write", id, generation, characteristic, value.copyOf())) }
    override fun close() {}
    fun take(): Operation = requireNotNull(operations.poll(5, TimeUnit.SECONDS)) { "Timed out waiting for GATT operation" }
    fun done(op: Operation, error: String? = null) {
        if (op.kind == "subscribe") listener.subscribed(op.id, op.generation, error) else listener.wrote(op.id, op.generation, error)
    }
}
class SessionGattQueueTest {
    @Test fun realRustSessionSerializesSubscriptionsAndStopsQueuedFramesOnFailure() = runBlocking {
        val transport = QueuedGatt()
        EvenRealities(transport).use { sdk ->
            sdk.startScan()
            withTimeout(5_000) { sdk.snapshot.first { it.devices.any { d -> d.deviceId == "left" } } }
            sdk.connect(DeviceRole.G2_LEFT, "left")
            val first = transport.take(); assertEquals("subscribe", first.kind); assertTrue(first.characteristic.endsWith("5402"))
            assertNull(transport.operations.poll(100, TimeUnit.MILLISECONDS))
            transport.done(first)
            val second = transport.take(); assertEquals("subscribe", second.kind); assertTrue(second.characteristic.endsWith("6402"))
            transport.done(second)
            withTimeout(5_000) { sdk.snapshot.first { snap -> snap.links.any { it.role == DeviceRole.G2_LEFT && it.phase == LinkPhase.READY } } }
            sdk.sendG2(DeviceRole.G2_LEFT, 0x70u, ByteArray(300) { it.toByte() }, false)
            val one = transport.take(); assertEquals("write", one.kind); assertTrue(one.bytes.isNotEmpty())
            assertNull(transport.operations.poll(100, TimeUnit.MILLISECONDS))
            transport.done(one)
            val two = transport.take(); assertEquals("write", two.kind); assertFalse(one.bytes.contentEquals(two.bytes))
            transport.done(two, "write failure")
            withTimeout(5_000) { sdk.snapshot.first { snap -> snap.links.any { it.role == DeviceRole.G2_LEFT && it.phase == LinkPhase.FAILED } } }
            try { sdk.submitAction("test.invalid") } catch (_: Exception) { }
            assertNull(transport.operations.poll(100, TimeUnit.MILLISECONDS))
            assertEquals(1, transport.disconnects.get())
            assertEquals(LinkPhase.FAILED, sdk.snapshot.value.links.first { it.role == DeviceRole.G2_LEFT }.phase)
            sdk.retry(DeviceRole.G2_LEFT)
            val retry = transport.take(); assertEquals("subscribe", retry.kind); assertNotEquals(first.generation, retry.generation)
            transport.listener.subscribed("left", first.generation, null)
            transport.listener.disconnected("left", first.generation, "stale")
            try { sdk.submitAction("test.invalid") } catch (_: Exception) { }
            assertNull(transport.operations.poll(100, TimeUnit.MILLISECONDS))
            transport.done(retry)
            val retryRender = transport.take(); assertEquals(retry.generation, retryRender.generation)
            transport.done(retryRender)
            withTimeout(5_000) { sdk.snapshot.first { snap -> snap.links.any { it.role == DeviceRole.G2_LEFT && it.phase == LinkPhase.READY && it.generation == retry.generation } } }
        }
        Unit
    }
    @Test fun unknownCharacteristicsFailBeforeTransportAndKeepLinkReady() = runBlocking {
        val transport = QueuedGatt()
        EvenRealities(transport).use { sdk ->
            sdk.startScan(); withTimeout(5000) { sdk.snapshot.first { it.devices.isNotEmpty() } }
            sdk.connect(DeviceRole.G2_LEFT, "left"); transport.done(transport.take()); transport.done(transport.take())
            withTimeout(5000) { sdk.snapshot.first { it.links.any { link -> link.role == DeviceRole.G2_LEFT && link.phase == LinkPhase.READY } } }
            for (uuid in listOf("5401", "bae80012-4f05-4503-8e65-3af1f7329d1f", "00000000-0000-0000-0000-000000000000")) {
                val failure = runCatching { sdk.sendRawConfirmed(DeviceRole.G2_LEFT, uuid, byteArrayOf(1)) }.exceptionOrNull()
                assertEquals("unknown_characteristic", (failure as? GattOperationException)?.code)
                assertNull(transport.operations.poll(100, TimeUnit.MILLISECONDS))
            }
            val readFailure = runCatching { sdk.readCharacteristic(DeviceRole.G2_LEFT, "5402") }.exceptionOrNull()
            assertEquals("unknown_characteristic", (readFailure as? GattOperationException)?.code)
            assertTrue(sdk.snapshot.value.links.any { it.role == DeviceRole.G2_LEFT && it.phase == LinkPhase.READY })
        }
    }
    @Test fun sessionReadMtuAndWritesShareFifoAndPublishNegotiatedState() = runBlocking {
        val transport = QueuedGatt()
        EvenRealities(transport).use { sdk ->
            sdk.startScan(); withTimeout(5000) { sdk.snapshot.first { it.devices.isNotEmpty() } }
            sdk.connect(DeviceRole.G2_LEFT, "left"); transport.done(transport.take()); transport.done(transport.take())
            withTimeout(5000) { sdk.snapshot.first { state -> state.links.any { it.role == DeviceRole.G2_LEFT && it.phase == LinkPhase.READY } } }
            val uuid = "00002760-08c2-11e1-9073-0e8ac72e5401"
            val inventory = sdk.discoveredGatt(DeviceRole.G2_LEFT)
            assertTrue(inventory.values.any { java.util.UUID.fromString(uuid) in it })
            val first = async(start = CoroutineStart.UNDISPATCHED) { sdk.sendRawConfirmed(DeviceRole.G2_LEFT, uuid, byteArrayOf(1)) }
            val firstWire = transport.take()
            val second = async(start = CoroutineStart.UNDISPATCHED) { sdk.sendRawConfirmed(DeviceRole.G2_LEFT, uuid, byteArrayOf(2)) }
            val read = async(start = CoroutineStart.UNDISPATCHED) { sdk.readCharacteristic(DeviceRole.G2_LEFT, uuid) }
            val mtu = async(start = CoroutineStart.UNDISPATCHED) { sdk.requestMtu(DeviceRole.G2_LEFT, 200) }
            sdk.evenAiSnapshot() // executor barrier
            assertNull(transport.operations.poll(100, TimeUnit.MILLISECONDS))
            transport.done(firstWire); first.await()
            val secondWire = transport.take(); assertEquals("write", secondWire.kind); assertArrayEquals(byteArrayOf(2), secondWire.bytes)
            transport.done(secondWire); second.await()
            val readWire = transport.take(); assertEquals("read", readWire.kind); assertEquals(uuid, readWire.characteristic)
            requireNotNull(transport.readCompletion).invoke(byteArrayOf(0xde.toByte(), 0xad.toByte()), null)
            assertArrayEquals(byteArrayOf(0xde.toByte(), 0xad.toByte()), read.await())
            assertEquals("mtu", transport.take().kind)
            requireNotNull(transport.mtuCompletion).invoke(180, null)
            assertEquals(180, mtu.await())
            withTimeout(5000) { sdk.snapshot.first { state -> state.links.any { it.role == DeviceRole.G2_LEFT && it.mtu.toInt() == 180 } } }
            val unsupportedRead = async(start = CoroutineStart.UNDISPATCHED) {
                runCatching { sdk.readCharacteristic(DeviceRole.G2_LEFT, "00002760-08c2-11e1-9073-0e8ac72e5402") }
            }
            assertEquals("read", transport.take().kind)
            requireNotNull(transport.readCompletion).invoke(null, GattOperationException("characteristic_not_readable", "Not readable"))
            assertEquals("characteristic_not_readable", (unsupportedRead.await().exceptionOrNull() as GattOperationException).code)
            sdk.disconnect(DeviceRole.G2_LEFT)
            withTimeout(5000) { sdk.snapshot.first { state -> state.links.any { it.role == DeviceRole.G2_LEFT && it.phase == LinkPhase.IDLE } } }
            val disconnected = runCatching { sdk.discoveredGatt(DeviceRole.G2_LEFT) }.exceptionOrNull()
            assertEquals("not_connected", (disconnected as? GattOperationException)?.code)
        }
        Unit
    }
    @Test fun mtuFailurePreservesOldValueAndQueueKeepsWorking() = runBlocking {
        val transport = QueuedGatt()
        EvenRealities(transport).use { sdk ->
            sdk.startScan(); withTimeout(5000) { sdk.snapshot.first { it.devices.isNotEmpty() } }
            sdk.connect(DeviceRole.G2_LEFT, "left"); transport.done(transport.take()); transport.done(transport.take())
            val ready = withTimeout(5000) { sdk.snapshot.first { state -> state.links.any { it.role == DeviceRole.G2_LEFT && it.phase == LinkPhase.READY } } }
            val before = ready.links.first { it.role == DeviceRole.G2_LEFT }.mtu
            val pending = async(start = CoroutineStart.UNDISPATCHED) { runCatching { sdk.requestMtu(DeviceRole.G2_LEFT, 200) } }
            assertEquals("mtu", transport.take().kind)
            requireNotNull(transport.mtuCompletion).invoke(180, GattOperationException("mtu_failed", "request failed"))
            assertEquals("mtu_failed", (pending.await().exceptionOrNull() as GattOperationException).code)
            sdk.evenAiSnapshot()
            assertEquals(before, sdk.snapshot.value.links.first { it.role == DeviceRole.G2_LEFT }.mtu)
            val next = async(start = CoroutineStart.UNDISPATCHED) { sdk.sendRawConfirmed(DeviceRole.G2_LEFT, "00002760-08c2-11e1-9073-0e8ac72e5401", byteArrayOf(1)) }
            val wire = transport.take(); assertEquals("write", wire.kind); transport.done(wire); next.await()
        }
    }
    @Test fun sessionExposesOnlyRedactedAuthAndClearsDiagnostics() = runBlocking {
        val transport = QueuedGatt()
        EvenRealities(transport).use { sdk ->
            sdk.startScan(); withTimeout(5000) { sdk.snapshot.first { it.devices.isNotEmpty() } }
            transport.listener.discovered("right", "Even G2_S21_R_0201", -40)
            withTimeout(5000) { sdk.snapshot.first { state -> state.devices.any { it.role == DeviceRole.G2_RIGHT } } }
            sdk.connect(DeviceRole.G2_RIGHT, "right")
            transport.done(transport.take()); transport.done(transport.take())
            val logs = withTimeout(5000) { sdk.sessionDiagnostics.first { rows -> rows.any { it.label == "G2_AUTH_TX" } } }
            val auth = logs.first { it.label == "G2_AUTH_TX" }
            assertEquals("[redacted]", auth.hex); assertFalse(auth.toString().contains("credential"))
            sdk.clearLogs()
            sdk.evenAiSnapshot() // executor barrier
            assertTrue(sdk.sessionDiagnostics.value.isEmpty())
        }
    }
    @Test fun installationRecoveryRequiresAcceptedFirmwareBeforeConnecting() = runBlocking {
        val transport = QueuedGatt()
        EvenRealities(transport).use { sdk ->
            sdk.startScan(); withTimeout(5000) { sdk.snapshot.first { it.devices.isNotEmpty() } }
            val failure = runCatching { sdk.reconnectG2AndVerifyInstallation() }.exceptionOrNull()
            assertEquals("not_accepted", (failure as? GattOperationException)?.code)
            assertNull(transport.operations.poll(100, TimeUnit.MILLISECONDS))
        }
    }
    @Test fun generationBoundWriteRejectsStaleBeforeCreatingEffects() = runBlocking {
        val transport = QueuedGatt()
        EvenRealities(transport).use { sdk ->
            sdk.startScan(); withTimeout(5000) { sdk.snapshot.first { it.devices.isNotEmpty() } }
            sdk.connect(DeviceRole.G2_LEFT, "left"); transport.done(transport.take()); transport.done(transport.take())
            val link = withTimeout(5000) { sdk.snapshot.first { state -> state.links.any { it.role == DeviceRole.G2_LEFT && it.phase == LinkPhase.READY } } }.links.first { it.role == DeviceRole.G2_LEFT }
            val uuid = "00002760-08c2-11e1-9073-0e8ac72e5401"
            val stale = runCatching { sdk.sendRawConfirmed(DeviceRole.G2_LEFT, link.generation + 1u, uuid, byteArrayOf(1)) }.exceptionOrNull()
            assertEquals("stale_connection", (stale as? GattOperationException)?.code)
            assertNull(transport.operations.poll(100, TimeUnit.MILLISECONDS))
            val valid = async(start = CoroutineStart.UNDISPATCHED) { sdk.sendRawConfirmed(DeviceRole.G2_LEFT, link.generation, uuid, byteArrayOf(2)) }
            val op = transport.take(); assertEquals("write", op.kind); assertArrayEquals(byteArrayOf(2), op.bytes)
            transport.done(op); valid.await()
        }
    }
    @Test fun cancellingQueuedConfirmedWriteNeverSendsAndKeepsLinkReady() = runBlocking {
        val transport = QueuedGatt()
        EvenRealities(transport).use { sdk ->
            sdk.startScan(); withTimeout(5000) { sdk.snapshot.first { it.devices.isNotEmpty() } }
            sdk.connect(DeviceRole.G2_LEFT, "left"); transport.done(transport.take()); transport.done(transport.take())
            val link = withTimeout(5000) { sdk.snapshot.first { state -> state.links.any { it.role == DeviceRole.G2_LEFT && it.phase == LinkPhase.READY } } }.links.first { it.role == DeviceRole.G2_LEFT }
            val uuid = "00002760-08c2-11e1-9073-0e8ac72e5401"
            val first = async(start = CoroutineStart.UNDISPATCHED) { sdk.sendRawConfirmed(DeviceRole.G2_LEFT, link.generation, uuid, byteArrayOf(1)) }
            val firstWire = transport.take()
            val queued = async(start = CoroutineStart.UNDISPATCHED) { sdk.sendRawConfirmed(DeviceRole.G2_LEFT, link.generation, uuid, byteArrayOf(2)) }
            sdk.evenAiSnapshot() // executor barrier: second operation is admitted before cancellation
            queued.cancel(); transport.done(firstWire); first.await()
            sdk.evenAiSnapshot() // executor barrier: queued cancellation has been handled
            assertNull(transport.operations.poll(100, TimeUnit.MILLISECONDS))
            assertEquals(LinkPhase.READY, sdk.snapshot.value.links.first { it.role == DeviceRole.G2_LEFT }.phase)
            val next = async(start = CoroutineStart.UNDISPATCHED) { sdk.sendRawConfirmed(DeviceRole.G2_LEFT, link.generation, uuid, byteArrayOf(3)) }
            val nextWire = transport.take(); assertArrayEquals(byteArrayOf(3), nextWire.bytes)
            transport.done(nextWire); next.await()
        }
    }
    @Test fun cancellingSubmittedWriteWaitsForCallbackBeforeNextWrite() = runBlocking {
        val transport = QueuedGatt()
        EvenRealities(transport).use { sdk ->
            sdk.startScan(); withTimeout(5000) { sdk.snapshot.first { it.devices.isNotEmpty() } }
            sdk.connect(DeviceRole.G2_LEFT, "left"); transport.done(transport.take()); transport.done(transport.take())
            val link = withTimeout(5000) { sdk.snapshot.first { state -> state.links.any { it.role == DeviceRole.G2_LEFT && it.phase == LinkPhase.READY } } }.links.first { it.role == DeviceRole.G2_LEFT }
            val uuid = "00002760-08c2-11e1-9073-0e8ac72e5401"
            val first = async(start = CoroutineStart.UNDISPATCHED) { sdk.sendRawConfirmed(DeviceRole.G2_LEFT, link.generation, uuid, byteArrayOf(1)) }
            val firstWire = transport.take(); first.cancel()
            val second = async(start = CoroutineStart.UNDISPATCHED) { sdk.sendRawConfirmed(DeviceRole.G2_LEFT, link.generation, uuid, byteArrayOf(2)) }
            sdk.evenAiSnapshot()
            assertNull(transport.operations.poll(100, TimeUnit.MILLISECONDS))
            transport.done(firstWire)
            val secondWire = transport.take(); assertArrayEquals(byteArrayOf(2), secondWire.bytes)
            transport.done(secondWire); second.await()
            assertEquals(LinkPhase.READY, sdk.snapshot.value.links.first { it.role == DeviceRole.G2_LEFT }.phase)
        }
    }
    @Test fun writeAfterPeerDisconnectReturnsStaleConnection() = runBlocking {
        val transport = QueuedGatt()
        EvenRealities(transport).use { sdk ->
            sdk.startScan(); withTimeout(5000) { sdk.snapshot.first { it.devices.isNotEmpty() } }
            sdk.connect(DeviceRole.G2_LEFT, "left"); transport.done(transport.take()); transport.done(transport.take())
            withTimeout(5000) { sdk.snapshot.first { it.links.any { link -> link.role == DeviceRole.G2_LEFT && link.phase == LinkPhase.READY } } }
            transport.listener.disconnected("left", transport.generation, null)
            withTimeout(5000) { sdk.snapshot.first { it.links.any { link -> link.role == DeviceRole.G2_LEFT && link.phase == LinkPhase.IDLE } } }
            val failure = runCatching { sdk.sendRawConfirmed(DeviceRole.G2_LEFT, "00002760-08c2-11e1-9073-0e8ac72e5401", byteArrayOf(1)) }.exceptionOrNull()
            assertEquals("stale_connection", (failure as? GattOperationException)?.code)
            assertNull(transport.operations.poll(100, TimeUnit.MILLISECONDS))
        }
    }
    @Test fun dedicatedInstallWaitsForReleaseAndCanCancelBeforeConnectCompletes() = runBlocking {
        val path = System.getenv("EVEN_TEST_G2_BUNDLE")
        org.junit.Assume.assumeTrue("Private pinned G2 fixture not configured", !path.isNullOrBlank())
        val bundle = java.io.File(requireNotNull(path)).readBytes()
        val transport = QueuedGatt()
        EvenRealities(transport).use { sdk ->
            sdk.startScan(); withTimeout(5000) { sdk.snapshot.first { it.devices.isNotEmpty() } }
            sdk.connect(DeviceRole.G2_LEFT, "left"); transport.done(transport.take()); transport.done(transport.take())
            withTimeout(5000) { sdk.snapshot.first { snap -> snap.links.any { it.role == DeviceRole.G2_LEFT && it.phase == LinkPhase.READY } } }
            sdk.startG2FirmwareInstall(DeviceRole.G2_LEFT, "left", "2.5.1.12", bundle)
            val connect = transport.take()
            assertEquals("firmware-connect", connect.kind); assertEquals("left", connect.id); assertTrue(transport.disconnects.get() >= 1)
            sdk.submitAction("action.firmware.cancel")
            withTimeout(5000) { sdk.snapshot.first { it.g2OtaPhase == "Cancelled" } }
            assertNull(transport.operations.poll(100, TimeUnit.MILLISECONDS))
        }
    }
    @Test fun ordinaryRingSessionDisconnectDoesNotCancelDedicatedDfu() = runBlocking {
        val init = System.getenv("EVEN_TEST_R1_INIT"); val app = System.getenv("EVEN_TEST_R1_APPLICATION")
        org.junit.Assume.assumeTrue("Private pinned R1 fixtures not configured", !init.isNullOrBlank() && !app.isNullOrBlank())
        val transport = QueuedGatt(executesFirmware = true)
        EvenRealities(transport).use { sdk ->
            sdk.startScan(); withTimeout(5000) { sdk.snapshot.first { it.devices.isNotEmpty() } }
            transport.listener.discovered("r1", "EVEN R1_000101", -40)
            withTimeout(5000) { sdk.snapshot.first { state -> state.devices.any { it.role == DeviceRole.R1 } } }
            sdk.startR1FirmwareUpdate("r1", "2.5.1.0007", java.io.File(requireNotNull(init)).readBytes(), java.io.File(requireNotNull(app)).readBytes())
            assertEquals("firmware-connect", transport.take().kind)
            sdk.disconnect(DeviceRole.R1); sdk.evenAiSnapshot()
            assertNotEquals("Cancelled", sdk.r1FirmwareStatus.value.stage)
            sdk.cancelR1FirmwareUpdate()
            withTimeout(5000) { sdk.r1FirmwareStatus.first { it.stage == "Cancelled" } }
        }
        Unit
    }
    @Test fun clearFirmwareStateCancelsActiveG2InstallAndResetsStatus() = runBlocking {
        val path = System.getenv("EVEN_TEST_G2_BUNDLE")
        org.junit.Assume.assumeTrue("Private pinned G2 fixture not configured", !path.isNullOrBlank())
        val bundle = java.io.File(requireNotNull(path)).readBytes()
        val transport = QueuedGatt()
        EvenRealities(transport).use { sdk ->
            sdk.startScan(); withTimeout(5000) { sdk.snapshot.first { it.devices.isNotEmpty() } }
            sdk.connect(DeviceRole.G2_LEFT, "left"); transport.done(transport.take()); transport.done(transport.take())
            withTimeout(5000) { sdk.snapshot.first { snap -> snap.links.any { it.role == DeviceRole.G2_LEFT && it.phase == LinkPhase.READY } } }
            sdk.startG2FirmwareInstall(DeviceRole.G2_LEFT, "left", "2.5.1.12", bundle)
            assertEquals("firmware-connect", transport.take().kind)
            sdk.clearFirmwareState()
            assertNull(sdk.snapshot.value.g2OtaPhase)
            assertNull(transport.operations.poll(100, TimeUnit.MILLISECONDS))
        }
    }
    @Test fun dedicatedInstallDoesNotConnectWhenReleaseFails() = runBlocking {
        val path = System.getenv("EVEN_TEST_G2_BUNDLE")
        org.junit.Assume.assumeTrue("Private pinned G2 fixture not configured", !path.isNullOrBlank())
        val bundle = java.io.File(requireNotNull(path)).readBytes()
        val transport = QueuedGatt()
        EvenRealities(transport).use { sdk ->
            sdk.startScan(); withTimeout(5000) { sdk.snapshot.first { it.devices.isNotEmpty() } }
            sdk.connect(DeviceRole.G2_LEFT, "left"); transport.done(transport.take()); transport.done(transport.take())
            withTimeout(5000) { sdk.snapshot.first { snap -> snap.links.any { it.role == DeviceRole.G2_LEFT && it.phase == LinkPhase.READY } } }
            transport.failNextDisconnect = true
            sdk.startG2FirmwareInstall(DeviceRole.G2_LEFT, "left", "2.5.1.12", bundle)
            val failed = withTimeout(5000) { sdk.snapshot.first { it.g2OtaPhase == "Failed" } }
            assertFalse(failed.g2OtaError.orEmpty().contains("private cleanup detail"))
            assertNull(transport.operations.poll(100, TimeUnit.MILLISECONDS))
        }
    }
    @Test fun invalidFirmwareIsRejectedBeforeAnyTransportWrite() = runBlocking {
        val transport = QueuedGatt()
        EvenRealities(transport).use { sdk ->
            val failure = runCatching { sdk.startG2FirmwareUpdate(DeviceRole.G2_RIGHT, "2.5.1.12", byteArrayOf(1, 2, 3)) }.exceptionOrNull()
            assertTrue(failure is SdkException.InvalidInput)
            val dedicated = runCatching { sdk.startG2FirmwareInstall(DeviceRole.G2_LEFT, "left", "2.5.1.12", byteArrayOf(1, 2, 3)) }.exceptionOrNull()
            assertTrue(dedicated is SdkException.InvalidInput)
            assertTrue(transport.operations.isEmpty()); assertEquals(0, transport.disconnects.get())
        }
    }
    @Test fun rawWriteCompletesOnlyAfterGattCallbackAndPropagatesFailure() = runBlocking {
        val transport = QueuedGatt()
        EvenRealities(transport).use { sdk ->
            sdk.startScan(); withTimeout(5000) { sdk.snapshot.first { it.devices.isNotEmpty() } }
            sdk.connect(DeviceRole.G2_LEFT, "left"); transport.done(transport.take()); transport.done(transport.take())
            withTimeout(5000) { sdk.snapshot.first { state -> state.links.any { it.role == DeviceRole.G2_LEFT && it.phase == LinkPhase.READY } } }
            val success = async(start = CoroutineStart.UNDISPATCHED) { sdk.sendRawConfirmed(DeviceRole.G2_LEFT, "00002760-08c2-11e1-9073-0e8ac72e5401", byteArrayOf(1, 2)) }
            val first = transport.take(); assertFalse(success.isCompleted); transport.done(first); withTimeout(5000) { success.await() }
            val failure = async(start = CoroutineStart.UNDISPATCHED) { runCatching { sdk.sendRawConfirmed(DeviceRole.G2_LEFT, "00002760-08c2-11e1-9073-0e8ac72e5401", byteArrayOf(3)) } }
            val second = transport.take(); transport.done(second, "transport error")
            assertTrue(withTimeout(5000) { failure.await() }.exceptionOrNull()?.message?.contains("transport error") == true)
        }
    }
}
