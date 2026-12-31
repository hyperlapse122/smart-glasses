package dev.h82.evenrealities

import dev.h82.evenrealities.bindings.DeviceRole
import dev.h82.evenrealities.bindings.LinkPhase
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.first
import org.junit.Assert.*
import org.junit.Test
import java.util.UUID

class AndroidBleGattTransportTest {
    private suspend fun connectSession(role: DeviceRole, name: String, vararg extra: BleGattAddress): Triple<Fixture, EvenRealities, FakeGatt> {
        val fixture = Fixture()
        val sdk = EvenRealities(fixture.transport)
        sdk.startScan()
        withTimeout(5000) { while (fixture.platform.scans.isEmpty()) delay(1) }
        fixture.platform.scans.single().events.discovered(G2, name, -40)
        withTimeout(5000) { sdk.snapshot.first { state -> state.devices.any { it.role == role } } }
        sdk.connect(role, G2)
        withTimeout(5000) { while (fixture.platform.connections.isEmpty()) delay(1) }
        val gatt = fixture.platform.connections.single()
        gatt.peerName = name; extra.forEach(gatt::add); gatt.finishSetup()
        withTimeout(5000) { while (gatt.subscribeCalls.isEmpty()) delay(1) }
        return Triple(fixture, sdk, gatt)
    }
    private suspend fun readyLeftSession(): Triple<Fixture, EvenRealities, FakeGatt> {
        val (fixture, sdk, gatt) = connectSession(DeviceRole.G2_LEFT, "Even G2_S21_L_0201", RAW_NOTIFY)
        gatt.events.subscribed(G2_NOTIFY, 0)
        withTimeout(5000) { while (gatt.subscribeCalls.size < 2) delay(1) }
        gatt.events.subscribed(RAW_NOTIFY, 0)
        withTimeout(5000) { sdk.snapshot.first { state -> state.links.any { it.role == DeviceRole.G2_LEFT && it.phase == LinkPhase.READY } } }
        return Triple(fixture, sdk, gatt)
    }
    @Test fun rightSessionOwnsOneSubscriptionAndPublishesInventoryUntilDisconnect() = runBlocking {
        val (_, sdk, gatt) = connectSession(DeviceRole.G2_RIGHT, "Even G2_S21_R_0201", RAW_NOTIFY)
        sdk.use {
            fun link() = sdk.snapshot.value.links.first { it.role == DeviceRole.G2_RIGHT }
            assertEquals(listOf(G2_NOTIFY), gatt.subscribeCalls)
            assertEquals(listOf(247), gatt.mtuRequests)
            gatt.events.subscribed(G2_NOTIFY, 0)
            withTimeout(5000) { sdk.snapshot.first { state -> state.links.any { it.role == DeviceRole.G2_RIGHT && it.mtu == 247.toUShort() } } }
            val inventory = withTimeout(5000) { sdk.discoveredGatt.first { DeviceRole.G2_RIGHT in it } }.getValue(DeviceRole.G2_RIGHT)
            assertEquals(setOf(G2_NOTIFY.characteristic, G2_WRITE.characteristic), inventory[G2_WRITE.service])
            assertEquals(setOf(RAW_NOTIFY.characteristic), inventory[RAW_NOTIFY.service])

            // Two observers share the session's one subscription. Losing an observer does not end it.
            val payload = byteArrayOf(0, 0x80.toByte(), 0xff.toByte())
            suspend fun received(block: () -> Unit): ByteArray {
                val next = async(start = CoroutineStart.UNDISPATCHED) { withTimeout(5000) { sdk.traffic.first { it.direction == "rx" } } }
                block()
                return next.await().data
            }
            val leaving = async(start = CoroutineStart.UNDISPATCHED) { sdk.traffic.first { it.direction == "rx" } }
            assertArrayEquals(payload, received { gatt.events.notification(G2_NOTIFY, payload) })
            assertArrayEquals(payload, leaving.await().data)
            assertArrayEquals(byteArrayOf(7), received { gatt.events.notification(G2_NOTIFY, byteArrayOf(7)) })
            assertEquals(listOf(G2_NOTIFY), gatt.subscribeCalls)
            assertTrue(gatt.disabledNotifications.isEmpty())

            sdk.disconnect(DeviceRole.G2_RIGHT)
            withTimeout(5000) { sdk.discoveredGatt.first { it.isEmpty() } }
            withTimeout(5000) { sdk.snapshot.first { link().phase == LinkPhase.IDLE } }
            val stale = async(start = CoroutineStart.UNDISPATCHED) { withTimeoutOrNull(200) { sdk.traffic.first { it.direction == "rx" } } }
            gatt.events.notification(G2_NOTIFY, byteArrayOf(9))
            assertNull(stale.await())
            assertEquals(1, gatt.disconnects); assertEquals(1, gatt.closes)
        }
    }
    @Test fun sessionSerializesBothWriteModesAndRejectsOverflowBeforeGatt() = runBlocking {
        val (_, sdk, gatt) = readyLeftSession()
        sdk.use {
            val generation = sdk.snapshot.value.links.first { it.role == DeviceRole.G2_LEFT }.generation
            val accepted = (0 until 33).map { index ->
                async(start = CoroutineStart.UNDISPATCHED) { sdk.sendRawConfirmed(DeviceRole.G2_LEFT, generation, G2_WRITE.uuid, byteArrayOf(index.toByte()), index % 2 == 0) }
            }
            sdk.evenAiSnapshot()
            val overflow = runCatching { sdk.sendRawConfirmed(DeviceRole.G2_LEFT, generation, G2_WRITE.uuid, byteArrayOf(99)) }.exceptionOrNull()
            assertEquals("queue_overflow", (overflow as? GattOperationException)?.code)
            assertTrue((overflow as GattOperationException).retryable)
            assertEquals(1, gatt.writes.size)
            for (index in accepted.indices) {
                withTimeout(5000) { while (gatt.writes.size <= index) delay(1) }
                assertArrayEquals(byteArrayOf(index.toByte()), gatt.writes[index].value)
                assertEquals(index % 2 == 0, gatt.writes[index].withResponse)
                gatt.events.wrote(G2_WRITE, 0); accepted[index].await()
            }
            assertEquals(33, gatt.writes.size)
            assertEquals(LinkPhase.READY, sdk.snapshot.value.links.first { it.role == DeviceRole.G2_LEFT }.phase)
        }
    }
    @Test fun sessionWriteTimeoutFailsActiveAndQueuedAndFencesBothNotifications() = runBlocking {
        val (fixture, sdk, gatt) = readyLeftSession()
        sdk.use {
            val generation = sdk.snapshot.value.links.first { it.role == DeviceRole.G2_LEFT }.generation
            val first = async(start = CoroutineStart.UNDISPATCHED) { runCatching { sdk.sendRawConfirmed(DeviceRole.G2_LEFT, generation, G2_WRITE.uuid, byteArrayOf(1)) } }
            withTimeout(5000) { while (gatt.writes.isEmpty()) delay(1) }
            val second = async(start = CoroutineStart.UNDISPATCHED) { runCatching { sdk.sendRawConfirmed(DeviceRole.G2_LEFT, generation, G2_WRITE.uuid, byteArrayOf(2)) } }
            sdk.evenAiSnapshot()
            val notifications = async(start = CoroutineStart.UNDISPATCHED) { withTimeoutOrNull(200) { sdk.traffic.first { it.direction == "rx" } } }
            fixture.platform.advance(15_000)
            assertEquals("write_timeout", (first.await().exceptionOrNull() as? GattOperationException)?.code)
            assertEquals("write_timeout", (second.await().exceptionOrNull() as? GattOperationException)?.code)
            assertTrue((first.await().exceptionOrNull() as GattOperationException).retryable)
            assertEquals(1, gatt.disconnects); assertEquals(1, gatt.closes)
            withTimeout(5000) { sdk.snapshot.first { state -> state.links.any { it.role == DeviceRole.G2_LEFT && it.phase == LinkPhase.FAILED } } }
            gatt.events.notification(G2_NOTIFY, byteArrayOf(1)); gatt.events.notification(RAW_NOTIFY, byteArrayOf(2))
            assertNull(notifications.await()); assertEquals(1, gatt.writes.size)
        }
    }
    @Test fun sessionWriteFailureKeepsLinkReadyAndSendsNextQueuedWrite() = runBlocking {
        val (_, sdk, gatt) = readyLeftSession()
        sdk.use {
            val generation = sdk.snapshot.value.links.first { it.role == DeviceRole.G2_LEFT }.generation
            val first = async(start = CoroutineStart.UNDISPATCHED) { runCatching { sdk.sendRawConfirmed(DeviceRole.G2_LEFT, generation, G2_WRITE.uuid, byteArrayOf(1), true) } }
            withTimeout(5000) { while (gatt.writes.isEmpty()) delay(1) }
            val second = async(start = CoroutineStart.UNDISPATCHED) { sdk.sendRawConfirmed(DeviceRole.G2_LEFT, generation, G2_WRITE.uuid, byteArrayOf(2), false) }
            sdk.evenAiSnapshot()
            gatt.events.wrote(G2_WRITE, 3)
            assertEquals("write_failed", (first.await().exceptionOrNull() as? GattOperationException)?.code)
            withTimeout(5000) { while (gatt.writes.size < 2) delay(1) }
            assertArrayEquals(byteArrayOf(2), gatt.writes[1].value)
            gatt.events.wrote(G2_WRITE, 0); second.await()
            assertEquals(LinkPhase.READY, sdk.snapshot.value.links.first { it.role == DeviceRole.G2_LEFT }.phase)
            assertEquals(0, gatt.closes)
        }
    }
    @Test fun automaticSubscriptionFailuresFailSessionAndFenceLateData() = runBlocking {
        for (startFailure in listOf(true, false)) {
            val fixture = Fixture(); val sdk = EvenRealities(fixture.transport)
            sdk.use {
                sdk.startScan(); withTimeout(5000) { while (fixture.platform.scans.isEmpty()) delay(1) }
                fixture.platform.scans.single().events.discovered(G2, "Even G2_S21_L_0201", -40)
                withTimeout(5000) { sdk.snapshot.first { state -> state.devices.any { it.role == DeviceRole.G2_LEFT } } }
                sdk.connect(DeviceRole.G2_LEFT, G2)
                withTimeout(5000) { while (fixture.platform.connections.isEmpty()) delay(1) }
                val gatt = fixture.platform.connections.single()
                gatt.peerName = "Even G2_S21_L_0201"; gatt.add(RAW_NOTIFY)
                if (startFailure) gatt.subscriptionError = "Subscribe could not start"
                gatt.finishSetup()
                withTimeout(5000) { while (gatt.subscribeCalls.isEmpty()) delay(1) }
                if (!startFailure) gatt.events.subscribed(G2_NOTIFY, 3)
                withTimeout(5000) { sdk.snapshot.first { state -> state.links.any { it.role == DeviceRole.G2_LEFT && it.phase == LinkPhase.FAILED } } }
                assertEquals(1, gatt.subscribeCalls.size); assertEquals(1, gatt.closes)
                val stale = async(start = CoroutineStart.UNDISPATCHED) { withTimeoutOrNull(200) { sdk.traffic.first { it.direction == "rx" } } }
                gatt.events.subscribed(G2_NOTIFY, 0); gatt.events.notification(G2_NOTIFY, byteArrayOf(1)); gatt.events.notification(RAW_NOTIFY, byteArrayOf(2))
                assertNull(stale.await())
            }
        }
    }
    @Test fun modernScanChecksBothPermissionsAndRechecksOnRetry() {
        val f = Fixture()
        f.platform.denied.add(SCAN_PERMISSION)
        f.transport.startScan(f.listener)
        assertEquals(listOf("Bluetooth permission denied: BLUETOOTH_SCAN"), f.listener.failures)
        assertTrue(f.platform.scans.isEmpty())

        f.platform.denied.clear()
        f.platform.denied.add(CONNECT_PERMISSION)
        f.transport.startScan(f.listener)
        f.transport.connect(G2, 1u, f.listener)
        assertEquals("Bluetooth permission denied: BLUETOOTH_CONNECT", f.listener.failures.last())
        assertEquals("Bluetooth permission denied: BLUETOOTH_CONNECT", f.listener.disconnects.single().error)
        assertTrue(f.platform.scans.isEmpty())
        assertTrue(f.platform.connections.isEmpty())

        f.platform.denied.clear()
        f.transport.startScan(f.listener)
        assertEquals(1, f.platform.scans.size)
        f.transport.connect(G2, 2u, f.listener)
        assertEquals(1, f.platform.connections.size)
    }

    @Test fun legacyScanRequiresLocationWhileDirectConnectionDoesNot() {
        val f = Fixture()
        f.platform.apiLevel = 30
        f.platform.denied.add(LOCATION_PERMISSION)
        f.transport.startScan(f.listener)
        assertEquals(listOf("Bluetooth permission denied: ACCESS_FINE_LOCATION"), f.listener.failures)
        assertTrue(f.platform.scans.isEmpty())
        f.transport.connect(G2, 1u, f.listener)
        assertEquals(1, f.platform.connections.size)

        f.platform.denied.clear()
        f.transport.startScan(f.listener)
        assertEquals(1, f.platform.scans.size)
    }

    @Test fun permissionProbeExceptionAndUnavailableOrOffAdapterPreventNativeCalls() {
        for ((state, message) in listOf(false to "Bluetooth is off", null to "Bluetooth is unavailable")) {
            val f = Fixture()
            f.platform.enabled = state
            f.transport.startScan(f.listener)
            f.transport.connect(G2, 1u, f.listener)
            assertEquals(message, f.listener.failures.single())
            assertEquals(message, f.listener.disconnects.single().error)
            assertTrue(f.platform.scans.isEmpty())
            assertTrue(f.platform.connections.isEmpty())
        }

        val f = Fixture()
        f.platform.throwPermission = true
        f.transport.startScan(f.listener)
        f.transport.connect(G2, 1u, f.listener)
        assertEquals("Bluetooth permission denied", f.listener.failures.single())
        assertEquals("Bluetooth permission denied", f.listener.disconnects.single().error)
        assertTrue(f.platform.scans.isEmpty())
        assertTrue(f.platform.connections.isEmpty())
    }

    @Test fun adapterProbeExceptionsPreventNativeCallsAndAllowRetry() {
        val cases = listOf(
            SecurityException("adapter permission revoked") to "Bluetooth permission denied",
            IllegalStateException("adapter service stopped") to "Bluetooth is unavailable",
        )
        for ((exception, message) in cases) {
            val f = Fixture()
            f.platform.adapterProbeError = exception
            f.transport.startScan(f.listener)
            f.transport.connect(G2, 1u, f.listener)
            assertEquals(listOf(message), f.listener.failures)
            assertEquals(listOf(Disconnect(G2, 1u, message)), f.listener.disconnects)
            assertTrue(f.platform.scans.isEmpty())
            assertTrue(f.platform.connections.isEmpty())

            f.platform.adapterProbeError = null
            f.transport.startScan(f.listener)
            f.ready(G2, 2u)
            assertEquals(1, f.platform.scans.size)
            assertEquals(listOf(Triple(G2, 2uL, 247)), f.listener.ready)
        }
    }

    @Test fun scanOwnsOneCallbackAndFencesResultsAfterStopAndRestart() {
        val f = Fixture()
        val competing = RecordingListener()
        f.transport.startScan(f.listener)
        val first = f.platform.scans.single()
        f.transport.startScan(competing)
        assertEquals(listOf("Bluetooth scan is already running"), competing.failures)
        assertSame(first, f.platform.scans.single())

        first.events.discovered(G2.lowercase(), "Even G2_PAIR_R", -40)
        first.events.discovered(G2, "Even G2_PAIR_R", -41)
        first.events.discovered(R1, "   ", -41)
        first.events.discovered("arbitrary-id", "Even G2_PAIR_L", -41)
        assertEquals(listOf(Triple(G2, "Even G2_PAIR_R", -40)), f.listener.discoveries)
        assertEquals(listOf(G2 to G2), f.listener.addresses)

        f.transport.stopScan()
        assertEquals(1, first.stops)
        f.transport.startScan(competing)
        val second = f.platform.scans.last()
        first.events.discovered(R1, "B210_RING_DEMO", -50)
        first.events.failed("stale error")
        assertEquals(1, f.listener.discoveries.size)
        assertEquals(0, second.stops)
        second.events.discovered(R1, "B210_RING_DEMO", -50)
        assertEquals(listOf(Triple(R1, "B210_RING_DEMO", -50)), competing.discoveries)
    }

    @Test fun cancelledRestartLeavesNoScanAndFencesLateResults() {
        val f = Fixture()
        f.transport.startScan(f.listener)
        val first = f.platform.scans.single()
        f.transport.stopScan()
        f.platform.onScanStart = { events ->
            f.transport.stopScan()
            events.discovered(G2, "Even G2_PAIR_R", -40)
        }
        f.transport.startScan(f.listener)
        val cancelled = f.platform.scans.last()
        assertEquals(listOf(1, 1), listOf(first.stops, cancelled.stops))
        cancelled.events.discovered(G2, "Even G2_PAIR_R", -40)
        first.events.discovered(G2, "Even G2_PAIR_R", -40)
        assertTrue(f.listener.discoveries.isEmpty())

        f.platform.onScanStart = null
        f.platform.scanStopError = IllegalStateException("adapter turned off")
        f.transport.startScan(f.listener)
        val failingStop = f.platform.scans.last()
        f.transport.stopScan()
        failingStop.events.discovered(G2, "Even G2_PAIR_R", -40)
        assertTrue(f.listener.discoveries.isEmpty())
        f.platform.scanStopError = null
        f.transport.startScan(f.listener)
        f.platform.scans.last().events.discovered(G2, "Even G2_PAIR_R", -40)
        assertEquals(1, f.listener.discoveries.size)
    }

    @Test fun scanErrorsStopOwnedScanAndAllowRestart() {
        val f = Fixture()
        f.platform.scanStartError = IllegalStateException("scanner rejected")
        f.transport.startScan(f.listener)
        assertEquals(listOf("scanner rejected"), f.listener.failures)

        f.platform.scanStartError = null
        f.transport.startScan(f.listener)
        val scan = f.platform.scans.single()
        scan.events.failed("Bluetooth scan failed (4)")
        scan.events.failed("late error")
        scan.events.discovered(G2, "Even G2_PAIR_R", -40)
        assertEquals(listOf("scanner rejected", "Bluetooth scan failed (4)"), f.listener.failures)
        assertEquals(1, scan.stops)
        assertTrue(f.listener.discoveries.isEmpty())
        f.transport.startScan(f.listener)
        assertEquals(2, f.platform.scans.size)
    }

    @Test fun inlineScanFailureRetainsOwnershipUntilNativeStop() {
        val f = Fixture()
        val competing = RecordingListener()
        f.platform.onScanStart = { events ->
            events.failed("inline scan failure")
            f.transport.startScan(competing)
            events.discovered(G2, "Even G2_PAIR_R", -40)
        }

        f.transport.startScan(f.listener)
        assertEquals(listOf("Bluetooth scan is already running"), competing.failures)
        assertEquals(listOf("inline scan failure"), f.listener.failures)
        assertEquals(1, f.platform.scans.single().stops)
        assertTrue(f.listener.discoveries.isEmpty())

        f.platform.onScanStart = null
        f.transport.startScan(competing)
        assertEquals(2, f.platform.scans.size)
    }

    @Test fun normalizesMacAddressesAndRejectsOpaquePeerIds() {
        val f = Fixture()
        f.transport.connect("6F1A2B3C-4D5E-4F60-9A8B-0C1D2E3F4A5B", 1u, f.listener)
        assertEquals("Bluetooth device address is invalid", f.listener.disconnects.single().error)
        assertTrue(f.platform.connections.isEmpty())

        f.transport.connect(G2.lowercase(), 2u, f.listener)
        assertEquals(G2, f.platform.connections.single().address)
    }

    @Test fun timesOutConnectionOrDiscoveryAndFencesItsCallbacks() {
        for (connected in listOf(false, true)) {
            val f = Fixture()
            val attempt = f.connect()
            if (connected) attempt.events.connected()
            f.platform.advance(11_999)
            assertTrue(f.listener.disconnects.isEmpty())
            f.platform.advance(1)
            assertEquals("GATT connection or service discovery timed out", f.listener.disconnects.single().error)
            assertEquals(1, attempt.disconnects)
            assertEquals(1, attempt.closes)

            attempt.events.connected()
            attempt.events.servicesDiscovered(0)
            attempt.events.mtuChanged(247, 0)
            assertTrue(f.listener.ready.isEmpty())
            assertTrue(attempt.mtuRequests.isEmpty())
        }
    }

    @Test fun closesFailedConnectionAndDiscoveryWithoutReportingReady() {
        val f = Fixture()
        f.platform.connectStartError = SecurityException("revoked")
        f.transport.connect(G2, 1u, f.listener)
        assertEquals("Bluetooth permission denied", f.listener.disconnects.single().error)
        assertTrue(f.platform.connections.isEmpty())
        f.platform.connectStartError = null

        val failedConnection = f.connect(generation = 2u)
        failedConnection.events.disconnected("GATT connection failed (133)")
        failedConnection.events.disconnected("duplicate")
        val rejected = f.connect(generation = 3u)
        rejected.discoverStarted = false
        rejected.events.connected()
        val discoveryError = f.connect(generation = 4u)
        discoveryError.events.connected()
        discoveryError.events.servicesDiscovered(129)
        assertEquals(listOf("Bluetooth permission denied", "GATT connection failed (133)", "Service discovery failed to start", "Service discovery failed (129)"),
            f.listener.disconnects.map { it.error })
        assertTrue(f.listener.ready.isEmpty())
        assertEquals(listOf(1, 1, 1), f.platform.connections.map { it.closes })
        assertTrue(f.platform.connections.all { it.mtuRequests.isEmpty() })
    }

    @Test fun disconnectBeforeOrDuringDiscoveryPreventsLateReadiness() {
        for (discoveryStarted in listOf(false, true)) {
            val f = Fixture()
            val old = f.connect()
            if (discoveryStarted) old.events.connected()
            f.transport.disconnect(G2)
            f.transport.disconnect(G2)
            old.finishSetup()
            assertEquals(if (discoveryStarted) 1 else 0, old.discoveryCalls)
            assertEquals(1, old.disconnects)
            assertEquals(1, old.closes)
            assertEquals(Disconnect(G2, 1u, null), f.listener.disconnects.single())
            assertTrue(old.mtuRequests.isEmpty())
            assertTrue(f.listener.ready.isEmpty())
        }
    }

    @Test fun inlineConnectCallbacksDiscoverAfterAttachmentOrCloseTheRetiredHandle() {
        val f = Fixture()
        f.platform.onConnect = { it.events.connected() }
        val early = f.connect()
        early.events.servicesDiscovered(0)
        early.events.mtuChanged(185, 0)
        assertEquals(1, early.discoveryCalls)
        assertEquals(Triple(G2, 1uL, 185), f.listener.ready.single())

        f.platform.onConnect = { it.events.disconnected(null) }
        val ended = f.connect(generation = 2u)
        ended.events.connected()
        f.platform.advance(12_000)
        assertEquals(0, ended.discoveryCalls)
        assertEquals(1, ended.closes)
        assertEquals(Disconnect(G2, 2u, "Device disconnected"), f.listener.disconnects.last())
        assertEquals(2, f.listener.disconnects.size)
        assertEquals(1, f.listener.ready.size)
    }

    @Test fun disconnectFailureClosesHandleAndFencesCallbacksAcrossMacCasing() {
        val f = Fixture()
        val old = f.ready(id = G2.lowercase())
        val errors = mutableListOf<String?>()
        f.transport.read(G2, NAME.uuid) { _, e -> errors.add(e?.code) }
        old.disconnectError = SecurityException("revoked")
        f.transport.disconnect(G2)
        assertEquals(Disconnect(G2.lowercase(), 1u, "GATT disconnect failed: Bluetooth permission denied"), f.listener.disconnects.single())
        assertEquals(listOf("disconnected"), errors)
        assertEquals(1, old.closes)

        val next = f.ready(generation = 2u)
        f.transport.read(G2.lowercase(), NAME.uuid) { _, e -> errors.add(e?.code) }
        old.events.disconnected("late")
        old.events.read(NAME, byteArrayOf(1), 0)
        assertEquals(1, f.listener.disconnects.size)
        assertEquals(listOf("disconnected"), errors)
        next.events.read(NAME, byteArrayOf(2), 0)
        assertEquals(listOf("disconnected", null), errors)
    }

    @Test fun remoteDropDuringSetupOrAfterReadyIsReportedOnceAndReconnects() {
        for (ready in listOf(false, true)) {
            val f = Fixture()
            val old = f.connect()
            old.events.connected()
            if (ready) {
                old.events.servicesDiscovered(0)
                old.events.mtuChanged(247, 0)
            }
            old.events.disconnected("remote drop")
            old.events.disconnected("duplicate")
            val next = f.ready(generation = 2u)
            old.events.disconnected("old generation")
            old.events.notification(G2_NOTIFY, byteArrayOf(1))
            assertEquals(Disconnect(G2, 1u, "remote drop"), f.listener.disconnects.single())
            assertEquals(1, old.closes)
            assertEquals(0, next.closes)
            assertEquals(2uL, f.listener.ready.last().second)
            assertTrue(f.listener.notifications.isEmpty())
        }
    }

    @Test fun mtuUsesNegotiatedValueAndOnlyReportsReadyOnce() {
        val f = Fixture()
        val link = f.connect()
        link.events.mtuChanged(185, 0)
        assertNull(f.transport.negotiatedMtu(G2))
        assertTrue(f.listener.ready.isEmpty())
        link.events.connected()
        link.events.servicesDiscovered(0)
        link.events.mtuChanged(185, 0)
        assertEquals(listOf(247), link.mtuRequests)
        assertEquals(Triple(G2, 1uL, 185), f.listener.ready.single())
        link.events.mtuChanged(518, 0)
        link.events.mtuChanged(247, 1)
        assertEquals(185, f.transport.negotiatedMtu(G2))
        link.events.mtuChanged(300, 0)
        assertEquals(300, f.transport.negotiatedMtu(G2))
        assertEquals(1, f.listener.ready.size)
    }

    private fun Fixture.refuseMtu(link: FakeGatt, mode: String) {
        link.mtuStarted = mode != "start rejected"
        link.events.connected()
        link.events.servicesDiscovered(0)
        if (mode == "callback rejected") link.events.mtuChanged(247, 1)
        if (mode == "invalid value") link.events.mtuChanged(22, 0)
        if (mode == "timeout") {
            platform.advance(4_999)
            assertTrue(listener.ready.isEmpty() && listener.disconnects.isEmpty())
            platform.advance(1)
        }
    }

    @Test fun refusedMtuEndsTheLinkWithItsErrorAndAllowsAnother() {
        for ((mode, error) in mapOf(
            "start rejected" to "MTU request could not start",
            "callback rejected" to "MTU request failed (1)",
            "invalid value" to "MTU request returned an invalid value: 22",
            "timeout" to "MTU request timed out",
        )) {
            val f = Fixture()
            val link = f.connect()
            f.refuseMtu(link, mode)
            assertTrue(f.listener.ready.isEmpty())
            assertEquals(listOf(Disconnect(G2, 1u, error)), f.listener.disconnects)
            assertEquals(listOf(1, 1), listOf(link.disconnects, link.closes))
            assertNull(f.transport.discoveredGatt(G2))
            link.events.mtuChanged(247, 0)
            f.platform.advance(20_000)
            assertEquals(1, f.listener.disconnects.size)
            f.ready(generation = 2u)
            assertEquals(Triple(G2, 2uL, 247), f.listener.ready.single())
        }
    }

    @Test fun r1FirmwareLinkKeepsTheDefaultMtuItNeedsAndEnforcesItsPayload() {
        for (mode in listOf("start rejected", "callback rejected", "timeout")) {
            val f = Fixture()
            f.transport.connectFirmware(R1, FirmwareProfile.R1_DFU_BOOTLOADER, 1u, f.listener)
            val link = f.platform.connections.single()
            link.add(DFU_CONTROL); link.add(DFU_PACKET)
            f.refuseMtu(link, mode)
            assertEquals(Triple(R1, 1uL, 23), f.listener.ready.single())
            f.transport.write(R1, DFU_PACKET.uuid, ByteArray(21), false)
            assertEquals("Write exceeds negotiated MTU", f.listener.writes.single().error)
            assertTrue(link.writes.isEmpty())
            f.transport.write(R1, DFU_PACKET.uuid, ByteArray(20), false)
            link.events.wrote(DFU_PACKET, 0)
            assertNull(f.listener.writes.last().error)
            f.platform.advance(20_000)
            assertTrue(f.listener.disconnects.isEmpty())
            if (mode == "timeout") {
                val results = mutableListOf<Pair<Int?, String?>>()
                val complete: (Int?, GattOperationException?) -> Unit = { mtu, error -> results.add(mtu to error?.code) }
                f.transport.requestMtu(R1, 300, complete)
                assertEquals(listOf(null to "busy"), results)
                link.events.mtuChanged(247, 0)
                assertEquals(23, f.transport.negotiatedMtu(R1))
                f.transport.requestMtu(R1, 300, complete)
                link.events.mtuChanged(300, 0)
                assertEquals(300 to null, results.last())
            }
        }
    }

    @Test fun sessionShowsARefusedMtuAndBecomesReadyOnRetry() = runBlocking {
        val fixture = Fixture()
        EvenRealities(fixture.transport).use { sdk ->
            sdk.startScan(); withTimeout(5000) { while (fixture.platform.scans.isEmpty()) delay(1) }
            fixture.platform.scans.single().events.discovered(G2, "Even G2_S21_L_0201", -40)
            withTimeout(5000) { sdk.snapshot.first { state -> state.devices.any { it.role == DeviceRole.G2_LEFT } } }
            suspend fun awaitLeft(phase: LinkPhase) = withTimeout(5000) {
                sdk.snapshot.first { state -> state.links.any { it.role == DeviceRole.G2_LEFT && it.phase == phase } }
            }.links.first { it.role == DeviceRole.G2_LEFT }
            suspend fun gatt(count: Int): FakeGatt {
                withTimeout(5000) { while (fixture.platform.connections.size < count) delay(1) }
                return fixture.platform.connections.last().also { it.peerName = "Even G2_S21_L_0201"; it.add(RAW_NOTIFY) }
            }
            sdk.connect(DeviceRole.G2_LEFT, G2)
            fixture.refuseMtu(gatt(1), "callback rejected")
            val failed = awaitLeft(LinkPhase.FAILED)
            assertEquals("MTU request failed (1)", failed.error)
            assertTrue(sdk.discoveredGatt.value.isEmpty())
            assertTrue(gatt(1).subscribeCalls.isEmpty())

            sdk.retry(DeviceRole.G2_LEFT)
            val next = gatt(2)
            next.finishSetup()
            for (target in listOf(G2_NOTIFY, RAW_NOTIFY)) {
                withTimeout(5000) { while (target !in next.subscribeCalls) delay(1) }
                next.events.subscribed(target, 0)
            }
            val ready = awaitLeft(LinkPhase.READY)
            assertEquals(failed.generation + 1u, ready.generation)
            assertNull(ready.error)
            assertTrue(DeviceRole.G2_LEFT in sdk.discoveredGatt.value)
        }
    }

    @Test fun callerMtuRequestUsesCallbackValueAndUpdatesTheWriteLimit() {
        val f = Fixture()
        val link = f.ready()
        val results = mutableListOf<Pair<Int?, String?>>()
        val complete: (Int?, GattOperationException?) -> Unit = { value, error -> results.add(value to error?.code) }
        for (invalid in listOf(20, 518)) f.transport.requestMtu(G2, invalid, complete)
        assertEquals(List(2) { null to "invalid_mtu" }, results)
        assertEquals(listOf(247), link.mtuRequests)

        f.transport.requestMtu(G2, 300, complete)
        f.transport.requestMtu(G2, 301, complete)
        assertEquals(null to "busy", results.last())
        assertEquals(247, f.transport.negotiatedMtu(G2))
        link.events.mtuChanged(288, 0)
        assertEquals(288 to null, results.last())
        assertEquals(listOf(247, 300), link.mtuRequests)
        assertEquals(1, f.listener.ready.size)
        f.transport.write(G2, G2_WRITE.uuid, ByteArray(286), false)
        assertEquals("Write exceeds negotiated MTU", f.listener.writes.single().error)
        f.transport.write(G2, G2_WRITE.uuid, ByteArray(285), false)
        link.events.wrote(G2_WRITE, 0)
        assertNull(f.listener.writes.last().error)
        assertEquals(285, link.writes.single().value.size)
    }

    @Test fun timedOutMtuRequestKeepsOldMtuAndDrainsLateCallbackBeforeRetry() {
        val f = Fixture()
        val link = f.ready()
        val results = mutableListOf<Pair<Int?, String?>>()
        val complete: (Int?, GattOperationException?) -> Unit = { value, error -> results.add(value to error?.code) }
        f.transport.requestMtu(G2, 300, complete)
        f.platform.advance(4_999)
        assertTrue(results.isEmpty())
        f.platform.advance(1)
        assertEquals(listOf(null to "mtu_timeout"), results)
        f.transport.requestMtu(G2, 301, complete)
        assertEquals(null to "busy", results.last())
        assertEquals(listOf(247, 300), link.mtuRequests)
        link.events.mtuChanged(300, 0)
        assertEquals(247, f.transport.negotiatedMtu(G2))
        assertEquals(2, results.size)

        f.transport.write(G2, G2_WRITE.uuid, ByteArray(244), false)
        link.events.wrote(G2_WRITE, 0)
        assertNull(f.listener.writes.last().error)
        f.transport.requestMtu(G2, 301, complete)
        link.events.mtuChanged(301, 0)
        assertEquals(301 to null, results.last())
        assertTrue(f.listener.disconnects.isEmpty())
    }

    @Test fun mtuRejectionAndDisconnectCompleteOnlyTheOwnedRequest() {
        val f = Fixture()
        val old = f.ready()
        val results = mutableListOf<Pair<Int?, String?>>()
        val complete: (Int?, GattOperationException?) -> Unit = { value, error -> results.add(value to error?.code) }
        old.mtuStarted = false
        f.transport.requestMtu(G2, 300, complete)
        old.mtuStarted = true
        f.transport.requestMtu(G2, 300, complete)
        old.events.mtuChanged(300, 3)
        assertEquals(List(2) { null to "mtu_failed" }, results)
        assertEquals(247, f.transport.negotiatedMtu(G2))
        f.transport.requestMtu(G2, 300, complete)
        f.transport.disconnect(G2)
        assertEquals(null to "disconnected", results.last())

        val next = f.ready(generation = 2u)
        f.transport.requestMtu(G2, 305, complete)
        old.events.mtuChanged(300, 0)
        assertEquals(3, results.size)
        next.events.mtuChanged(305, 0)
        assertEquals(305 to null, results.last())
        f.platform.advance(5_000)
        assertEquals(4, results.size)
    }

    @Test fun resolvesFullUuidsInExpectedServicesAndRoutesAcknowledgedNotifications() {
        val f = Fixture()
        val link = f.connect()
        val wrongService = G2_NOTIFY.copy(service = R1_NOTIFY.service)
        link.add(wrongService)
        link.add(RAW_NOTIFY)
        link.finishSetup()
        f.transport.subscribe(G2, "5402")
        assertEquals("Subscribe characteristic is unavailable", f.listener.subscriptions.last().error)
        f.transport.subscribe(G2, G2_NOTIFY.uuid.uppercase())
        link.events.subscribed(wrongService, 0)
        assertEquals(1, f.listener.subscriptions.size)
        link.events.subscribed(G2_NOTIFY, 0)
        assertNull(f.listener.subscriptions.last().error)
        f.transport.subscribe(G2, G2_NOTIFY.uuid)
        assertNull(f.listener.subscriptions.last().error)
        f.transport.subscribe(G2, RAW_NOTIFY.uuid)
        link.events.subscribed(RAW_NOTIFY, 0)
        assertEquals(listOf(G2_NOTIFY, RAW_NOTIFY), link.subscribeCalls)
        assertTrue(f.transport.supportsG2LeftMic(G2))

        val data = byteArrayOf(0xaa.toByte(), 0x21, 0, 0xff.toByte())
        link.events.notification(G2_NOTIFY, data)
        data.fill(0)
        link.events.notification(wrongService, byteArrayOf(3))
        link.events.notification(RAW_NOTIFY, byteArrayOf(7))
        assertEquals(listOf(G2_NOTIFY.uuid, RAW_NOTIFY.uuid), f.listener.notifications.map { it.first })
        assertArrayEquals(byteArrayOf(0xaa.toByte(), 0x21, 0, 0xff.toByte()), f.listener.notifications.first().second)
        assertArrayEquals(byteArrayOf(7), f.listener.notifications.last().second)

        f.transport.disconnect(G2)
        link.events.notification(G2_NOTIFY, byteArrayOf(1))
        assertEquals(2, f.listener.notifications.size)
        assertFalse(f.transport.supportsG2LeftMic(G2))
    }

    @Test fun appReadinessRequiresFullProfileAndDoesNotStartMtuForIncompleteDiscovery() {
        val cases = listOf(
            Triple("S20_123_R", listOf(G2_WRITE.copy(service = RAW_NOTIFY.service)), G2_WRITE.service),
            Triple("S20_123_R", listOf(G2_NOTIFY, G2_WRITE.copy(service = RAW_NOTIFY.service)), G2_WRITE.characteristic),
            Triple("S20_123_R", listOf(G2_WRITE), G2_NOTIFY.characteristic),
            Triple("S20_123_L", listOf(G2_WRITE, G2_NOTIFY), RAW_NOTIFY.service),
            Triple("S20_123_L", listOf(G2_WRITE, G2_NOTIFY, RAW_NOTIFY.copy(characteristic = G2_NOTIFY.characteristic)), RAW_NOTIFY.characteristic),
            Triple("B210_123", emptyList(), R1_WRITE.service),
            Triple("B210_123", listOf(G2_WRITE, G2_NOTIFY), R1_WRITE.service),
            Triple("B210_123", listOf(R1_WRITE), R1_NOTIFY.characteristic),
        )
        for ((name, characteristics, missing) in cases) {
            val f = Fixture()
            val link = f.connect()
            link.peerName = name
            link.characteristics.clear()
            link.characteristics.addAll(characteristics)
            link.finishSetup()
            assertTrue(f.listener.disconnects.single().error.orEmpty().contains(missing.toString()))
            assertEquals(1, link.closes)
            assertTrue(link.mtuRequests.isEmpty())
            assertTrue(link.subscribeCalls.isEmpty())
            assertTrue(f.listener.ready.isEmpty())
            assertNull(f.transport.discoveredGatt(G2))
        }
    }

    @Test fun discoveredInventoryIsScopedToReadyGenerationAndIncludesEmptyServices() {
        val f = Fixture()
        val first = f.connect()
        first.peerName = "S20_123_L"
        first.add(RAW_NOTIFY)
        first.emptyServices.add(DFU_CONTROL.service)
        first.events.connected()
        first.events.servicesDiscovered(0)
        assertNull(f.transport.discoveredGatt(G2))
        first.events.mtuChanged(247, 0)
        assertEquals(
            mapOf(
                G2_WRITE.service to setOf(G2_NOTIFY.characteristic, G2_WRITE.characteristic),
                NAME.service to setOf(NAME.characteristic),
                RAW_NOTIFY.service to setOf(RAW_NOTIFY.characteristic),
                DFU_CONTROL.service to emptySet(),
            ),
            f.transport.discoveredGatt(G2),
        )
        assertEquals(CharacteristicPresence.PRESENT, f.transport.characteristicPresence(G2, RAW_NOTIFY.uuid))
        f.transport.disconnect(G2)
        assertNull(f.transport.discoveredGatt(G2))
        assertEquals(CharacteristicPresence.UNKNOWN, f.transport.characteristicPresence(G2, RAW_NOTIFY.uuid))
        f.ready(generation = 2u)
        first.events.servicesDiscovered(0)
        assertEquals(CharacteristicPresence.ABSENT, f.transport.characteristicPresence(G2, RAW_NOTIFY.uuid))
    }

    @Test fun subscriptionStartAndCallbackFailuresDoNotEnableDeliveryAndCanRetry() {
        val f = Fixture()
        val link = f.ready()
        link.subscriptionError = "Subscribe could not start"
        f.transport.subscribe(G2, G2_NOTIFY.uuid)
        link.events.notification(G2_NOTIFY, byteArrayOf(1))
        assertEquals("Subscribe could not start", f.listener.subscriptions.single().error)
        link.subscriptionError = null
        f.transport.subscribe(G2, G2_NOTIFY.uuid)
        link.events.subscribed(G2_NOTIFY, 3)
        link.events.notification(G2_NOTIFY, byteArrayOf(2))
        assertEquals("Subscribe failed (3)", f.listener.subscriptions.last().error)
        assertEquals(listOf(G2_NOTIFY), link.disabledNotifications)
        assertTrue(f.listener.notifications.isEmpty())

        f.transport.subscribe(G2, G2_NOTIFY.uuid)
        link.events.subscribed(G2_NOTIFY, 0)
        link.events.notification(G2_NOTIFY, byteArrayOf(3))
        assertArrayEquals(byteArrayOf(3), f.listener.notifications.single().second)
    }

    @Test fun cccdTimeoutRetiresLinkAndFencesLateAcknowledgementAndData() {
        val f = Fixture()
        val old = f.ready()
        f.transport.subscribe(G2, G2_NOTIFY.uuid)
        f.platform.advance(15_000)
        assertEquals("Subscribe timed out", f.listener.subscriptions.single().error)
        assertEquals(1, old.closes)
        val next = f.ready(generation = 2u)
        f.transport.subscribe(G2, G2_NOTIFY.uuid)
        old.events.subscribed(G2_NOTIFY, 0)
        old.events.notification(G2_NOTIFY, byteArrayOf(1))
        next.events.notification(G2_NOTIFY, byteArrayOf(2))
        assertEquals(1, f.listener.subscriptions.size)
        assertTrue(f.listener.notifications.isEmpty())
        next.events.subscribed(G2_NOTIFY, 0)
        next.events.notification(G2_NOTIFY, byteArrayOf(3))
        assertEquals(Completion(G2, 2u, null), f.listener.subscriptions.last())
        assertArrayEquals(byteArrayOf(3), f.listener.notifications.single().second)
    }

    @Test fun dedicatedFirmwareConnectAcceptsG2LensAndNegotiatesMtu() {
        val f = Fixture()
        f.transport.connectFirmware(G2, FirmwareProfile.G2_OTA, 6u, f.listener)
        val incomplete = f.platform.connections.single()
        incomplete.finishSetup()
        assertTrue(f.listener.ready.isEmpty())
        assertTrue(f.listener.disconnects.single().error.orEmpty().contains(OTA_WRITE.service.toString()))
        assertEquals(1, incomplete.closes)

        f.transport.connectFirmware(G2, FirmwareProfile.G2_OTA, 7u, f.listener)
        val lens = f.platform.connections.last()
        lens.peerName = "S20_123_L"
        lens.add(OTA_WRITE)
        lens.add(OTA_NOTIFY)
        lens.finishSetup()
        assertEquals(Triple(G2, 7uL, 247), f.listener.ready.single())
        assertEquals(listOf(247), lens.mtuRequests)
        assertTrue(f.transport.g2OtaCapabilities(G2).supported)
    }

    @Test fun bootloaderServiceIsOnlyAcceptedByFirmwareConnect() {
        val f = Fixture()
        val standard = f.connect(id = R1)
        standard.characteristics.clear()
        standard.add(DFU_CONTROL)
        standard.events.connected()
        standard.events.servicesDiscovered(0)
        assertEquals("Required service not found: ${R1_WRITE.service}", f.listener.disconnects.single().error)
        assertEquals(1, standard.closes)

        f.transport.connectFirmware(R1, FirmwareProfile.R1_DFU_BOOTLOADER, 2u, f.listener)
        val firmware = f.platform.connections.last()
        firmware.characteristics.clear()
        firmware.add(DFU_CONTROL)
        firmware.add(DFU_PACKET)
        firmware.events.connected()
        firmware.events.servicesDiscovered(0)
        firmware.events.mtuChanged(247, 0)
        assertEquals(Triple(R1, 2uL, 247), f.listener.ready.single())
        assertTrue(firmware.subscribeCalls.isEmpty())
        f.transport.subscribe(R1, R1_NOTIFY.uuid)
        assertEquals("Subscribe characteristic is unavailable", f.listener.subscriptions.single().error)
        f.transport.subscribe(R1, DFU_CONTROL.uuid)
        firmware.events.subscribed(DFU_CONTROL, 0)
        assertNull(f.listener.subscriptions.last().error)
        assertEquals(listOf(DFU_CONTROL), firmware.subscribeCalls)
        assertEquals(CharacteristicPresence.ABSENT, f.transport.characteristicPresence(R1, DFU_BUTTONLESS.uuid))
        assertEquals(CharacteristicPresence.PRESENT, f.transport.characteristicPresence(R1, DFU_PACKET.uuid))
    }

    @Test fun firmwareProfilesRejectEveryOtherProfileAndDevice() {
        val application = listOf(R1_WRITE, R1_NOTIFY)
        val buttonless = application + DFU_BUTTONLESS
        val bootloader = listOf(DFU_CONTROL, DFU_PACKET)
        val lens = listOf(G2_WRITE, G2_NOTIFY, OTA_WRITE, OTA_NOTIFY)
        data class Case(val profile: FirmwareProfile, val name: String?, val characteristics: List<BleGattAddress>, val code: String?)
        val cases = listOf(
            Case(FirmwareProfile.R1_DFU_BUTTONLESS, "B210_123", buttonless, null),
            Case(FirmwareProfile.R1_DFU_BUTTONLESS, "B210_123", application, "service_not_found"),
            Case(FirmwareProfile.R1_DFU_BUTTONLESS, null, bootloader, "characteristic_not_found"),
            Case(FirmwareProfile.R1_DFU_BOOTLOADER, null, bootloader, null),
            Case(FirmwareProfile.R1_DFU_BOOTLOADER, "B210_123", buttonless, "characteristic_not_found"),
            Case(FirmwareProfile.R1_DFU_BOOTLOADER, null, listOf(DFU_CONTROL), "characteristic_not_found"),
            Case(FirmwareProfile.R1_DFU_BOOTLOADER, "S20_123_R", lens, "unsupported_device"),
            Case(FirmwareProfile.G2_OTA, "S20_123_L", lens, null),
            Case(FirmwareProfile.G2_OTA, "S20_123_R", lens - OTA_NOTIFY, "characteristic_not_found"),
            Case(FirmwareProfile.G2_OTA, "B210_123", buttonless, "unsupported_device"),
        )
        for (case in cases) {
            val f = Fixture()
            f.transport.connectFirmware(R1, case.profile, 1u, f.listener)
            val link = f.platform.connections.single()
            link.peerName = case.name
            link.characteristics.clear(); link.characteristics.addAll(case.characteristics)
            link.finishSetup()
            assertEquals(case.toString(), listOfNotNull(case.code), f.listener.rejections)
            assertEquals(case.toString(), if (case.code == null) 1 else 0, f.listener.ready.size)
            assertEquals(case.toString(), if (case.code == null) 0 else 1, link.closes)
            assertEquals(case.toString(), if (case.code == null) 0 else 1, f.listener.disconnects.size)
            assertTrue(link.subscribeCalls.isEmpty())
        }
    }

    @Test fun boundedAttWritesAndIndependentLinksIgnoreUnrelatedCallbacks() {
        val f = Fixture()
        val g2 = f.ready()
        val r1 = f.ready(id = R1, generation = 2u)
        f.transport.subscribe(G2, G2_NOTIFY.uuid)
        g2.events.subscribed(G2_NOTIFY, 0)
        f.transport.subscribe(R1, R1_NOTIFY.uuid)
        r1.events.subscribed(R1_NOTIFY, 0)
        g2.events.notification(G2_NOTIFY, byteArrayOf(1))
        r1.events.notification(R1_NOTIFY, byteArrayOf(2))
        f.transport.write(G2, G2_WRITE.uuid, ByteArray(245), false)
        assertEquals("Write exceeds negotiated MTU", f.listener.writes.single().error)
        assertTrue(g2.writes.isEmpty())

        val payload = ByteArray(244) { it.toByte() }
        f.transport.write(G2, G2_WRITE.uuid, payload, false)
        f.transport.write(G2, G2_WRITE.uuid, byteArrayOf(9), true)
        assertEquals("Another GATT operation is pending", f.listener.writes.last().error)
        assertArrayEquals(payload, g2.writes.single().value)
        assertFalse(g2.writes.single().withResponse)
        g2.events.wrote(G2_NOTIFY, 0)
        assertEquals(2, f.listener.writes.size)

        f.transport.write(R1, R1_WRITE.uuid, byteArrayOf(2), true)
        assertTrue(r1.writes.single().withResponse)
        r1.events.wrote(R1_WRITE, 0)
        assertEquals(Completion(R1, 2u, null), f.listener.writes.last())
        f.transport.disconnect(G2)
        assertEquals(Completion(G2, 1u, "Device disconnected"), f.listener.writes.last())
        g2.events.wrote(G2_WRITE, 0)
        assertEquals(4, f.listener.writes.size)
        assertEquals(247, f.transport.negotiatedMtu(R1))
        f.transport.write(R1, R1_WRITE.uuid, byteArrayOf(4), true)
        r1.events.wrote(R1_WRITE, 0)
        assertEquals(Completion(R1, 2u, null), f.listener.writes.last())
        assertArrayEquals(byteArrayOf(4), r1.writes.last().value)
        g2.events.notification(G2_NOTIFY, byteArrayOf(9))
        r1.events.notification(R1_NOTIFY, byteArrayOf(3))
        assertEquals(listOf(G2_NOTIFY.uuid, R1_NOTIFY.uuid, R1_NOTIFY.uuid), f.listener.notifications.map { it.first })
        assertEquals(listOf<Byte>(1, 2, 3), f.listener.notifications.map { it.second.single() })
    }

    @Test fun writeFailureReleasesOperationAndFullUnknownUuidNeverWrites() {
        val f = Fixture()
        val link = f.ready()
        link.add(target("00001800-0000-1000-8000-00805f9b34fb", "00000000-0000-0000-0000-000000000001"))
        f.transport.write(G2, "5401", byteArrayOf(1), false)
        f.transport.write(G2, "0-0-0-0-1", byteArrayOf(1), false)
        assertEquals(listOf("Write characteristic is unavailable", "Write characteristic is unavailable"), f.listener.writes.map { it.error })
        assertTrue(link.writes.isEmpty())

        f.transport.write(G2, G2_WRITE.uuid, byteArrayOf(1), false)
        link.events.wrote(G2_WRITE, 5)
        assertEquals("Write failed (5): Pair or bond this device in Android Bluetooth settings, then reconnect.", f.listener.writes.last().error)
        f.transport.write(G2, G2_WRITE.uuid, byteArrayOf(2), false)
        link.events.wrote(G2_WRITE, 0)
        assertNull(f.listener.writes.last().error)
        assertEquals(2, link.writes.size)
        f.transport.write(G2, G2_WRITE.uuid, byteArrayOf(3), false)
        link.events.wrote(G2_WRITE, 15)
        assertEquals("Write failed (15): Pair or bond this device in Android Bluetooth settings, then reconnect.", f.listener.writes.last().error)
        assertEquals("Write failed (3)", bleStatusMessage("Write", 3))
    }

    @Test fun timedOutWriteClosesLinkAndCannotCompleteAReplacementOperation() {
        val f = Fixture()
        val old = f.ready()
        f.transport.subscribe(G2, G2_NOTIFY.uuid)
        old.events.subscribed(G2_NOTIFY, 0)
        f.transport.write(G2, G2_WRITE.uuid, byteArrayOf(1), false)
        f.platform.advance(14_999)
        assertTrue(f.listener.writes.isEmpty())
        f.platform.advance(1)
        assertEquals("Write timed out", f.listener.writes.single().error)
        assertEquals(Disconnect(G2, 1u, "Write timed out"), f.listener.disconnects.single())
        assertEquals(1, old.disconnects)
        assertEquals(1, old.closes)

        val replacement = f.ready(generation = 2u)
        f.transport.write(G2, G2_WRITE.uuid, byteArrayOf(2), false)
        old.events.notification(G2_NOTIFY, byteArrayOf(1))
        old.events.wrote(G2_WRITE, 0)
        assertEquals(1, f.listener.writes.size)
        assertTrue(f.listener.notifications.isEmpty())
        replacement.events.wrote(G2_WRITE, 0)
        assertEquals(Completion(G2, 2u, null), f.listener.writes.last())
    }

    @Test fun readsDeviceNameBytesAndTimesOutOnlyTheOwnedOperation() {
        val f = Fixture()
        val link = f.ready()
        val results = mutableListOf<Pair<ByteArray?, String?>>()
        val read: (ByteArray?, GattOperationException?) -> Unit = { value, error -> results.add(value to error?.code) }
        f.transport.read(G2, "5402", read)
        assertEquals("characteristic_not_found", results.single().second)
        assertTrue(link.readCalls.isEmpty())

        f.transport.read(G2, NAME.uuid, read)
        link.events.read(G2_NOTIFY, byteArrayOf(9), 0)
        assertEquals(1, results.size)
        val data = byteArrayOf(0xde.toByte(), 0xad.toByte(), 0xbe.toByte(), 0xef.toByte())
        link.events.read(NAME, data, 0)
        data.fill(0)
        assertArrayEquals(byteArrayOf(0xde.toByte(), 0xad.toByte(), 0xbe.toByte(), 0xef.toByte()), results.last().first)
        assertNull(results.last().second)

        f.transport.read(G2, NAME.uuid, read)
        link.events.read(NAME, byteArrayOf(1), 5)
        assertEquals(null to "read_failed", results.last())

        f.transport.read(G2, NAME.uuid, read)
        f.platform.advance(15_000)
        assertEquals(null to "timeout", results.last())
        link.events.read(NAME, byteArrayOf(1), 0)
        assertEquals(4, results.size)
        assertEquals(1, link.closes)
    }

    @Test fun readsDiscoveredControlCharacteristicsByLinkAndExactService() {
        val f = Fixture()
        val g2 = f.ready()
        val r1 = f.ready(id = R1, generation = 2u)
        val g2Results = mutableListOf<Pair<ByteArray?, String?>>()
        val r1Results = mutableListOf<Pair<ByteArray?, String?>>()
        val g2Read: (ByteArray?, GattOperationException?) -> Unit = { value, error -> g2Results.add(value to error?.code) }
        val r1Read: (ByteArray?, GattOperationException?) -> Unit = { value, error -> r1Results.add(value to error?.code) }

        f.transport.subscribe(G2, G2_WRITE.uuid)
        g2.events.subscribed(G2_WRITE, 0)
        f.transport.subscribe(G2, G2_WRITE.uuid.uppercase())
        assertEquals(listOf(G2_WRITE), g2.subscribeCalls)
        assertEquals(List(2) { Completion(G2, 1u, null) }, f.listener.subscriptions)

        f.transport.read(G2, G2_NOTIFY.uuid, g2Read)
        f.transport.read(G2, R1_WRITE.uuid, g2Read)
        assertEquals(listOf("characteristic_not_readable", "characteristic_not_found"), g2Results.map { it.second })
        assertTrue(g2.readCalls.isEmpty())
        f.transport.read(G2, G2_WRITE.uuid.uppercase(), g2Read)
        f.transport.read(R1, R1_WRITE.uuid, r1Read)
        g2.events.read(G2_WRITE.copy(service = R1_WRITE.service), byteArrayOf(9), 0)
        assertEquals(2, g2Results.size)
        assertEquals(listOf(G2_WRITE), g2.readCalls)
        assertEquals(listOf(R1_WRITE), r1.readCalls)

        g2.events.read(G2_WRITE, byteArrayOf(1), 0)
        g2.events.notification(G2_WRITE, byteArrayOf(3))
        f.transport.disconnect(G2)
        g2.events.notification(G2_WRITE, byteArrayOf(4))
        r1.events.read(R1_WRITE, byteArrayOf(2), 0)
        assertArrayEquals(byteArrayOf(1), g2Results.last().first)
        assertArrayEquals(byteArrayOf(2), r1Results.single().first)
        assertNull(r1Results.single().second)
        assertEquals(G2_WRITE.uuid, f.listener.notifications.single().first)
        assertArrayEquals(byteArrayOf(3), f.listener.notifications.single().second)
        assertEquals(1, g2.disconnects)
        assertEquals(1, g2.closes)
        assertNull(f.transport.discoveredGatt(G2))
    }

    @Test fun readsUnambiguousDiscoveredUuidAndRejectsAnAmbiguousOne() {
        val f = Fixture()
        val link = f.connect()
        val single = target("cfcd10ee-8e7a-4e81-9cbd-4a1ae210e941", "9ef5f2a9-9905-407b-84f8-be165464d6e1")
        val ambiguous = single.copy(characteristic = UUID.fromString("c9cb158c-271a-4e4e-b540-ffcbb164d905"))
        link.add(single)
        link.add(ambiguous)
        link.add(ambiguous.copy(service = NAME.service))
        link.readable.add(single)
        link.finishSetup()
        val results = mutableListOf<Pair<ByteArray?, String?>>()
        val read: (ByteArray?, GattOperationException?) -> Unit = { data, error -> results.add(data to error?.code) }

        f.transport.read(G2, ambiguous.uuid, read)
        assertEquals(listOf(null to "characteristic_not_found"), results)
        assertTrue(link.readCalls.isEmpty())
        f.transport.read(G2, single.uuid, read)
        link.events.read(single, byteArrayOf(7), 0)
        assertEquals(listOf(single), link.readCalls)
        assertArrayEquals(byteArrayOf(7), results.last().first)
        assertNull(results.last().second)
    }

    @Test fun closeStopsScanClosesAllLinksAndCompletesPendingReadOnce() {
        val f = Fixture()
        f.transport.startScan(f.listener)
        val scan = f.platform.scans.single()
        val g2 = f.ready()
        val r1 = f.connect(id = R1, generation = 2u)
        val readErrors = mutableListOf<String?>()
        f.transport.read(G2, NAME.uuid) { _, error -> readErrors.add(error?.code) }
        f.transport.close()
        f.transport.close()
        f.transport.startScan(f.listener)
        f.transport.connect(G2, 3u, f.listener)
        g2.events.read(NAME, byteArrayOf(1), 0)
        r1.events.connected()
        scan.events.discovered(G2, "Even G2_PAIR_R", -40)
        f.platform.advance(20_000)

        assertEquals(listOf("transport_disposed"), readErrors)
        assertEquals(listOf(1, 1), listOf(g2.closes, r1.closes))
        assertEquals(1, scan.stops)
        assertEquals(1, f.platform.scans.size)
        assertEquals(2, f.platform.connections.size)
        assertEquals(listOf("Bluetooth transport is closed"), f.listener.failures)
        assertEquals(listOf(G2, R1, G2), f.listener.disconnects.map { it.id })
        assertTrue(f.listener.discoveries.isEmpty())
        assertEquals(1, f.listener.ready.size)
    }

    private class Fixture {
        val platform = FakePlatform()
        val transport = AndroidBleGattTransport(platform)
        val listener = RecordingListener()

        fun connect(id: String = G2, generation: ULong = 1u): FakeGatt {
            transport.connect(id, generation, listener)
            return platform.connections.last()
        }

        fun ready(id: String = G2, generation: ULong = 1u): FakeGatt = connect(id, generation).also { it.finishSetup() }
    }

    private class FakePlatform : BlePlatform {
        data class Scan(val events: BleScanEvents, var stops: Int = 0)
        data class Timer(val due: Long, val action: () -> Unit)
        override var apiLevel = 34
        val denied = mutableSetOf<String>()
        var enabled: Boolean? = true
        var adapterProbeError: RuntimeException? = null
        var throwPermission = false
        var scanStartError: RuntimeException? = null
        var scanStopError: RuntimeException? = null
        var connectStartError: RuntimeException? = null
        var onScanStart: ((BleScanEvents) -> Unit)? = null
        var onConnect: ((FakeGatt) -> Unit)? = null
        val scans = mutableListOf<Scan>()
        val connections = mutableListOf<FakeGatt>()
        private var time = 0L
        private val timers = mutableListOf<Timer>()

        override fun hasPermission(permission: String): Boolean {
            if (throwPermission) throw SecurityException("revoked")
            return permission !in denied
        }

        override fun adapterEnabled(): Boolean? {
            adapterProbeError?.let { throw it }
            return enabled
        }

        override fun scan(events: BleScanEvents): () -> Unit {
            scanStartError?.let { throw it }
            val scan = Scan(events)
            scans.add(scan)
            onScanStart?.invoke(events)
            return { scan.stops++; scanStopError?.let { throw it } }
        }

        override fun connect(address: String, events: BleGattEvents): FakeGatt {
            connectStartError?.let { throw it }
            return FakeGatt(address, events).also {
                connections.add(it)
                onConnect?.invoke(it)
            }
        }

        override fun after(delayMillis: Long, action: () -> Unit): () -> Unit {
            val timer = Timer(time + delayMillis, action)
            timers.add(timer)
            return { timers.remove(timer) }
        }

        fun advance(ms: Long) {
            val end = time + ms
            while (true) {
                val next = timers.filter { it.due <= end }.minByOrNull { it.due } ?: break
                timers.remove(next)
                time = next.due
                next.action()
            }
            time = end
        }
    }

    private class FakeGatt(val address: String, val events: BleGattEvents) : BleGatt {
        data class Write(val value: ByteArray, val withResponse: Boolean)
        override var peerName: String? = null
        val characteristics = (if (address == R1) listOf(R1_NOTIFY, R1_WRITE, NAME) else listOf(G2_NOTIFY, G2_WRITE, NAME)).toMutableSet()
        val readable = mutableSetOf(NAME, G2_WRITE, R1_WRITE)
        val emptyServices = mutableSetOf<UUID>()
        val subscribeCalls = mutableListOf<BleGattAddress>()
        val disabledNotifications = mutableListOf<BleGattAddress>()
        val readCalls = mutableListOf<BleGattAddress>()
        val writes = mutableListOf<Write>()
        val mtuRequests = mutableListOf<Int>()
        var mtuStarted = true
        var discoverStarted = true
        var discoveryCalls = 0
        var subscriptionError: String? = null
        var disconnectError: RuntimeException? = null
        var disconnects = 0
        var closes = 0

        fun add(target: BleGattAddress) { characteristics.add(target) }
        fun finishSetup() {
            events.connected()
            events.servicesDiscovered(0)
            events.mtuChanged(247, 0)
        }
        override fun discoverServices() = discoverStarted.also { discoveryCalls++ }
        override fun discoveredServices(): Map<UUID, Set<UUID>> = emptyServices.associateWith { emptySet<UUID>() } +
            characteristics.groupBy({ it.service }, { it.characteristic }).mapValues { (_, values) -> values.toSet() }
        override fun requestMtu(mtu: Int): Boolean = mtuStarted.also { mtuRequests.add(mtu) }
        override fun disconnect() {
            disconnects++
            disconnectError?.let { throw it }
        }
        override fun close() { closes++ }

        override fun findCharacteristic(target: BleGattAddress): BleCharacteristic? {
            if (target !in characteristics) return null
            return object : BleCharacteristic {
                override val address = target
                override val readable = target in this@FakeGatt.readable
                override fun subscribe(): String? = subscriptionError.also { subscribeCalls.add(target) }
                override fun disableLocalNotifications() { disabledNotifications.add(target) }
                override fun read(): Boolean = readCalls.add(target)
                override fun write(value: ByteArray, withResponse: Boolean): Boolean = writes.add(Write(value.copyOf(), withResponse))
            }
        }
    }

    private data class Completion(val id: String, val generation: ULong, val error: String?)
    private data class Disconnect(val id: String, val generation: ULong, val error: String?)
    private class RecordingListener : GattTransport.Listener {
        val ready = mutableListOf<Triple<String, ULong, Int>>()
        val disconnects = mutableListOf<Disconnect>()
        val writes = mutableListOf<Completion>()
        val subscriptions = mutableListOf<Completion>()
        val notifications = mutableListOf<Pair<String, ByteArray>>()
        val discoveries = mutableListOf<Triple<String, String, Int>>()
        val addresses = mutableListOf<Pair<String, String>>()
        val failures = mutableListOf<String>()
        val rejections = mutableListOf<String>()

        override fun connected(id: String, generation: ULong, mtu: Int) { ready.add(Triple(id, generation, mtu)) }
        override fun disconnected(id: String, generation: ULong, error: String?) { disconnects.add(Disconnect(id, generation, error)) }
        override fun wrote(id: String, generation: ULong, error: String?) { writes.add(Completion(id, generation, error)) }
        override fun subscribed(id: String, generation: ULong, error: String?) { subscriptions.add(Completion(id, generation, error)) }
        override fun notification(id: String, generation: ULong, characteristic: String, data: ByteArray) { notifications.add(characteristic to data) }
        override fun discovered(id: String, name: String, rssi: Int) { discoveries.add(Triple(id, name, rssi)) }
        override fun discoveredAddress(id: String, address: String) { addresses.add(id to address) }
        override fun profileRejected(id: String, generation: ULong, error: GattOperationException) {
            rejections.add(error.code)
            disconnected(id, generation, error.message)
        }
        override fun failure(message: String) { failures.add(message) }
    }

    private companion object {
        const val G2 = "AA:BB:CC:DD:EE:01"
        const val R1 = "AA:BB:CC:DD:EE:03"
        const val SCAN_PERMISSION = "android.permission.BLUETOOTH_SCAN"
        const val CONNECT_PERMISSION = "android.permission.BLUETOOTH_CONNECT"
        const val LOCATION_PERMISSION = "android.permission.ACCESS_FINE_LOCATION"
        val G2_WRITE = target("00002760-08c2-11e1-9073-0e8ac72e5450", "00002760-08c2-11e1-9073-0e8ac72e5401")
        val G2_NOTIFY = target("00002760-08c2-11e1-9073-0e8ac72e5450", "00002760-08c2-11e1-9073-0e8ac72e5402")
        val RAW_NOTIFY = target("00002760-08c2-11e1-9073-0e8ac72e6450", "00002760-08c2-11e1-9073-0e8ac72e6402")
        val OTA_WRITE = target("00002760-08c2-11e1-9073-0e8ac72e1001", "00002760-08c2-11e1-9073-0e8ac72e0001")
        val OTA_NOTIFY = target("00002760-08c2-11e1-9073-0e8ac72e1001", "00002760-08c2-11e1-9073-0e8ac72e0002")
        val R1_WRITE = target("bae80001-4f05-4503-8e65-3af1f7329d1f", "bae80012-4f05-4503-8e65-3af1f7329d1f")
        val R1_NOTIFY = target("bae80001-4f05-4503-8e65-3af1f7329d1f", "bae80013-4f05-4503-8e65-3af1f7329d1f")
        val DFU_CONTROL = target("0000fe59-0000-1000-8000-00805f9b34fb", "8ec90001-f315-4f60-9fb8-838830daea50")
        val DFU_PACKET = target("0000fe59-0000-1000-8000-00805f9b34fb", "8ec90002-f315-4f60-9fb8-838830daea50")
        val DFU_BUTTONLESS = target("0000fe59-0000-1000-8000-00805f9b34fb", "8ec90003-f315-4f60-9fb8-838830daea50")
        val NAME = target("00001800-0000-1000-8000-00805f9b34fb", "00002a00-0000-1000-8000-00805f9b34fb")
        val BleGattAddress.uuid: String get() = characteristic.toString()
        fun target(service: String, characteristic: String) = BleGattAddress(UUID.fromString(service), UUID.fromString(characteristic))
    }
}
