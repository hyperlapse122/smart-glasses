package dev.h82.evenrealities

import dev.h82.evenrealities.bindings.DeviceRole
import dev.h82.evenrealities.bindings.LinkPhase
import java.io.IOException
import java.util.Base64
import java.util.Collections
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.async
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import kotlinx.coroutines.withTimeoutOrNull
import okhttp3.Protocol
import okhttp3.Request
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import okio.ByteString
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test

class SourceGattContractTest {
    @Test
    fun lateConnectAfterTimeoutOrCancellationReleasesAllocation() {
        for (cancelled in listOf(false, true)) {
            SourceGattHarness().use { harness ->
                val transport = harness.transport
                val runtime = harness.runtime
                val sink = harness.sink
                transport.connect("g2_r", 1u, sink)
                val socket = runtime.sockets.single()
                socket.open()
                val command = socket.commands("connect").single()

                if (cancelled) transport.disconnect("g2_r") else runtime.advance(120_000)
                assertTrue(sink.connected.isEmpty())
                val result = sink.disconnected.single()
                assertEquals(1uL, result.generation)
                if (!cancelled) assertTrue(result.detail.orEmpty().contains("connect timed out"))

                socket.answer(command, connection("conn-g2_r-1"))
                assertEquals("conn-g2_r-1", socket.commands("disconnect").single().getString("connectionId"))
                assertTrue(socket.commands("request_mtu").isEmpty())
                assertTrue(sink.connected.isEmpty())
                assertEquals(1, sink.disconnected.size)
            }
        }
    }

    @Test
    fun followUpCloseReasonSettlesPendingWriteAndReportsLossOnce() {
        SourceGattHarness().use { harness ->
            val transport = harness.transport
            val runtime = harness.runtime
            val sink = harness.sink
            val socket = harness.connect()
            transport.write("g2_r", "00002760-08c2-11e1-9073-0e8ac72e5401", byteArrayOf(1), false)
            val write = socket.commands("write").single()

            socket.error()
            socket.closed(1006, "Connection reset by peer")
            runtime.advance(0)

            assertTrue(sink.writes.single().detail.orEmpty().contains("Connection reset by peer"))
            assertEquals(1uL, sink.losses.single().generation)
            assertTrue(sink.diagnostics.any { it.contains("1006") && it.contains("Connection reset by peer") })
            socket.acknowledgeWrite(write)
            runtime.advance(120_000)
            assertEquals(1, sink.writes.size)
            assertEquals(1, sink.losses.size)
        }
    }

    @Test
    fun standaloneErrorAndStaleCloseCannotTearDownReplacement() {
        SourceGattHarness().use { harness ->
            val transport = harness.transport
            val runtime = harness.runtime
            val sink = harness.sink
            val old = harness.connect()
            old.error()
            runtime.advance(0)
            val failure = sink.losses.single()
            assertTrue(failure.detail.contains("WebSocket error event"))

            val fresh = harness.connect(generation = 2u)
            old.closed(1006, "Broken pipe")
            runtime.advance(0)
            assertEquals(listOf(failure), sink.losses)
            assertTrue(sink.disconnected.isEmpty())

            transport.write("g2_r", "00002760-08c2-11e1-9073-0e8ac72e5401", byteArrayOf(2), false)
            fresh.acknowledgeWrite(fresh.commands("write").single())
            assertEquals(listOf(SourceGattOutcome(2u, null)), sink.writes)
        }
    }

    @Test
    fun reconnectWaitsForFailedSocketToSettle() {
        SourceGattHarness().use { harness ->
            val transport = harness.transport
            val runtime = harness.runtime
            val sink = harness.sink
            val old = harness.connect()
            transport.write("g2_r", "00002760-08c2-11e1-9073-0e8ac72e5401", byteArrayOf(1), false)

            old.error()
            transport.connect("g2_r", 2u, sink)
            assertEquals(1, runtime.sockets.size)
            assertEquals(1, old.commands("connect").size)
            assertTrue(sink.writes.isEmpty())

            runtime.advance(0)
            assertEquals(2, runtime.sockets.size)
            val fresh = runtime.sockets.last()
            fresh.open()
            harness.completeConnection(fresh, generation = 2u)
            assertTrue(sink.writes.single().detail.orEmpty().contains("WebSocket error event"))
            assertEquals(1uL, sink.losses.single().generation)
            assertEquals(listOf(1uL to 23, 2uL to 23), sink.connected)
        }
    }

    @Test
    fun openingAuthenticationFailureSurvivesEmptyFollowUpClose() {
        SourceGattHarness().use { harness ->
            val transport = harness.transport
            val runtime = harness.runtime
            val sink = harness.sink
            transport.connect("g2_r", 1u, sink)
            val socket = runtime.sockets.single()
            socket.error("Unexpected server response: 401", httpCode = 401)
            socket.closed(1006, "")
            runtime.advance(120_000)

            val loss = sink.losses.single()
            assertEquals(1uL, loss.generation)
            assertFalse(loss.retryable)
            assertTrue(loss.detail.contains("401"))
            assertTrue(sink.diagnostics.any { it.contains("HTTP 401 Unauthorized") })
            assertEquals(1, runtime.sockets.size)
            assertTrue(socket.commands("connect").isEmpty())
            assertTrue(sink.connected.isEmpty())
        }
    }

    @Test
    fun recognizedErrorFollowedByGoingAwayKeepsCloseCode() {
        SourceGattHarness().use { harness ->
            val runtime = harness.runtime
            val sink = harness.sink
            val socket = harness.connect()
            socket.error("Broken pipe")
            socket.closed(1001, "bridge shutting down")
            runtime.advance(0)

            val loss = sink.losses.single()
            assertEquals(1uL, loss.generation)
            assertFalse(loss.retryable)
            assertTrue(loss.detail.contains("1001"))
        }
    }

    @Test
    fun unknownCloseAndErrorDetailsStayOutOfAllCallbacks() {
        val untrustedDetail = "ws://localhost/?token=sample-bridge-token&value=sample-query-value"
        for (abruptClose in listOf(true, false)) {
            SourceGattHarness().use { harness ->
                val transport = harness.transport
                val runtime = harness.runtime
                val sink = harness.sink
                val socket = harness.connect()
                transport.write("g2_r", "00002760-08c2-11e1-9073-0e8ac72e5401", byteArrayOf(1), false)

                if (abruptClose) socket.closed(1006, untrustedDetail) else socket.error(untrustedDetail)
                runtime.advance(0)

                val failure = sink.losses.single()
                val pendingWrite = sink.writes.single()
                assertNotNull(pendingWrite.detail)
                assertEquals(1, sink.diagnostics.size)
                val reported = sink.diagnostics + sink.failures + listOfNotNull(failure.detail, pendingWrite.detail)
                assertTrue(reported.none { it.contains("sample-bridge-token") || it.contains("sample-query-value") })
            }
        }
    }

    @Test
    fun closedBridgeReturnsClockToWallTime() {
        SourceGattHarness().use { harness ->
            val transport = harness.transport
            val runtime = harness.runtime
            val socket = harness.connect()
            socket.answer(socket.commands("wait_clock").single(), JSONObject().put("timeMs", 5_000))
            val deviceTime = transport.nowMillis()
            runtime.advance(5)
            assertEquals(deviceTime, transport.nowMillis())

            socket.closed(1006, "")
            runtime.advance(0)
            val afterClose = transport.nowMillis()
            runtime.advance(5)
            assertEquals(afterClose + 5, transport.nowMillis())
        }
    }

    @Test
    fun bridgeWithoutWaitClockUsesWallTimeWithoutDiagnostics() {
        SourceGattHarness().use { harness ->
            val transport = harness.transport
            val runtime = harness.runtime
            val sink = harness.sink
            val socket = harness.connect()
            socket.receive(JSONObject()
                .put("type", "error")
                .put("requestId", socket.commands("wait_clock").single().getString("requestId"))
                .put("code", "UNKNOWN_COMMAND")
                .put("message", "unknown command wait_clock"))

            val before = transport.nowMillis()
            runtime.advance(5)
            assertEquals(before + 5, transport.nowMillis())
            runtime.advance(1_000)
            assertEquals(1, socket.commands("wait_clock").size)
            assertTrue(sink.diagnostics.isEmpty())
            assertTrue(sink.failures.isEmpty())
        }
    }

    @Test
    fun malformedJsonResponseAndBinaryFrameEachReportADiagnostic() {
        SourceGattHarness().use { harness ->
            val socket = harness.connect()
            val sink = harness.sink
            socket.receiveText("{not-json")
            assertEquals(1, sink.diagnostics.size)
            socket.receiveBinary(ByteString.of(0, 1))
            assertEquals(2, sink.diagnostics.size)
            socket.receive(JSONObject().put("type", "response").put("command", "scan_start")
                .put("requestId", "scan-x").put("result", JSONObject().put("nope", true)))
            assertEquals(3, sink.diagnostics.size)
            assertTrue(sink.notifications.isEmpty())
        }
    }

    @Test
    fun activeNotificationKeepsSequenceAndStaleCallbacksCannotCorruptLink() {
        SourceGattHarness().use { harness ->
            val transport = harness.transport
            assertTrue(transport.diagnostics.value.isEmpty())
            assertEquals(EmulatorCapabilities(), transport.capabilities.value)
            assertTrue(transport.connections.value.isEmpty())
            val runtime = harness.runtime
            val sink = harness.sink
            val services = fullOtaProfile(includeRender = true)
            assertEquals(G2OtaCapabilities(), transport.g2OtaCapabilities("g2_l"))
            transport.connect("g2_l", 1u, sink)
            val socket = runtime.sockets.single()
            socket.open()
            harness.completeConnection(socket, peer = "g2_l", services = services)
            assertFalse(transport.supportsBond)
            assertFalse(transport.supportsG2LeftMic("g2_l"))
            assertEquals(G2OtaCapabilities(true, false), transport.g2OtaCapabilities("g2_l"))
            val expectedCapabilities = EmulatorCapabilities(g2Ota = true)
            assertEquals(expectedCapabilities, transport.capabilities.value)
            val connection = requireNotNull(transport.connections.value["g2_l"])
            assertEquals("g2_l", connection.peer); assertEquals("conn-g2_l-1", connection.connectionId)
            assertEquals(1uL, connection.generation); assertEquals(1uL, connection.sessionGeneration)
            assertEquals(23, connection.mtu); assertTrue(connection.connected)
            assertEquals("11:22:33:44:55:66", connection.address); assertEquals(expectedCapabilities, connection.capabilities)

            socket.receiveText("{not-json")
            socket.receive(JSONObject().put("type", "response").put("command", "scan_start").put("requestId", "scan-x").put("result", JSONObject().put("nope", true)))
            socket.receiveBinary(ByteString.of(0, 1))
            assertEquals(listOf("malformed_message", "malformed_message", "malformed_message"), transport.diagnostics.value.map { it.kind })

            fun notification(generation: Int, seq: Int, data: String, length: Int) =
                JSONObject().put("type", "notification").put("connectionId", "conn-g2_l-$generation")
                    .put("peer", "g2_l").put("generation", generation).put("characteristic", G2_RENDER_NOTIFY)
                    .put("service", "00002760-08c2-11e1-9073-0e8ac72e6450").put("seq", seq).put("timeMs", seq * 10).put("data", data).put("length", length)
            socket.receive(notification(2, 4, "AQI=", 2))
            assertTrue(sink.notifications.isEmpty())
            socket.receive(notification(1, 5, "CQgH", 3))
            val received = sink.notifications.single()
            assertEquals("g2_l", received.peer)
            assertEquals(1uL, received.generation)
            assertEquals(G2_RENDER_NOTIFY, received.characteristic)
            assertEquals(5uL, received.sequence)
            assertArrayEquals(byteArrayOf(9, 8, 7), received.data)

            fun disconnected(generation: Int) =
                JSONObject().put("type", "disconnected").put("connectionId", "conn-g2_l-$generation")
                    .put("peer", "g2_l").put("generation", generation).put("reason", "replaced")
            socket.receive(disconnected(2))
            assertTrue(sink.losses.isEmpty()); assertEquals(connection, transport.connections.value["g2_l"])
            assertEquals(CharacteristicPresence.PRESENT, transport.characteristicPresence("g2_l", G2_RENDER_NOTIFY))
            socket.receive(disconnected(1))
            assertFalse(transport.connections.value.containsKey("g2_l"))
            val loss = sink.losses.single()
            assertEquals(1uL, loss.generation)
            assertFalse(loss.retryable)
            assertEquals(CharacteristicPresence.UNKNOWN, transport.characteristicPresence("g2_l", G2_RENDER_NOTIFY))
            transport.write("g2_l", OTA_WRITE, byteArrayOf(1), false)
            assertTrue(socket.commands("write").isEmpty())
            assertEquals(3, sink.diagnostics.size)
            assertEquals(3, transport.diagnostics.value.size)
        }
    }

    @Test
    fun malformedConnectReleasesOnlyMatchingAllocatedPeer() {
        SourceGattHarness().use { harness ->
            harness.transport.connect("g2_r", 1u, harness.sink)
            val socket = harness.runtime.sockets.single(); socket.open()
            val invalid = connection("conn-g2_r-1").put("services", JSONArray())
            socket.answer(socket.commands("connect").single(), invalid)
            assertEquals("conn-g2_r-1", socket.commands("disconnect").single().getString("connectionId"))
            assertTrue(harness.sink.connected.isEmpty())
            assertTrue(harness.sink.disconnected.isNotEmpty())
        }
        SourceGattHarness().use { harness ->
            harness.transport.connect("g2_r", 1u, harness.sink)
            val socket = harness.runtime.sockets.single(); socket.open()
            val invalid = connection("conn-r1-1").put("services", JSONArray())
            socket.answer(socket.commands("connect").single(), invalid)
            assertTrue(socket.commands("disconnect").isEmpty())
            assertTrue(harness.sink.connected.isEmpty())
        }
    }

    @Test
    fun validConnectForDifferentPeerIsRejectedWithoutDisconnectingIt() {
        SourceGattHarness().use { harness ->
            harness.transport.connect("g2_r", 1u, harness.sink)
            val socket = harness.runtime.sockets.single(); socket.open()
            socket.answer(socket.commands("connect").single(), connection("conn-r1-9"))
            assertTrue(harness.sink.connected.isEmpty())
            assertTrue(harness.sink.disconnected.single().detail!!.contains("peer mismatch"))
            assertTrue(socket.commands("disconnect").isEmpty())
        }
    }

    @Test
    fun unrelatedLateResponseCannotConsumeTimedOutConnectCleanup() {
        SourceGattHarness().use { harness ->
            val transport = harness.transport; transport.connect("g2_r", 1u, harness.sink)
            val socket = harness.runtime.sockets.single(); socket.open()
            val command = socket.commands("connect").single()
            harness.runtime.advance(120_000)
            socket.receive(JSONObject().put("type", "response").put("requestId", command.getString("requestId"))
                .put("command", "scan_start").put("result", JSONObject().put("scanning", true).put("advertisements", JSONArray())))
            socket.answer(command, connection("conn-g2_r-9"))
            assertEquals("conn-g2_r-9", socket.commands("disconnect").single().getString("connectionId"))
            assertTrue(harness.sink.connected.isEmpty())
        }
    }

    @Test
    fun malformedLateConnectReleasesOnlyRequestedPeer() {
        SourceGattHarness().use { harness ->
            val transport = harness.transport; transport.connect("g2_r", 1u, harness.sink)
            val socket = harness.runtime.sockets.single(); socket.open()
            val command = socket.commands("connect").single()
            harness.runtime.advance(120_000)
            socket.answer(command, connection("conn-g2_r-9").put("services", JSONArray()))
            assertEquals("conn-g2_r-9", socket.commands("disconnect").single().getString("connectionId"))
            assertTrue(harness.sink.connected.isEmpty())
        }
        SourceGattHarness().use { harness ->
            val transport = harness.transport; transport.connect("g2_r", 1u, harness.sink)
            val socket = harness.runtime.sockets.single(); socket.open()
            val command = socket.commands("connect").single()
            harness.runtime.advance(120_000)
            socket.answer(command, connection("conn-r1-9").put("services", JSONArray()))
            assertTrue(socket.commands("disconnect").isEmpty())
            socket.answer(command, connection("conn-g2_r-9"))
            assertEquals("conn-g2_r-9", socket.commands("disconnect").single().getString("connectionId"))
        }
    }

    @Test
    fun otaCapabilityRequiresAllFourSourceProfileCharacteristics() {
        for (missing in listOf("0001", "0002", "5401", "5402")) {
            SourceGattHarness().use { harness ->
                val transport = harness.transport; transport.connect("g2_l", 1u, harness.sink)
                val socket = harness.runtime.sockets.single(); socket.open()
                harness.completeConnection(socket, peer = "g2_l", services = fullOtaProfile(omit = missing), batch = true)
                assertEquals(G2OtaCapabilities(false, false), transport.g2OtaCapabilities("g2_l"))
                assertFalse(transport.capabilities.value.g2Ota)
                assertFalse(requireNotNull(transport.connections.value["g2_l"]).capabilities.g2Ota)
            }
        }
    }

    @Test
    fun ringConnectKeepsPriorG2OtaCapabilityAndOwnConnectionSnapshot() {
        SourceGattHarness().use { harness ->
            val transport = harness.transport; transport.connect("g2_l", 1u, harness.sink)
            val socket = harness.runtime.sockets.single(); socket.open()
            harness.completeConnection(socket, peer = "g2_l", services = fullOtaProfile(), batch = true, leftMic = true)
            val left = requireNotNull(transport.connections.value["g2_l"])
            assertTrue(left.capabilities.g2LeftMic); assertTrue(left.capabilities.g2Ota)
            transport.connect("r1", 2u, harness.sink)
            harness.completeConnection(socket, peer = "r1", generation = 2u)
            assertFalse(transport.capabilities.value.g2LeftMic); assertTrue(transport.capabilities.value.g2Ota)
            assertEquals(left, transport.connections.value["g2_l"])
            assertEquals(transport.capabilities.value, requireNotNull(transport.connections.value["r1"]).capabilities)
        }
    }

    @Test
    fun overlappingRingConnectPreservesG2OtaWhenMtuCallbacksArriveLater() {
        SourceGattHarness().use { harness ->
            val transport = harness.transport; transport.connect("g2_l", 1u, harness.sink);
            val socket = harness.runtime.sockets.single(); socket.open(); transport.connect("r1", 2u, harness.sink)
            val connects = socket.commands("connect")
            socket.answer(connects.single { it.getString("peer") == "g2_l" }, connection("conn-g2_l-1").put("services", fullOtaProfile()))
            socket.answer(connects.single { it.getString("peer") == "r1" }, connection("conn-r1-1"))
            val mtus = socket.commands("request_mtu")
            for (peer in listOf("g2_l", "r1")) {
                val id = "conn-$peer-1"
                socket.answer(mtus.single { it.getString("connectionId") == id }, JSONObject().put("connectionId", id).put("mtu", 247).put("previousMtu", 23))
            }
            assertTrue(transport.capabilities.value.g2Ota)
            assertTrue(requireNotNull(transport.connections.value["r1"]).capabilities.g2Ota)
        }
    }

    @Test
    fun replacementRefreshesOtaAndMicrophoneCapabilities() {
        SourceGattHarness().use { harness ->
            val transport = harness.transport
            val runtime = harness.runtime
            val sink = harness.sink
            val service = JSONObject().put("uuid", "00002760-08c2-11e1-9073-0e8ac72e1001")
                .put("characteristics", JSONArray().put(JSONObject().put("uuid", OTA_WRITE).put("properties", JSONArray().put("writeWithoutResponse"))))

            assertFalse(transport.supportsG2LeftMic("g2_l"))
            transport.connect("g2_l", 1u, sink)
            val socket = runtime.sockets.single()
            socket.open()
            harness.completeConnection(socket, peer = "g2_l", services = fullOtaProfile(), batch = true, leftMic = true)
            assertTrue(transport.supportsG2LeftMic("g2_l"))
            assertEquals(G2OtaCapabilities(true, true), transport.g2OtaCapabilities("g2_l"))

            transport.connect("g2_l", 2u, sink)
            harness.completeConnection(socket, peer = "g2_l", generation = 2u, services = connection("conn-g2_l-2").getJSONArray("services"), batch = true)
            assertFalse(transport.supportsG2LeftMic("g2_l"))
            assertEquals(G2OtaCapabilities(false, false), transport.g2OtaCapabilities("g2_l"))
        }
    }

    @Test
    fun timedOutWriteDropsQueuedWriteAndSessionCanReconnect() = runBlocking {
        SourceGattHarness().use { harness ->
            val runtime = harness.runtime
            EvenRealities(harness.transport).use { sdk ->
                sdk.startScan()
                val socket = runtime.awaitSocket()
                socket.open()
                val role = DeviceRole.G2_LEFT
                socket.discoverLeftPeer(sdk)
                sdk.connect(role, "g2_l")
                val firstGeneration = socket.completeSdkConnection(sdk, attempt = 1, subscriptions = 0)
                socket.acknowledgeFirstHeartbeat(runtime)
                val first = async(start = CoroutineStart.UNDISPATCHED) {
                    runCatching { sdk.sendRawConfirmed(role, "00002760-08c2-11e1-9073-0e8ac72e5401", byteArrayOf(1)) }
                }
                val queued = async(start = CoroutineStart.UNDISPATCHED) {
                    runCatching { sdk.sendRawConfirmed(role, "00002760-08c2-11e1-9073-0e8ac72e5401", byteArrayOf(2)) }
                }
                assertArrayEquals(byteArrayOf(1), Base64.getDecoder().decode(socket.awaitCommand("write", 2).getString("data")))
                runtime.advance(60_000)

                assertTrue(withTimeout(5_000) { first.await() }.exceptionOrNull()?.message.orEmpty().contains("write timed out"))
                assertTrue(withTimeout(5_000) { queued.await() }.isFailure)
                assertEquals("conn-g2_l-1", socket.awaitCommand("disconnect").getString("connectionId"))
                assertEquals(1, socket.commands("disconnect").size)
                withTimeout(5_000) {
                    sdk.snapshot.first { snapshot -> snapshot.links.any { it.role == role && it.phase != LinkPhase.READY } }
                }
                assertEquals(2, socket.commands("write").size)
                sdk.retry(role)
                assertTrue(socket.completeSdkConnection(sdk, attempt = 2, subscriptions = 2) > firstGeneration)
                val heartbeat = Base64.getDecoder().decode(socket.awaitDueWrite(runtime, 3).getString("data"))
                assertFalse("The abandoned write must not reach the new link", heartbeat.contentEquals(byteArrayOf(2)))
                assertEquals(3, socket.commands("write").size)
            }
        }
    }

    @Test
    fun readsUppercaseDeviceNameAndRejectsNotifyCharacteristicLocally() {
        SourceGattHarness().use { harness ->
            val transport = harness.transport
            val socket = harness.connect()

            val notify = "00002760-08c2-11e1-9073-0e8ac72e5402"
            val replies = mutableListOf<Pair<ByteArray?, GattOperationException?>>()
            transport.read("g2_r", notify) { value, error -> replies += value to error }
            assertEquals("characteristic_not_readable", replies.single().second?.code)
            assertTrue(socket.commands("read").isEmpty())

            val nameUuid = "00002A00-0000-1000-8000-00805F9B34FB"
            val expected = "Even G2_S21_R_0201".encodeToByteArray()
            transport.read("g2_r", nameUuid) { value, error -> replies += value to error }
            val read = socket.commands("read").single()
            assertEquals("conn-g2_r-1", read.getString("connectionId"))
            assertTrue(nameUuid.equals(read.getString("characteristic"), ignoreCase = true))
            assertEquals(1, replies.size)
            socket.answer(read, JSONObject().put("connectionId", "conn-g2_r-1")
                .put("characteristic", nameUuid.lowercase())
                .put("data", Base64.getEncoder().encodeToString(expected)))
            assertEquals(2, replies.size)
            assertEquals(null, replies.last().second)
            assertArrayEquals(expected, replies.last().first)
        }
    }

    @Test
    fun sdkBoundsWriteQueueAndSettlesPendingWriteOnClose() = runBlocking {
        SourceGattHarness().use { harness ->
            val runtime = harness.runtime
            EvenRealities(harness.transport).use { sdk ->
                sdk.startScan()
                val socket = runtime.awaitSocket()
                socket.open()
                val role = DeviceRole.G2_LEFT
                socket.discoverLeftPeer(sdk)
                sdk.connect(role, "g2_l")
                socket.completeSdkConnection(sdk, attempt = 1, subscriptions = 0)
                socket.acknowledgeFirstHeartbeat(runtime)

                val notify = "00002760-08c2-11e1-9073-0e8ac72e5402"
                val readError = runCatching { sdk.readCharacteristic(role, notify) }.exceptionOrNull()
                assertEquals("characteristic_not_readable", (readError as? GattOperationException)?.code)
                assertTrue(socket.commands("read").isEmpty())

                val writeCharacteristic = "00002760-08c2-11e1-9073-0e8ac72e5401"
                val admitted = (1..33).map { value ->
                    async(start = CoroutineStart.UNDISPATCHED) {
                        sdk.sendRawConfirmed(role, writeCharacteristic, byteArrayOf(value.toByte()))
                    }
                }
                val overflow = async(start = CoroutineStart.UNDISPATCHED) {
                    runCatching { sdk.sendRawConfirmed(role, writeCharacteristic, byteArrayOf(34)) }
                }
                val overflowError = withTimeout(5_000) { overflow.await() }.exceptionOrNull()
                assertEquals("queue_overflow", (overflowError as? GattOperationException)?.code)

                for ((index, completion) in admitted.withIndex()) {
                    val count = index + 1
                    val write = socket.awaitCommand("write", count + 1)
                    assertEquals(count + 1, socket.commands("write").size)
                    assertEquals("conn-g2_l-1", write.getString("connectionId"))
                    assertArrayEquals(byteArrayOf(count.toByte()), Base64.getDecoder().decode(write.getString("data")))
                    assertFalse(completion.isCompleted)
                    socket.acknowledgeWrite(write)
                    withTimeout(5_000) { completion.await() }
                }

                assertEquals(LinkPhase.READY, sdk.snapshot.value.links.single { it.role == role }.phase)
                val pending = async(start = CoroutineStart.UNDISPATCHED) {
                    runCatching { sdk.sendRawConfirmed(role, writeCharacteristic, byteArrayOf(35)) }
                }
                socket.awaitCommand("write", 35)
                sdk.close()

                val disposed = withTimeout(5_000) { pending.await() }.exceptionOrNull()
                assertEquals("transport_disposed", (disposed as? GattOperationException)?.code)
                assertEquals(1000, socket.closeCode)
                assertTrue(sdk.snapshot.value.links.none { it.role == role && it.phase == LinkPhase.READY })
                val connectError = runCatching { sdk.connect(DeviceRole.R1, "r1") }.exceptionOrNull()
                val scanError = runCatching { sdk.startScan() }.exceptionOrNull()
                assertEquals("transport_disposed", (connectError as? GattOperationException)?.code)
                assertEquals("transport_disposed", (scanError as? GattOperationException)?.code)
                assertEquals(1, runtime.sockets.size)
                assertEquals(1, socket.commands("connect").size)
                assertEquals(1, socket.commands("scan_start").size)
                assertEquals(35, socket.commands("write").size)
            }
        }
    }

    @Test
    fun otaBatchUsesSourceFramesAndChecksMtuPerFrame() {
        val oversized = hex("aa2101030101c00002b2c1") +
            hex("aa21010d0101c10000000000000000000000000fd4")
        val valid = hex("aa2102030101c00002b2c1") + hex("aa2102060101c10001020304c389")
        val services = fullOtaProfile()

        SourceGattHarness().use { harness ->
            val transport = harness.transport
            val sink = harness.sink
            val socket = harness.connect(services = services, batch = true)
            assertEquals(G2OtaCapabilities(true, true), transport.g2OtaCapabilities("g2_r"))
            transport.writeOtaBlock("g2_r", OTA_WRITE, oversized)
            assertTrue(sink.writes.single().detail.orEmpty().contains("MTU"))
            assertTrue(socket.commands("write").isEmpty())

            transport.writeOtaBlock("g2_r", OTA_WRITE, valid)
            val write = socket.commands("write").single()
            assertEquals("conn-g2_r-1", write.getString("connectionId"))
            assertEquals(OTA_WRITE, write.getString("characteristic"))
            assertTrue(write.getBoolean("otaBlock"))
            assertFalse(write.getBoolean("withResponse"))
            assertArrayEquals(valid, Base64.getDecoder().decode(write.getString("data")))
            assertEquals(1, sink.writes.size)
            socket.acknowledgeWrite(write)
            assertEquals(SourceGattOutcome(1u, null), sink.writes.last())
            assertEquals(2, sink.writes.size)
        }

        SourceGattHarness().use { harness ->
            val transport = harness.transport
            val sink = harness.sink
            val socket = harness.connect(mtu = 24, services = services, batch = true)
            transport.writeOtaBlock("g2_r", OTA_WRITE, oversized)
            val write = socket.commands("write").single()
            assertArrayEquals(oversized, Base64.getDecoder().decode(write.getString("data")))
            socket.acknowledgeWrite(write)
            assertEquals(listOf(SourceGattOutcome(1u, null)), sink.writes)
        }
    }
}

private const val G2_RENDER_NOTIFY = "00002760-08c2-11e1-9073-0e8ac72e6402"
private const val OTA_WRITE = "00002760-08c2-11e1-9073-0e8ac72e0001"

private fun hex(value: String): ByteArray = value.chunked(2).map { it.toInt(16).toByte() }.toByteArray()

private fun firmwareMetadata(): JSONObject = JSONObject().put("backend", "renode").put("executesFirmware", true)

private fun connection(id: String): JSONObject {
    val peer = id.removePrefix("conn-").substringBeforeLast('-')
    val generation = id.substringAfterLast('-').toInt()
    val service = if (peer == "r1") "bae80001-4f05-4503-8e65-3af1f7329d1f" else "00002760-08c2-11e1-9073-0e8ac72e5450"
    val notify = if (peer == "r1") "bae80013-4f05-4503-8e65-3af1f7329d1f" else "00002760-08c2-11e1-9073-0e8ac72e5402"
    val services = JSONArray().put(JSONObject().put("uuid", service).put("characteristics", JSONArray().put(JSONObject().put("uuid", notify).put("properties", JSONArray().put("notify")))))
        .put(JSONObject().put("uuid", "00001800-0000-1000-8000-00805f9b34fb").put("characteristics", JSONArray().put(JSONObject().put("uuid", "00002a00-0000-1000-8000-00805f9b34fb").put("properties", JSONArray().put("read")))))
    return JSONObject().put("connectionId", id).put("peer", peer).put("generation", generation)
        .put("name", "Even-$peer").put("address", "11:22:33:44:55:66").put("mtu", 23)
        .put("services", services).put("emulator", firmwareMetadata())
}

private class SourceGattHarness : AutoCloseable {
    val runtime = SourceGattRuntime()
    val sink = SourceGattListener()
    val transport = EmulatorGattTransport("ws://localhost:1234", "sample-test-token", runtime)

    fun connect(generation: ULong = 1u, mtu: Int = 23, services: JSONArray? = null, batch: Boolean = false): SourceGattSocket {
        transport.connect("g2_r", generation, sink)
        val socket = runtime.sockets.last()
        socket.open()
        completeConnection(socket, generation = generation, mtu = mtu, services = services, batch = batch)
        return socket
    }

    fun completeConnection(
        socket: SourceGattSocket,
        peer: String = "g2_r",
        generation: ULong = 1u,
        mtu: Int = 23,
        services: JSONArray? = null,
        batch: Boolean = false,
        leftMic: Boolean = false,
    ) {
        val id = "conn-$peer-$generation"
        val reply = connection(id).put("otaBlock", batch)
        if (services != null) reply.put("services", services)
        if (leftMic) reply.getJSONObject("emulator").put("g2LeftMic", true)
        val command = socket.commands("connect").last()
        assertEquals(peer, command.getString("peer"))
        socket.answer(command, reply)
        socket.answer(socket.commands("request_mtu").last(), JSONObject()
            .put("connectionId", id).put("mtu", mtu).put("previousMtu", 23))
        assertEquals(generation to mtu, sink.connected.last())
    }

    override fun close() = transport.close()
}

private class SourceGattRuntime : BridgeRuntime {
    @Volatile private var time = 1_000L
    private val scheduled = Collections.synchronizedMap(linkedMapOf<Runnable, Long>())
    val sockets = java.util.Collections.synchronizedList(mutableListOf<SourceGattSocket>())
    suspend fun awaitSocket(): SourceGattSocket = withTimeout(5_000) { while (sockets.isEmpty()) delay(1); sockets.single() }
    override fun open(request: Request, listener: WebSocketListener): WebSocket =
        SourceGattSocket(request, listener).also(sockets::add)
    override fun schedule(task: Runnable, delayMs: Long) { scheduled[task] = time + delayMs }
    override fun cancel(task: Runnable) { scheduled.remove(task) }
    override fun now() = time
    override fun close() { scheduled.clear() }

    fun advance(delta: Long) {
        val end = time + delta
        while (true) {
            val task = synchronized(scheduled) {
                val next = scheduled.entries.filter { it.value <= end }.minByOrNull { it.value }
                    ?: return@synchronized null
                val task = next.key
                time = next.value
                scheduled.remove(task)
                task
            } ?: break
            task.run()
        }
        time = end
    }
}

private class SourceGattSocket(
    private val request: Request,
    private val listener: WebSocketListener,
) : WebSocket {
    private val sent = Collections.synchronizedList(mutableListOf<JSONObject>())
    override fun request() = request
    override fun queueSize() = 0L
    override fun send(text: String): Boolean = sent.add(JSONObject(text))
    override fun send(bytes: ByteString) = false
    @Volatile var closeCode: Int? = null
        private set
    override fun close(code: Int, reason: String?): Boolean {
        closeCode = code
        return true
    }
    override fun cancel() {}

    fun commands(type: String) = synchronized(sent) { sent.filter { it.getString("type") == type } }
    suspend fun awaitCommand(type: String, count: Int = 1): JSONObject =
        requireNotNull(withTimeoutOrNull(5_000) {
            var matches = commands(type)
            while (matches.size < count) {
                delay(5)
                matches = commands(type)
            }
            matches[count - 1]
        }) { "Timed out waiting for GATT command $type #$count" }
    fun open() = listener.onOpen(this, response(101, "Switching Protocols"))
    fun closed(code: Int, detail: String) = listener.onClosed(this, code, detail)
    fun error(detail: String? = null, httpCode: Int? = null) =
        listener.onFailure(this, IOException(detail), httpCode?.let { response(it, "Unauthorized") })

    private fun response(code: Int, detail: String) = Response.Builder()
        .request(request).protocol(Protocol.HTTP_1_1).code(code).message(detail).build()
    fun receiveText(text: String) = listener.onMessage(this, text)
    fun receiveBinary(bytes: ByteString) = listener.onMessage(this, bytes)
    fun receive(message: JSONObject) = receiveText(message.toString())
    fun answer(command: JSONObject, result: JSONObject) = receive(JSONObject()
        .put("type", "response").put("command", command.getString("type"))
        .put("requestId", command.getString("requestId")).put("result", result))

    fun acknowledgeWrite(command: JSONObject) = answer(command, JSONObject()
        .put("connectionId", command.getString("connectionId"))
        .put("characteristic", command.getString("characteristic"))
        .put("written", Base64.getDecoder().decode(command.getString("data")).size)
        .put("withResponse", command.getBoolean("withResponse")))
}

private suspend fun SourceGattSocket.discoverLeftPeer(sdk: EvenRealities) {
    val advertisement = JSONObject().put("peer", "g2_l").put("name", "Even G2_S21_L_0201")
        .put("address", "11:22:33:44:55:66").put("connectable", true).put("serviceUuids", JSONArray())
        .put("emulator", firmwareMetadata())
    answer(awaitCommand("scan_start"), JSONObject().put("scanning", true).put("advertisements", JSONArray().put(advertisement)))
    withTimeout(5_000) {
        sdk.snapshot.first { snapshot -> snapshot.devices.any { it.deviceId == "g2_l" } }
    }
}

private suspend fun SourceGattSocket.completeSdkConnection(sdk: EvenRealities, attempt: Int, subscriptions: Int): ULong {
    val id = "conn-g2_l-$attempt"
    answer(awaitCommand("connect", attempt), connection(id))
    answer(awaitCommand("request_mtu", attempt), JSONObject()
        .put("connectionId", id).put("mtu", 247).put("previousMtu", 23))
    for (index in subscriptions + 1..subscriptions + 2) {
        val command = awaitCommand("subscribe", index)
        answer(command, JSONObject().put("connectionId", id)
            .put("characteristic", command.getString("characteristic")).put("subscribed", true))
    }
    val snapshot = withTimeout(5_000) {
        sdk.snapshot.first { snapshot ->
            snapshot.links.any { it.role == DeviceRole.G2_LEFT && it.phase == LinkPhase.READY }
        }
    }
    return snapshot.links.single { it.role == DeviceRole.G2_LEFT }.generation
}

/** The emulated left lens expects its first heartbeat as soon as it is ready. */
private suspend fun SourceGattSocket.acknowledgeFirstHeartbeat(runtime: SourceGattRuntime) =
    acknowledgeWrite(awaitDueWrite(runtime, 1))

private suspend fun SourceGattSocket.awaitDueWrite(runtime: SourceGattRuntime, count: Int): JSONObject = withTimeout(5_000) {
    while (commands("write").size < count) { runtime.advance(0); delay(1) }
    commands("write")[count - 1]
}

private data class SourceGattOutcome(val generation: ULong, val detail: String?)
private data class SourceGattLoss(val generation: ULong, val detail: String, val retryable: Boolean)

private data class SourceGattNotification(
    val peer: String,
    val generation: ULong,
    val characteristic: String,
    val data: ByteArray,
    val sequence: ULong?,
)

private class SourceGattListener : GattTransport.Listener {
    val connected = mutableListOf<Pair<ULong, Int>>()
    val disconnected = mutableListOf<SourceGattOutcome>()
    val losses = mutableListOf<SourceGattLoss>()
    val writes = mutableListOf<SourceGattOutcome>()
    val diagnostics = mutableListOf<String>()
    val failures = mutableListOf<String>()
    val notifications = mutableListOf<SourceGattNotification>()

    override fun discovered(id: String, name: String, rssi: Int) {}
    override fun connected(id: String, generation: ULong, mtu: Int) { connected += generation to mtu }
    override fun disconnected(id: String, generation: ULong, error: String?) { disconnected += SourceGattOutcome(generation, error) }
    override fun transportLost(id: String, generation: ULong, detail: String, retryable: Boolean) { losses += SourceGattLoss(generation, detail, retryable) }
    override fun subscribed(id: String, generation: ULong, error: String?) {}
    override fun wrote(id: String, generation: ULong, error: String?) { writes += SourceGattOutcome(generation, error) }
    override fun notification(id: String, generation: ULong, characteristic: String, data: ByteArray) =
        notification(id, generation, characteristic, data, null)
    override fun notification(id: String, generation: ULong, characteristic: String, data: ByteArray, sequence: ULong?) {
        notifications += SourceGattNotification(id, generation, characteristic, data, sequence)
    }
    override fun failure(message: String) { failures += message }
    override fun diagnostic(message: String) { diagnostics += message }
}
