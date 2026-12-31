package dev.h82.evenrealities

import java.util.Base64
import okhttp3.Request
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import okio.ByteString
import org.json.JSONObject
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.filter
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.CancellableContinuation
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.withContext
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException
import java.util.concurrent.atomic.AtomicBoolean
import dev.h82.evenrealities.bindings.DeviceRole
import dev.h82.evenrealities.bindings.SdkException
import dev.h82.evenrealities.bindings.validateRawCharacteristic

/** Sanitized transport diagnostics. Never contains payloads or credentials. */
data class GattDiagnostic(val kind: String, val message: String, val peer: String? = null, val generation: ULong? = null)

/** Capabilities of an accepted original-firmware Renode bridge. */
data class EmulatorCapabilities(
    val backend: String = "renode", val executesFirmware: Boolean = true,
    val bondControl: Boolean = false, val modeledRingBinding: Boolean = false,
    val macAddress: Boolean = true, val g2LeftMic: Boolean = false,
    val g2Ota: Boolean = false, val r1Dfu: Boolean = true,
)
data class EmulatorConnectionMetadata(
    val peer: String, val connectionId: String, val generation: ULong, val sessionGeneration: ULong,
    val mtu: Int, val name: String, val address: String, val connected: Boolean,
    val capabilities: EmulatorCapabilities,
)

data class EmulatorGattNotification(val characteristic: String, val data: ByteArray, val timeMs: Long, val sequence: ULong?)

private const val MAX_DEVICE_TIME = 9_007_199_254_740_991L
/** How far the devices may run while the app waits for nothing sooner. */
private const val CLOCK_STEP_MS = 50L
private const val CLOCK_RETRY_MS = 1_000L

internal fun firmwareWriteTimeout(characteristic: String, data: ByteArray): Long {
    val g2Ota = characteristic.equals("00002760-08c2-11e1-9073-0e8ac72e0001", true)
    val r1Control = characteristic.equals("8ec90001-f315-4f60-9fb8-838830daea50", true)
    return when {
        g2Ota && data.size >= 9 && data[0] == 0xaa.toByte() && data[1] == 0x21.toByte() &&
            data[4] == 1.toByte() && data[5] == 1.toByte() && data[6] == 0xc0.toByte() && data[8] == 3.toByte() -> 300_000
        r1Control && data.contentEquals(byteArrayOf(4)) -> 120_000
        else -> 60_000
    }
}

/** A generation-fenced raw connection view. The primary companion session remains role-based. */
class EmulatorConnectionHandle internal constructor(
    private val transport: EmulatorGattTransport,
    val metadata: EmulatorConnectionMetadata,
    internal val events: MutableSharedFlow<EmulatorGattNotification>,
) {
    internal val explicitlyClosed = AtomicBoolean(false)
    val generation: ULong get() = metadata.generation
    val connected: Boolean get() = !explicitlyClosed.get() && transport.isHandleActive(this)
    /** No replay; queued events are discarded when this generation is no longer active. */
    val notifications: Flow<EmulatorGattNotification> = events.filter { connected }
    suspend fun subscribe(characteristic: String) = transport.handleOperation(this, "subscribe", characteristic, null, false)
    suspend fun write(characteristic: String, data: ByteArray, withResponse: Boolean = false) =
        transport.handleOperation(this, "write", characteristic, data.copyOf(), withResponse)
    fun disconnect() { if (explicitlyClosed.compareAndSet(false, true)) transport.disconnectHandle(this) }
}

/** A raw-GATT connection to a firmware emulator bridge. */
class EmulatorGattTransport internal constructor(url: String, internal val token: String, private val runtime: BridgeRuntime) : GattTransport {
    constructor(url: String, token: String) : this(url, token, AndroidBridgeRuntime())
    private val _capabilities = MutableStateFlow(EmulatorCapabilities())
    val capabilities: StateFlow<EmulatorCapabilities> = _capabilities.asStateFlow()
    private val _connections = MutableStateFlow<Map<String, EmulatorConnectionMetadata>>(emptyMap())
    val connections: StateFlow<Map<String, EmulatorConnectionMetadata>> = _connections.asStateFlow()
    private val _diagnostics = MutableStateFlow<List<GattDiagnostic>>(emptyList())
    /** Most recent 100 sanitized connection diagnostics. */
    val diagnostics: StateFlow<List<GattDiagnostic>> = _diagnostics.asStateFlow()
    private fun recordDiagnostic(kind: String, message: String, peer: String? = null, generation: ULong? = null) {
        synchronized(lock) {
            val safePeer = peer?.takeIf { it in setOf("g2_r", "g2_l", "r1") }
            _diagnostics.value = (_diagnostics.value + GattDiagnostic(kind, message, safePeer, generation)).takeLast(100)
        }
    }
    private data class Link(val peer: String, val generation: ULong, val listener: GattTransport.Listener, var connectionId: String = "", var characteristics: Set<String>? = null, var inventory: Map<java.util.UUID, Set<java.util.UUID>>? = null, var mtu: Int = 23, var ota: G2OtaCapabilities = G2OtaCapabilities(), var leftMic: Boolean = false, val notifications: MutableSharedFlow<EmulatorGattNotification> = MutableSharedFlow(extraBufferCapacity = 128), val handleMutex: Mutex = Mutex(), var handleOperations: Int = 0)
    private data class DeferredConnect(val id: String, val generation: ULong, val listener: GattTransport.Listener, val firmware: Boolean)
    private data class PendingSocketFailure(val socket: WebSocket, val reason: String, val retryable: Boolean, val settle: Runnable)
    private data class Pending(val callback: (JSONObject?, String?) -> Unit, val timeout: Runnable, val message: JSONObject)
    private val lock = Any()
    private val links = mutableMapOf<String, Link>()
    private val pending = mutableMapOf<String, Pending>()
    private val handleWaiters = mutableMapOf<String, MutableSet<CancellableContinuation<Unit>>>()
    private val retiredHandleReasons = LinkedHashMap<String, String>()
    private fun failHandleWaiters(connectionId: String, code: String, message: String) {
        val waiters = synchronized(lock) {
            if (connectionId.isNotEmpty()) {
                retiredHandleReasons[connectionId] = code
                while (retiredHandleReasons.size > 100) retiredHandleReasons.remove(retiredHandleReasons.keys.first())
            }
            handleWaiters.remove(connectionId)?.toList().orEmpty()
        }
        waiters.forEach { if (it.isActive) it.resumeWithException(GattOperationException(code, message)) }
    }

    private val timedOutConnects = LinkedHashMap<String, String>()
    private val deferredConnections = LinkedHashMap<String, DeferredConnect>()
    private val deferred = mutableListOf<JSONObject>()
    private var listener: GattTransport.Listener? = null
    private var nextId = 0L
    private val clock = DeviceClock(runtime)
    private var ready = false
    private var reportedModeledBinding: Boolean? = null
    private var closed = false
    @Volatile private var scanning = false
    private val initialRequest: Request
    private var socket: WebSocket? = null
    private var socketFailure: PendingSocketFailure? = null

    init {
        require(url.startsWith("ws://") || url.startsWith("wss://")) { "Expected a WebSocket URL" }
        require(token.isNotBlank()) { "A bridge token is required" }
        initialRequest = Request.Builder().url(url).header("Authorization", "Bearer $token").build()
    }
    private fun ensureSocket() {
        if (closed || socket != null) return
        socket = runtime.open(initialRequest, object : WebSocketListener() {
            override fun onOpen(webSocket: WebSocket, response: Response) {
                val queued = synchronized(lock) {
                    if (closed || socket !== webSocket) { webSocket.close(1000, ""); return }
                    ready = true
                    deferred.toList().also { deferred.clear() }
                }
                queued.forEach { message ->
                    if (!webSocket.send(message.toString())) {
                        val failed = synchronized(lock) { pending.remove(message.optString("requestId")) }
                        failed?.let { runtime.cancel(it.timeout); it.callback(null, "Bridge send failed") }
                    }
                }
                waitClock()
            }
            override fun onMessage(webSocket: WebSocket, text: String) {
                synchronized(lock) { if (!closed && socket === webSocket) onMessage(text) }
            }
            override fun onMessage(webSocket: WebSocket, bytes: ByteString) {
                synchronized(lock) { if (!closed && socket === webSocket) { recordDiagnostic("malformed_message", "Invalid bridge message"); listener?.diagnostic("Invalid bridge message") } }
            }
            override fun onClosing(webSocket: WebSocket, code: Int, reason: String) { webSocket.close(code, reason) }
            override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
                val authCode = response?.code?.takeIf { it == 401 || it == 403 }
                    ?: Regex("\\b(401|403)\\b").find(t.message.orEmpty())?.value?.toIntOrNull()
                val reason = when (authCode) { 401 -> "HTTP 401 Unauthorized"; 403 -> "HTTP 403 Forbidden"; else -> "WebSocket error event" }
                deferSocketFailure(webSocket, reason, authCode == null)
            }
            override fun onClosed(webSocket: WebSocket, code: Int, reason: String) {
                val detail = when (reason) { "Connection reset by peer", "bridge shutting down" -> ": $reason"; else -> "" }
                val safeCode = if (code in 1000..4999) " ($code$detail)" else ""
                val deferred = synchronized(lock) {
                    val saved = socketFailure?.takeIf { it.socket === webSocket }
                    if (saved != null) { socketFailure = null; runtime.cancel(saved.settle) }
                    saved
                }
                val finalReason = if (deferred != null && !deferred.retryable) deferred.reason else "Bridge disconnected$safeCode"
                // 1006 means the network dropped the socket. With any other code the bridge closed it on purpose.
                failSocket(webSocket, finalReason, (deferred?.retryable ?: true) && code == 1006)
            }
        })
    }
    private fun request(type: String, body: JSONObject = JSONObject(), timeoutMs: Long = 60_000, callback: (JSONObject?, String?) -> Unit = { _, _ -> }) {
        synchronized(lock) {
            if (closed) { callback(null, "Bridge is closed"); return }
            val id = "android-${++nextId}"
            val message = JSONObject(body.toString()).put("type", type).put("requestId", id)
            val timeout = Runnable {
                val expired = synchronized(lock) {
                    val wasDeferred = deferred.removeAll { it.optString("requestId") == id }
                    pending.remove(id)?.also { item ->
                        if (!wasDeferred && item.message.optString("type") == "connect") {
                            timedOutConnects[id] = item.message.optString("peer")
                            while (timedOutConnects.size > 128) timedOutConnects.remove(timedOutConnects.keys.first())
                        }
                    }
                }
                expired?.callback?.invoke(null, "Bridge $type timed out")
            }
            pending[id] = Pending(callback, timeout, message)
            runtime.schedule(timeout, timeoutMs)
            if (ready) {
                if (socket?.send(message.toString()) != true) {
                    pending.remove(id); runtime.cancel(timeout); callback(null, "Bridge send failed")
                }
            } else { deferred.add(message); ensureSocket() }
        }
    }
    override val executesFirmware: Boolean get() = true
    /** The emulator brings its own radio, so the phone's adapter and permissions do not matter. */
    override fun bluetoothReady(): Boolean = true
    override fun supportsR1Dfu(id: String): Boolean = capabilities.value.r1Dfu
    override fun nowMillis(): Long = clock.now()
    override fun scheduleAt(atMillis: Long, action: () -> Unit): () -> Unit = clock.scheduleAt(atMillis, action)
    /** Reads the devices' time, then lets them run to the next thing the app waits for. */
    private fun waitClock(untilMs: Long = 0) {
        val current = synchronized(lock) { socket.takeIf { ready && !closed } } ?: return
        fun isCurrent() = synchronized(lock) { ready && !closed && socket === current }
        request("wait_clock", JSONObject().put("untilMs", minOf(untilMs, MAX_DEVICE_TIME)), timeoutMs = 300_000) { result, error ->
            if (!isCurrent()) return@request
            if (result != null) {
                val time = (result.get("timeMs") as Number).toLong()
                clock.follow(time)
                // What the devices sent and what just came due must be handled first: it can set an earlier deadline.
                settle { if (isCurrent()) waitClock(time + (clock.untilNextMs() ?: CLOCK_STEP_MS).coerceIn(1, CLOCK_STEP_MS)) }
            } else {
                clock.unfollow()
                // A bridge that does not know the command leaves the devices on phone time.
                if (error?.contains("unknown", ignoreCase = true) == true) return@request
                if (error == "Invalid wait_clock response") listener?.diagnostic(error)
                runtime.schedule(Runnable { if (isCurrent()) waitClock() }, CLOCK_RETRY_MS)
            }
        }
    }
    private fun settle(then: () -> Unit) {
        val waiting = synchronized(lock) { (links.values.map { it.listener } + listOfNotNull(listener)).distinct() }
        waiting.foldRight(then) { next, rest -> { next.settled(rest) } }()
    }
    private fun advertisement(value: JSONObject) {
        if (!scanning) return
        val metadata = value.optJSONObject("emulator") ?: return
        if (metadata.optString("backend") != "renode" || !metadata.optBoolean("executesFirmware", metadata.optBoolean("executes_firmware"))) return
        listener?.let { reportModeledBinding(metadata, it) }
        val peer = value.optString("peer")
        if (peer in setOf("g2_r", "g2_l", "r1")) {
            listener?.discovered(peer, value.optString("name"), value.optInt("rssi", 0))
            val address = value.optString("address")
            if (address.matches(Regex("(?i)^[0-9a-f]{2}(:[0-9a-f]{2}){5}$"))) listener?.discoveredAddress(peer, address)
        }
    }
    private fun reportModeledBinding(metadata: JSONObject, target: GattTransport.Listener) {
        val supported = metadata.opt("modeledRingBinding") == true
        val changed = synchronized(lock) {
            _capabilities.value = _capabilities.value.copy(modeledRingBinding = supported)
            if (reportedModeledBinding == supported) false
            else { reportedModeledBinding = supported; true }
        }
        if (changed) target.modeledRingBindingSupported(supported)
    }
    private fun releaseLateAllocation(requestId: String, message: JSONObject) {
        val allocated = message.optJSONObject("result")?.opt("connectionId") as? String ?: return
        val matches = synchronized(lock) {
            val peer = timedOutConnects[requestId]
            if (peer in setOf("g2_r", "g2_l", "r1") && allocated.matches(Regex("conn-${peer}-[1-9][0-9]{0,9}"))) {
                timedOutConnects.remove(requestId); true
            } else false
        }
        if (matches) request("disconnect", JSONObject().put("connectionId", allocated))
    }
    private fun onMessage(raw: String) {
        val message = try { JSONObject(raw) } catch (_: Exception) { recordDiagnostic("malformed_message", "Invalid bridge message"); return listener?.diagnostic("Invalid bridge message") ?: Unit }
        if (!dev.h82.evenrealities.bindings.isValidGattServerMessage(raw)) {
            recordDiagnostic("malformed_message", "Invalid bridge message")
            val type = message.opt("type") as? String
            val requestId = message.opt("requestId") as? String
            val entry = if (type in setOf("response", "error") && requestId != null) synchronized(lock) { pending.remove(requestId) } else null
            if (entry != null) {
                runtime.cancel(entry.timeout)
                // A malformed connect reply can still identify a bridge allocation. Release
                // only an ID for the peer we requested; never trust arbitrary server text.
                if (entry.message.optString("type") == "connect") {
                    val peer = entry.message.optString("peer")
                    val allocated = message.optJSONObject("result")?.opt("connectionId") as? String
                    if (peer in setOf("g2_r", "g2_l", "r1") && allocated != null && allocated.matches(Regex("conn-${peer}-[1-9][0-9]{0,9}"))) {
                        request("disconnect", JSONObject().put("connectionId", allocated))
                    }
                }
                val reason = if (entry.message.optString("type") == "wait_clock") "Invalid wait_clock response" else "Invalid bridge message"
                listener?.diagnostic(reason)
                entry.callback(null, reason)
            } else {
                if (type == "response" && message.optString("command") == "connect" && requestId != null) releaseLateAllocation(requestId, message)
                listener?.diagnostic("Invalid bridge message")
            }
            return
        }
        when (message.optString("type")) {
            "advertisement" -> message.optJSONObject("advertisement")?.let(::advertisement)
            "response", "error" -> {
                val requestId = message.optString("requestId")
                val entry = synchronized(lock) { pending.remove(requestId) }
                if (entry == null) {
                    if (message.optString("type") == "response" && message.optString("command") == "connect") {
                        releaseLateAllocation(requestId, message)
                    } else if (message.optString("type") == "response" && message.optString("command") == "scan_start" && !validScanResult(message.optJSONObject("result"))) {
                        listener?.diagnostic("Invalid bridge message")
                    }
                    return
                }
                runtime.cancel(entry.timeout)
                val error = when {
                    message.optString("type") == "error" -> {
                        val messageText = message.optString("message")
                        when {
                            messageText.contains("0xFD", ignoreCase = true) -> "GATT write failed (ATT 0xFD)"
                            entry.message.optString("type") == "wait_clock" && messageText.contains("unknown", ignoreCase = true) -> "unknown command"
                            else -> "Bridge request failed"
                        }
                    }
                    message.optString("command") != entry.message.optString("type") -> "Bridge response command mismatch"
                    message.optJSONObject("result") == null -> "Invalid bridge response result"
                    else -> null
                }
                val result = if (error == null) message.optJSONObject("result") else null
                val shapeError = if (result != null) invalidResponse(entry.message, result) else null
                if (shapeError != null) listener?.diagnostic(shapeError)
                entry.callback(if (shapeError == null) result else null, error ?: shapeError)
            }
            "notification" -> {
                val connection = message.optString("connectionId")
                val link = synchronized(lock) { links.values.firstOrNull { it.connectionId == connection } } ?: return
                if (message.has("peer") && message.optString("peer") != link.peer) { link.listener.diagnostic("Bridge notification peer mismatch"); return }
                val encoded = message.opt("data") as? String
                val bytes = try { if (encoded == null) null else Base64.getDecoder().decode(encoded) } catch (_: IllegalArgumentException) { null }
                val characteristic = message.opt("characteristic") as? String
                val declaredLength = message.opt("length")
                val seq = message.opt("seq")
                val timestamp = message.opt("timeMs")
                if (bytes == null || characteristic.isNullOrBlank() ||
                    (declaredLength != null && (declaredLength !is Number || declaredLength.toLong() != bytes.size.toLong() || declaredLength.toDouble() != bytes.size.toDouble())) ||
                    (seq != null && (seq !is Number || seq.toDouble() < 0 || seq.toDouble() > 9_007_199_254_740_991.0 || seq.toDouble() % 1.0 != 0.0)) ||
                    (timestamp != null && (timestamp !is Number || timestamp.toDouble() < 0 || timestamp.toDouble() > 9_007_199_254_740_991.0 || timestamp.toDouble() % 1.0 != 0.0)) ||
                    (link.characteristics != null && characteristic.lowercase() !in link.characteristics!!)) {
                    link.listener.diagnostic("Invalid bridge notification data"); return
                }
                val sequence = (seq as? Number)?.toLong()?.toULong()
                link.notifications.tryEmit(EmulatorGattNotification(characteristic, bytes.copyOf(), message.getLong("timeMs"), sequence))
                link.listener.notification(link.peer, link.generation, characteristic, bytes, sequence)
            }
            "disconnected" -> {
                val connection = message.optString("connectionId")
                val link = synchronized(lock) { links.values.firstOrNull { it.connectionId == connection }?.also { links.remove(it.peer); _connections.value = _connections.value - it.peer } } ?: return
                failHandleWaiters(link.connectionId, "disconnected", "Device disconnected")
                link.listener.transportLost(link.peer, link.generation, "Device disconnected", false)
            }
        }
    }
    private fun validScanResult(result: JSONObject?): Boolean {
        if (result == null || result.opt("scanning") !is Boolean) return false
        val advertisements = result.optJSONArray("advertisements") ?: return false
        return (0 until advertisements.length()).all { advertisements.optJSONObject(it) != null }
    }
    private fun invalidResponse(request: JSONObject, result: JSONObject): String? {
        val type = request.optString("type")
        if (type == "scan_start") return if (validScanResult(result)) null else "Invalid scan response"
        if (type == "wait_clock") {
            val value = result.opt("timeMs")
            val number = (value as? Number)?.toDouble()
            return if (number == null || !number.isFinite() || number < 0 || number > 9_007_199_254_740_991.0 || number % 1.0 != 0.0) "Invalid wait_clock response" else null
        }
        if (type !in setOf("subscribe", "write", "read", "request_mtu")) return null
        if (result.optString("connectionId") != request.optString("connectionId")) return "Bridge response connection mismatch"
        return when (type) {
            "read" -> {
                val data = result.opt("data") as? String
                val valid = data != null && runCatching { Base64.getDecoder().decode(data) }.isSuccess
                if (!result.optString("characteristic").equals(request.optString("characteristic"), true) || !valid) "Invalid read response" else null
            }
            "subscribe" -> if (!result.optString("characteristic").equals(request.optString("characteristic"), true) || result.opt("subscribed") != true) "Invalid subscription response" else null
            "write" -> {
                val expected = try { Base64.getDecoder().decode(request.optString("data")).size } catch (_: IllegalArgumentException) { -1 }
                val written = result.opt("written")
                if (!result.optString("characteristic").equals(request.optString("characteristic"), true) || written !is Number || written.toDouble() != expected.toDouble() || result.opt("withResponse") != request.opt("withResponse")) "Invalid write response" else null
            }
            "request_mtu" -> {
                val mtu = result.opt("mtu"); val previous = result.opt("previousMtu")
                if (mtu !is Number || mtu.toDouble() % 1.0 != 0.0 || mtu.toInt() !in 23..517 || previous !is Number || previous.toDouble() % 1.0 != 0.0 || previous.toInt() !in 23..517) "Invalid bridge MTU" else null
            }
            else -> null
        }
    }
    private fun deferSocketFailure(failed: WebSocket, reason: String, retryable: Boolean) {
        synchronized(lock) {
            if (closed || socket !== failed || socketFailure != null) return
            recordDiagnostic("socket_error", reason)
            ready = false
            lateinit var settle: Runnable
            settle = Runnable {
                val saved = synchronized(lock) {
                    socketFailure?.takeIf { it.socket === failed && it.settle === settle }?.also { socketFailure = null }
                } ?: return@Runnable
                failSocket(failed, saved.reason, saved.retryable)
            }
            socketFailure = PendingSocketFailure(failed, reason, retryable, settle)
            runtime.schedule(settle, 0)
        }
    }
    private fun failSocket(failed: WebSocket, reason: String, retryable: Boolean) {
        val (requests, active) = synchronized(lock) {
            if (closed || socket !== failed) return
            socketFailure?.let { runtime.cancel(it.settle) }; socketFailure = null
            socket = null
            ready = false
            reportedModeledBinding = null
            _capabilities.value = _capabilities.value.copy(modeledRingBinding = false)
            timedOutConnects.clear()
            deferred.clear()
            pending.values.toList().also { pending.clear() } to links.values.toList().also { links.clear(); _connections.value = emptyMap() }
        }
        clock.unfollow()
        // Notify established links first so the session advances their generations before
        // failures from old pending operations can be delivered.
        active.forEach { it.listener.transportLost(it.peer, it.generation, reason, retryable) }
        active.forEach { failHandleWaiters(it.connectionId, "disconnected", "Bridge disconnected") }
        requests.forEach { runtime.cancel(it.timeout); it.callback(null, reason) }
        listener?.diagnostic(reason)
        if (active.isEmpty()) listener?.failure(reason)
        val delayed = synchronized(lock) { deferredConnections.values.toList().also { deferredConnections.clear() } }
        delayed.forEach { connectPeer(it.id, it.generation, it.listener, it.firmware) }
    }
    override fun startScan(listener: GattTransport.Listener) {
        this.listener = listener
        scanning = true
        request("scan_start") { result, error ->
            if (error != null) listener.failure(error)
            else {
                val list = result?.optJSONArray("advertisements")
                if (list != null) for (i in 0 until list.length()) list.optJSONObject(i)?.let(::advertisement)
            }
        }
    }
    override fun stopScan() {
        scanning = false
        val cancelled = synchronized(lock) {
            val ids = pending.filterValues { it.message.optString("type") == "scan_start" }.keys.toList()
            deferred.removeAll { it.optString("requestId") in ids }
            ids.mapNotNull { pending.remove(it) }
        }
        cancelled.forEach { runtime.cancel(it.timeout) }
        request("scan_stop")
    }
    override fun connect(id: String, generation: ULong, listener: GattTransport.Listener) = connectPeer(id, generation, listener, firmware = false)
    override fun connectFirmware(id: String, profile: FirmwareProfile, generation: ULong, listener: GattTransport.Listener) {
        profile.mismatch(if (id == "r1") DeviceRole.R1 else if (id == "g2_l") DeviceRole.G2_LEFT else DeviceRole.G2_RIGHT)
            ?.let { return listener.profileRejected(id, generation, it) }
        // Callers check the DFU characteristics through characteristicPresence, which separates absent from unknown metadata.
        connectPeer(id, generation, listener, firmware = true)
    }
    private fun connectPeer(id: String, generation: ULong, listener: GattTransport.Listener, firmware: Boolean) {
        synchronized(lock) {
        require(id in setOf("g2_r", "g2_l", "r1")) { "Invalid emulator peer" }
        val held = synchronized(lock) {
            if (closed) { listener.disconnected(id, generation, "Bridge is closed"); true }
            else if (socketFailure != null) {
                deferredConnections.put(id, DeferredConnect(id, generation, listener, firmware))?.let { it.listener.disconnected(it.id, it.generation, "Connection replaced") }
                true
            } else false
        }
        if (held) return
        val link = Link(id, generation, listener)
        this.listener = listener
        val previous = synchronized(lock) { _connections.value = _connections.value - id; links.put(id, link) }
        if (previous != null) {
            failHandleWaiters(previous.connectionId, "stale_connection", "Connection was replaced")
            if (previous.connectionId.isNotEmpty()) request("disconnect", JSONObject().put("connectionId", previous.connectionId))
            previous.listener.disconnected(id, previous.generation, "Connection replaced")
        }
        request("connect", JSONObject().put("peer", id)) { result, error ->
            if (error != null || result == null) {
                val current = synchronized(lock) { if (links[id] === link) { links.remove(id); true } else false }
                if (current) listener.disconnected(id, generation, error ?: "Missing bridge response")
            } else if (synchronized(lock) { links[id] === link }) {
                val metadata = result.optJSONObject("emulator")
                val connection = result.optString("connectionId")
                if (result.optString("peer") != id) {
                    synchronized(lock) { if (links[id] === link) links.remove(id) }
                    return@request listener.disconnected(id, generation, "Bridge response peer mismatch")
                }
                if (metadata?.optString("backend") != "renode" || !metadata.optBoolean("executesFirmware", metadata.optBoolean("executes_firmware")) || connection.isBlank()) {
                    synchronized(lock) { if (links[id] === link) links.remove(id) }
                    if (connection.isNotBlank()) request("disconnect", JSONObject().put("connectionId", connection))
                    val detail = "Bridge needs the original firmware on Renode (non-firmware peer)"
                    recordDiagnostic("protocol_error", detail, id, generation)
                    return@request listener.disconnected(id, generation, detail)
                }
                link.connectionId = connection
                val services = result.optJSONArray("services")
                link.characteristics = services?.let { list -> runCatching {
                    buildSet {
                        for (i in 0 until list.length()) {
                            val service = requireNotNull(list.optJSONObject(i)) { "Invalid service" }
                            val chars = requireNotNull(service.optJSONArray("characteristics")) { "Invalid characteristics" }
                            for (j in 0 until chars.length()) {
                                val entry = requireNotNull(chars.optJSONObject(j)) { "Invalid characteristic" }
                                val uuid = entry.optString("uuid"); require(uuid.isNotBlank()) { "Missing characteristic UUID" }
                                add(uuid.lowercase())
                            }
                        }
                    }
                }.getOrNull() }
                link.inventory = services?.let { list -> runCatching {
                    buildMap<java.util.UUID, Set<java.util.UUID>> {
                        for (index in 0 until list.length()) {
                            val service = list.getJSONObject(index)
                            val chars = service.getJSONArray("characteristics")
                            put(java.util.UUID.fromString(service.getString("uuid")), buildSet {
                                for (position in 0 until chars.length()) add(java.util.UUID.fromString(chars.getJSONObject(position).getString("uuid")))
                            })
                        }
                    }
                }.getOrNull() }
                val validServices = services != null && link.characteristics != null
                fun hasService(uuid: String): Boolean = validServices && (0 until services!!.length()).any { services.optJSONObject(it)?.optString("uuid")?.equals(uuid, true) == true }
                if (!firmware && id == "r1" && validServices && !hasService("bae80001-4f05-4503-8e65-3af1f7329d1f")) {
                    synchronized(lock) { if (links[id] === link) links.remove(id) }
                    request("disconnect", JSONObject().put("connectionId", connection))
                    return@request listener.disconnected(id, generation, "R1 application service not found")
                }
                fun hasProfile(service: String, vararg required: String): Boolean {
                    if (!validServices) return false
                    val entry = (0 until services!!.length()).mapNotNull { services.optJSONObject(it) }.firstOrNull { it.optString("uuid").equals(service, true) } ?: return false
                    val chars = entry.optJSONArray("characteristics") ?: return false
                    return required.all { uuid -> (0 until chars.length()).any { chars.optJSONObject(it)?.optString("uuid")?.equals(uuid, true) == true } }
                }
                val prefix = "00002760-08c2-11e1-9073-0e8ac72e"
                val ota = id != "r1" && hasProfile(prefix + "1001", prefix + "0001", prefix + "0002") && hasProfile(prefix + "5450", prefix + "5401", prefix + "5402")
                link.ota = G2OtaCapabilities(ota, ota && result.opt("otaBlock") == true)
                link.leftMic = id == "g2_l" && metadata.opt("g2LeftMic") == true
                request("request_mtu", JSONObject().put("connectionId", connection).put("mtu", 247)) { mtu, mtuError ->
                    if (synchronized(lock) { links[id] === link }) {
                        val value = mtu?.optInt("mtu", 0) ?: 0
                        if (mtuError != null || value !in 23..517) {
                            synchronized(lock) { if (links[id] === link) links.remove(id) }
                            request("disconnect", JSONObject().put("connectionId", connection))
                            listener.disconnected(id, generation, when (mtuError) {
                                "Bridge request_mtu timed out" -> "MTU request timed out"
                                null, "Bridge request failed" -> "MTU request failed"
                                else -> "MTU request failed: $mtuError"
                            })
                        } else {
                            link.mtu = value
                            synchronized(lock) {
                                if (links[id] !== link) return@synchronized
                                val acceptedCapabilities = _capabilities.value.copy(
                                    g2LeftMic = metadata.opt("g2LeftMic") == true,
                                    modeledRingBinding = metadata.opt("modeledRingBinding") == true,
                                    g2Ota = if (id == "r1") _capabilities.value.g2Ota else ota,
                                )
                                _capabilities.value = acceptedCapabilities
                                _connections.value = _connections.value + (id to EmulatorConnectionMetadata(
                                    id, connection, result.getLong("generation").toULong(), generation, value,
                                    result.getString("name"), result.getString("address"), true, acceptedCapabilities,
                                ))
                            }
                            if (synchronized(lock) { links[id] === link }) {
                                reportModeledBinding(metadata, listener)
                                listener.connected(id, generation, value)
                            }
                        }
                    }
                }
            } else {
                // The caller disconnected or replaced this generation while connect was pending.
                result.optString("connectionId").takeIf { it.isNotBlank() }?.let { connection ->
                    request("disconnect", JSONObject().put("connectionId", connection))
                }
            }
        }
        }
    }
    /** Returns a handle only after the requested bridge connection is established. */
    fun connectionHandle(peer: String): EmulatorConnectionHandle? = synchronized(lock) {
        val link = links[peer] ?: return@synchronized null
        val metadata = _connections.value[peer] ?: return@synchronized null
        if (link.connectionId != metadata.connectionId || link.generation != metadata.sessionGeneration) return@synchronized null
        EmulatorConnectionHandle(this, metadata, link.notifications)
    }
    internal fun isHandleActive(handle: EmulatorConnectionHandle): Boolean = synchronized(lock) {
        val link = links[handle.metadata.peer]
        !closed && link != null && link.connectionId == handle.metadata.connectionId && link.generation == handle.metadata.sessionGeneration
    }
    internal suspend fun handleOperation(handle: EmulatorConnectionHandle, command: String, characteristic: String, data: ByteArray?, withResponse: Boolean) {
        val link = synchronized(lock) {
            if (closed) throw GattOperationException("transport_disposed", "Bridge is closed")
            if (handle.explicitlyClosed.get()) throw GattOperationException("disconnected", "Connection is closed")
            val current = links[handle.metadata.peer]
            if (current == null || current.connectionId != handle.metadata.connectionId || current.generation != handle.metadata.sessionGeneration) {
                val code = retiredHandleReasons[handle.metadata.connectionId] ?: "stale_connection"
                throw GattOperationException(code, "Connection is no longer active")
            }
            if (current.handleOperations >= 33) throw GattOperationException("queue_overflow", "GATT queue is full")
            current.handleOperations++
            current
        }
        try {
            link.handleMutex.withLock {
                // An already-sent operation must settle before the next request can be sent.
                withContext(NonCancellable) { performHandleOperation(handle, command, characteristic, data, withResponse) }
            }
        } finally {
            synchronized(lock) { link.handleOperations-- }
        }
    }
    private suspend fun performHandleOperation(handle: EmulatorConnectionHandle, command: String, characteristic: String, data: ByteArray?, withResponse: Boolean): Unit = suspendCancellableCoroutine { continuation ->
        synchronized(lock) {
            if (closed) { continuation.resumeWithException(GattOperationException("transport_disposed", "Bridge is closed")); return@synchronized }
            if (handle.explicitlyClosed.get()) { continuation.resumeWithException(GattOperationException("disconnected", "Connection is closed")); return@synchronized }
            val link = links[handle.metadata.peer]
            if (link == null || link.connectionId != handle.metadata.connectionId || link.generation != handle.metadata.sessionGeneration) {
                val code = retiredHandleReasons[handle.metadata.connectionId] ?: "stale_connection"
                continuation.resumeWithException(GattOperationException(code, "Connection is no longer active")); return@synchronized
            }
            val role = when (link.peer) { "g2_r" -> DeviceRole.G2_RIGHT; "g2_l" -> DeviceRole.G2_LEFT; else -> DeviceRole.R1 }
            val canonical = try { validateRawCharacteristic(role, characteristic) } catch (_: SdkException.InvalidInput) {
                continuation.resumeWithException(GattOperationException("unknown_characteristic", "Unknown characteristic")); return@synchronized
            }
            if (data != null && !fitsGattWrite(data.size, link.mtu)) {
                continuation.resumeWithException(GattOperationException("write_too_large", "Write exceeds negotiated MTU")); return@synchronized
            }
            val body = JSONObject().put("connectionId", link.connectionId).put("characteristic", canonical)
            if (command == "subscribe") body.put("enable", true)
            else body.put("data", Base64.getEncoder().encodeToString(requireNotNull(data))).put("withResponse", withResponse)
            handleWaiters.getOrPut(link.connectionId) { mutableSetOf() }.add(continuation)
            continuation.invokeOnCancellation { synchronized(lock) { handleWaiters[link.connectionId]?.let { it.remove(continuation); if (it.isEmpty()) handleWaiters.remove(link.connectionId) } } }
            request(command, body) { _, error ->
                synchronized(lock) { handleWaiters[link.connectionId]?.let { it.remove(continuation); if (it.isEmpty()) handleWaiters.remove(link.connectionId) } }
                if (continuation.isActive) {
                    if (error == null) continuation.resume(Unit)
                    else continuation.resumeWithException(GattOperationException(if (command == "write") "write_failed" else "subscribe_failed", error))
                }
            }
        }
    }
    internal fun disconnectHandle(handle: EmulatorConnectionHandle) {
        val link = synchronized(lock) {
            val current = links[handle.metadata.peer]
            if (current == null || current.connectionId != handle.metadata.connectionId || current.generation != handle.metadata.sessionGeneration) null
            else { links.remove(current.peer); _connections.value = _connections.value - current.peer; current }
        } ?: return
        failHandleWaiters(link.connectionId, "disconnected", "Connection is closed")
        request("disconnect", JSONObject().put("connectionId", link.connectionId))
        link.listener.disconnected(link.peer, link.generation, null)
    }
    override fun disconnect(id: String) {
        val delayed = synchronized(lock) { deferredConnections.remove(id) }
        delayed?.listener?.disconnected(id, delayed.generation, "Connection cancelled")
        val link = synchronized(lock) { _connections.value = _connections.value - id; links.remove(id) } ?: return
        failHandleWaiters(link.connectionId, "disconnected", "Connection is closed")
        if (link.connectionId.isNotEmpty()) request("disconnect", JSONObject().put("connectionId", link.connectionId))
        link.listener.disconnected(id, link.generation, null)
    }
    override fun characteristicPresence(id: String, characteristic: String): CharacteristicPresence {
        val values = synchronized(lock) { links[id]?.characteristics } ?: return CharacteristicPresence.UNKNOWN
        return if (characteristic.lowercase() in values) CharacteristicPresence.PRESENT else CharacteristicPresence.ABSENT
    }
    override fun negotiatedMtu(id: String): Int? = synchronized(lock) { links[id]?.takeIf { it.connectionId.isNotEmpty() }?.mtu }
    override fun requestMtu(id: String, mtu: Int, completion: (Int?, GattOperationException?) -> Unit) {
        if (mtu !in 23..517) return completion(null, GattOperationException("invalid_mtu", "MTU must be between 23 and 517"))
        val link = synchronized(lock) { links[id]?.takeIf { it.connectionId.isNotEmpty() } }
            ?: return completion(null, GattOperationException("not_connected", "Device is not connected"))
        request("request_mtu", JSONObject().put("connectionId", link.connectionId).put("mtu", mtu)) { result, error ->
            val value = (result?.opt("mtu") as? Number)?.toInt()
            val active = synchronized(lock) {
                if (links[id] !== link) false
                else if (error == null && value != null && value in 23..517) {
                    link.mtu = value
                    _connections.value[id]?.let { _connections.value = _connections.value + (id to it.copy(mtu = value)) }
                    true
                } else true
            }
            if (!active) completion(null, GattOperationException("disconnected", "Connection is no longer active"))
            else if (error != null || value == null || value !in 23..517) completion(null, GattOperationException(if (error?.contains("timed out") == true) "mtu_timeout" else "mtu_failed", "MTU request failed"))
            else completion(value, null)
        }
    }
    override fun discoveredGatt(id: String): Map<java.util.UUID, Set<java.util.UUID>>? = synchronized(lock) {
        links[id]?.takeIf { it.connectionId.isNotEmpty() }?.inventory?.mapValues { it.value.toSet() }?.toMap()
    }
    override fun g2OtaCapabilities(id: String): G2OtaCapabilities = synchronized(lock) { links[id]?.ota ?: G2OtaCapabilities() }
    override fun supportsG2LeftMic(id: String): Boolean = synchronized(lock) { links[id]?.leftMic == true }
    override fun writeOtaBlock(id: String, characteristic: String, value: ByteArray) {
        val link = synchronized(lock) { links[id] } ?: return
        if (!link.ota.batch || !characteristic.equals("00002760-08c2-11e1-9073-0e8ac72e0001", true) ||
            !dev.h82.evenrealities.bindings.validateG2OtaBlock(value, link.mtu.toUShort())) {
            link.listener.wrote(id, link.generation, "Invalid OTA batch or frame exceeds MTU")
            return
        }
        val message = JSONObject().put("connectionId", link.connectionId).put("characteristic", characteristic)
            .put("data", Base64.getEncoder().encodeToString(value)).put("withResponse", false).put("otaBlock", true)
        request("write", message, timeoutMs = 120_000) { _, error -> link.listener.wrote(id, link.generation, error) }
    }
    override fun subscribe(id: String, characteristic: String) {
        val link = synchronized(lock) { links[id] } ?: return
        val message = JSONObject().put("connectionId", link.connectionId).put("characteristic", characteristic).put("enable", true)
        request("subscribe", message) { _, error -> link.listener.subscribed(id, link.generation, error) }
    }
    override fun read(id: String, characteristic: String, completion: (ByteArray?, GattOperationException?) -> Unit) {
        if (!characteristic.equals(DEVICE_NAME_CHARACTERISTIC, true)) return completion(null, GattOperationException("characteristic_not_readable", "Characteristic is not readable"))
        val link = synchronized(lock) { links[id] } ?: return completion(null, GattOperationException("not_connected", "Device is not connected"))
        if (link.characteristics != null && characteristic.lowercase() !in link.characteristics!!) return completion(null, GattOperationException("characteristic_not_found", "Characteristic was not discovered"))
        val message = JSONObject().put("connectionId", link.connectionId).put("characteristic", characteristic)
        request("read", message) { result, error ->
            if (error != null || result == null) completion(null, GattOperationException(if (closed) "transport_disposed" else "read_failed", error ?: "Read failed"))
            else completion(Base64.getDecoder().decode(result.getString("data")), null)
        }
    }
    override fun write(id: String, characteristic: String, value: ByteArray, withResponse: Boolean) {
        val link = synchronized(lock) { links[id] } ?: return
        if (!fitsGattWrite(value.size, link.mtu)) return link.listener.wrote(id, link.generation, "Write exceeds negotiated MTU")
        val message = JSONObject().put("connectionId", link.connectionId).put("characteristic", characteristic)
            .put("data", Base64.getEncoder().encodeToString(value)).put("withResponse", withResponse)
        request("write", message, timeoutMs = firmwareWriteTimeout(characteristic, value)) { _, error -> link.listener.wrote(id, link.generation, error) }
    }
    override fun close() {
        var delayed = emptyList<DeferredConnect>()
        val (requests, active, connection) = synchronized(lock) {
            if (closed) return
            closed = true; ready = false; scanning = false; deferred.clear(); timedOutConnects.clear(); socketFailure?.let { runtime.cancel(it.settle) }; socketFailure = null
            delayed = deferredConnections.values.toList(); deferredConnections.clear()
            Triple(pending.values.toList().also { pending.clear() }, links.values.toList().also { links.clear(); _connections.value = emptyMap() }, socket.also { socket = null })
        }
        delayed.forEach { it.listener.disconnected(it.id, it.generation, "Bridge closed") }
        active.forEach { failHandleWaiters(it.connectionId, "transport_disposed", "Bridge is closed") }
        requests.forEach { runtime.cancel(it.timeout); it.callback(null, "Bridge closed") }
        active.forEach { it.listener.disconnected(it.peer, it.generation, null) }
        connection?.close(1000, "")
        clock.close()
        runtime.close()
    }
}
