package dev.h82.evenrealities

import android.bluetooth.BluetoothDevice
import android.content.Context
import java.util.Locale

private val bluetoothAddress = Regex("[0-9A-F]{2}(:[0-9A-F]{2}){5}")

internal fun normalizeBluetoothAddress(value: String): String? {
    val address = value.trim().uppercase(Locale.ROOT)
    return address.takeIf(bluetoothAddress::matches)
}

internal const val DEFAULT_BOND_TIMEOUT_MS = 25_000L
private const val MAX_BOND_TIMEOUT_MS = 60_000L

/** Creates and removes OS bonds. The operating system owns the pairing dialog and stores the bonds. */
class AndroidBond internal constructor(private val platform: AndroidBondPlatform) : AutoCloseable {
    constructor(context: Context) : this(SystemBondPlatform(context.applicationContext))

    /** The bond state that a pending operation waits for. */
    private enum class Goal(val state: Int, val notStarted: String, val timedOut: String) {
        BOND(BluetoothDevice.BOND_BONDED, "Pairing could not start", "Pairing timed out"),
        UNBOND(BluetoothDevice.BOND_NONE, "Bond removal could not start", "Bond removal timed out"),
    }

    private class Pending(val goal: Goal, val completion: (String?) -> Unit) {
        var stopObserving: (() -> Unit)? = null
        var cancelTimeout: (() -> Unit)? = null

        fun cancelWait() {
            cancelTimeout?.invoke()
            stopObserving?.invoke()
        }
    }

    private val pending = mutableMapOf<String, Pending>()
    private var closed = false

    @Synchronized fun state(address: String): Int {
        check(!closed) { "Pairing manager is closed" }
        val normalized = normalizeBluetoothAddress(address)
            ?: throw IllegalArgumentException("Invalid Bluetooth address")
        return platform.device(normalized).state()
    }

    /** Starts an OS pairing operation and reports its final state or timeout. */
    fun ensure(address: String, completion: (String?) -> Unit) = ensure(address, DEFAULT_BOND_TIMEOUT_MS, completion)

    @Synchronized fun ensure(address: String, timeoutMs: Long, completion: (String?) -> Unit) {
        if (closed) return completion("Pairing manager is closed")
        val normalized = normalizeBluetoothAddress(address) ?: return completion("Invalid Bluetooth address")
        if (timeoutMs <= 0) return completion("Invalid pairing timeout")

        begin(normalized, Goal.BOND, timeoutMs.coerceAtMost(MAX_BOND_TIMEOUT_MS), completion) { device ->
            // A bond the OS is already negotiating is joined, not requested again.
            if (device.state() == BluetoothDevice.BOND_NONE) device.createBond() else false
        }
    }

    private fun begin(
        address: String,
        goal: Goal,
        timeoutMs: Long,
        completion: (String?) -> Unit,
        request: (AndroidBondDevice) -> Boolean,
    ) {
        val device: AndroidBondDevice
        val initialState: Int
        try {
            device = platform.device(address)
            initialState = device.state()
        } catch (e: RuntimeException) {
            return completion(e.pairingError(goal))
        }
        if (address in pending) return completion("Pairing is already in progress")
        if (initialState == goal.state) return completion(null)

        val operation = Pending(goal, completion)
        pending[address] = operation
        val startError = try {
            operation.stopObserving = platform.observe { changedAddress, previous ->
                if (changedAddress == address) handleStateChange(address, operation, device, previous)
            }
            val requested = request(device)
            val current = device.state()
            when {
                current == goal.state -> null
                requested || goal == Goal.BOND && current == BluetoothDevice.BOND_BONDING -> {
                    operation.cancelTimeout = platform.after(timeoutMs) { onTimeout(address, operation) }
                    return
                }
                else -> goal.notStarted
            }
        } catch (e: RuntimeException) {
            e.pairingError(goal)
        }
        finish(address, operation, startError)
    }

    @Synchronized private fun handleStateChange(
        address: String,
        operation: Pending,
        device: AndroidBondDevice,
        previous: Int,
    ) {
        if (pending[address] !== operation) return
        val current = try {
            device.state()
        } catch (e: RuntimeException) {
            return finish(address, operation, e.pairingError(operation.goal))
        }
        when {
            current == operation.goal.state -> finish(address, operation, null)
            current == BluetoothDevice.BOND_NONE && previous == BluetoothDevice.BOND_BONDING ->
                finish(address, operation, "Pairing was declined or failed")
        }
    }

    @Synchronized private fun onTimeout(address: String, operation: Pending) {
        finish(address, operation, operation.goal.timedOut)
    }

    private fun finish(address: String, operation: Pending, error: String?) {
        if (pending[address] !== operation) return
        pending.remove(address)
        operation.cancelWait()
        operation.completion(error)
    }

    /**
     * Removes this device's OS bond and reports once the OS confirms it, or a timeout.
     * Android has no public call for this, so a build can refuse it. The error then says that removal could not start.
     */
    @Synchronized fun removeAndWait(address: String, completion: (String?) -> Unit) {
        if (closed) return completion("Pairing manager is closed")
        val normalized = normalizeBluetoothAddress(address) ?: return completion("Invalid Bluetooth address")
        begin(normalized, Goal.UNBOND, DEFAULT_BOND_TIMEOUT_MS, completion, AndroidBondDevice::removeBond)
    }

    /** Returns whether the OS accepted a bond removal. Use [removeAndWait] to learn when the bond is gone. */
    @Synchronized fun remove(address: String): Boolean {
        val normalized = normalizeBluetoothAddress(address)
        if (closed || normalized == null || normalized in pending) return false
        return try {
            platform.device(normalized).run { state() != BluetoothDevice.BOND_NONE && removeBond() }
        } catch (_: RuntimeException) {
            false
        }
    }

    override fun close() {
        val cancelled = synchronized(this) {
            if (closed) return
            closed = true
            pending.values.toList().also { pending.clear() }
        }
        cancelled.forEach { it.cancelWait() }
        cancelled.forEach { it.completion("Pairing cancelled") }
    }

    private fun RuntimeException.pairingError(goal: Goal): String = when (this) {
        is SecurityException -> message ?: "Bluetooth permission denied"
        is IllegalArgumentException -> message ?: "Invalid Bluetooth address"
        else -> message ?: goal.notStarted
    }
}
