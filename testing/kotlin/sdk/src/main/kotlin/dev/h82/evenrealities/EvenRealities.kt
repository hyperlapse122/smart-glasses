package dev.h82.evenrealities

import dev.h82.evenrealities.bindings.BluetoothStatus
import dev.h82.evenrealities.bindings.CompanionSession
import dev.h82.evenrealities.bindings.DiscoveredGattService
import dev.h82.evenrealities.bindings.SessionReport
import dev.h82.evenrealities.bindings.TransportBackend
import dev.h82.evenrealities.bindings.TransportEnvironment
import dev.h82.evenrealities.bindings.DeviceRole
import dev.h82.evenrealities.bindings.DeviceSettings
import dev.h82.evenrealities.bindings.SettingAcknowledgement
import dev.h82.evenrealities.bindings.SettingTicket
import dev.h82.evenrealities.bindings.SdkException
import dev.h82.evenrealities.bindings.validateRawCharacteristic
import dev.h82.evenrealities.bindings.EffectKind
import dev.h82.evenrealities.bindings.LinkPhase
import dev.h82.evenrealities.bindings.SessionSnapshot
import dev.h82.evenrealities.bindings.ProtocolEvent
import dev.h82.evenrealities.bindings.TransportEffect
import dev.h82.evenrealities.bindings.classifyDevice
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withTimeout
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException
import java.time.Instant
import java.time.ZoneId
import java.util.UUID
import java.util.concurrent.Executors
import java.util.concurrent.CountDownLatch
import java.util.concurrent.RejectedExecutionException
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean

data class DeviceNotification(val role: DeviceRole, val characteristic: String, val data: ByteArray, val receivedAtMs: Long, val sequence: ULong? = null)
/** Redacted protocol metadata; payload contents are never retained in this log. */
data class GattTraffic(val direction: String, val role: DeviceRole, val deviceId: String, val characteristic: String, val data: ByteArray, val timeMs: Long, val sequence: ULong? = null)
data class SessionLog(val role: DeviceRole, val characteristic: String, val service: UByte?, val byteCount: Int, val receivedAtMs: Long)
data class SafeSessionDiagnostic(val label: String, val role: DeviceRole, val generation: ULong, val byteCount: ULong, val fragmentCount: UInt) {
    val hex: String get() = "[redacted]"
}
private val safeSessionDiagnosticLabels = setOf(
    "G2_AUTH_TX", "G2_AUTH_RX", "G2_PIPE_ROLE_TX", "G2_PIPE_ROLE_RX",
    "G2_TIME_SYNC_TX", "G2_TIME_SYNC_RX", "G2_CFG_REQUEST_TX", "G2_CFG_REPORT_RX",
    "R1_PAIR_AUTH_TX", "R1_PAIR_AUTH_RX", "R1_TIME_SYNC_TX", "R1_TIME_SYNC_RX",
    "G2_BRIGHTNESS_TX", "G2_SILENT_TX", "G2_WEAR_TX", "G2_SETTING_INFO_RX",
    "G2_OTA_RELEASE_SESSION", "G2_OTA_REJECTED", "G2_OTA_FAILED", "G2_OTA_CANCELLED", "G2_OTA_COMPLETE",
    "R1_DFU_RELEASE_SESSION", "R1_DFU_REJECTED", "R1_DFU_FAILED", "R1_DFU_CANCELLED", "R1_DFU_COMPLETE",
    "R1_UNPAIR", "R1_UNPAIR_BOND", "G2_UNPAIR_SENT", "G2_UNPAIR_BOND", "DISCONNECTED", "OPERATION_BUSY", "g2_magic_exhausted",
)
internal fun safeSessionDiagnostics(entries: List<dev.h82.evenrealities.bindings.SessionDiagnostic>): List<SafeSessionDiagnostic> =
    entries.filter { it.label in safeSessionDiagnosticLabels }
        .map { SafeSessionDiagnostic(it.label, it.role, it.generation, it.byteCount, it.fragmentCount) }
internal fun appendLog(logs: List<SessionLog>, event: SessionLog): List<SessionLog> = (logs + event).takeLast(200)

/** Owns one shared G2/R1 session and the selected transport. */
class EvenRealities(private val transport: GattTransport, initialOwnership: dev.h82.evenrealities.bindings.RingOwnership?) : AutoCloseable {
    constructor(transport: GattTransport) : this(transport, null)
    val isEmulator: Boolean get() = transport is EmulatorGattTransport
    /** False after a firmware emulator connects without a left lens microphone path. */
    val glassesMicrophoneSupported: Boolean get() = (transport as? EmulatorGattTransport)?.capabilities?.value?.g2LeftMic ?: true
    private val session = CompanionSession().apply { initialOwnership?.let(::restoreRingOwnership) }
    @Volatile private var sessionThread: Thread? = null
    private val executor = Executors.newSingleThreadExecutor { runnable ->
        Thread(runnable, "even-session").also { sessionThread = it }
    }
    /**
     * Runs everything that can reach code of the app: flow updates and resumed calls. A subscriber can need a lock
     * that the caller of [close] holds, so it must never run on the thread that [close] waits for.
     */
    private val publisher = Executors.newSingleThreadExecutor { Thread(it, "even-publisher").apply { isDaemon = true } }
    private fun tell(update: () -> Unit) {
        try { publisher.execute(update) }
        // Only after close, when nobody waits for this thread any more.
        catch (_: RejectedExecutionException) { update() }
    }
    private val closed = AtomicBoolean(false)
    private val _snapshot = MutableStateFlow(session.snapshot())
    val snapshot: StateFlow<SessionSnapshot> = _snapshot.asStateFlow()
    private val _discoveredGatt = MutableStateFlow<Map<DeviceRole, Map<UUID, Set<UUID>>>>(emptyMap())
    /** Services and characteristics discovered on each connected device, for diagnostics. A role disappears when its link ends. */
    val discoveredGatt: StateFlow<Map<DeviceRole, Map<UUID, Set<UUID>>>> = _discoveredGatt.asStateFlow()
    private val _deviceSettings = MutableStateFlow(session.deviceSettings())
    /** Queue/readback state; pending becomes false only after the queued settings batch settles. */
    val deviceSettings: StateFlow<DeviceSettings> = _deviceSettings.asStateFlow()
    private val _notificationState = MutableStateFlow(session.notificationSnapshotJson())
    /** JSON includes recent notification content; treat it as private user data. */
    val notificationState: StateFlow<String> = _notificationState.asStateFlow()
    private val _error = MutableStateFlow<String?>(null)
    val error: StateFlow<String?> = _error.asStateFlow()
    private val _notifications = MutableSharedFlow<DeviceNotification>(extraBufferCapacity = 256, onBufferOverflow = BufferOverflow.DROP_OLDEST)
    /** Raw data can contain personal information. Subscribers are responsible for handling it. */
    val notifications: SharedFlow<DeviceNotification> = _notifications.asSharedFlow()
    private val _events = MutableSharedFlow<ProtocolEvent>(extraBufferCapacity = 256, onBufferOverflow = BufferOverflow.DROP_OLDEST)
    val events: SharedFlow<ProtocolEvent> = _events.asSharedFlow()
    private val _traffic = MutableSharedFlow<GattTraffic>(extraBufferCapacity = 256, onBufferOverflow = BufferOverflow.DROP_OLDEST)
    val traffic: SharedFlow<GattTraffic> = _traffic.asSharedFlow()
    private val rawWaiters = mutableMapOf<ULong, Pair<DeviceRole, kotlin.coroutines.Continuation<Unit>>>()
    private val unobservedRaw = mutableMapOf<ULong, DeviceRole>()
    private val _logs = MutableStateFlow<List<SessionLog>>(emptyList())
    val logs: StateFlow<List<SessionLog>> = _logs.asStateFlow()
    private val _sessionDiagnostics = MutableStateFlow<List<SafeSessionDiagnostic>>(emptyList())
    /** Selected session events contain metadata only; their bytes are always redacted. */
    val sessionDiagnostics: StateFlow<List<SafeSessionDiagnostic>> = _sessionDiagnostics.asStateFlow()
    private val _goMoreSetup = MutableStateFlow(session.gomoreSetup())
    /** Generation-scoped R1 health setup. Secret keys are never included. */
    val goMoreSetup: StateFlow<dev.h82.evenrealities.bindings.GoMoreSetupSnapshot> = _goMoreSetup.asStateFlow()
    private val _glassFeatures = MutableStateFlow(readGlassFeatures())
    /** What the glasses reported for their status, live page, last image and conversation. */
    val glassFeatures: StateFlow<GlassFeatureState> = _glassFeatures.asStateFlow()
    private fun readGlassFeatures() = GlassFeatureState(
        session.glassesStatus(), session.hubLiveReport(), session.hubImageReport(), session.conversateSnapshot(), session.evenAiSnapshot())
    private var lastSessionDiagnostics: List<SafeSessionDiagnostic> = emptyList()
    private fun emitEvents() {
        session.drainEvents().forEach { event -> tell {
            _events.tryEmit(event)
            _logs.value = appendLog(_logs.value, SessionLog(event.role, event.characteristic, event.service, event.payload.size, event.receivedAtMs))
        } }
        val fresh = safeSessionDiagnostics(session.sessionDiagnostics())
        val overlap = (minOf(lastSessionDiagnostics.size, fresh.size) downTo 0).first { count ->
            lastSessionDiagnostics.takeLast(count) == fresh.take(count)
        }
        lastSessionDiagnostics = fresh
        val setup = session.gomoreSetup()
        tell {
            if (overlap < fresh.size) _sessionDiagnostics.value = (_sessionDiagnostics.value + fresh.drop(overlap)).takeLast(128)
            _goMoreSetup.value = setup
        }
    }
    fun clearLogs() { ensureOpen(); dispatch {
        session.enqueueAction("action.console.clear-logs", "{}")
        tell { _logs.value = emptyList(); _sessionDiagnostics.value = emptyList() }
    } }
    private val devices = mutableMapOf<String, DeviceRole>()
    private val queued = mutableMapOf<DeviceRole, ArrayDeque<TransportEffect>>()
    private val effectOrder = java.util.IdentityHashMap<TransportEffect, Long>()
    private var nextQueueOrder = 0L
    private var installationEpoch = 0L
    private var installationPeers: G2RecoveryPeers? = null
    private val installationRecoveryMutex = Mutex()
    private fun clearQueued(role: DeviceRole) { queued.remove(role)?.forEach { effectOrder.remove(it) } }
    private val inFlight = mutableMapOf<DeviceRole, TransportEffect>()
    private data class PendingRead(val id: String, val generation: ULong, val characteristic: String, val order: Long, val continuation: kotlinx.coroutines.CancellableContinuation<ByteArray>)
    private data class PendingMtu(val id: String, val generation: ULong, val mtu: Int, val order: Long, val continuation: kotlinx.coroutines.CancellableContinuation<Int>)
    private val readQueue = mutableMapOf<DeviceRole, ArrayDeque<PendingRead>>()
    private val activeReads = mutableMapOf<DeviceRole, PendingRead>()
    private val mtuQueue = mutableMapOf<DeviceRole, ArrayDeque<PendingMtu>>()
    private val activeMtus = mutableMapOf<DeviceRole, PendingMtu>()
    private val queueLimit = 32
    private val forcedFailures = mutableMapOf<Pair<String, ULong>, String>()
    private var draining = false
    private val r1Updater = R1FirmwareUpdater(transport, { submit { session.releaseRingForFirmware() } }, tell = ::tell,
        report = { result -> dispatch { session.reportR1FirmwareResult(result) } })
    private val _sessionReport = MutableStateFlow(session.sessionReport())
    /** What a support report needs to know about the session. Never contains payloads or credentials. */
    val sessionReport: StateFlow<SessionReport> = _sessionReport.asStateFlow()
    private var bluetooth = BluetoothStatus.UNCHECKED
    private val ownSecrets = listOfNotNull((transport as? EmulatorGattTransport)?.token)
    /** Values that must never appear in an error, a log or a report. The emulator's pairing code is always one of them. */
    fun setRedactedSecrets(secrets: List<String>) { ensureOpen(); session.setRedactedSecrets(ownSecrets + secrets.filter { it.isNotBlank() }) }
    private fun reportEnvironment(status: BluetoothStatus) {
        bluetooth = status
        val firmware = transport.executesFirmware
        session.reportEnvironment(TransportEnvironment(if (firmware) TransportBackend.RENODE else TransportBackend.HARDWARE, firmware, status))
    }
    /** Reads the phone's Bluetooth access again, for example after the user changed it in the system settings. */
    fun refreshBluetoothAccess() { ensureOpen(); dispatch { checkBluetooth() } }
    private fun checkBluetooth() {
        val ready = transport.bluetoothReady() ?: return
        reportEnvironment(if (ready) BluetoothStatus.READY else BluetoothStatus.BLOCKED)
    }
    val r1FirmwareStatus: StateFlow<R1UpdateStatus> = r1Updater.status
    /**
     * Updates the ring that [peer] names by ID or address; a blank value selects the known ring. A refusal is thrown
     * as a [GattOperationException] and also shown in [r1FirmwareStatus], and it leaves the ring's link alone.
     * The firmware is validated before the ring is disconnected.
     */
    fun startR1FirmwareUpdate(peer: String, version: String, initPacket: ByteArray, application: ByteArray) {
        ensureOpen()
        r1Updater.checkIdle()
        val target = try { session.r1FirmwareTarget(peer) } catch (e: SdkException) {
            val detail = when (e) {
                is SdkException.InvalidInput -> e.detail
                is SdkException.InvalidState -> e.detail
                else -> e.message.orEmpty()
            }
            val failure = GattOperationException(detail.substringBefore(": ", "r1_dfu_failed"), detail.substringAfter(": "))
            r1Updater.refuse(failure)
            // The session has recorded the refusal; publish it.
            dispatch {}
            throw failure
        }
        r1Updater.start(target, version, initPacket, application, transport.executesFirmware)
    }
    fun cancelR1FirmwareUpdate() = r1Updater.cancel()
    /** Clears the G2 state and retires only the R1 update active when reset begins. */
    suspend fun clearFirmwareState() = kotlinx.coroutines.withContext(kotlinx.coroutines.NonCancellable) {
        ensureOpen()
        val previous = r1Updater.beginReset()
        try { submit { installationEpoch++; installationPeers = null; session.enqueueAction("action.glassapps.clear-ota-state", "{}") } }
        finally { previous?.join() }
    }
    private fun updatingR1(): Boolean = r1Updater.running

    init {
        session.setBondSupported(transport.supportsBond)
        if (transport !is EmulatorGattTransport) session.setModeledRingBindingSupported(false)
        session.setRedactedSecrets(ownSecrets)
        reportEnvironment(BluetoothStatus.UNCHECKED)
        _sessionReport.value = session.sessionReport()
    }

    /** Cancels the wait for the session's next deadline. */
    private var cancelTimer: () -> Unit = {}
    private var timerFailedUntil = Long.MIN_VALUE
    /** Advances the session to the present, so that [block] and the timers see the same time. */
    private fun advance() {
        val now = transport.nowMillis()
        if (now < timerFailedUntil) return
        try { session.tick(now) } catch (e: Exception) {
            timerFailedUntil = now + 1_000
            tell { _error.value = e.message ?: "Session timer failed" }
        }
    }
    /** Hands the session's work to the transport and the app, then waits for the next deadline. */
    private fun settle() {
        drain(); emitEvents(); publish()
        cancelTimer()
        cancelTimer = {}
        if (closed.get()) return
        val next = session.nextDeadlineMs() ?: return
        cancelTimer = transport.scheduleAt(maxOf(next, timerFailedUntil)) { dispatch {} }
    }

    @Volatile private var finalState: (() -> Unit)? = null
    private fun publish() {
        val update = currentState()
        // A closed session never changes again, whatever was still waiting here.
        tell { if (finalState == null) { update(); finalState?.invoke() } }
    }
    private fun currentState(): () -> Unit {
        val state = session.snapshot()
        val gatt = state.links.filter { it.phase != LinkPhase.IDLE && it.phase != LinkPhase.FAILED }
            .mapNotNull { link -> transport.discoveredGatt(link.deviceId)?.let { link.role to it } }.toMap()
        val settings = session.deviceSettings()
        val notifications = session.notificationSnapshotJson()
        val report = session.sessionReport()
        val features = readGlassFeatures()
        return {
            _discoveredGatt.value = gatt
            _snapshot.value = state
            _deviceSettings.value = settings
            _notificationState.value = notifications
            _sessionReport.value = report
            _glassFeatures.value = features
        }
    }
    private fun dispatch(block: () -> Unit) {
        if (closed.get()) return
        try {
            executor.execute {
                if (closed.get()) return@execute
                try { advance(); block() }
                catch (e: Exception) { tell { _error.value = e.message ?: "Session failed" } }
                try { settle() }
                catch (e: Exception) { tell { _error.value = e.message ?: "Session failed" }; publish() }
            }
        } catch (_: RejectedExecutionException) { }
    }
    private fun clock() {
        val now = Instant.now()
        val (currentOffset, sleepOffset) = clockOffsets(now, ZoneId.systemDefault())
        session.setClockWithSleepOffset(now.epochSecond, currentOffset, sleepOffset)
    }
    private fun validateCharacteristic(role: DeviceRole, characteristic: String): String = try {
        validateRawCharacteristic(role, characteristic)
    } catch (_: SdkException.InvalidInput) {
        throw GattOperationException("unknown_characteristic", "Unknown characteristic")
    }
    private fun ensureOpen() { if (closed.get()) throw GattOperationException("transport_disposed", "Session is closed") }
    fun startScan() { ensureOpen(); dispatch { tell { _error.value = null }; reportEnvironment(BluetoothStatus.CHECKING); checkBluetooth(); session.startScan() } }
    fun stopScan() { ensureOpen(); dispatch { session.stopScan() } }
    fun connect(role: DeviceRole, deviceId: String) { ensureOpen(); dispatch { check(role != DeviceRole.R1 || !updatingR1()) { "R1 firmware update is active" }; clock(); session.connect(role, deviceId) } }
    fun disconnect(role: DeviceRole) { ensureOpen(); dispatch { session.disconnect(role) } }
    fun retry(role: DeviceRole) { ensureOpen(); dispatch { check(role != DeviceRole.R1 || !updatingR1()) { "R1 firmware update is active" }; clock(); session.retry(role) } }
    fun requestUnbond() { ensureOpen(); dispatch { session.requestUnbond() } }
    /** Retries R1 pairing only on the still-open connection generation. */
    fun retryR1Pair(generation: ULong) { ensureOpen(); dispatch { session.retryR1Pair(generation) } }
    fun sendRaw(role: DeviceRole, characteristic: String, data: ByteArray, withResponse: Boolean = false) { ensureOpen(); dispatch {
        val id = session.sendCancellableRaw(role, characteristic, data.copyOf(), withResponse)
        unobservedRaw[id] = role
    } }
    /** Completes only after the selected transport reports the write result. */
    suspend fun sendRawConfirmed(role: DeviceRole, characteristic: String, data: ByteArray, withResponse: Boolean = false): Unit =
        sendRawConfirmedInternal(role, null, characteristic, data, withResponse)
    /** Reject a stale generation before creating any new GATT effect. */
    suspend fun sendRawConfirmed(role: DeviceRole, generation: ULong, characteristic: String, data: ByteArray, withResponse: Boolean = false): Unit =
        sendRawConfirmedInternal(role, generation, characteristic, data, withResponse)
    private suspend fun sendRawConfirmedInternal(role: DeviceRole, generation: ULong?, characteristic: String, data: ByteArray, withResponse: Boolean): Unit = suspendCancellableCoroutine { continuation ->
        if (closed.get()) { continuation.resumeWithException(GattOperationException("transport_disposed", "Session is closed")); return@suspendCancellableCoroutine }
        val copied = data.copyOf()
        try { executor.execute {
            if (!continuation.isActive) return@execute
            if (closed.get()) { fail(continuation, GattOperationException("transport_disposed", "Session is closed")); return@execute }
            try {
                advance()
                val admittedLink = session.snapshot().links.firstOrNull { it.role == role }
                if (generation != null && (admittedLink == null || admittedLink.generation != generation || admittedLink.phase != LinkPhase.READY))
                    throw GattOperationException("stale_connection", "Connection was replaced or closed")
                val canonical = validateCharacteristic(role, characteristic)
                drain()
                if ((queued[role]?.size ?: 0) + (readQueue[role]?.size ?: 0) + (mtuQueue[role]?.size ?: 0) >= queueLimit) throw GattOperationException("queue_overflow", "GATT queue is full")
                val link = session.snapshot().links.firstOrNull { it.role == role }
                if (generation != null && (link == null || link.generation != generation))
                    throw GattOperationException("stale_connection", "Connection was replaced or closed")
                if (link == null || link.phase != LinkPhase.READY) {
                    val stale = link != null && link.generation > 0uL && link.phase in setOf(LinkPhase.IDLE, LinkPhase.FAILED)
                    throw GattOperationException(if (stale) "stale_connection" else "not_connected", if (stale) "Connection is no longer active" else "Device is not connected")
                }
                val mtu = transport.negotiatedMtu(link.deviceId)
                if (mtu != null && !fitsGattWrite(copied.size, mtu)) throw GattOperationException("write_too_large", "Write exceeds negotiated MTU")
                val effectId = session.sendCancellableRaw(role, canonical, copied, withResponse)
                rawWaiters[effectId] = role to continuation
                continuation.invokeOnCancellation {
                    try { executor.execute {
                        if (!closed.get() && session.cancelUnsubmittedRawEffect(effectId, link.generation)) {
                            queued[role]?.removeAll { effect ->
                                if (effect.effectId == effectId) { effectOrder.remove(effect); true } else false
                            }
                            rawWaiters.remove(effectId)
                        }
                    } } catch (_: RejectedExecutionException) { }
                }
                settle()
            } catch (e: Exception) { fail(continuation, e) }
        } } catch (e: RejectedExecutionException) { if (continuation.isActive) continuation.resumeWithException(e) }
    }
    /** Reads a source-supported characteristic in the same bounded GATT queue as writes. */
    suspend fun readCharacteristic(role: DeviceRole, characteristic: String): ByteArray = suspendCancellableCoroutine { continuation ->
        if (closed.get()) { continuation.resumeWithException(GattOperationException("transport_disposed", "Session is closed")); return@suspendCancellableCoroutine }
        try { executor.execute {
            if (!continuation.isActive) return@execute
            if (closed.get()) { fail(continuation, GattOperationException("transport_disposed", "Session is closed")); return@execute }
            val link = session.snapshot().links.firstOrNull { it.role == role && it.phase != LinkPhase.IDLE && it.phase != LinkPhase.FAILED }
            if (link == null) { fail(continuation, GattOperationException("not_connected", "Device is not connected")); return@execute }
            val canonical = try { validateCharacteristic(role, characteristic) } catch (e: GattOperationException) { fail(continuation, e); return@execute }
            val queue = readQueue.getOrPut(role) { ArrayDeque() }
            if (queue.size + (queued[role]?.size ?: 0) + (mtuQueue[role]?.size ?: 0) >= queueLimit) { fail(continuation, GattOperationException("queue_overflow", "GATT queue is full")); return@execute }
            val request = PendingRead(link.deviceId, link.generation, canonical, ++nextQueueOrder, continuation)
            queue.addLast(request)
            continuation.invokeOnCancellation { try { executor.execute { readQueue[role]?.remove(request) } } catch (_: RejectedExecutionException) { } }
            runNext(role)
        } } catch (_: RejectedExecutionException) { if (continuation.isActive) continuation.resumeWithException(GattOperationException("transport_disposed", "Session is closed")) }
    }
    /** Negotiates an ATT MTU through the same per-device ordered queue as reads and writes. */
    suspend fun requestMtu(role: DeviceRole, mtu: Int): Int = suspendCancellableCoroutine { continuation ->
        if (closed.get()) { continuation.resumeWithException(GattOperationException("transport_disposed", "Session is closed")); return@suspendCancellableCoroutine }
        if (mtu !in 23..517) { continuation.resumeWithException(GattOperationException("invalid_mtu", "MTU must be between 23 and 517")); return@suspendCancellableCoroutine }
        try { executor.execute {
            if (!continuation.isActive) return@execute
            if (closed.get()) { fail(continuation, GattOperationException("transport_disposed", "Session is closed")); return@execute }
            val link = session.snapshot().links.firstOrNull { it.role == role && it.phase == LinkPhase.READY }
            if (link == null) { fail(continuation, GattOperationException("not_connected", "Device is not connected")); return@execute }
            val queue = mtuQueue.getOrPut(role) { ArrayDeque() }
            if (queue.size + (queued[role]?.size ?: 0) + (readQueue[role]?.size ?: 0) >= queueLimit) { fail(continuation, GattOperationException("queue_overflow", "GATT queue is full")); return@execute }
            val request = PendingMtu(link.deviceId, link.generation, mtu, ++nextQueueOrder, continuation)
            queue.addLast(request)
            continuation.invokeOnCancellation { try { executor.execute { mtuQueue[role]?.remove(request) } } catch (_: RejectedExecutionException) { } }
            runNext(role)
        } } catch (_: RejectedExecutionException) { if (continuation.isActive) continuation.resumeWithException(GattOperationException("transport_disposed", "Session is closed")) }
    }
    /** Returns the discovered GATT inventory of the current ready generation. */
    suspend fun discoveredGatt(role: DeviceRole): Map<UUID, Set<UUID>> = submit {
        val link = session.snapshot().links.firstOrNull { it.role == role && it.phase == LinkPhase.READY }
            ?: throw GattOperationException("not_connected", "Device is not connected")
        transport.discoveredGatt(link.deviceId)?.mapValues { it.value.toSet() }?.toMap()
            ?: throw GattOperationException("unsupported", "GATT inventory is unavailable")
    }
    fun performAction(actionId: String, payloadJson: String = "{}") { ensureOpen(); dispatch {
        clock(); session.enqueueAction(actionId, payloadJson)
    } }
    /** Returns on acceptance. Settings writes/refreshes are queued; observe deviceSettings for completion or failure. */
    suspend fun submitAction(actionId: String, payloadJson: String = "{}"): Unit = submit { session.enqueueAction(actionId, payloadJson) }
    /** Await this setting's firmware acknowledgement. Cancellation cannot recall an in-flight GATT write. */
    suspend fun applySetting(actionId: String, payloadJson: String = "{}"): SettingAcknowledgement {
        val ticket = submit(onUndelivered = ::abandonSetting) { session.submitSetting(actionId, payloadJson) }
        return awaitSettingTicket(ticket)
    }
    /** The SDK validates the pinned bundle before any firmware update is started. */
    suspend fun startG2FirmwareUpdate(role: DeviceRole, version: String, bundle: ByteArray) {
        val copy = bundle.copyOf()
        submit { session.startG2FirmwareUpdate(role, version, copy); installationEpoch++; installationPeers = null }
    }
    /** Starts an installation using a dedicated firmware link after the current link is released. */
    suspend fun startG2FirmwareInstall(role: DeviceRole, deviceId: String, version: String, bundle: ByteArray) {
        val copy = bundle.copyOf()
        submit {
            val links = session.snapshot().links
            val peers = G2RecoveryPeers.fromReadyLinks(links)
            session.startG2FirmwareInstall(role, deviceId, version, copy)
            installationEpoch++; installationPeers = peers
        }
    }
    /** Reconnects the original lenses and returns only the SDK's fresh installation readback. */
    suspend fun reconnectG2AndVerifyInstallation(): dev.h82.evenrealities.bindings.G2Installation = installationRecoveryMutex.withLock {
        val plan = submit {
            val result = session.snapshot().g2Installation ?: throw GattOperationException("not_accepted", "No accepted installation is available")
            val peers = installationPeers ?: throw GattOperationException("missing_peer", "The original lens pair is unavailable")
            G2RecoveryPlan(installationEpoch, peers, result.expectedVersion)
        }
        suspend fun ensureCurrent() = submit {
            val installation = session.snapshot().g2Installation
            if (installationEpoch != plan.epoch || installation == null || installation.expectedVersion != plan.expectedVersion)
                throw GattOperationException("stale_installation", "The installation changed during verification")
        }
        suspend fun connectOriginal(role: DeviceRole, id: String, previousGeneration: ULong) {
            val released = submit {
                val state = session.snapshot()
                if (installationEpoch != plan.epoch || state.g2Installation == null)
                    throw GattOperationException("stale_installation", "The installation changed during verification")
                val link = state.links.firstOrNull { it.role == role } ?: throw GattOperationException("not_connected", "Lens state is unavailable")
                if (link.phase == LinkPhase.READY && link.deviceId == id && link.generation == previousGeneration) {
                    session.disconnect(role); true
                } else false
            }
            if (released) withTimeout(120_000) { snapshot.first { state ->
                state.closed || state.g2Installation == null || state.links.firstOrNull { it.role == role }?.phase == LinkPhase.IDLE
            } }
            val generation = submit {
                val state = session.snapshot()
                if (installationEpoch != plan.epoch || state.g2Installation == null)
                    throw GattOperationException("stale_installation", "The installation changed during verification")
                val link = state.links.firstOrNull { it.role == role } ?: throw GattOperationException("not_connected", "Lens state is unavailable")
                if (link.phase == LinkPhase.READY) {
                    if (link.deviceId != id) throw GattOperationException("wrong_device", "A different lens is connected")
                    link.generation
                } else {
                    if (link.phase !in setOf(LinkPhase.IDLE, LinkPhase.FAILED)) {
                        if (link.deviceId != id) throw GattOperationException("wrong_device", "A different lens is connecting")
                    } else { clock(); session.connect(role, id) }
                    session.snapshot().links.first { it.role == role }.generation
                }
            }
            val state = withTimeout(120_000) { snapshot.first { value ->
                val link = value.links.firstOrNull { it.role == role }
                value.closed || value.g2Installation == null || link == null || link.generation != generation ||
                    link.phase in setOf(LinkPhase.READY, LinkPhase.FAILED)
            } }
            val link = state.links.firstOrNull { it.role == role }
            if (state.closed || state.g2Installation == null || link == null || link.generation != generation ||
                link.deviceId != id || link.phase != LinkPhase.READY ||
                (role == DeviceRole.G2_RIGHT && !link.authenticated))
                throw GattOperationException("reconnect_failed", "Could not authenticate the original lens")
            ensureCurrent()
        }
        recoverG2Installation(plan, ::connectOriginal, ::ensureCurrent, {
            val reply = withTimeout(60_000) { applySetting("action.settings.g2-refresh-config") }
            if (!reply.ok) throw GattOperationException("readback_failed", "The glasses did not confirm the settings readback")
        }, {
            submit { session.snapshot().g2Installation ?: throw GattOperationException("stale_installation", "The installation was cleared") }
        })
    }
    /** Delivers a native notification lifecycle or capture event to the shared policy. */
    suspend fun notificationHostEvent(operation: String, payloadJson: String): String = submit { session.notificationHostEvent(operation, payloadJson) }
    /** Safe capture metadata; microphone samples are returned only by [takeEvenAiCapture]. */
    suspend fun evenAiSnapshot(): String = submit { session.evenAiSnapshot() }
    /** Consume one completed shared G2 microphone capture. */
    suspend fun takeEvenAiCapture(): ByteArray? = submit { session.takeEvenAiCapture() }
    suspend fun setGoMoreAutoSetupEnabled(enabled: Boolean) = submit { session.setGomoreAutoSetupEnabled(enabled) }
    suspend fun submitGoMoreSetupKey(key: String): ULong = submit { session.submitGomoreSetupKey(key) }
    /** Supplies a missing ring key from [storedKey], or from one derived on this phone. */
    suspend fun enableGoMoreLocalKey(storedKey: String?) = submit { session.enableGomoreLocalKey(storedKey) }
    /** Sends the saved or derived key. Returns null when no ring is connected yet. */
    suspend fun activateGoMoreLocalKey(): ULong? = submit { session.activateGomoreLocalKey() }
    /** The key the ring last accepted. Keep it in protected storage only. */
    suspend fun acknowledgedGoMoreKey(): String? = submit { session.acknowledgedGomoreKey() }
    @OptIn(ExperimentalCoroutinesApi::class)
    private suspend fun <T> submit(onUndelivered: (T) -> Unit = {}, block: () -> T): T = suspendCancellableCoroutine { continuation ->
        if (closed.get()) { continuation.resumeWithException(GattOperationException("transport_disposed", "Session is closed")); return@suspendCancellableCoroutine }
        try {
            executor.execute {
                if (!continuation.isActive) return@execute
                if (closed.get()) { fail(continuation, GattOperationException("transport_disposed", "Session is closed")); return@execute }
                try {
                    advance()
                    clock()
                    val result = settleForDelivery(block(), onUndelivered, ::settle)
                    tell {
                        if (continuation.isActive) continuation.resume(result) { _, undelivered, _ -> onUndelivered(undelivered) }
                        else onUndelivered(result)
                    }
                } catch (e: Exception) {
                    tell { _error.value = e.message ?: "Session failed" }
                    bestEffortCleanup(::settle)
                    fail(continuation, e)
                }
            }
        } catch (e: RejectedExecutionException) { if (continuation.isActive) continuation.resumeWithException(e) }
    }
    fun sendG2(role: DeviceRole, service: UByte, payload: ByteArray, syncBoth: Boolean = true) = dispatch {
        session.sendG2(role, service, payload, syncBoth)
    }
    fun sendR1(module: UByte, command: UByte, subcommand: UByte, payload: ByteArray, status: UByte = 0u) = dispatch {
        session.sendR1(module, command, subcommand, payload, status)
    }
    fun clearError() { _error.value = null }
    private fun isCurrent(role: DeviceRole, generation: ULong) = session.snapshot().links.any { it.role == role && it.generation == generation }
    private val listener = object : GattTransport.Listener {
        override fun modeledRingBindingSupported(supported: Boolean) = dispatch {
            session.setModeledRingBindingSupported(supported)
        }
        override fun discovered(id: String, name: String, rssi: Int) = dispatch {
            val role = classifyDevice(name) ?: return@dispatch
            devices[id] = role
            session.reportDiscovered(role, id, name, rssi)
        }
        override fun discoveredAddress(id: String, address: String) = dispatch {
            devices[id]?.let { session.reportDeviceAddress(it, id, address) }
        }
        override fun connected(id: String, generation: ULong, mtu: Int) = dispatch {
            devices[id]?.let { role ->
                if (bluetooth != BluetoothStatus.READY) checkBluetooth()
                session.reportConnected(role, generation, mtu.toUShort())
                transport.discoveredGatt(id)?.let { services ->
                    session.reportDiscoveredGatt(role, generation, services.map { (uuid, characteristics) ->
                        DiscoveredGattService(uuid.toString(), characteristics.map(UUID::toString))
                    })
                }
                if (role != DeviceRole.R1) {
                    val capability = transport.g2OtaCapabilities(id)
                    session.reportG2OtaCapability(role, generation, capability.supported, capability.batch)
                }
            }
        }
        override fun disconnected(id: String, generation: ULong, error: String?) = dispatch {
            devices[id]?.let { role ->
                val failure = forcedFailures.remove(id to generation)
                if (!isCurrent(role, generation)) return@let
                clearQueued(role); inFlight.remove(role); failRaw(role, error ?: failure ?: "Disconnected"); session.reportDisconnected(role, generation, error ?: failure)
            }
        }
        override fun transportLost(id: String, generation: ULong, detail: String, retryable: Boolean) = dispatch {
            devices[id]?.let { role ->
                if (!isCurrent(role, generation)) return@let
                clearQueued(role); inFlight.remove(role); failRaw(role, detail); session.reportTransportLost(role, generation, detail, retryable)
            }
        }
        override fun subscribed(id: String, generation: ULong, error: String?) = dispatch {
            devices[id]?.let { role ->
                val effect = inFlight[role] ?: return@let
                if (effect.kind != EffectKind.SUBSCRIBE || effect.generation != generation || effect.deviceId != id) return@let
                session.reportSubscribed(role, generation, error)
                inFlight.remove(role)
                if (error != null) {
                    clearQueued(role)
                    disconnectFailedLink(role, id, generation, error)
                } else runNext(role)
            }
        }
        override fun wrote(id: String, generation: ULong, error: String?) = dispatch {
            devices[id]?.let { role ->
                val effect = inFlight[role] ?: return@let
                if (effect.kind != EffectKind.WRITE || effect.generation != generation || effect.deviceId != id) return@let
                val waiter = rawWaiters.remove(effect.effectId)?.second
                val isRaw = waiter != null || unobservedRaw.remove(effect.effectId) != null
                session.reportEffectResult(effect.effectId, generation, error)
                waiter?.let { waiter ->
                    if (waiter is kotlinx.coroutines.CancellableContinuation<*> && !waiter.isActive) return@let
                    if (error == null) finish(waiter, Unit) else fail(waiter, GattOperationException(if (isWriteTimeout(error)) "write_timeout" else "write_failed", error))
                }
                inFlight.remove(role)
                if (error != null) {
                    val ready = session.snapshot().links.any { it.role == role && it.generation == generation && it.phase == LinkPhase.READY }
                    if (isRaw && !isWriteTimeout(error) && ready) {
                        if (waiter == null) tell { _error.value = "GATT write failed" }
                        runNext(role)
                    } else {
                        clearQueued(role)
                        if (isRaw && isWriteTimeout(error) && ready) {
                            session.reportDisconnected(role, generation, error)
                            failRaw(role, error)
                            transport.disconnect(id)
                        } else disconnectFailedLink(role, id, generation, error)
                    }
                } else runNext(role)
            }
        }
        override fun notification(id: String, generation: ULong, characteristic: String, data: ByteArray) = notification(id, generation, characteristic, data, null)
        override fun notification(id: String, generation: ULong, characteristic: String, data: ByteArray, sequence: ULong?) = dispatch {
            devices[id]?.let {
                if (!isCurrent(it, generation)) return@let
                val time = transport.nowMillis()
                session.receiveNotification(it, generation, characteristic, data, time)
                tell {
                    _notifications.tryEmit(DeviceNotification(it, characteristic, data.copyOf(), time, sequence))
                    _traffic.tryEmit(GattTraffic("rx", it, id, characteristic, data.copyOf(), time, sequence))
                }
            }
        }
        override fun failure(message: String) = dispatch { session.stopScan(); checkBluetooth(); tell { _error.value = message } }
        override fun diagnostic(message: String) = dispatch { tell { _error.value = message } }
        override fun settled(then: () -> Unit) { try { executor.execute(then) } catch (_: RejectedExecutionException) { then() } }
    }
    private fun disconnectFailedLink(role: DeviceRole, id: String, generation: ULong, error: String) {
        val failed = session.snapshot().links.any { it.role == role && it.generation == generation && it.phase == LinkPhase.FAILED }
        if (failed) {
            forcedFailures[id to generation] = error
            transport.disconnect(id)
        }
    }
    /** Resumes after everything the session published before it, so the caller sees the matching state. */
    private fun <T> finish(waiter: kotlin.coroutines.Continuation<T>, value: T) = tell {
        if (waiter !is kotlinx.coroutines.CancellableContinuation<*> || waiter.isActive) waiter.resume(value)
    }
    private fun fail(waiter: kotlin.coroutines.Continuation<*>, error: Exception) = tell {
        if (waiter !is kotlinx.coroutines.CancellableContinuation<*> || waiter.isActive) waiter.resumeWithException(error)
    }
    private fun failRaw(role: DeviceRole, error: String) {
        val code = if (closed.get()) "transport_disposed" else if (isWriteTimeout(error)) "write_timeout" else "disconnected"
        val reads = readQueue.remove(role)?.toList().orEmpty() + listOfNotNull(activeReads.remove(role))
        reads.forEach { request -> fail(request.continuation, GattOperationException(code, error)) }
        val mtus = mtuQueue.remove(role)?.toList().orEmpty() + listOfNotNull(activeMtus.remove(role))
        mtus.forEach { request -> fail(request.continuation, GattOperationException(code, error)) }
        val ids = rawWaiters.filterValues { it.first == role }.keys.toList()
        ids.forEach { id -> rawWaiters.remove(id)?.second?.let { waiter ->
            fail(waiter, GattOperationException(code, error))
        } }
        unobservedRaw.entries.removeAll { it.value == role }
    }
    private fun drain() {
        if (draining) return
        draining = true
        try {
            while (true) {
                val effects = session.drainEffects()
                if (effects.isEmpty()) break
                val batchCounts = effects.filter { it.kind == EffectKind.SUBSCRIBE || it.kind == EffectKind.WRITE }
                    .mapNotNull { it.role }.groupingBy { it }.eachCount()
                val rejected = batchCounts.filter { (role, count) ->
                    val pending = (queued[role]?.size ?: 0) + (readQueue[role]?.size ?: 0) + (mtuQueue[role]?.size ?: 0)
                    val immediate = if (role !in inFlight && role !in activeReads && role !in activeMtus) 1 else 0
                    pending + count > queueLimit + immediate
                }.keys
                effects.forEach { effect ->
                    when (effect.kind) {
                        EffectKind.START_SCAN -> transport.startScan(listener)
                        EffectKind.STOP_SCAN -> transport.stopScan()
                        EffectKind.CONNECT -> {
                            effect.role?.let { devices[effect.deviceId] = it }
                            if (effect.firmwareProfile) transport.connectFirmware(effect.deviceId, FirmwareProfile.G2_OTA, effect.generation, listener)
                            else transport.connect(effect.deviceId, effect.generation, listener)
                        }
                        EffectKind.DISCONNECT -> {
                            if (effect.firmwareProfile) {
                                var releaseError: String? = null
                                try {
                                    effect.role?.let { clearQueued(it); inFlight.remove(it); failRaw(it, "Disconnected") }
                                    transport.disconnect(effect.deviceId)
                                } catch (_: Exception) { releaseError = "Transport cleanup failed" }
                                finally { session.reportG2FirmwareRelease(effect.effectId, releaseError) }
                            } else {
                                effect.role?.let { clearQueued(it); inFlight.remove(it); failRaw(it, "Disconnected") }
                                transport.disconnect(effect.deviceId)
                            }
                        }
                        EffectKind.BOND -> effect.role?.let { role ->
                            transport.bond(effect.deviceId) { error -> dispatch { session.reportBonded(role, effect.generation, error) } }
                        }
                        EffectKind.UNBOND -> effect.role?.let { role ->
                            transport.unbond(effect.deviceId) { error -> dispatch { session.reportUnbonded(role, effect.generation, error) } }
                        }
                        EffectKind.SUBSCRIBE, EffectKind.WRITE -> effect.role?.let {
                            val queue = queued.getOrPut(it) { ArrayDeque() }
                            if (it in rejected) {
                                val error = "GATT queue is full"
                                if (effect.kind == EffectKind.WRITE) session.reportEffectResult(effect.effectId, effect.generation, error)
                                else session.reportSubscribed(it, effect.generation, error)
                                rawWaiters.remove(effect.effectId)?.second?.let { waiter ->
                                    fail(waiter, GattOperationException("queue_overflow", error))
                                }
                                unobservedRaw.remove(effect.effectId)
                            } else { effectOrder[effect] = ++nextQueueOrder; queue.addLast(effect); runNext(it) }
                        }
                    }
                }
            }
        } finally { draining = false }
    }
    private fun runNext(role: DeviceRole) {
        if (role in inFlight || role in activeReads || role in activeMtus) return
        val nextRead = readQueue[role]?.firstOrNull()
        val nextEffect = queued[role]?.firstOrNull()
        val nextMtu = mtuQueue[role]?.firstOrNull()
        val effectSequence = nextEffect?.let { effectOrder[it] } ?: Long.MAX_VALUE
        val readSequence = nextRead?.order ?: Long.MAX_VALUE
        val mtuSequence = nextMtu?.order ?: Long.MAX_VALUE
        if (nextMtu != null && mtuSequence < minOf(readSequence, effectSequence)) {
            val request = requireNotNull(mtuQueue[role]?.removeFirstOrNull())
            if (!request.continuation.isActive) { runNext(role); return }
            activeMtus[role] = request
            transport.requestMtu(request.id, request.mtu) { negotiated, error -> dispatch {
                if (activeMtus[role] !== request) return@dispatch
                activeMtus.remove(role)
                val valid = error == null && negotiated != null && negotiated in 23..517 && isCurrent(role, request.generation) &&
                    runCatching { session.setMtu(role, request.generation, negotiated.toUShort()) }.isSuccess
                if (request.continuation.isActive) {
                    if (error != null) fail(request.continuation, error)
                    else if (valid) finish(request.continuation, requireNotNull(negotiated))
                    else fail(request.continuation, GattOperationException("mtu_failed", "Invalid negotiated MTU"))
                }
                runNext(role)
            } }
            return
        }
        val read = if (nextRead != null && readSequence < effectSequence) readQueue[role]?.removeFirstOrNull() else null
        if (read != null) {
            if (!read.continuation.isActive) { runNext(role); return }
            activeReads[role] = read
            transport.read(read.id, read.characteristic) { data, error -> dispatch {
                if (activeReads[role] !== read) return@dispatch
                activeReads.remove(role)
                if (read.continuation.isActive) {
                    if (error != null) fail(read.continuation, error)
                    else if (data != null) finish(read.continuation, data.copyOf())
                    else fail(read.continuation, GattOperationException("read_failed", "Read returned no data"))
                }
                runNext(role)
            } }
            return
        }
        val effect = queued[role]?.removeFirstOrNull() ?: return
        effectOrder.remove(effect)
        val raw = rawWaiters[effect.effectId]?.second as? kotlinx.coroutines.CancellableContinuation<*>
        if (raw != null || unobservedRaw.containsKey(effect.effectId)) {
            if (raw != null && !raw.isActive) {
                session.cancelUnsubmittedRawEffect(effect.effectId, effect.generation)
                rawWaiters.remove(effect.effectId)
                runNext(role)
                return
            }
            if (!session.markRawEffectSubmitted(effect.effectId, effect.generation)) {
                rawWaiters.remove(effect.effectId)
                unobservedRaw.remove(effect.effectId)
                if (raw != null) fail(raw, GattOperationException("stale_connection", "Connection is no longer active"))
                runNext(role)
                return
            }
        }
        inFlight[role] = effect
        when (effect.kind) {
            EffectKind.SUBSCRIBE -> transport.subscribe(effect.deviceId, effect.characteristic)
            EffectKind.WRITE -> {
                val time = transport.nowMillis()
                tell { _traffic.tryEmit(GattTraffic("tx", role, effect.deviceId, effect.characteristic, effect.data.copyOf(), time)) }
                if (effect.otaBlock) transport.writeOtaBlock(effect.deviceId, effect.characteristic, effect.data)
                else transport.write(effect.deviceId, effect.characteristic, effect.data, effect.withResponse)
            }
            else -> error("Unexpected queued operation")
        }
    }
    override fun close() {
        if (!closed.compareAndSet(false, true)) return
        r1Updater.close()
        val completed = CountDownLatch(1)
        val cleanup = Runnable {
            try {
                cancelTimer()
                session.shutdown()
                finalState = currentState()
                drain(); DeviceRole.entries.forEach { failRaw(it, "Session closed") }
            } finally {
                try { transport.close() } finally {
                    session.close()
                    executor.shutdown()
                    publisher.shutdown()
                    completed.countDown()
                }
            }
        }
        if (Thread.currentThread() === sessionThread) cleanup.run()
        else {
            executor.execute(cleanup)
            try { check(completed.await(10, TimeUnit.SECONDS)) { "Session did not close within 10 seconds" } }
            catch (e: InterruptedException) { Thread.currentThread().interrupt(); throw e }
        }
        // On the caller's thread, so that the closed state is visible when this returns.
        finalState?.invoke()
    }
}

private fun isWriteTimeout(error: String): Boolean = error == "Write timed out" || error == "Bridge write timed out"

/** Offsets at the actual instants preserve transitions across the sleep interval. */
internal fun clockOffsets(now: Instant, zone: ZoneId): Pair<Int, Int> =
    zone.rules.getOffset(now).totalSeconds / 60 to zone.rules.getOffset(now.minusSeconds(8 * 60 * 60L)).totalSeconds / 60

internal inline fun <T> settleForDelivery(result: T, onUndelivered: (T) -> Unit, settle: () -> Unit): T {
    try {
        settle()
    } catch (error: Exception) {
        onUndelivered(result)
        throw error
    }
    return result
}

internal inline fun bestEffortCleanup(release: () -> Unit) {
    try {
        release()
    } catch (_: Exception) {
        // A failed release must allow the remaining handles to close.
    }
}

internal fun abandonSetting(ticket: SettingTicket) {
    bestEffortCleanup { ticket.cancel() }
    bestEffortCleanup { ticket.close() }
}

internal suspend fun awaitSettingTicket(ticket: SettingTicket): SettingAcknowledgement = try {
    ticket.awaitResult()
} catch (e: CancellationException) {
    bestEffortCleanup { ticket.cancel() }
    throw e
} finally {
    bestEffortCleanup { ticket.close() }
}
