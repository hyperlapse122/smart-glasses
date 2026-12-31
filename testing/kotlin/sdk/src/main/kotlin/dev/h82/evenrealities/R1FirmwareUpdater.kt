package dev.h82.evenrealities

import dev.h82.evenrealities.bindings.*
import kotlinx.coroutines.*
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlin.coroutines.coroutineContext

/** The progress reflects acknowledged firmware bytes, not bytes merely queued to Bluetooth. */
data class R1UpdateStatus(
    val stage: String = "Idle", val progress: R1DfuProgress? = null, val error: String? = null,
    val retries: List<R1DfuEvent> = emptyList(), val notices: List<R1DfuNotice> = emptyList(),
    /** How the ring reached its bootloader, in order. */
    val entryEvents: List<R1DfuEntryEvent> = emptyList(),
    /** A stable reason for [error], such as `r1_dfu_timeout` or `session_release_failed`. */
    val errorCode: String? = null,
)

private const val DFU_CONTROL = "8ec90001-f315-4f60-9fb8-838830daea50"
private const val DFU_PACKET = "8ec90002-f315-4f60-9fb8-838830daea50"
private val PAIRING_CODES = setOf("r1_bond_required", "ble_auth_required")
private val MISSING_PROFILE_CODES = setOf("service_not_found", "characteristic_not_found")

private fun R1DfuErrorCode.label(): String = when (this) {
    R1DfuErrorCode.CRC_MISMATCH -> "r1_dfu_crc_mismatch"
    R1DfuErrorCode.OFFSET_INVALID -> "r1_dfu_offset_invalid"
    R1DfuErrorCode.INVALID_OBJECT_SIZE -> "r1_dfu_max_size"
    R1DfuErrorCode.TIMEOUT -> "r1_dfu_timeout"
    R1DfuErrorCode.TRANSPORT -> "r1_dfu_transport"
    R1DfuErrorCode.PROTOCOL -> "r1_dfu_protocol"
}

private fun R1UpdateStatus.result(version: String): R1FirmwareResult {
    val code = errorCode ?: "r1_dfu_failed"
    return when (stage) {
        "Complete" -> R1FirmwareResult.Complete(version)
        "Cancelled" -> R1FirmwareResult.Cancelled
        else -> if (code == "session_release_failed") R1FirmwareResult.Rejected(code, error.orEmpty()) else R1FirmwareResult.Failed(code, error.orEmpty())
    }
}

/**
 * Drives the shared Rust DFU state machines using the selected transport.
 * [tell] publishes a status change; the owner can move it to the thread that may run the app's code.
 * [report] receives how each update ended, or why it did not start.
 */
internal class R1FirmwareUpdater(
    private val transport: GattTransport,
    private val disconnectSession: suspend () -> Unit,
    private val createTransfer: (String, ByteArray, ByteArray) -> R1FirmwareTransfer = ::R1FirmwareTransfer,
    private val tell: (() -> Unit) -> Unit = { it() },
    private val report: (R1FirmwareResult) -> Unit = {},
) : AutoCloseable {
    private sealed interface Event {
        data class Connected(val id: String, val generation: ULong, val mtu: Int) : Event
        data class Disconnected(val id: String, val generation: ULong, val error: String?, val code: String? = null) : Event
        data class Subscribed(val id: String, val generation: ULong, val error: String?) : Event
        data class Wrote(val id: String, val generation: ULong, val error: String?) : Event
        data class Notification(val id: String, val generation: ULong, val characteristic: String, val data: ByteArray) : Event
        data class Failure(val message: String) : Event
        /** The time that the update waited for has come. */
        data object Due : Event
        /** Everything before this has been handled. */
        data class Settled(val then: () -> Unit) : Event
    }
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val _status = MutableStateFlow(R1UpdateStatus())
    val status: StateFlow<R1UpdateStatus> = _status.asStateFlow()
    /** The latest status, also while [tell] still has it on its way to [status]. */
    private var latest = R1UpdateStatus()
    private fun show(value: R1UpdateStatus) { latest = value; tell { _status.value = value } }
    val running: Boolean @Synchronized get() = job != null
    @Synchronized fun checkIdle() {
        if (job == null) return
        val busy = GattOperationException("r1_dfu_busy", "An R1 DFU transfer is already running")
        report(R1FirmwareResult.Rejected(busy.code, busy.message.orEmpty()))
        throw busy
    }
    /** Shows why an update did not start. */
    @Synchronized fun refuse(reason: GattOperationException) {
        if (job == null) show(R1UpdateStatus("Failed", error = reason.message, errorCode = reason.code))
    }
    private var job: Job? = null
    private var closed = false
    private val retiring = mutableSetOf<Job>()

    @Synchronized fun start(peer: String, version: String, init: ByteArray, app: ByteArray, bridge: Boolean) {
        check(!closed) { "R1 updater is closed" }
        checkIdle()
        require(peer.isNotBlank())
        val initCopy = init.copyOf(); val appCopy = app.copyOf()
        val predecessors = retiring.toList()
        show(R1UpdateStatus(stage = "Validating"))
        val running = scope.launch(start = CoroutineStart.LAZY) {
            predecessors.joinAll()
            coroutineContext.ensureActive()
            runUpdate(peer, version, initCopy, appCopy, bridge)
        }
        job = running
        running.invokeOnCompletion {
            synchronized(this) {
                // A cancelled job may never enter runUpdate.
                if (job === running) {
                    job = null
                    show(latest.copy(stage = "Cancelled"))
                    report(R1FirmwareResult.Cancelled)
                }
            }
        }
        running.start()
    }
    @Synchronized fun cancel() { job?.cancel() }
    /** Reset only the operation observed at entry; later operations remain independent. */
    fun beginReset(): Job? = synchronized(this) {
            val current = job
            job = null
            if (current != null) {
                retiring.add(current)
                current.invokeOnCompletion { synchronized(this) { retiring.remove(current) } }
            }
            show(R1UpdateStatus())
            current?.cancel()
            current
    }
    private fun now(): ULong = transport.nowMillis().coerceAtLeast(0).toULong()
    private suspend fun runUpdate(peer: String, version: String, init: ByteArray, app: ByteArray, bridge: Boolean) {
        val owner = requireNotNull(coroutineContext[Job])
        fun publish(value: R1UpdateStatus) { synchronized(this) { if (job === owner) show(value) } }
        val events = Channel<Event>(Channel.UNLIMITED)
        var currentPeer: String? = null
        var entry: R1DfuEntry? = null
        var transfer: R1FirmwareTransfer? = null
        var terminal: R1UpdateStatus? = null
        val listener = object : GattTransport.Listener {
            override fun discovered(id: String, name: String, rssi: Int) = Unit
            override fun connected(id: String, generation: ULong, mtu: Int) { events.trySend(Event.Connected(id, generation, mtu)) }
            override fun disconnected(id: String, generation: ULong, error: String?) { events.trySend(Event.Disconnected(id, generation, error)) }
            override fun profileRejected(id: String, generation: ULong, error: GattOperationException) {
                events.trySend(Event.Disconnected(id, generation, error.message, error.code))
            }
            override fun subscribed(id: String, generation: ULong, error: String?) { events.trySend(Event.Subscribed(id, generation, error)) }
            override fun wrote(id: String, generation: ULong, error: String?) { events.trySend(Event.Wrote(id, generation, error)) }
            override fun notification(id: String, generation: ULong, characteristic: String, data: ByteArray) { events.trySend(Event.Notification(id, generation, characteristic, data.copyOf())) }
            override fun failure(message: String) { events.trySend(Event.Failure(message)) }
            override fun settled(then: () -> Unit) { if (events.trySend(Event.Settled(then)).isFailure) then() }
        }
        /** The next event, or null once [due] has passed. */
        suspend fun next(due: ULong?): Event? {
            val cancelWake = due?.let { transport.scheduleAt(it.toLong()) { events.trySend(Event.Due) } }
            try {
                while (true) when (val event = events.receive()) {
                    is Event.Settled -> event.then()
                    Event.Due -> return null
                    else -> return event
                }
            } finally { cancelWake?.invoke() }
        }
        var failureCode: String? = null
        val entryEvents = mutableListOf<R1DfuEntryEvent>()
        try {
            // Validate both pinned artifacts before disconnecting an existing session.
            failureCode = "r1_pin_mismatch"
            transfer = createTransfer(version, init, app)
            failureCode = null
            entry = if (bridge) R1DfuEntry.withTiming(peer, now(), 300u, 0u, 0u) else R1DfuEntry(peer, now())
            var started: ULong? = null
            var connectedMtu = 0
            var connected = false
            while (true) {
                coroutineContext.ensureActive()
                val effect = entry.effect(now())
                val state = entry.progress()
                entryEvents += entry.drainEvents()
                if (state.phase == R1DfuEntryPhase.READY) break
                if (state.phase != R1DfuEntryPhase.RUNNING) {
                    failureCode = if (state.failedStep == R1DfuEntryEffectKind.DISCONNECT_SESSION) "session_release_failed" else failureCode ?: "r1_dfu_entry_failed"
                    val detail = state.error ?: "R1 bootloader entry failed"
                    error(if (failureCode == "session_release_failed") "Could not release the session r1 link: $detail" else detail)
                }
                if (effect == null) continue
                publish(R1UpdateStatus(stage = effect.kind.name, entryEvents = entryEvents.toList()))
                if (now() >= effect.readyAtMs && started != effect.ticket) {
                    started = effect.ticket
                    when (effect.kind) {
                        R1DfuEntryEffectKind.DISCONNECT_SESSION -> {
                            val refused = try { disconnectSession(); null } catch (e: CancellationException) { throw e } catch (e: Exception) { e.message ?: "The session kept its link" }
                            entry.complete(effect.ticket, effect.generation, if (refused == null) R1DfuEntryOutcome.SUCCEEDED else R1DfuEntryOutcome.FAILED, null, refused, now())
                        }
                        R1DfuEntryEffectKind.CONNECT_BUTTONLESS, R1DfuEntryEffectKind.CONNECT_BOOTLOADER -> {
                            currentPeer = effect.peer; connected = false
                            val profile = if (effect.kind == R1DfuEntryEffectKind.CONNECT_BUTTONLESS) FirmwareProfile.R1_DFU_BUTTONLESS else FirmwareProfile.R1_DFU_BOOTLOADER
                            transport.connectFirmware(effect.peer, profile, effect.generation, listener)
                        }
                        R1DfuEntryEffectKind.SUBSCRIBE_BUTTONLESS, R1DfuEntryEffectKind.SUBSCRIBE_BOOTLOADER -> transport.subscribe(effect.peer, requireNotNull(effect.characteristic))
                        R1DfuEntryEffectKind.ENTER_BUTTONLESS -> transport.write(effect.peer, requireNotNull(effect.characteristic), effect.data, effect.withResponse)
                        R1DfuEntryEffectKind.AWAIT_DISCONNECT -> Unit
                        R1DfuEntryEffectKind.DISCONNECT_BUTTONLESS -> { if (connected) transport.disconnect(effect.peer); connected = false; entry.complete(effect.ticket, effect.generation, R1DfuEntryOutcome.SUCCEEDED, null, null, now()) }
                        R1DfuEntryEffectKind.VERIFY_MTU -> entry.complete(effect.ticket, effect.generation, if (connectedMtu >= effect.minimumMtu.toInt()) R1DfuEntryOutcome.SUCCEEDED else R1DfuEntryOutcome.FAILED, null, if (connectedMtu >= effect.minimumMtu.toInt()) null else "Bootloader MTU is below ${effect.minimumMtu}", now())
                    }
                }
                // A step that finished on the spot has already been replaced.
                if (entry.effect(now())?.ticket != effect.ticket) continue
                val event = next(if (started == effect.ticket) effect.deadlineMs else effect.readyAtMs) ?: continue
                val current = entry.effect(now()) ?: continue
                fun complete(outcome: R1DfuEntryOutcome, error: String? = null) { entry.complete(current.ticket, current.generation, outcome, null, error, now()) }
                when (event) {
                    is Event.Connected -> if (event.id == current.peer && event.generation == current.generation && current.kind in setOf(R1DfuEntryEffectKind.CONNECT_BUTTONLESS, R1DfuEntryEffectKind.CONNECT_BOOTLOADER)) {
                        connected = true; connectedMtu = event.mtu
                        val required = requireNotNull(current.characteristic)
                        val presence = transport.characteristicPresence(event.id, required)
                        val packet = if (current.kind == R1DfuEntryEffectKind.CONNECT_BOOTLOADER) transport.characteristicPresence(event.id, DFU_PACKET) else CharacteristicPresence.PRESENT
                        when {
                            !transport.supportsR1Dfu(event.id) -> { failureCode = "r1_dfu_unsupported"; complete(R1DfuEntryOutcome.FAILED, "This connection does not support R1 firmware updates") }
                            presence == CharacteristicPresence.ABSENT && current.kind == R1DfuEntryEffectKind.CONNECT_BUTTONLESS -> complete(R1DfuEntryOutcome.CHARACTERISTIC_MISSING)
                            presence != CharacteristicPresence.PRESENT || packet != CharacteristicPresence.PRESENT -> complete(R1DfuEntryOutcome.FAILED, "Required firmware characteristic is unavailable or unknown")
                            else -> complete(R1DfuEntryOutcome.SUCCEEDED)
                        }
                    }
                    is Event.Disconnected -> if (event.id == current.peer && event.generation == current.generation) {
                        connected = false
                        if (event.code in MISSING_PROFILE_CODES && current.kind == R1DfuEntryEffectKind.CONNECT_BUTTONLESS) complete(R1DfuEntryOutcome.CHARACTERISTIC_MISSING)
                        else if (!entry.disconnected(event.generation, now())) {
                            failureCode = event.code
                            complete(R1DfuEntryOutcome.FAILED, event.error ?: "Firmware link disconnected")
                        }
                    }
                    is Event.Subscribed -> if (event.id == current.peer && event.generation == current.generation && current.kind in setOf(R1DfuEntryEffectKind.SUBSCRIBE_BUTTONLESS, R1DfuEntryEffectKind.SUBSCRIBE_BOOTLOADER)) complete(if (event.error == null) R1DfuEntryOutcome.SUCCEEDED else R1DfuEntryOutcome.FAILED, event.error)
                    is Event.Wrote -> if (event.id == current.peer && event.generation == current.generation && current.kind == R1DfuEntryEffectKind.ENTER_BUTTONLESS) complete(if (event.error == null) R1DfuEntryOutcome.SUCCEEDED else R1DfuEntryOutcome.FAILED, event.error)
                    is Event.Failure -> complete(R1DfuEntryOutcome.FAILED, event.message)
                    is Event.Notification, is Event.Settled, Event.Due -> Unit
                }
            }
            val ready = entry.progress(); currentPeer = ready.peer
            var pending: R1DfuWrite? = null
            val retries = mutableListOf<R1DfuEvent>()
            val notices = mutableListOf<R1DfuNotice>()
            while (true) {
                coroutineContext.ensureActive()
                val write = transfer.nextWrite(now())
                retries.addAll(transfer.drainEvents()); if (retries.size > 100) retries.subList(0, retries.size - 100).clear()
                notices.addAll(transfer.drainNotices()); if (notices.size > 100) notices.subList(0, notices.size - 100).clear()
                val progress = transfer.progress()
                val current = R1UpdateStatus("Transfer", progress, null, retries.toList(), notices.toList(), entryEvents.toList())
                publish(current)
                when (progress.phase) {
                    R1DfuPhase.COMPLETE -> { terminal = current.copy(stage = "Complete"); break }
                    R1DfuPhase.FAILED, R1DfuPhase.CANCELLED -> { failureCode = progress.errorCode?.label(); error(progress.error ?: "R1 transfer ${progress.phase}") }
                    else -> Unit
                }
                if (write != null) { check(pending == null); pending = write; transport.write(ready.peer, write.characteristic, write.data, write.withResponse) }
                val waiting = transfer.progress()
                val due = when {
                    pending != null -> null
                    waiting.readyAtMs > now() -> waiting.readyAtMs
                    else -> waiting.deadlineMs
                }
                when (val e = next(due)) {
                    is Event.Wrote -> if (e.id == ready.peer && e.generation == ready.generation && pending != null) { transfer.writeCompleted(pending.ticket, e.error, now()); pending = null }
                    is Event.Notification -> if (e.id == ready.peer && e.generation == ready.generation && e.characteristic.equals(DFU_CONTROL, true)) transfer.notification(e.data, now())
                    is Event.Disconnected -> if (e.id == ready.peer && e.generation == ready.generation) { failureCode = e.code ?: "disconnected"; error(e.error ?: "Firmware link disconnected") }
                    is Event.Failure -> error(e.message)
                    else -> Unit
                }
            }
        } catch (e: CancellationException) {
            bestEffortCleanup { entry?.cancel() }
            bestEffortCleanup { transfer?.cancel() }
            terminal = synchronized(this) { if (job === owner) latest else R1UpdateStatus() }.copy(stage = "Cancelled", progress = transfer?.progress(), error = null)
        } catch (e: Exception) {
            val detail = e.message ?: "Firmware update failed"
            val guided = detail.contains(PAIRING_GUIDANCE)
            val code = failureCode?.takeIf { it in PAIRING_CODES || !guided } ?: if (guided) "ble_auth_required" else "r1_dfu_failed"
            terminal = synchronized(this) { if (job === owner) latest else R1UpdateStatus() }
                .copy(stage = "Failed", progress = transfer?.progress(), error = if (code in PAIRING_CODES && !guided) "$detail: $PAIRING_GUIDANCE" else detail, errorCode = code, entryEvents = entryEvents.toList())
        }
        finally {
            bestEffortCleanup { currentPeer?.let(transport::disconnect) }
            bestEffortCleanup { entry?.close() }
            bestEffortCleanup { transfer?.close() }
            events.close()
            while (true) { val left = events.tryReceive().getOrNull() ?: break; if (left is Event.Settled) left.then() }
            synchronized(this) {
                val current = job === owner
                if (current) { job = null; terminal?.let(::show) }
                // A reset hides how the update ended, except that it was cancelled.
                terminal?.takeIf { current || it.stage == "Cancelled" }?.let { report(it.result(version)) }
            }
        }
    }
    override fun close() {
        val running = synchronized(this) {
            closed = true
            (retiring + listOfNotNull(job)).toList()
        }
        running.forEach { it.cancel() }
        if (running.isNotEmpty()) runBlocking { running.joinAll() }
        scope.cancel()
    }
}
