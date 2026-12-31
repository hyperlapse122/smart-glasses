package dev.h82.evenrealities

import dev.h82.evenrealities.bindings.DeviceRole
import dev.h82.evenrealities.bindings.LinkPhase
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.first
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.Before
import org.junit.Test
import java.io.ByteArrayOutputStream
import java.io.File
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.Collections
import java.util.concurrent.atomic.AtomicLong
import java.util.zip.CRC32

private const val VERSION = "2.5.1.0007"
private const val CONTROL = "8ec90001-f315-4f60-9fb8-838830daea50"
private const val PACKET = "8ec90002-f315-4f60-9fb8-838830daea50"
private const val BUTTONLESS = "8ec90003-f315-4f60-9fb8-838830daea50"
private const val SET_PRN = 2
private const val SELECT = 6

/**
 * A ring that speaks the Nordic secure DFU protocol, beside a left lens. It checks what it is sent, so an update
 * only completes when the real transfer engine delivered the signed init packet and every byte of the image.
 */
private class DfuRing(
    private val imageSize: Int,
    override val executesFirmware: Boolean = true,
    private val hasButtonless: Boolean = true,
    private val dfuSupported: Boolean = true,
    /** The ring keeps the application link open after ENTER_BOOTLOADER. */
    private val staysConnected: Boolean = false,
    /** Refuses the n-th firmware connection. */
    private val refuse: (Int) -> GattOperationException? = { null },
    /** Leaves SELECT without an answer; every wait then ends at once. */
    private val silentSelect: Boolean = false,
) : GattTransport {
    private class Link(val listener: GattTransport.Listener, val generation: ULong, val firmware: Boolean)
    private class Object(val type: Int, val size: Int) { val data = ByteArrayOutputStream() }

    private val links = Collections.synchronizedMap(mutableMapOf<String, Link>())
    private lateinit var scanner: GattTransport.Listener
    private val skipped = AtomicLong()
    @Volatile private var stalled = false
    private var bootloader = false
    private var prn = 0
    private var packetsSinceReceipt = 0
    private var current: Object? = null
    private val committed = mapOf(1 to ByteArrayOutputStream(), 2 to ByteArrayOutputStream())
    private val checksums = mapOf(1 to CRC32(), 2 to CRC32())

    val events: MutableList<String> = Collections.synchronizedList(mutableListOf())
    val profiles: MutableList<FirmwareProfile> = Collections.synchronizedList(mutableListOf())
    val controls: MutableList<ByteArray> = Collections.synchronizedList(mutableListOf())
    val packetSizes: MutableList<Int> = Collections.synchronizedList(mutableListOf())
    val entered: MutableList<ByteArray> = Collections.synchronizedList(mutableListOf())
    val init: ByteArray get() = committed.getValue(1).toByteArray()
    val image: ByteArray get() = committed.getValue(2).toByteArray()
    /** An update of the left lens has written its first request. */
    val lensWrote = CompletableDeferred<Unit>()
    val halfway = CompletableDeferred<Unit>()
    @Volatile var hold: CompletableDeferred<Unit>? = null
    @Volatile var refuseRelease = false
    fun open(id: String) = links.containsKey(id)

    override fun nowMillis() = System.currentTimeMillis() + skipped.get()
    override fun scheduleAt(atMillis: Long, action: () -> Unit): () -> Unit {
        if (stalled) { skipped.addAndGet(maxOf(0, atMillis - nowMillis())); return runAfter(0, action) }
        return runAfter(atMillis - nowMillis(), action)
    }
    override fun startScan(listener: GattTransport.Listener) {
        scanner = listener
        listener.discovered("left", "Even G2_S21_L_0201", -40)
        listener.discovered("r1", "EVEN R1_000101", -40)
    }
    override fun stopScan() = Unit
    override fun connect(id: String, generation: ULong, listener: GattTransport.Listener) {
        events += "session:$id"
        links[id] = Link(listener, generation, false)
        listener.connected(id, generation, 247)
    }
    override fun connectFirmware(id: String, profile: FirmwareProfile, generation: ULong, listener: GattTransport.Listener) {
        if (profile == FirmwareProfile.G2_OTA) {
            links[id] = Link(listener, generation, true)
            listener.connected(id, generation, 247)
            return
        }
        events += "firmware:$id"; profiles += profile
        refuse(profiles.size)?.let { listener.profileRejected(id, generation, it); return }
        links[id] = Link(listener, generation, true)
        prn = 0; packetsSinceReceipt = 0
        // A dropped link loses the object that was not executed yet.
        current?.let { lost -> checksums.getValue(lost.type).apply { reset(); update(committed.getValue(lost.type).toByteArray()) } }
        current = null
        listener.connected(id, generation, 23)
    }
    override fun supportsR1Dfu(id: String) = dfuSupported
    override fun g2OtaCapabilities(id: String) = G2OtaCapabilities(supported = true, batch = true)
    override fun characteristicPresence(id: String, characteristic: String) =
        if (characteristic != BUTTONLESS || hasButtonless && !bootloader) CharacteristicPresence.PRESENT else CharacteristicPresence.ABSENT
    override fun disconnect(id: String) {
        val link = links[id] ?: return
        if (refuseRelease && !link.firmware) error("The link is stuck")
        links.remove(id); events += "disconnect:$id"
        link.listener.disconnected(id, link.generation, null)
    }
    override fun subscribe(id: String, characteristic: String) {
        val link = links.getValue(id)
        if (link.firmware) events += "subscribe:$characteristic"
        link.listener.subscribed(id, link.generation, null)
    }
    override fun write(id: String, characteristic: String, value: ByteArray, withResponse: Boolean) {
        val link = links.getValue(id)
        if (!link.firmware || id == "left") {
            link.listener.wrote(id, link.generation, null)
            if (link.firmware) lensWrote.complete(Unit)
            return
        }
        assertEquals("Only packets go without a response", characteristic != PACKET, withResponse)
        link.listener.wrote(id, link.generation, null)
        fun reply(vararg parts: ByteArray) = link.listener.notification(id, link.generation, CONTROL, parts.fold(byteArrayOf()) { all, next -> all + next })
        when (characteristic) {
            BUTTONLESS -> {
                events += "enter"; entered += value; bootloader = true
                if (!staysConnected) { links.remove(id); link.listener.disconnected(id, link.generation, null) }
            }
            PACKET -> {
                packetSizes += value.size
                val target = requireNotNull(current)
                target.data.write(value); checksums.getValue(target.type).update(value)
                if (target.type == 2 && committed.getValue(2).size() + target.data.size() >= imageSize / 2) {
                    halfway.complete(Unit)
                    hold?.let { runBlocking { it.await() } }
                }
                if (prn > 0 && ++packetsSinceReceipt == prn) { packetsSinceReceipt = 0; reply(byteArrayOf(0x60, 3, 1), checksum(target.type)) }
            }
            CONTROL -> {
                controls += value
                val little = ByteBuffer.wrap(value).order(ByteOrder.LITTLE_ENDIAN)
                val ok = byteArrayOf(0x60, value[0], 1)
                when (value[0].toInt()) {
                    1 -> { current = Object(value[1].toInt(), little.getInt(2)); packetsSinceReceipt = 0; reply(ok) }
                    SET_PRN -> { prn = little.getShort(1).toInt(); reply(ok) }
                    3 -> reply(ok, checksum(requireNotNull(current).type))
                    4 -> {
                        // An update that resumes at the end of an object executes it once more.
                        current?.let { done ->
                            assertEquals("An object must be whole when it is executed", done.size, done.data.size())
                            committed.getValue(done.type).write(done.data.toByteArray()); current = null
                        }
                        reply(ok)
                    }
                    SELECT -> if (silentSelect) stalled = true
                        else reply(ok, int(if (value[1].toInt() == 1) 512 else 4_096), checksum(value[1].toInt()))
                }
            }
        }
    }
    private fun checksum(type: Int): ByteArray {
        val size = committed.getValue(type).size() + (current?.takeIf { it.type == type }?.data?.size() ?: 0)
        return int(size) + int(checksums.getValue(type).value.toInt())
    }
    private fun int(value: Int) = ByteBuffer.allocate(4).order(ByteOrder.LITTLE_ENDIAN).putInt(value).array()
    override fun close() = Unit
}

/** The production transfer engine with the pinned, signed image. */
class R1FirmwareInstallTest {
    private lateinit var init: ByteArray
    private lateinit var image: ByteArray

    @Before fun pinnedImage() {
        val initPath = System.getenv("EVEN_TEST_R1_INIT"); val imagePath = System.getenv("EVEN_TEST_R1_APPLICATION")
        assumeTrue("Private pinned R1 fixtures not configured", !initPath.isNullOrBlank() && !imagePath.isNullOrBlank())
        init = File(requireNotNull(initPath)).readBytes(); image = File(requireNotNull(imagePath)).readBytes()
    }

    private suspend fun EvenRealities.discover() {
        startScan()
        withTimeout(5_000) { snapshot.first { state -> state.devices.size == 2 } }
    }
    private suspend fun EvenRealities.connectRing(ring: DfuRing) {
        connect(DeviceRole.R1, "r1")
        withTimeout(5_000) { snapshot.first { state -> state.links.any { it.role == DeviceRole.R1 && it.phase !in setOf(LinkPhase.IDLE, LinkPhase.CONNECTING) } } }
        assertTrue(ring.open("r1"))
    }
    private fun EvenRealities.update(peer: String = "") = startR1FirmwareUpdate(peer, VERSION, init, image)
    /** The session shows the failure where the app reads errors, and logs it. */
    private suspend fun EvenRealities.reported(code: String, label: String) = withTimeout(5_000) {
        val state = snapshot.first { it.error?.startsWith("$code: ") == true }
        assertEquals(state.error, state.links.first { it.role == DeviceRole.R1 }.error)
        sessionDiagnostics.first { entries -> entries.any { it.label == label && it.role == DeviceRole.R1 } }
    }
    private suspend fun EvenRealities.finished() = withTimeout(60_000) { r1FirmwareStatus.first { it.stage in setOf("Complete", "Failed", "Cancelled") } }
    private fun EvenRealities.refusal(peer: String = "") = assertThrows(GattOperationException::class.java) { update(peer) }.code

    @Test fun installsTheSignedImageAfterReleasingTheSessionLink() = runBlocking {
        val ring = DfuRing(image.size)
        EvenRealities(ring).use { sdk ->
            sdk.discover(); sdk.connectRing(ring)
            sdk.update()
            val status = sdk.finished()
            assertEquals(status.error, "Complete", status.stage)
            assertNull(status.error); assertNull(status.errorCode)
            val progress = requireNotNull(status.progress)
            assertEquals(image.size.toUInt(), progress.offset)
            assertEquals(image.size.toUInt(), progress.total)
            assertEquals(listOf("session:r1", "disconnect:r1", "firmware:r1", "subscribe:$BUTTONLESS", "enter",
                "firmware:r1", "subscribe:$CONTROL", "disconnect:r1"), ring.events.toList())
            assertEquals(listOf(FirmwareProfile.R1_DFU_BUTTONLESS, FirmwareProfile.R1_DFU_BOOTLOADER), ring.profiles.toList())
            assertArrayEquals(byteArrayOf(1), ring.entered.single())
            assertArrayEquals(init, ring.init); assertArrayEquals(image, ring.image)
            assertEquals(listOf(SET_PRN, SELECT, 1, 3, 4, SET_PRN, SELECT), ring.controls.take(7).map { it[0].toInt() })
            assertEquals(listOf(0, 12), ring.controls.filter { it[0].toInt() == SET_PRN }.map { it[1].toInt() })
            assertTrue(ring.packetSizes.all { it <= 20 })
            assertEquals((init.size + 19) / 20 + image.size.floorDiv(4_096) * 205 + (image.size % 4_096 + 19) / 20, ring.packetSizes.size)
            assertEquals(listOf("R1_DFU_BUTTONLESS"), status.entryEvents.map { it.label })
            assertEquals("R1_DFU_COMPLETE", status.notices.last().label)
            val logged = withTimeout(5_000) { sdk.sessionDiagnostics.first { entries -> entries.any { it.label == "R1_DFU_COMPLETE" } } }
            assertEquals(listOf("R1_DFU_RELEASE_SESSION", "DISCONNECTED", "R1_DFU_COMPLETE"),
                logged.map { it.label }.filter { it.startsWith("R1_DFU") || it == "DISCONNECTED" })
            assertNull(sdk.snapshot.value.error)
        }
    }

    @Test fun ringWithoutTheButtonlessServiceIsAlreadyInItsBootloader() = runBlocking {
        val missingService = { attempt: Int -> if (attempt == 1) GattOperationException("service_not_found", "Required service not found: FE59") else null }
        for (ring in listOf(DfuRing(image.size, hasButtonless = false), DfuRing(image.size, refuse = missingService))) launch(Dispatchers.Default) {
            EvenRealities(ring).use { sdk ->
                sdk.discover(); sdk.update()
                val status = sdk.finished()
                assertEquals(status.error, "Complete", status.stage)
                assertEquals(listOf(FirmwareProfile.R1_DFU_BUTTONLESS, FirmwareProfile.R1_DFU_BOOTLOADER), ring.profiles.toList())
                assertTrue(ring.entered.isEmpty())
                assertEquals(listOf("R1_DFU_BOOTLOADER_MODE"), status.entryEvents.map { it.label })
                assertArrayEquals(image, ring.image)
            }
        }
    }

    @Test fun ringWithoutEitherFirmwareProfileFailsAfterBothAttempts() = runBlocking {
        val ring = DfuRing(image.size, refuse = { GattOperationException("service_not_found", "DFU service missing") })
        EvenRealities(ring).use { sdk ->
            sdk.discover(); sdk.update()
            val status = sdk.finished()
            assertEquals("Failed", status.stage)
            assertTrue(status.error, status.error!!.contains("DFU service missing"))
            assertEquals(listOf(FirmwareProfile.R1_DFU_BUTTONLESS, FirmwareProfile.R1_DFU_BOOTLOADER), ring.profiles.toList())
            assertTrue(ring.controls.isEmpty())
        }
    }

    @Test fun ringThatKeepsItsLinkIsDisconnectedAndUpdated() = runBlocking {
        val ring = DfuRing(image.size, staysConnected = true)
        EvenRealities(ring).use { sdk ->
            sdk.discover(); sdk.update()
            val status = sdk.finished()
            assertEquals(status.error, "Complete", status.stage)
            assertEquals(listOf("R1_DFU_BUTTONLESS", "R1_DFU_BUTTONLESS_NO_DISCONNECT"), status.entryEvents.map { it.label })
            assertEquals(listOf("enter", "disconnect:r1", "firmware:r1"), ring.events.dropWhile { it != "enter" }.take(3))
            assertArrayEquals(image, ring.image)
        }
    }

    @Test fun missingSelectReplyFailsAtTheResponseLimit() = runBlocking {
        val ring = DfuRing(image.size, silentSelect = true)
        val updater = R1FirmwareUpdater(ring, {})
        try {
            updater.start("r1", VERSION, init, image, true)
            val status = withTimeout(20_000) { updater.status.first { it.stage in setOf("Complete", "Failed") } }
            assertEquals("Failed", status.stage); assertEquals("r1_dfu_timeout", status.errorCode)
            assertEquals(listOf(SET_PRN, SELECT), ring.controls.map { it[0].toInt() })
            assertTrue(ring.packetSizes.isEmpty()); assertFalse(ring.open("r1"))
        } finally { updater.close() }
    }

    @Test fun refusedPairingTellsThePersonWhatToDo() = runBlocking {
        for (status in listOf(5, 15)) {
            val ring = DfuRing(image.size, refuse = { GattOperationException("subscribe_failed", bleStatusMessage("Subscribe failed", status)) })
            EvenRealities(ring).use { sdk ->
                sdk.discover(); sdk.update()
                val failed = sdk.finished()
                assertEquals("Failed", failed.stage); assertEquals("ble_auth_required", failed.errorCode)
                assertTrue(failed.error, failed.error!!.contains("Pair or bond this device in Android Bluetooth settings"))
                assertEquals(1, ring.profiles.size); assertTrue(ring.controls.isEmpty())
            }
        }
    }

    @Test fun connectionThatCannotCarryAnUpdateIsClosedWithoutWriting() = runBlocking {
        val ring = DfuRing(image.size, dfuSupported = false)
        EvenRealities(ring).use { sdk ->
            sdk.discover(); sdk.update()
            val status = sdk.finished()
            assertEquals("Failed", status.stage); assertEquals("r1_dfu_unsupported", status.errorCode)
            assertEquals(1, ring.profiles.size); assertFalse(ring.open("r1"))
            assertTrue(ring.entered.isEmpty()); assertTrue(ring.controls.isEmpty())
        }
    }

    @Test fun refusedTargetsKeepTheRingConnected() = runBlocking {
        val ring = DfuRing(image.size)
        EvenRealities(ring).use { sdk ->
            assertEquals("device_not_found", sdk.refusal())
            sdk.reported("device_not_found", "R1_DFU_REJECTED")
            sdk.discover(); sdk.connectRing(ring)
            assertEquals("device_not_found", sdk.refusal("AA:BB:CC:DD:EE:FF"))
            withTimeout(5_000) { sdk.r1FirmwareStatus.first { it.stage == "Failed" && it.errorCode == "device_not_found" } }
            assertEquals("wrong_device_role", sdk.refusal("left"))
            assertTrue(ring.open("r1")); assertTrue(ring.profiles.isEmpty()); assertFalse("disconnect:r1" in ring.events)
            sdk.close()
            assertEquals("transport_disposed", sdk.refusal())
        }
        val physical = DfuRing(image.size, executesFirmware = false)
        EvenRealities(physical).use { sdk ->
            sdk.discover(); sdk.connectRing(physical)
            assertEquals("r1_image_unavailable", sdk.refusal())
            assertTrue(physical.open("r1")); assertTrue(physical.profiles.isEmpty()); assertFalse("disconnect:r1" in physical.events)
        }
    }

    @Test fun damagedImageAndRefusedReleaseNeverReachTheFirmwareLink() = runBlocking {
        val ring = DfuRing(image.size)
        EvenRealities(ring).use { sdk ->
            sdk.discover(); sdk.connectRing(ring)
            val damaged = image.copyOf().also { it[it.lastIndex] = (it.last().toInt() xor 0xff).toByte() }
            sdk.startR1FirmwareUpdate("", VERSION, init, damaged)
            assertEquals("r1_pin_mismatch", sdk.finished().errorCode)
            sdk.reported("r1_pin_mismatch", "R1_DFU_FAILED")
            assertTrue(ring.open("r1"))
            sdk.clearFirmwareState()
            withTimeout(5_000) { sdk.r1FirmwareStatus.first { it == R1UpdateStatus() } }
        }
        val busy = DfuRing(image.size)
        EvenRealities(busy).use { sdk ->
            sdk.discover(); sdk.connectRing(busy)
            busy.refuseRelease = true
            sdk.update()
            val status = sdk.finished()
            assertEquals("session_release_failed", status.errorCode)
            assertEquals("Could not release the session r1 link: The link is stuck", status.error)
            sdk.reported("session_release_failed", "R1_DFU_REJECTED")
            assertTrue(busy.profiles.isEmpty())
            busy.refuseRelease = false
        }
        val stuck = DfuRing(image.size)
        val updater = R1FirmwareUpdater(stuck, { error("The link is stuck") })
        try {
            updater.start("r1", VERSION, init, image, true)
            val status = withTimeout(5_000) { updater.status.first { it.stage == "Failed" } }
            assertEquals("session_release_failed", status.errorCode); assertEquals("Could not release the session r1 link: The link is stuck", status.error)
            assertTrue(stuck.profiles.isEmpty())
            updater.beginReset()?.join()
            assertEquals(R1UpdateStatus(), updater.status.value)
        } finally { updater.close() }
    }

    @Test fun lensTrafficAndASecondStartLeaveARunningUpdateAlone() = runBlocking {
        val ring = DfuRing(image.size); val hold = CompletableDeferred<Unit>(); ring.hold = hold
        EvenRealities(ring).use { sdk ->
            sdk.discover()
            sdk.connect(DeviceRole.G2_LEFT, "left")
            withTimeout(5_000) { sdk.snapshot.first { state -> state.links.any { it.role == DeviceRole.G2_LEFT && it.phase == LinkPhase.READY } } }
            sdk.update()
            withTimeout(30_000) { ring.halfway.await() }
            assertEquals("r1_dfu_busy", sdk.refusal())
            sdk.reported("r1_dfu_busy", "R1_DFU_REJECTED")
            sdk.sendRawConfirmed(DeviceRole.G2_LEFT, "00002760-08c2-11e1-9073-0e8ac72e5401", byteArrayOf(1))
            sdk.disconnect(DeviceRole.R1); sdk.disconnect(DeviceRole.G2_LEFT); sdk.evenAiSnapshot()
            hold.complete(Unit)
            val status = sdk.finished()
            assertEquals(status.error, "Complete", status.stage)
            assertArrayEquals(image, ring.image); assertEquals(2, ring.profiles.size)
        }
    }

    @Test fun resetEndsBothRunningTransfers() = runBlocking {
        val bundlePath = System.getenv("EVEN_TEST_G2_BUNDLE")
        assumeTrue("Private pinned G2 bundle not configured", !bundlePath.isNullOrBlank())
        val bundle = File(requireNotNull(bundlePath)).readBytes()
        val ring = DfuRing(image.size); val hold = CompletableDeferred<Unit>(); ring.hold = hold
        EvenRealities(ring).use { sdk ->
            sdk.discover()
            sdk.startG2FirmwareInstall(DeviceRole.G2_LEFT, "left", "2.5.1.12", bundle)
            // The lens accepts the first request and never answers it.
            withTimeout(10_000) { ring.lensWrote.await() }
            assertEquals("Begin", withTimeout(5_000) { sdk.snapshot.first { it.g2OtaPhase != null } }.g2OtaPhase)
            sdk.update()
            withTimeout(30_000) { ring.halfway.await() }
            assertEquals("Begin", sdk.snapshot.value.g2OtaPhase); assertEquals("Transfer", sdk.r1FirmwareStatus.value.stage)
            val reset = async(Dispatchers.Default) { sdk.clearFirmwareState() }
            withTimeout(5_000) { sdk.r1FirmwareStatus.first { it == R1UpdateStatus() } }
            hold.complete(Unit)
            withTimeout(5_000) { reset.await() }
            val state = withTimeout(5_000) { sdk.snapshot.first { it.g2OtaPhase == null } }
            assertNull(state.g2OtaError); assertNull(state.g2Installation); assertNull(state.error)
            assertEquals(R1UpdateStatus(), sdk.r1FirmwareStatus.value)
            assertFalse(ring.open("left")); assertFalse(ring.open("r1"))
        }
    }

    @Test fun resetDuringATransferLeavesTheNextUpdateAlone() = runBlocking {
        val ring = DfuRing(image.size); val hold = CompletableDeferred<Unit>(); ring.hold = hold
        EvenRealities(ring).use { sdk ->
            sdk.discover(); sdk.update()
            withTimeout(30_000) { ring.halfway.await() }
            val reset = async(Dispatchers.Default) { sdk.clearFirmwareState() }
            withTimeout(5_000) { sdk.r1FirmwareStatus.first { it.stage == "Idle" } }
            sdk.update()
            assertNotEquals("Idle", withTimeout(5_000) { sdk.r1FirmwareStatus.first { it.stage != "Idle" } }.stage)
            ring.hold = null; hold.complete(Unit)
            withTimeout(5_000) { reset.await() }
            val status = sdk.finished()
            assertEquals(status.error, "Complete", status.stage)
            assertArrayEquals(image, ring.image.takeLast(image.size).toByteArray())
        }
    }
}
