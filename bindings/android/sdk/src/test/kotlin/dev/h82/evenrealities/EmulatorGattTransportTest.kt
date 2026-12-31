package dev.h82.evenrealities

import okhttp3.Protocol
import okhttp3.Request
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import okio.ByteString
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test
import java.io.IOException
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.first
import dev.h82.evenrealities.bindings.DeviceRole
import dev.h82.evenrealities.bindings.LinkPhase

private class TestRuntime : BridgeRuntime {
    var time = 1000L
    val sockets = java.util.Collections.synchronizedList(mutableListOf<TestSocket>())
    suspend fun awaitSocket(): TestSocket = withTimeout(5_000) { while (sockets.isEmpty()) delay(1); sockets.single() }
    private val scheduled = java.util.Collections.synchronizedMap(linkedMapOf<Runnable, Long>())
    override fun open(request: Request, listener: WebSocketListener): WebSocket = TestSocket(request, listener, this).also { sockets.add(it) }
    override fun schedule(task: Runnable, delayMs: Long) { scheduled[task] = time + delayMs }
    override fun cancel(task: Runnable) { scheduled.remove(task) }
    override fun now() = time
    override fun close() { scheduled.clear() }
    fun advance(ms: Long) { time += ms; val due = synchronized(scheduled) { scheduled.filterValues { it <= time }.keys.toList() }; due.forEach { scheduled.remove(it); it.run() } }
}
private class TestSocket(private val req: Request, private val listener: WebSocketListener, private val runtime: TestRuntime) : WebSocket {
    val sent = java.util.Collections.synchronizedList(mutableListOf<JSONObject>())
    var closed = false
    override fun request() = req
    override fun queueSize() = 0L
    override fun send(text: String): Boolean { sent.add(JSONObject(text)); return !closed }
    override fun send(bytes: ByteString) = false
    override fun close(code: Int, reason: String?): Boolean { closed = true; return true }
    override fun cancel() { closed = true }
    fun opened() { listener.onOpen(this, Response.Builder().request(req).protocol(Protocol.HTTP_1_1).code(101).message("Switching Protocols").build()) }
    fun receive(message: JSONObject) { listener.onMessage(this, message.toString()) }
    fun receiveRaw(value: String) { listener.onMessage(this, value) }
    fun receiveBinary(value: ByteArray) { listener.onMessage(this, ByteString.of(*value)) }
    fun fail(message: String) { listener.onFailure(this, IOException(message), null) }
    fun serverClosed(code: Int, reason: String = "") { listener.onClosed(this, code, reason) }
    fun flush() = runtime.advance(0)
    /** The emulated left lens expects its first heartbeat as soon as it is ready. */
    suspend fun acknowledgeFirstHeartbeat() = withTimeout(5_000) {
        while (synchronized(sent) { sent.none { it.getString("type") == "write" } }) { flush(); delay(1) }
        answer(synchronized(sent) { sent.single { it.getString("type") == "write" } }, JSONObject())
    }
    fun request(type: String): JSONObject = sent.last { it.getString("type") == type }
    fun answer(request: JSONObject, result: JSONObject) {
        when (request.getString("type")) {
            "scan_start" -> if (!result.has("scanning")) result.put("scanning", true)
            "connect" -> if (result.opt("connectionId") is String) {
                val id = result.getString("connectionId")
                val peer = request.getString("peer")
                if (!result.has("peer")) result.put("peer", peer)
                if (!result.has("generation")) result.put("generation", id.substringAfterLast('-').toIntOrNull() ?: 1)
                if (!result.has("name")) result.put("name", "device-$peer")
                if (!result.has("address")) result.put("address", "11:22:33:44:55:66")
                if (!result.has("mtu")) result.put("mtu", 23)
                if (!result.has("services")) {
                    val service = if (peer == "r1") "bae80001-4f05-4503-8e65-3af1f7329d1f" else "00002760-08c2-11e1-9073-0e8ac72e5450"
                    val characteristic = if (peer == "r1") "bae80013-4f05-4503-8e65-3af1f7329d1f" else "00002760-08c2-11e1-9073-0e8ac72e5402"
                    val write = if (peer == "r1") "bae80012-4f05-4503-8e65-3af1f7329d1f" else "00002760-08c2-11e1-9073-0e8ac72e5401"
                    val writeProperties = JSONArray().put("writeWithoutResponse"); if (peer == "r1") writeProperties.put("write")
                    val chars = JSONArray().put(JSONObject().put("uuid", characteristic).put("properties", JSONArray().put("notify")))
                        .put(JSONObject().put("uuid", write).put("properties", writeProperties))
                    val services = JSONArray().put(JSONObject().put("uuid", service).put("characteristics", chars))
                    services.put(JSONObject().put("uuid", "00001800-0000-1000-8000-00805f9b34fb").put("characteristics", JSONArray().put(JSONObject().put("uuid", "00002a00-0000-1000-8000-00805f9b34fb").put("properties", JSONArray().put("read")))))
                    if (peer == "g2_l") services.put(JSONObject().put("uuid", "00002760-08c2-11e1-9073-0e8ac72e6450").put("characteristics", JSONArray().put(JSONObject().put("uuid", "00002760-08c2-11e1-9073-0e8ac72e6402").put("properties", JSONArray().put("notify")))))
                    if (peer == "g2_r") services.put(JSONObject().put("uuid", "00002760-08c2-11e1-9073-0e8ac72e7450").put("characteristics", JSONArray().put(JSONObject().put("uuid", "00002760-08c2-11e1-9073-0e8ac72e7402").put("properties", JSONArray().put("notify")))))
                    result.put("services", services)
                }
            }
            "read" -> { if (!result.has("connectionId")) result.put("connectionId", request.getString("connectionId")); if (!result.has("characteristic")) result.put("characteristic", request.getString("characteristic")) }
            "request_mtu" -> { if (!result.has("connectionId")) result.put("connectionId", request.getString("connectionId")); if (!result.has("previousMtu")) result.put("previousMtu", 23) }
            "subscribe" -> { if (!result.has("connectionId")) result.put("connectionId", request.getString("connectionId")); if (!result.has("characteristic")) result.put("characteristic", request.getString("characteristic")); if (!result.has("subscribed")) result.put("subscribed", true) }
            "write" -> { if (!result.has("connectionId")) result.put("connectionId", request.getString("connectionId")); if (!result.has("characteristic")) result.put("characteristic", request.getString("characteristic")); if (!result.has("written")) result.put("written", java.util.Base64.getDecoder().decode(request.getString("data")).size); if (!result.has("withResponse")) result.put("withResponse", request.getBoolean("withResponse")) }
        }
        receive(JSONObject().put("type", "response").put("requestId", request.getString("requestId")).put("command", request.getString("type")).put("result", result))
    }
}
private class RecordingListener : GattTransport.Listener {
    val discoveries = mutableListOf<String>()
    val names = mutableMapOf<String, String>()
    val addresses = mutableListOf<String>()
    val connected = mutableListOf<String>()
    val disconnected = mutableListOf<String>()
    val lost = mutableListOf<String>()
    val modeledBinding = mutableListOf<Boolean>()
    override fun modeledRingBindingSupported(supported: Boolean) { modeledBinding.add(supported) }
    val retryable = mutableListOf<Boolean>()
    val lossDetails = mutableListOf<String>()
    val subscribed = mutableListOf<String>()
    val writes = mutableListOf<String>()
    val notifications = mutableListOf<ByteArray>()
    val sequences = mutableListOf<ULong?>()
    val errors = mutableListOf<String>()
    val diagnostics = mutableListOf<String>()
    override fun discovered(id: String, name: String, rssi: Int) { discoveries.add(id); names[id] = name }
    override fun discoveredAddress(id: String, address: String) { addresses.add("$id:$address") }
    override fun connected(id: String, generation: ULong, mtu: Int) { connected.add("$id:$generation:$mtu") }
    override fun disconnected(id: String, generation: ULong, error: String?) { disconnected.add("$id:$generation:$error") }
    override fun transportLost(id: String, generation: ULong, detail: String, retryable: Boolean) { lost.add("$id:$generation"); this.retryable.add(retryable); lossDetails.add(detail) }
    override fun subscribed(id: String, generation: ULong, error: String?) { subscribed.add("$id:$generation:$error") }
    override fun wrote(id: String, generation: ULong, error: String?) { writes.add("$id:$generation:$error") }
    override fun notification(id: String, generation: ULong, characteristic: String, data: ByteArray) { notifications.add(data) }
    override fun notification(id: String, generation: ULong, characteristic: String, data: ByteArray, sequence: ULong?) { notifications.add(data); sequences.add(sequence) }
    override fun failure(message: String) { errors.add(message) }
    override fun diagnostic(message: String) { diagnostics.add(message) }
}
private fun metadata() = JSONObject().put("backend", "renode").put("executesFirmware", true).put("modeledRingBinding", true)
private fun advertisement(peer: String, valid: Boolean = true) = JSONObject().put("peer", peer).put("name", "device-$peer")
    .put("address", "11:22:33:44:55:66").put("connectable", true).put("serviceUuids", JSONArray())
    .put("emulator", if (valid) metadata() else JSONObject().put("backend", "mock").put("executesFirmware", false))

private fun notification(id: String, characteristic: String, data: String, sequence: Int = 1): JSONObject {
    val peer = id.removePrefix("conn-").substringBeforeLast('-')
    val service = if (peer == "r1") "bae80001-4f05-4503-8e65-3af1f7329d1f" else if (characteristic.endsWith("6402")) "00002760-08c2-11e1-9073-0e8ac72e6450" else "00002760-08c2-11e1-9073-0e8ac72e5450"
    return JSONObject().put("type", "notification").put("connectionId", id).put("peer", peer)
        .put("generation", id.substringAfterLast('-').toInt()).put("service", service).put("characteristic", characteristic)
        .put("seq", sequence).put("timeMs", 1000).put("data", data).put("length", java.util.Base64.getDecoder().decode(data).size)
}
private fun disconnected(id: String): JSONObject = JSONObject().put("type", "disconnected").put("connectionId", id)
    .put("peer", id.removePrefix("conn-").substringBeforeLast('-')).put("generation", id.substringAfterLast('-').toInt()).put("reason", "peer_disconnected")

class EmulatorGattTransportTest {
    // Legacy transport tests isolate sequencing with abbreviated peer fixtures. This test
    // exercises the production Rust validator with actual boundary message shapes.
    @Test fun sessionSnapshotAndMetadataLogDoNotContainBridgeToken() {
        val token = "private-bridge-token-example"
        val runtime = TestRuntime(); val transport = EmulatorGattTransport("ws://localhost:1234", token, runtime)
        EvenRealities(transport).use { sdk ->
            assertFalse(sdk.snapshot.value.toString().contains(token))
            assertFalse(sdk.logs.value.toString().contains(token))
            assertTrue(runtime.sockets.isEmpty())
        }
    }
    @Test fun opensLazilyAndReportsThreeIdentitiesAndSourceCapabilities() {
        val runtime = TestRuntime(); val transport = EmulatorGattTransport("ws://localhost:1234", "t", runtime)
        val sink = RecordingListener()
        assertTrue(runtime.sockets.isEmpty()); assertTrue(transport.diagnostics.value.isEmpty())
        assertEquals(EmulatorCapabilities(), transport.capabilities.value)
        transport.startScan(sink)
        assertEquals(1, runtime.sockets.size)
        val socket = runtime.sockets.single(); socket.opened()
        val identities = listOf(
            Triple("g2_r", "Even G2_S21_R_0201", "02:45:76:00:02:01"),
            Triple("g2_l", "Even G2_S21_L_0201", "02:45:76:00:02:02"),
            Triple("r1", "EVEN R1_000101", "02:45:76:00:01:01"),
        )
        val advertised = JSONArray()
        identities.forEach { (peer, name, address) -> advertised.put(advertisement(peer).put("name", name).put("address", address)) }
        socket.answer(socket.request("scan_start"), JSONObject().put("advertisements", advertised))
        assertTrue(transport.capabilities.value.modeledRingBinding)
        assertEquals(listOf(true), sink.modeledBinding)
        assertEquals(identities.map { it.first }, sink.discoveries)
        identities.forEach { (peer, name, address) -> assertEquals(name, sink.names[peer]); assertTrue(sink.addresses.contains("$peer:$address")) }
        assertTrue(transport.diagnostics.value.isEmpty())
        transport.connect("g2_r", 1u, sink)
        socket.answer(socket.request("connect"), JSONObject().put("emulator", metadata().put("g2LeftMic", true)).put("connectionId", "conn-g2_r-1").put("services", fullOtaProfile()))
        socket.answer(socket.request("request_mtu"), JSONObject().put("mtu", 23))
        val expected = EmulatorCapabilities(modeledRingBinding = true, g2LeftMic = true, g2Ota = true)
        assertEquals(expected, transport.capabilities.value)
        val connection = requireNotNull(transport.connections.value["g2_r"])
        assertEquals("g2_r", connection.peer); assertEquals(1uL, connection.generation)
        assertEquals(23, connection.mtu); assertTrue(connection.connected); assertEquals(expected, connection.capabilities)
        assertEquals(1, runtime.sockets.size); assertTrue(transport.diagnostics.value.isEmpty())
        transport.close()
    }
    @Test fun generationHandlesDistinguishExplicitCloseReplacementAndTransportDisposal() = runBlocking {
        val runtime = TestRuntime(); val transport = EmulatorGattTransport("ws://localhost:1234", "t", runtime)
        val sink = RecordingListener(); transport.connect("g2_l", 1u, sink)
        val socket = runtime.sockets.single(); socket.opened()
        fun connectReply(generation: Int) {
            val id = "conn-g2_l-$generation"
            socket.answer(socket.request("connect"), JSONObject().put("emulator", metadata()).put("connectionId", id).put("services", fullOtaProfile(includeRender = true)))
            socket.answer(socket.request("request_mtu"), JSONObject().put("mtu", 247))
        }
        connectReply(1)
        val first = requireNotNull(transport.connectionHandle("g2_l")); assertEquals(1uL, first.generation)
        val render = "00002760-08c2-11e1-9073-0e8ac72e6402"
        val write = "00002760-08c2-11e1-9073-0e8ac72e5401"
        val subscription = async(start = CoroutineStart.UNDISPATCHED) { first.subscribe(render) }
        socket.answer(socket.request("subscribe"), JSONObject()); subscription.await()
        val observed = async(start = CoroutineStart.UNDISPATCHED) { withTimeout(5000) { first.notifications.first() } }
        socket.receive(notification("conn-g2_l-1", render, "AQI=", 4))
        assertArrayEquals(byteArrayOf(1, 2), observed.await().data)
        val firstPending = async(start = CoroutineStart.UNDISPATCHED) { runCatching { first.write(write, byteArrayOf(1)) } }
        first.disconnect(); assertFalse(first.connected)
        assertEquals("disconnected", (firstPending.await().exceptionOrNull() as GattOperationException).code)
        val writesBefore = socket.sent.count { it.optString("type") == "write" }
        assertEquals("disconnected", (runCatching { first.write(write, byteArrayOf(1)) }.exceptionOrNull() as GattOperationException).code)
        assertEquals(writesBefore, socket.sent.count { it.optString("type") == "write" })
        transport.connect("g2_l", 2u, sink); connectReply(2)
        val second = requireNotNull(transport.connectionHandle("g2_l")); assertEquals(2uL, second.generation)
        val secondPending = async(start = CoroutineStart.UNDISPATCHED) { runCatching { second.write(write, byteArrayOf(2)) } }
        transport.connect("g2_l", 3u, sink); connectReply(3)
        assertEquals("stale_connection", (secondPending.await().exceptionOrNull() as GattOperationException).code)
        val writesAfterReplacement = socket.sent.count { it.optString("type") == "write" }
        val third = requireNotNull(transport.connectionHandle("g2_l")); assertEquals(3uL, third.generation)
        assertFalse(second.connected)
        assertEquals("stale_connection", (runCatching { second.write(write, byteArrayOf(1)) }.exceptionOrNull() as GattOperationException).code)
        val newest = async(start = CoroutineStart.UNDISPATCHED) { withTimeout(5000) { third.notifications.first() } }
        socket.receive(notification("conn-g2_l-2", render, "AwQ=", 5))
        assertFalse(newest.isCompleted)
        socket.receive(notification("conn-g2_l-3", render, "BQY=", 6))
        assertArrayEquals(byteArrayOf(5, 6), newest.await().data)
        assertEquals(writesAfterReplacement, socket.sent.count { it.optString("type") == "write" })
        assertTrue(transport.diagnostics.value.isEmpty())
        val thirdPending = async(start = CoroutineStart.UNDISPATCHED) { runCatching { third.write(write, byteArrayOf(3)) } }
        transport.close(); assertFalse(third.connected)
        assertEquals("transport_disposed", (thirdPending.await().exceptionOrNull() as GattOperationException).code)
        assertEquals("transport_disposed", (runCatching { third.write(write, byteArrayOf(1)) }.exceptionOrNull() as GattOperationException).code)
    }
    @Test fun connectionHandlesSerializeBoundAndCancelOperations() = runBlocking {
        val runtime = TestRuntime(); val transport = EmulatorGattTransport("ws://localhost:1234", "t", runtime)
        val sink = RecordingListener(); transport.connect("g2_l", 1u, sink)
        val socket = runtime.sockets.single(); socket.opened()
        socket.answer(socket.request("connect"), JSONObject().put("emulator", metadata()).put("connectionId", "conn-g2_l-1"))
        socket.answer(socket.request("request_mtu"), JSONObject().put("mtu", 23))
        val first = requireNotNull(transport.connectionHandle("g2_l"))
        val second = requireNotNull(transport.connectionHandle("g2_l"))
        val characteristic = "00002760-08c2-11e1-9073-0e8ac72e5401"
        assertEquals("write_too_large", (runCatching { first.write(characteristic, ByteArray(21)) }.exceptionOrNull() as GattOperationException).code)
        assertTrue(socket.sent.none { it.optString("type") == "write" })
        val tasks = (0 until 33).map { index ->
            async(start = CoroutineStart.UNDISPATCHED) { runCatching { (if (index % 2 == 0) first else second).write(characteristic, byteArrayOf(index.toByte())) } }
        }
        assertEquals(1, socket.sent.count { it.optString("type") == "write" })
        assertEquals("queue_overflow", (runCatching { first.write(characteristic, byteArrayOf(99)) }.exceptionOrNull() as GattOperationException).code)
        tasks[1].cancelAndJoin()
        tasks[0].cancel()
        // Cancellation cannot allow a later write to overtake a request already on the wire.
        yield(); assertEquals(1, socket.sent.count { it.optString("type") == "write" })
        socket.answer(socket.request("write"), JSONObject())
        withTimeout(5_000) { while (socket.sent.count { it.optString("type") == "write" } < 2) yield() }
        for (index in 2 until 33) {
            withTimeout(5_000) { while (socket.sent.count { it.optString("type") == "write" } < index) yield() }
            val wire = socket.request("write")
            assertArrayEquals(byteArrayOf(index.toByte()), java.util.Base64.getDecoder().decode(wire.getString("data")))
            socket.answer(wire, JSONObject())
            assertTrue(tasks[index].await().isSuccess)
        }
        val recovered = async(start = CoroutineStart.UNDISPATCHED) { first.write(characteristic, byteArrayOf(99)) }
        socket.answer(socket.request("write"), JSONObject()); recovered.await()
        transport.close()
        tasks.forEach { runCatching { it.await() } }
    }
    @Test fun disconnectSettlesActiveAndQueuedHandleWritesWithDisconnected() = runBlocking {
        val runtime = TestRuntime(); val transport = EmulatorGattTransport("ws://localhost:1234", "t", runtime)
        val sink = RecordingListener(); transport.connect("g2_l", 1u, sink)
        val socket = runtime.sockets.single(); socket.opened()
        socket.answer(socket.request("connect"), JSONObject().put("emulator", metadata()).put("connectionId", "conn-g2_l-1"))
        socket.answer(socket.request("request_mtu"), JSONObject().put("mtu", 23))
        val handle = requireNotNull(transport.connectionHandle("g2_l"))
        val characteristic = "00002760-08c2-11e1-9073-0e8ac72e5401"
        val active = async(start = CoroutineStart.UNDISPATCHED) { runCatching { handle.write(characteristic, byteArrayOf(1)) } }
        val waiting = async(start = CoroutineStart.UNDISPATCHED) { runCatching { handle.write(characteristic, byteArrayOf(2)) } }
        transport.disconnect("g2_l")
        assertEquals("disconnected", (active.await().exceptionOrNull() as GattOperationException).code)
        assertEquals("disconnected", (waiting.await().exceptionOrNull() as GattOperationException).code)
        assertEquals(1, socket.sent.count { it.optString("type") == "write" })
        transport.close()
    }
    @Test fun modeledBindingRequiresExplicitTrueFromAcceptedBridgeMetadata() {
        for ((field, expected) in listOf(true to true, false to false, null to false, "true" to false)) {
            val runtime = TestRuntime(); val transport = EmulatorGattTransport("ws://localhost:1234", "t", runtime)
            assertFalse(transport.capabilities.value.modeledRingBinding)
            val sink = RecordingListener(); transport.connect("g2_r", 1u, sink)
            val socket = runtime.sockets.single(); socket.opened()
            val meta = JSONObject().put("backend", "renode").put("executesFirmware", true)
            if (field != null) meta.put("modeledRingBinding", field)
            socket.answer(socket.request("connect"), JSONObject().put("emulator", meta).put("connectionId", "conn-g2_r-1"))
            socket.answer(socket.request("request_mtu"), JSONObject().put("mtu", 247))
            assertEquals(listOf(expected), sink.modeledBinding)
            assertEquals(expected, transport.capabilities.value.modeledRingBinding)
            transport.close()
        }
    }
    @Test fun strictServerValidationRejectsMalformedMatchingResponseImmediately() {
        val runtime = TestRuntime(); val transport = EmulatorGattTransport("ws://localhost:1234", "t", runtime)
        val sink = RecordingListener(); transport.startScan(sink); val socket = runtime.sockets.single(); socket.opened()
        val scan = socket.request("scan_start")
        socket.answer(scan, JSONObject().put("scanning", true).put("advertisements", "wrong"))
        assertTrue(sink.diagnostics.contains("Invalid bridge message"))
        assertTrue(sink.errors.any { it.contains("Invalid bridge message") })
        assertTrue(sink.discoveries.isEmpty())
        transport.close()
    }
    @Test fun strictServerValidationAcceptsEmptyScanAndRejectsUnknownEvent() {
        val runtime = TestRuntime(); val transport = EmulatorGattTransport("ws://localhost:1234", "t", runtime)
        val sink = RecordingListener(); transport.startScan(sink); val socket = runtime.sockets.single(); socket.opened()
        socket.answer(socket.request("scan_start"), JSONObject().put("scanning", true).put("advertisements", JSONArray()))
        assertTrue(sink.errors.isEmpty())
        socket.receive(JSONObject().put("type", "notification").put("connectionId", "conn-g2_r-3"))
        assertTrue(sink.diagnostics.contains("Invalid bridge message"))
        transport.close()
    }
    @Test fun scanAcceptsOnlyFirmwarePeersAndDropsLateResults() {
        val runtime = TestRuntime(); val transport = EmulatorGattTransport("ws://127.0.0.1:1234", "private-token", runtime)
        val sink = RecordingListener(); transport.startScan(sink); val socket = runtime.sockets.single()
        assertEquals("Bearer private-token", socket.request().header("Authorization")); socket.opened()
        val scan = socket.request("scan_start")
        socket.answer(scan, JSONObject().put("advertisements", JSONArray().put(advertisement("g2_r")).put(advertisement("r1", false))))
        assertEquals(listOf("g2_r"), sink.discoveries)
        transport.stopScan()
        socket.receive(JSONObject().put("type", "advertisement").put("advertisement", advertisement("r1")))
        assertEquals(listOf("g2_r"), sink.discoveries); transport.close()
    }
    @Test fun delayedConnectAfterDisconnectIsCleanedUpWithoutResurrection() {
        val runtime = TestRuntime(); val transport = EmulatorGattTransport("ws://localhost:1234", "t", runtime)
        val sink = RecordingListener(); transport.connect("g2_r", 7u, sink);
        val socket = runtime.sockets.single(); socket.opened(); val connect = socket.request("connect")
        transport.disconnect("g2_r"); socket.answer(connect, JSONObject().put("emulator", metadata()).put("connectionId", "conn-g2_r-1"))
        assertTrue(sink.connected.isEmpty()); assertEquals("conn-g2_r-1", socket.request("disconnect").getString("connectionId"))
        transport.close()
    }
    @Test fun routesSubscriptionsAndNotificationsByConnection() {
        val runtime = TestRuntime(); val transport = EmulatorGattTransport("ws://localhost:1234", "t", runtime)
        val sink = RecordingListener(); transport.connect("g2_r", 3u, sink);
        val socket = runtime.sockets.single(); socket.opened(); socket.answer(socket.request("connect"), JSONObject().put("emulator", metadata()).put("connectionId", "conn-g2_r-1"))
        socket.answer(socket.request("request_mtu"), JSONObject().put("mtu", 247)); assertEquals(listOf("g2_r:3:247"), sink.connected)
        transport.subscribe("g2_r", "00002760-08c2-11e1-9073-0e8ac72e5402"); socket.answer(socket.request("subscribe"), JSONObject())
        transport.subscribe("g2_r", "00002760-08c2-11e1-9073-0e8ac72e7402"); socket.answer(socket.request("subscribe"), JSONObject())
        assertEquals(2, sink.subscribed.size)
        socket.receive(JSONObject().put("type", "notification").put("connectionId", "unknown").put("characteristic", "00002760-08c2-11e1-9073-0e8ac72e5402").put("data", "AP8="))
        assertTrue(sink.notifications.isEmpty())
        socket.receive(notification("conn-g2_r-1", "00002760-08c2-11e1-9073-0e8ac72e5402", "AP8="))
        assertArrayEquals(byteArrayOf(0, -1), sink.notifications.single())
        socket.receive(notification("conn-g2_r-1", "00002760-08c2-11e1-9073-0e8ac72e5402", "AQ==", 123))
        assertEquals(123uL, sink.sequences.last()); assertArrayEquals(byteArrayOf(1), sink.notifications.last())
        transport.write("g2_r", "00002760-08c2-11e1-9073-0e8ac72e5401", byteArrayOf(0, -1), false)
        val write = socket.request("write"); assertEquals("AP8=", write.getString("data")); assertFalse(write.getBoolean("withResponse"))
        socket.answer(write, JSONObject()); assertEquals(listOf("g2_r:3:null"), sink.writes); transport.close()
    }
    @Test fun timesOutScanAndCloseRejectsPendingConnect() {
        val runtime = TestRuntime(); val transport = EmulatorGattTransport("ws://localhost:1234", "t", runtime)
        val sink = RecordingListener(); transport.startScan(sink); runtime.sockets.single().opened(); runtime.advance(60_000)
        assertTrue(sink.errors.any { it.contains("scan_start timed out") })
        transport.connect("r1", 4u, sink); transport.close()
        assertTrue(sink.disconnected.any { it.startsWith("r1:4:") })
    }
    @Test fun wrongTokenFailureDoesNotInventConnection() {
        val runtime = TestRuntime(); val transport = EmulatorGattTransport("ws://localhost:1234", "bad", runtime)
        val sink = RecordingListener(); assertTrue(transport.diagnostics.value.isEmpty())
        transport.startScan(sink); runtime.sockets.single().fail("HTTP 401"); runtime.advance(0)
        assertTrue(sink.errors.any { it.contains("401") }); assertTrue(sink.connected.isEmpty())
        assertEquals("socket_error", transport.diagnostics.value.single().kind)
        assertTrue(transport.diagnostics.value.single().message.contains("401")); transport.close()
    }
    @Test fun oldSocketCannotDeliverNotificationAfterReconnect() {
        val runtime = TestRuntime(); val transport = EmulatorGattTransport("ws://localhost:1234", "t", runtime)
        val sink = RecordingListener(); transport.connect("r1", 1u, sink);
        val old = runtime.sockets.single(); old.opened(); old.answer(old.request("connect"), JSONObject().put("emulator", metadata()).put("connectionId", "conn-r1-1")); old.answer(old.request("request_mtu"), JSONObject().put("mtu", 247))
        old.fail("closed"); old.flush(); assertEquals(listOf("r1:1"), sink.lost)
        transport.connect("r1", 2u, sink); val fresh = runtime.sockets.last(); fresh.opened()
        fresh.answer(fresh.request("connect"), JSONObject().put("emulator", metadata()).put("connectionId", "conn-r1-2")); fresh.answer(fresh.request("request_mtu"), JSONObject().put("mtu", 247))
        old.receive(notification("conn-r1-2", "bae80013-4f05-4503-8e65-3af1f7329d1f", "AQ=="))
        assertTrue(sink.notifications.isEmpty())
        fresh.receive(notification("conn-r1-2", "bae80013-4f05-4503-8e65-3af1f7329d1f", "Ag=="))
        assertArrayEquals(byteArrayOf(2), sink.notifications.single()); transport.close()
    }
    @Test fun rejectsMalformedConnectionAndDisconnectsAllocatedPeer() {
        val runtime = TestRuntime(); val transport = EmulatorGattTransport("ws://localhost:1234", "t", runtime)
        val sink = RecordingListener(); transport.connect("g2_r", 3u, sink)
        val socket = runtime.sockets.single(); socket.opened()
        socket.answer(socket.request("connect"), JSONObject().put("emulator", JSONObject().put("backend", "mock").put("executesFirmware", false)).put("connectionId", "conn-g2_r-3"))
        assertTrue(sink.connected.isEmpty()); assertEquals("conn-g2_r-3", socket.request("disconnect").getString("connectionId"))
        assertTrue(sink.disconnected.single().contains("non-firmware")); transport.close()
    }
    @Test fun invalidMtuFailsRatherThanInventingAConnection() {
        val runtime = TestRuntime(); val transport = EmulatorGattTransport("ws://localhost:1234", "t", runtime)
        val sink = RecordingListener(); transport.connect("g2_r", 3u, sink);
        val socket = runtime.sockets.single(); socket.opened(); socket.answer(socket.request("connect"), JSONObject().put("emulator", metadata()).put("connectionId", "conn-g2_r-1"))
        socket.answer(socket.request("request_mtu"), JSONObject().put("mtu", 1))
        assertTrue(sink.connected.isEmpty()); assertTrue(sink.disconnected.single().contains("Invalid bridge message")); assertEquals("conn-g2_r-1", socket.request("disconnect").getString("connectionId")); transport.close()
    }
    @Test fun malformedNotificationIsReportedWithoutDeliveringBytes() {
        val runtime = TestRuntime(); val transport = EmulatorGattTransport("ws://localhost:1234", "t", runtime)
        val sink = RecordingListener(); transport.connect("g2_r", 3u, sink);
        val socket = runtime.sockets.single(); socket.opened(); socket.answer(socket.request("connect"), JSONObject().put("emulator", metadata()).put("connectionId", "conn-g2_r-1")); socket.answer(socket.request("request_mtu"), JSONObject().put("mtu", 247))
        socket.receive(JSONObject().put("type", "notification").put("connectionId", "conn-g2_r-1").put("data", "%%%"))
        assertTrue(sink.notifications.isEmpty()); assertEquals(listOf("Invalid bridge message"), sink.diagnostics)
        socket.receive(notification("conn-g2_r-1", "00002760-08c2-11e1-9073-0e8ac72e5402", ""))
        assertArrayEquals(byteArrayOf(), sink.notifications.single()); transport.close()
    }
    @Test fun cancelledScanIsNotSentWhenSocketOpensLate() {
        val runtime = TestRuntime(); val transport = EmulatorGattTransport("ws://localhost:1234", "t", runtime)
        val sink = RecordingListener(); transport.startScan(sink); transport.stopScan()
        val socket = runtime.sockets.single(); socket.opened()
        assertTrue(socket.sent.none { it.optString("type") == "scan_start" })
        assertEquals("scan_stop", socket.request("scan_stop").getString("type")); runtime.advance(60_000)
        assertTrue(sink.discoveries.isEmpty()); assertTrue(sink.errors.isEmpty()); transport.close()
    }
    @Test fun firmwareConnectCanExceedTenSeconds() {
        val runtime = TestRuntime(); val transport = EmulatorGattTransport("ws://localhost:1234", "t", runtime)
        val sink = RecordingListener(); transport.connect("r1", 1u, sink);
        val socket = runtime.sockets.single(); socket.opened(); val request = socket.request("connect")
        runtime.advance(10_000); assertTrue(sink.disconnected.isEmpty()); assertTrue(sink.connected.isEmpty())
        socket.answer(request, JSONObject().put("emulator", metadata()).put("connectionId", "conn-r1-1"))
        socket.answer(socket.request("request_mtu"), JSONObject().put("mtu", 247))
        assertEquals(listOf("r1:1:247"), sink.connected); transport.close()
    }
    @Test fun serviceDiscoveryDistinguishesAbsentCharacteristicFromUnknownMetadata() {
        val runtime = TestRuntime(); val transport = EmulatorGattTransport("ws://localhost:1234", "t", runtime)
        val sink = RecordingListener(); transport.connectFirmware("r1", FirmwareProfile.R1_DFU_BUTTONLESS, 1u, sink)
        val socket = runtime.sockets.single(); socket.opened()
        val chars = JSONArray().put(JSONObject().put("uuid", "8ec90001-f315-4f60-9fb8-838830daea50").put("properties", JSONArray().put("write").put("notify")))
        val services = JSONArray().put(JSONObject().put("uuid", "0000fe59-0000-1000-8000-00805f9b34fb").put("characteristics", chars))
        socket.answer(socket.request("connect"), JSONObject().put("emulator", metadata()).put("connectionId", "conn-r1-1").put("services", services))
        socket.answer(socket.request("request_mtu"), JSONObject().put("mtu", 247))
        assertEquals(CharacteristicPresence.PRESENT, transport.characteristicPresence("r1", "8EC90001-F315-4F60-9FB8-838830DAEA50"))
        assertEquals(CharacteristicPresence.ABSENT, transport.characteristicPresence("r1", "8ec90003-f315-4f60-9fb8-838830daea50"))
        assertEquals(CharacteristicPresence.UNKNOWN, transport.characteristicPresence("unconnected", "anything")); transport.close()
    }
    @Test fun missingDfuServiceIsKnownAbsentAfterCompleteDiscovery() {
        val runtime = TestRuntime(); val transport = EmulatorGattTransport("ws://localhost:1234", "t", runtime)
        val sink = RecordingListener(); transport.connectFirmware("r1", FirmwareProfile.R1_DFU_BUTTONLESS, 1u, sink)
        val socket = runtime.sockets.single(); socket.opened()
        socket.answer(socket.request("connect"), JSONObject().put("emulator", metadata()).put("connectionId", "conn-r1-1"))
        socket.answer(socket.request("request_mtu"), JSONObject().put("mtu", 247))
        assertEquals(CharacteristicPresence.ABSENT, transport.characteristicPresence("r1", "8ec90003-f315-4f60-9fb8-838830daea50"))
        transport.close()
    }
    @Test fun malformedDiscoveryIsUnknownRatherThanFalseAbsence() {
        val runtime = TestRuntime(); val transport = EmulatorGattTransport("ws://localhost:1234", "t", runtime)
        val sink = RecordingListener(); transport.connect("r1", 1u, sink)
        val socket = runtime.sockets.single(); socket.opened()
        socket.answer(socket.request("connect"), JSONObject().put("emulator", metadata()).put("connectionId", "conn-r1-1").put("services", JSONArray().put(JSONObject().put("uuid", "fe59"))))
        assertTrue(sink.connected.isEmpty()); assertTrue(sink.disconnected.single().contains("Invalid bridge message"))
        assertEquals(CharacteristicPresence.UNKNOWN, transport.characteristicPresence("r1", "8ec90003-f315-4f60-9fb8-838830daea50")); transport.close()
    }
    @Test fun replacingConnectedPeerReleasesOldConnection() {
        val runtime = TestRuntime(); val transport = EmulatorGattTransport("ws://localhost:1234", "t", runtime)
        val sink = RecordingListener(); transport.connect("r1", 1u, sink);
        val socket = runtime.sockets.single(); socket.opened(); socket.answer(socket.request("connect"), JSONObject().put("emulator", metadata()).put("connectionId", "conn-r1-1")); socket.answer(socket.request("request_mtu"), JSONObject().put("mtu", 247))
        transport.connect("r1", 2u, sink)
        assertEquals("conn-r1-1", socket.request("disconnect").getString("connectionId"))
        assertTrue(sink.disconnected.any { it.startsWith("r1:1:") })
        socket.answer(socket.request("connect"), JSONObject().put("emulator", metadata()).put("connectionId", "conn-r1-2")); socket.answer(socket.request("request_mtu"), JSONObject().put("mtu", 247))
        assertTrue(sink.connected.contains("r1:2:247")); transport.close()
    }
    @Test fun malformedUnknownScanResponseAndBinaryAreDiagnosedWithoutPayloadLeak() {
        val runtime = TestRuntime(); val transport = EmulatorGattTransport("ws://localhost:1234", "t", runtime)
        val sink = RecordingListener(); transport.startScan(sink); val socket = runtime.sockets.single(); socket.opened()
        socket.receiveRaw("{not-json secret-value")
        socket.receive(JSONObject().put("type", "response").put("command", "scan_start").put("requestId", "unknown").put("result", JSONObject().put("nope", true)))
        socket.receiveBinary(byteArrayOf(0, 1))
        assertEquals(3, sink.diagnostics.count { it.contains("Invalid bridge message") })
        assertTrue(sink.diagnostics.none { it.contains("secret-value") })
        assertTrue(transport.diagnostics.value.none { it.message.contains("secret-value") })
        repeat(105) { socket.receiveBinary(byteArrayOf(1)) }
        assertEquals(100, transport.diagnostics.value.size)
        assertTrue(transport.diagnostics.value.all { it.kind == "malformed_message" && it.peer == null })
        transport.close()
    }
    @Test fun socketFailureSettlesOnNextTurnAndMergesSafeCloseOnce() {
        val runtime = TestRuntime(); val transport = EmulatorGattTransport("ws://localhost:1234", "t", runtime)
        val sink = RecordingListener(); transport.connect("g2_r", 1u, sink)
        val socket = runtime.sockets.single(); socket.opened()
        socket.answer(socket.request("connect"), JSONObject().put("emulator", metadata()).put("connectionId", "conn-g2_r-1"))
        socket.answer(socket.request("request_mtu"), JSONObject().put("mtu", 247))
        socket.fail("private-token"); assertTrue(sink.lost.isEmpty())
        socket.serverClosed(1006, "Connection reset by peer")
        assertEquals(1, sink.lost.size); assertTrue(sink.lossDetails.single().contains("1006: Connection reset by peer"))
        runtime.advance(0); socket.serverClosed(1001, "private-token")
        assertEquals(1, sink.lost.size); assertFalse(sink.lossDetails.single().contains("private-token"))
        transport.close()
    }
    @Test fun connectWaitsForPendingSocketFailureSettlement() {
        val runtime = TestRuntime(); val transport = EmulatorGattTransport("ws://localhost:1234", "t", runtime)
        val sink = RecordingListener(); transport.connect("g2_r", 1u, sink)
        val old = runtime.sockets.single(); old.opened()
        old.answer(old.request("connect"), JSONObject().put("emulator", metadata()).put("connectionId", "conn-g2_r-1"))
        old.answer(old.request("request_mtu"), JSONObject().put("mtu", 247))
        old.fail("Broken pipe")
        val prior = old.sent.size
        transport.connect("g2_l", 2u, sink)
        assertEquals(prior, old.sent.size); assertEquals(1, runtime.sockets.size)
        old.serverClosed(1001, "bridge shutting down")
        assertEquals(listOf("g2_r:1"), sink.lost); assertEquals(listOf(false), sink.retryable)
        assertEquals(2, runtime.sockets.size)
        val fresh = runtime.sockets.last(); fresh.opened(); assertEquals("g2_l", fresh.request("connect").getString("peer"))
        old.serverClosed(1006, "private-token"); runtime.advance(0)
        assertEquals(1, sink.lost.size); assertTrue(sink.diagnostics.none { it.contains("private-token") })
        transport.close()
    }
    @Test fun timedOutConnectReleasesLateAllocatedPeer() {
        val runtime = TestRuntime(); val transport = EmulatorGattTransport("ws://localhost:1234", "t", runtime)
        val sink = RecordingListener(); transport.connect("g2_r", 7u, sink);
        val socket = runtime.sockets.single(); socket.opened(); val connect = socket.request("connect")
        runtime.advance(60_000); assertTrue(sink.disconnected.any { it.contains("timed out") })
        socket.answer(connect, JSONObject().put("emulator", metadata()).put("connectionId", "conn-g2_r-9"))
        assertEquals("conn-g2_r-9", socket.request("disconnect").getString("connectionId")); assertTrue(sink.connected.isEmpty())
        transport.close()
    }
    @Test fun socketFailureRedactsSecretsAndClockContinuesMonotonically() {
        val runtime = TestRuntime(); val transport = EmulatorGattTransport("ws://localhost:1234", "t", runtime)
        val sink = RecordingListener(); transport.connect("g2_r", 1u, sink)
        val socket = runtime.sockets.single(); socket.opened()
        socket.answer(socket.request("connect"), JSONObject().put("emulator", metadata()).put("connectionId", "conn-g2_r-1"))
        socket.answer(socket.request("request_mtu"), JSONObject().put("mtu", 247))
        socket.answer(socket.request("wait_clock"), JSONObject().put("timeMs", 1503))
        val before = transport.nowMillis()
        socket.fail("private-token-in-a-url"); socket.flush()
        assertTrue(sink.lossDetails.single().contains("WebSocket error event"))
        assertFalse(sink.lossDetails.single().contains("private-token"))
        assertEquals("socket_error", transport.diagnostics.value.single().kind)
        assertFalse(transport.diagnostics.value.single().message.contains("private-token"))
        runtime.advance(2500)
        assertEquals(before + 2500, transport.nowMillis())
        socket.serverClosed(1006)
        assertEquals(1, sink.lossDetails.size)
        transport.close()
    }
    @Test fun onlyAbnormalBridgeLossRequestsAutomaticRetry() {
        fun connected(): Triple<EmulatorGattTransport, TestSocket, RecordingListener> {
            val runtime = TestRuntime(); val transport = EmulatorGattTransport("ws://localhost:1234", "t", runtime)
            val sink = RecordingListener(); transport.connect("g2_r", 1u, sink)
            val socket = runtime.sockets.single(); socket.opened()
            socket.answer(socket.request("connect"), JSONObject().put("emulator", metadata()).put("connectionId", "conn-g2_r-1"))
            socket.answer(socket.request("request_mtu"), JSONObject().put("mtu", 247))
            return Triple(transport, socket, sink)
        }
        connected().let { (transport, socket, sink) -> socket.fail("network lost"); socket.flush(); assertEquals(listOf(true), sink.retryable); transport.close() }
        connected().let { (transport, socket, sink) -> socket.serverClosed(1006); assertEquals(listOf(true), sink.retryable); transport.close() }
        for (code in listOf(1000, 1001, 1005, 1008, 1011, 4001)) connected().let { (transport, socket, sink) ->
            socket.serverClosed(code); assertEquals("close $code", listOf(false), sink.retryable); transport.close()
        }
        connected().let { (transport, socket, sink) ->
            socket.receive(disconnected("conn-g2_r-1"))
            assertEquals(listOf(false), sink.retryable); transport.close()
        }
        val runtime = TestRuntime(); val transport = EmulatorGattTransport("ws://localhost:1234", "t", runtime)
        val sink = RecordingListener(); transport.connect("g2_r", 2u, sink); val socket = runtime.sockets.single()
        socket.fail("HTTP 401"); socket.flush(); assertEquals(listOf(false), sink.retryable); transport.close()
    }
    @Test fun firmwareTimeoutClassificationIsNarrow() {
        val g2 = "00002760-08c2-11e1-9073-0e8ac72e0001"
        val r1 = "8ec90001-f315-4f60-9fb8-838830daea50"
        val end = byteArrayOf(0xaa.toByte(), 0x21, 0, 0, 1, 1, 0xc0.toByte(), 0, 3)
        assertEquals(300_000L, firmwareWriteTimeout(g2, end))
        assertEquals(60_000L, firmwareWriteTimeout(g2, end.copyOf().also { it[8] = 2 }))
        assertEquals(60_000L, firmwareWriteTimeout(g2, end.copyOf(8)))
        assertEquals(60_000L, firmwareWriteTimeout("unknown", end))
        assertEquals(120_000L, firmwareWriteTimeout(r1, byteArrayOf(4)))
        assertEquals(60_000L, firmwareWriteTimeout(r1, byteArrayOf(4, 0)))
    }
    @Test fun firmwareEndAndWaitClockAllowFiveMinutesButNormalWritesStayBounded() {
        fun fixture(): Triple<TestRuntime, EmulatorGattTransport, RecordingListener> {
            val runtime = TestRuntime(); val transport = EmulatorGattTransport("ws://localhost:1234", "t", runtime)
            val sink = RecordingListener(); transport.connect("g2_l", 1u, sink)
            val socket = runtime.sockets.single(); socket.opened()
            socket.answer(socket.request("connect"), JSONObject().put("emulator", metadata()).put("connectionId", "conn-g2_l-1"))
            socket.answer(socket.request("request_mtu"), JSONObject().put("mtu", 23))
            return Triple(runtime, transport, sink)
        }
        val (normalRuntime, normal, normalSink) = fixture()
        normal.write("g2_l", "00002760-08c2-11e1-9073-0e8ac72e5401", byteArrayOf(1), false)
        normalRuntime.advance(60_000); assertTrue(normalSink.writes.single().contains("timed out"))
        normal.close()
        val (runtime, ota, sink) = fixture(); val socket = runtime.sockets.single()
        val end = byteArrayOf(0xaa.toByte(), 0x21, 0, 0, 1, 1, 0xc0.toByte(), 0, 3)
        ota.write("g2_l", "00002760-08c2-11e1-9073-0e8ac72e0001", end, false)
        val initialClockRequests = socket.sent.count { it.optString("type") == "wait_clock" }
        runtime.advance(120_000); assertTrue(sink.writes.isEmpty())
        assertEquals(initialClockRequests, socket.sent.count { it.optString("type") == "wait_clock" })
        runtime.advance(180_000); assertTrue(sink.writes.single().contains("timed out"))
        ota.close()
    }
    @Test fun normalWritesRespectNegotiatedAttPayload() {
        val runtime = TestRuntime(); val transport = EmulatorGattTransport("ws://localhost:1234", "t", runtime)
        val sink = RecordingListener(); transport.connect("g2_l", 1u, sink)
        val socket = runtime.sockets.single(); socket.opened()
        socket.answer(socket.request("connect"), JSONObject().put("emulator", metadata()).put("connectionId", "conn-g2_l-1"))
        socket.answer(socket.request("request_mtu"), JSONObject().put("mtu", 23))
        transport.write("g2_l", "00002760-08c2-11e1-9073-0e8ac72e5401", ByteArray(21), false)
        assertTrue(sink.writes.single().contains("exceeds negotiated MTU")); assertTrue(socket.sent.none { it.getString("type") == "write" })
        transport.write("g2_l", "00002760-08c2-11e1-9073-0e8ac72e5401", ByteArray(20), false)
        val write = socket.request("write"); assertEquals(20, java.util.Base64.getDecoder().decode(write.getString("data")).size)
        socket.answer(write, JSONObject()); assertTrue(sink.writes.last().endsWith(":null")); transport.close()
    }
    @Test fun otaCapabilityAndLeftMicFollowExplicitBridgeMetadata() {
        val runtime = TestRuntime(); val transport = EmulatorGattTransport("ws://localhost:1234", "t", runtime)
        val sink = RecordingListener(); transport.connect("g2_r", 1u, sink); val socket = runtime.sockets.single(); socket.opened()
        val otaService = JSONObject().put("uuid", "00002760-08c2-11e1-9073-0e8ac72e1001").put("characteristics", JSONArray().put(JSONObject().put("uuid", "00002760-08c2-11e1-9073-0e8ac72e0001").put("properties", JSONArray().put("writeWithoutResponse"))))

        socket.answer(socket.request("connect"), JSONObject().put("emulator", metadata()).put("connectionId", "conn-g2_r-1").put("otaBlock", true))
        socket.answer(socket.request("request_mtu"), JSONObject().put("mtu", 247))
        assertEquals(G2OtaCapabilities(false, false), transport.g2OtaCapabilities("g2_r"))
        transport.connect("g2_l", 2u, sink)
        socket.answer(socket.request("connect"), JSONObject().put("emulator", metadata().put("g2LeftMic", true)).put("connectionId", "conn-g2_l-1").put("otaBlock", true).put("services", fullOtaProfile()))
        socket.answer(socket.request("request_mtu"), JSONObject().put("mtu", 247))
        assertEquals(G2OtaCapabilities(true, true), transport.g2OtaCapabilities("g2_l"))
        assertTrue(transport.supportsG2LeftMic("g2_l")); assertFalse(transport.supportsG2LeftMic("g2_r"))
        transport.disconnect("g2_l"); assertFalse(transport.supportsG2LeftMic("g2_l")); transport.close()
    }
    @Test fun otaBatchRejectsOversizeFramesAndWritesOneOrderedBlock() {
        fun bytes(hex: String) = hex.chunked(2).map { it.toInt(16).toByte() }.toByteArray()
        val runtime = TestRuntime(); val transport = EmulatorGattTransport("ws://localhost:1234", "t", runtime)
        val sink = RecordingListener(); transport.connect("g2_r", 1u, sink); val socket = runtime.sockets.single(); socket.opened()
        val service = JSONObject().put("uuid", "00002760-08c2-11e1-9073-0e8ac72e1001").put("characteristics", JSONArray().put(JSONObject().put("uuid", "00002760-08c2-11e1-9073-0e8ac72e0001").put("properties", JSONArray().put("writeWithoutResponse"))))

        socket.answer(socket.request("connect"), JSONObject().put("emulator", metadata()).put("connectionId", "conn-g2_r-1").put("otaBlock", true).put("services", fullOtaProfile()))
        socket.answer(socket.request("request_mtu"), JSONObject().put("mtu", 23))
        val char = "00002760-08c2-11e1-9073-0e8ac72e0001"
        val control = "aa2102030101c00002b2c1"
        transport.writeOtaBlock("g2_r", char, bytes(control + "aa21020d0101c100000102030405060708090a4419"))
        assertTrue(sink.writes.single().contains("exceeds MTU")); assertTrue(socket.sent.none { it.getString("type") == "write" })
        val block = bytes(control + "aa2102060101c10001020304c389")
        transport.writeOtaBlock("g2_r", char, block)
        val write = socket.request("write")
        assertTrue(write.getBoolean("otaBlock")); assertFalse(write.getBoolean("withResponse"))
        assertArrayEquals(block, java.util.Base64.getDecoder().decode(write.getString("data")))
        socket.answer(write, JSONObject()); assertEquals(2, sink.writes.size); assertTrue(sink.writes.last().endsWith(":null"))
        transport.close()
    }
    @Test fun normalRingRejectsBootloaderButFirmwareConnectionCanWrite() {
        val runtime = TestRuntime(); val transport = EmulatorGattTransport("ws://localhost:1234", "t", runtime)
        val sink = RecordingListener(); transport.connect("r1", 1u, sink); val socket = runtime.sockets.single(); socket.opened()
        val services = JSONArray().put(JSONObject().put("uuid", "0000fe59-0000-1000-8000-00805f9b34fb").put("characteristics", JSONArray().put(JSONObject().put("uuid", "8ec90003-f315-4f60-9fb8-838830daea50").put("properties", JSONArray().put("write").put("notify")))))

        socket.answer(socket.request("connect"), JSONObject().put("emulator", metadata()).put("connectionId", "conn-r1-1").put("services", services))
        assertTrue(sink.disconnected.single().contains("application service not found")); assertTrue(sink.connected.isEmpty())
        transport.connectFirmware("r1", FirmwareProfile.R1_DFU_BUTTONLESS, 2u, sink)
        socket.answer(socket.request("connect"), JSONObject().put("emulator", metadata()).put("connectionId", "conn-r1-2").put("services", services))
        socket.answer(socket.request("request_mtu"), JSONObject().put("mtu", 247))
        transport.write("r1", "8ec90003-f315-4f60-9fb8-838830daea50", byteArrayOf(1), true)
        val write = socket.request("write")
        socket.receive(JSONObject().put("type", "error").put("requestId", write.getString("requestId")).put("code", "ATT_ERROR").put("message", "ATT 0xFD"))
        assertTrue(sink.writes.single().contains("0xFD")); transport.close()
    }
    @Test fun firmwareProfileForAnotherDeviceIsRejectedWithoutRadioWork() {
        val runtime = TestRuntime(); val transport = EmulatorGattTransport("ws://localhost:1234", "t", runtime)
        val sink = RecordingListener()
        transport.connectFirmware("r1", FirmwareProfile.G2_OTA, 1u, sink)
        transport.connectFirmware("g2_l", FirmwareProfile.R1_DFU_BOOTLOADER, 2u, sink)
        assertEquals(2, sink.disconnected.size)
        assertTrue(sink.disconnected.all { it.contains("does not apply") })
        assertTrue(runtime.sockets.isEmpty()); transport.close()
    }
    @Test fun virtualPeersReportBondingAsUnavailable() {
        val transport = EmulatorGattTransport("ws://localhost:1234", "t", TestRuntime())
        val results = mutableListOf<String?>()
        assertFalse(transport.supportsBond)
        transport.bond("r1", results::add)
        transport.unbond("r1", results::add)
        assertEquals(listOf("Bonding is unavailable", "Bond removal is unavailable"), results)
        transport.close()
    }
    @Test fun wireBytesMatchStandardBase64Vectors() {
        val runtime = TestRuntime(); val transport = EmulatorGattTransport("ws://localhost:1234", "t", runtime)
        val sink = RecordingListener(); transport.connect("r1", 1u, sink); val socket = runtime.sockets.single(); socket.opened()
        socket.answer(socket.request("connect"), JSONObject().put("emulator", metadata()).put("connectionId", "conn-r1-1"))
        socket.answer(socket.request("request_mtu"), JSONObject().put("mtu", 517))
        val characteristic = "bae80012-4f05-4503-8e65-3af1f7329d1f"
        val all = ByteArray(256) { it.toByte() }
        for ((value, encoded) in listOf(byteArrayOf(0, 1, 2, 3, 4) to "AAECAwQ=", "hello".toByteArray() to "aGVsbG8=", all to null)) {
            transport.write("r1", characteristic, value, true)
            val write = socket.request("write")
            if (encoded != null) assertEquals(encoded, write.getString("data"))
            assertArrayEquals(value, java.util.Base64.getDecoder().decode(write.getString("data")))
            socket.answer(write, JSONObject())
        }
        val name = "00002a00-0000-1000-8000-00805f9b34fb"
        val reads = mutableListOf<Pair<ByteArray?, GattOperationException?>>()
        for (data in listOf("", java.util.Base64.getEncoder().encodeToString(all), "!!!", "A===")) {
            transport.read("r1", name) { value, error -> reads += value to error }
            socket.answer(socket.request("read"), JSONObject().put("data", data))
        }
        assertArrayEquals(byteArrayOf(), reads[0].first); assertArrayEquals(all, reads[1].first)
        assertTrue(reads.drop(2).all { it.first == null && it.second != null })
        assertEquals(4, reads.size); transport.close()
    }
    @Test fun waitClockAcceptsSafeIntegerAndRejectsMalformedTime() {
        val invalid = listOf<Any?>(null, -1, 1.5, "1503", true, 9_007_199_254_740_992L)
        for (value in invalid) {
            val runtime = TestRuntime(); val transport = EmulatorGattTransport("ws://localhost:1234", "t", runtime)
            val sink = RecordingListener(); transport.startScan(sink); val socket = runtime.sockets.single(); socket.opened()
            val request = socket.request("wait_clock")
            assertEquals(0L, request.getLong("untilMs"))
            val result = JSONObject(); if (value != null) result.put("timeMs", value)
            socket.answer(request, result)
            assertEquals(1000L, transport.nowMillis())
            assertTrue(sink.diagnostics.any { it.contains("Invalid wait_clock response") })
            val before = socket.sent.count { it.getString("type") == "wait_clock" }
            runtime.advance(1000)
            assertEquals(before + 1, socket.sent.count { it.getString("type") == "wait_clock" })
            transport.close()
        }
        run {
            val runtime = TestRuntime(); val transport = EmulatorGattTransport("ws://localhost:1234", "t", runtime)
            val sink = RecordingListener(); transport.startScan(sink); val socket = runtime.sockets.single(); socket.opened()
            val request = socket.request("wait_clock")
            socket.receive(JSONObject().put("type", "response").put("command", "wait_clock")
                .put("requestId", request.getString("requestId")).put("result", JSONObject.NULL))
            assertEquals(1000L, transport.nowMillis())
            val before = socket.sent.count { it.getString("type") == "wait_clock" }
            runtime.advance(1000)
            assertEquals(before + 1, socket.sent.count { it.getString("type") == "wait_clock" })
            transport.close()
        }
        val runtime = TestRuntime(); val transport = EmulatorGattTransport("ws://localhost:1234", "t", runtime)
        val sink = RecordingListener(); transport.startScan(sink); val socket = runtime.sockets.single(); socket.opened()
        socket.answer(socket.request("wait_clock"), JSONObject().put("timeMs", 1503))
        assertEquals("The time the SDK shows stays continuous", 1000L, transport.nowMillis())
        assertEquals(1553L, socket.request("wait_clock").getLong("untilMs"))
        transport.close()
    }
    @Test fun waitEndsWhenTheDevicesHaveRunThatLongHoweverLongThePhoneWaited() {
        val runtime = TestRuntime(); val transport = EmulatorGattTransport("ws://localhost:1234", "t", runtime)
        transport.startScan(RecordingListener()); val socket = runtime.sockets.single(); socket.opened()
        fun reach(timeMs: Long) = socket.answer(socket.request("wait_clock"), JSONObject().put("timeMs", timeMs))
        assertEquals(0L, socket.request("wait_clock").getLong("untilMs"))
        reach(1_000)
        var done = 0
        transport.scheduleAt(transport.nowMillis() + 80) { done++ }
        runtime.advance(60_000)
        reach(1_050)
        // The devices stop where the app waits, not a whole step later.
        assertEquals(1_080L, socket.request("wait_clock").getLong("untilMs"))
        assertEquals(0, done)
        reach(1_080)
        assertEquals(1, done)
        transport.close()
    }
    @Test fun phoneTimeCountsAgainOnceTheBridgeIsGone() {
        val runtime = TestRuntime(); val transport = EmulatorGattTransport("ws://localhost:1234", "t", runtime)
        transport.startScan(RecordingListener()); val socket = runtime.sockets.single(); socket.opened()
        socket.answer(socket.request("wait_clock"), JSONObject().put("timeMs", 5_000))
        var done = 0
        transport.scheduleAt(transport.nowMillis() + 5) { done++ }
        runtime.advance(5)
        assertEquals(0, done)
        socket.serverClosed(1006)
        runtime.advance(5)
        assertEquals(1, done)
        transport.close()
    }
    @Test fun bridgeWithoutTheClockCommandLeavesTheDevicesOnPhoneTime() {
        val runtime = TestRuntime(); val transport = EmulatorGattTransport("ws://localhost:1234", "t", runtime)
        val sink = RecordingListener(); transport.startScan(sink); val socket = runtime.sockets.single(); socket.opened()
        socket.receive(JSONObject().put("type", "error").put("requestId", socket.request("wait_clock").getString("requestId"))
            .put("code", "UNKNOWN_COMMAND").put("message", "unknown command wait_clock"))
        var done = 0
        transport.scheduleAt(transport.nowMillis() + 5) { done++ }
        runtime.advance(5)
        assertEquals(1, done)
        runtime.advance(5_000)
        assertEquals(1, socket.sent.count { it.getString("type") == "wait_clock" })
        assertTrue(sink.diagnostics.isEmpty()); assertTrue(transport.diagnostics.value.isEmpty())
        transport.close()
    }
    @Test fun rejectsMismatchedResponseAndNotificationMetadata() {
        val runtime = TestRuntime(); val transport = EmulatorGattTransport("ws://localhost:1234", "t", runtime)
        val sink = RecordingListener(); transport.connect("r1", 1u, sink);
        val socket = runtime.sockets.single(); socket.opened(); val connect = socket.request("connect")
        socket.receive(JSONObject().put("type", "response").put("requestId", connect.getString("requestId")).put("command", "write").put("result", JSONObject()))
        assertTrue(sink.connected.isEmpty()); assertTrue(sink.disconnected.single().contains("Invalid bridge message"))
        transport.connect("r1", 2u, sink); socket.answer(socket.request("connect"), JSONObject().put("emulator", metadata()).put("connectionId", "conn-r1-2")); socket.answer(socket.request("request_mtu"), JSONObject().put("mtu", 247))
        socket.receive(JSONObject().put("type", "notification").put("connectionId", "conn-r1-2").put("peer", "g2_r").put("characteristic", "a").put("data", "AQ==").put("length", 1))
        socket.receive(JSONObject().put("type", "notification").put("connectionId", "conn-r1-2").put("peer", "r1").put("characteristic", "a").put("data", "AQ==").put("length", 2))
        socket.receive(JSONObject().put("type", "notification").put("connectionId", "conn-r1-2").put("peer", "r1").put("characteristic", "a").put("data", "AQ==").put("length", 1).put("seq", -1))
        assertTrue(sink.notifications.isEmpty()); assertEquals(4, sink.diagnostics.size); transport.close()
    }
    @Test fun rejectsWriteAndSubscribeResponsesForAnotherConnection() {
        val runtime = TestRuntime(); val transport = EmulatorGattTransport("ws://localhost:1234", "t", runtime)
        val sink = RecordingListener(); transport.connect("r1", 2u, sink);
        val socket = runtime.sockets.single(); socket.opened(); socket.answer(socket.request("connect"), JSONObject().put("emulator", metadata()).put("connectionId", "conn-r1-2")); socket.answer(socket.request("request_mtu"), JSONObject().put("mtu", 247))
        transport.subscribe("r1", "bae80013-4f05-4503-8e65-3af1f7329d1f"); socket.answer(socket.request("subscribe"), JSONObject().put("connectionId", "wrong")); assertTrue(sink.subscribed.single().contains("Invalid bridge message"))
        transport.write("r1", "bae80012-4f05-4503-8e65-3af1f7329d1f", byteArrayOf(1, 2), true); socket.answer(socket.request("write"), JSONObject().put("written", 1)); assertTrue(sink.writes.single().contains("Invalid write"))
        transport.close()
    }
    @Test fun advertisementPreservesRealAddressButRejectsMalformedAddress() {
        val runtime = TestRuntime(); val transport = EmulatorGattTransport("ws://localhost:1234", "t", runtime)
        val sink = RecordingListener(); transport.startScan(sink); val socket = runtime.sockets.single(); socket.opened()
        socket.answer(socket.request("scan_start"), JSONObject().put("advertisements", JSONArray()))
        socket.receive(JSONObject().put("type", "advertisement").put("advertisement", advertisement("g2_r").put("address", "02:45:76:00:02:01")))
        socket.receive(JSONObject().put("type", "advertisement").put("advertisement", advertisement("r1").put("address", "not-a-mac")))
        assertEquals(listOf("g2_r:02:45:76:00:02:01"), sink.addresses); transport.close()
    }
    @Test fun rejectsQemuOrRenodeWithoutFirmwareAndDisconnectsAllocatedPeer() {
        listOf(JSONObject().put("backend", "qemu").put("executesFirmware", true), JSONObject().put("backend", "renode").put("executesFirmware", false)).forEach { meta ->
            val runtime = TestRuntime(); val transport = EmulatorGattTransport("ws://localhost:1234", "t", runtime)
            val sink = RecordingListener(); transport.connect("g2_r", 3u, sink);
            val socket = runtime.sockets.single(); socket.opened(); socket.answer(socket.request("connect"), JSONObject().put("emulator", meta).put("connectionId", "conn-g2_r-3"))
            assertTrue(sink.connected.isEmpty()); assertTrue(sink.disconnected.single().contains("needs the original firmware on Renode")); assertEquals("conn-g2_r-3", socket.request("disconnect").getString("connectionId"))
            assertEquals(EmulatorCapabilities(), transport.capabilities.value); assertTrue(transport.connections.value.isEmpty())
            val diagnostic = transport.diagnostics.value.single()
            assertEquals("protocol_error", diagnostic.kind); assertEquals("g2_r", diagnostic.peer); assertEquals(3uL, diagnostic.generation)
            assertTrue(diagnostic.message.contains("needs the original firmware on Renode")); transport.close()
        }
    }
    @Test fun sessionReadIsBoundedAndCloseTerminatesPendingOperations() = runBlocking {
        val runtime = TestRuntime(); val transport = EmulatorGattTransport("ws://localhost:1234", "t", runtime)
        val sdk = EvenRealities(transport); sdk.startScan(); val socket = runtime.awaitSocket(); socket.opened()
        suspend fun command(type: String, count: Int) = withTimeout(5000) {
            while (true) { val matches = synchronized(socket.sent) { socket.sent.filter { it.optString("type") == type } }; if (matches.size >= count) return@withTimeout matches[count - 1]; delay(5) }
            error("unreachable")
        }
        try {
            socket.answer(command("scan_start", 1), JSONObject().put("advertisements", JSONArray().put(advertisement("g2_l").put("name", "Even G2_S21_L_0201"))))
            withTimeout(5000) { sdk.snapshot.first { it.devices.any { d -> d.deviceId == "g2_l" } } }
            sdk.connect(DeviceRole.G2_LEFT, "g2_l"); socket.answer(command("connect", 1), JSONObject().put("emulator", metadata()).put("connectionId", "conn-g2_l-1"))
            socket.answer(command("request_mtu", 1), JSONObject().put("mtu", 247)); socket.answer(command("subscribe", 1), JSONObject()); socket.answer(command("subscribe", 2), JSONObject())
            withTimeout(5000) { sdk.snapshot.first { it.links.any { l -> l.role == DeviceRole.G2_LEFT && l.phase == LinkPhase.READY } } }
            socket.acknowledgeFirstHeartbeat()
            val denied = runCatching { sdk.readCharacteristic(DeviceRole.G2_LEFT, "00002760-08c2-11e1-9073-0e8ac72e5402") }.exceptionOrNull()
            assertEquals("characteristic_not_readable", (denied as GattOperationException).code)
            val read = async(start = CoroutineStart.UNDISPATCHED) { sdk.readCharacteristic(DeviceRole.G2_LEFT, DEVICE_NAME_CHARACTERISTIC) }
            socket.answer(command("read", 1), JSONObject().put("data", java.util.Base64.getEncoder().encodeToString("Even".toByteArray())))
            assertEquals("Even", String(withTimeout(5000) { read.await() }))
            val active = async(start = CoroutineStart.UNDISPATCHED) { runCatching { sdk.sendRawConfirmed(DeviceRole.G2_LEFT, "00002760-08c2-11e1-9073-0e8ac72e5401", byteArrayOf(1)) } }
            command("write", 2)
            val pending = (1..32).map { async(start = CoroutineStart.UNDISPATCHED) { runCatching { sdk.readCharacteristic(DeviceRole.G2_LEFT, DEVICE_NAME_CHARACTERISTIC) } } }
            val overflow = async(start = CoroutineStart.UNDISPATCHED) { runCatching { sdk.readCharacteristic(DeviceRole.G2_LEFT, DEVICE_NAME_CHARACTERISTIC) } }
            assertEquals("queue_overflow", (withTimeout(5000) { overflow.await() }.exceptionOrNull() as GattOperationException).code)
            sdk.close()
            assertEquals("transport_disposed", (withTimeout(5000) { active.await() }.exceptionOrNull() as GattOperationException).code)
            pending.forEach { assertEquals("transport_disposed", (withTimeout(5000) { it.await() }.exceptionOrNull() as GattOperationException).code) }
            assertTrue(sdk.snapshot.value.closed); assertTrue(sdk.snapshot.value.links.none { it.phase == LinkPhase.READY })
            assertEquals("transport_disposed", (runCatching { sdk.startScan() }.exceptionOrNull() as GattOperationException).code)
            assertEquals("transport_disposed", (runCatching { sdk.connect(DeviceRole.G2_LEFT, "g2_l") }.exceptionOrNull() as GattOperationException).code)
        } finally { sdk.close() }
    }
    @Test fun overflowingRawWritesDoNotFailAcceptedFifoQueue() = runBlocking {
        val runtime = TestRuntime(); val transport = EmulatorGattTransport("ws://localhost:1234", "t", runtime)
        val sdk = EvenRealities(transport); sdk.startScan(); val socket = runtime.awaitSocket(); socket.opened()
        suspend fun command(type: String, count: Int) = withTimeout(5000) {
            while (true) { val matches = synchronized(socket.sent) { socket.sent.filter { it.optString("type") == type } }; if (matches.size >= count) return@withTimeout matches[count - 1]; delay(5) }
            error("unreachable")
        }
        try {
            socket.answer(command("scan_start", 1), JSONObject().put("advertisements", JSONArray().put(advertisement("g2_l").put("name", "Even G2_S21_L_0201"))))
            withTimeout(5000) { sdk.snapshot.first { it.devices.any { d -> d.deviceId == "g2_l" } } }
            sdk.connect(DeviceRole.G2_LEFT, "g2_l"); socket.answer(command("connect", 1), JSONObject().put("emulator", metadata()).put("connectionId", "conn-g2_l-1"))
            socket.answer(command("request_mtu", 1), JSONObject().put("mtu", 247)); socket.answer(command("subscribe", 1), JSONObject()); socket.answer(command("subscribe", 2), JSONObject())
            withTimeout(5000) { sdk.snapshot.first { it.links.any { l -> l.role == DeviceRole.G2_LEFT && l.phase == LinkPhase.READY } } }
            socket.acknowledgeFirstHeartbeat()
            val accepted = (1..33).map { value -> async(start = CoroutineStart.UNDISPATCHED) { runCatching { sdk.sendRawConfirmed(DeviceRole.G2_LEFT, "00002760-08c2-11e1-9073-0e8ac72e5401", byteArrayOf(value.toByte())) } } }
            val overflow = async(start = CoroutineStart.UNDISPATCHED) { runCatching { sdk.sendRawConfirmed(DeviceRole.G2_LEFT, "00002760-08c2-11e1-9073-0e8ac72e5401", byteArrayOf(34)) } }
            assertEquals("queue_overflow", (withTimeout(5000) { overflow.await() }.exceptionOrNull() as GattOperationException).code)
            for (value in 1..33) {
                val write = command("write", value + 1)
                assertArrayEquals(byteArrayOf(value.toByte()), java.util.Base64.getDecoder().decode(write.getString("data")))
                socket.answer(write, JSONObject()); assertTrue(withTimeout(5000) { accepted[value - 1].await() }.isSuccess)
            }
            assertTrue(sdk.snapshot.value.links.any { it.role == DeviceRole.G2_LEFT && it.phase == LinkPhase.READY })
        } finally { sdk.close() }
    }
    @Test fun acknowledgedWriteSucceedsWhileQueuedWriteFailsOnImmediateDisconnect() = runBlocking {
        val runtime = TestRuntime(); val transport = EmulatorGattTransport("ws://localhost:1234", "t", runtime)
        EvenRealities(transport).use { sdk ->
            sdk.startScan(); val socket = runtime.awaitSocket(); socket.opened()
            suspend fun waitCommand(type: String, count: Int) = withTimeout(5000) {
                while (true) { val matches = synchronized(socket.sent) { socket.sent.filter { it.optString("type") == type } }; if (matches.size >= count) return@withTimeout matches.last(); delay(5) }
                error("unreachable")
            }
            val scan = waitCommand("scan_start", 1)
            socket.answer(scan, JSONObject().put("advertisements", JSONArray().put(advertisement("g2_l").put("name", "Even G2_S21_L_0201"))))
            withTimeout(5000) { sdk.snapshot.first { it.devices.any { d -> d.deviceId == "g2_l" } } }
            sdk.connect(DeviceRole.G2_LEFT, "g2_l"); socket.answer(waitCommand("connect", 1), JSONObject().put("emulator", metadata()).put("connectionId", "conn-g2_l-1"))
            socket.answer(waitCommand("request_mtu", 1), JSONObject().put("mtu", 247))
            socket.answer(waitCommand("subscribe", 1), JSONObject()); socket.answer(waitCommand("subscribe", 2), JSONObject())
            withTimeout(5000) { sdk.snapshot.first { snap -> snap.links.any { it.role == DeviceRole.G2_LEFT && it.phase == LinkPhase.READY } } }
            socket.acknowledgeFirstHeartbeat()
            val first = async(start = CoroutineStart.UNDISPATCHED) { runCatching { sdk.sendRawConfirmed(DeviceRole.G2_LEFT, "00002760-08c2-11e1-9073-0e8ac72e5401", byteArrayOf(1)) } }
            val second = async(start = CoroutineStart.UNDISPATCHED) { runCatching { sdk.sendRawConfirmed(DeviceRole.G2_LEFT, "00002760-08c2-11e1-9073-0e8ac72e5401", byteArrayOf(2)) } }
            val write = waitCommand("write", 2)
            socket.answer(write, JSONObject()); socket.receive(disconnected("conn-g2_l-1"))
            assertTrue(withTimeout(5000) { first.await() }.isSuccess)
            val secondError = withTimeout(5000) { second.await() }.exceptionOrNull()
            assertEquals("disconnected", (secondError as? GattOperationException)?.code)
            withTimeout(5000) { sdk.snapshot.first { snap -> snap.links.any { it.role == DeviceRole.G2_LEFT && it.phase != LinkPhase.READY } } }
        }
        Unit
    }
}
