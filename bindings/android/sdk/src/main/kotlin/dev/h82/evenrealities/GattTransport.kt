package dev.h82.evenrealities

import dev.h82.evenrealities.bindings.DeviceRole

class GattOperationException(val code: String, message: String) : Exception(message) {
    /** True when repeating the operation, on a new connection if this one ended, can succeed. */
    val retryable: Boolean get() = code in RETRYABLE_GATT_CODES
}

private val RETRYABLE_GATT_CODES = setOf(
    "busy", "disconnected", "mtu_failed", "mtu_timeout", "not_connected", "permission_denied", "queue_overflow",
    "read_failed", "stale_connection", "subscribe_failed", "timeout", "write_failed", "write_timeout",
)

internal fun fitsGattWrite(size: Int, mtu: Int): Boolean = size >= 0 && mtu in 23..517 && size <= mtu - 3

internal const val DEVICE_NAME_CHARACTERISTIC = "00002a00-0000-1000-8000-00805f9b34fb"

data class G2OtaCapabilities(val supported: Boolean = false, val batch: Boolean = false)

/** The services a firmware link must discover, and the devices the profile applies to. */
enum class FirmwareProfile(internal val label: String, internal val roles: Set<DeviceRole>) {
    G2_OTA("G2 OTA", setOf(DeviceRole.G2_RIGHT, DeviceRole.G2_LEFT)),
    R1_DFU_BUTTONLESS("R1 buttonless DFU", setOf(DeviceRole.R1)),
    R1_DFU_BOOTLOADER("R1 bootloader DFU", setOf(DeviceRole.R1));

    internal fun mismatch(role: DeviceRole): GattOperationException? =
        if (role in roles) null else GattOperationException("unsupported_device", "$label does not apply to $role")
}

enum class CharacteristicPresence { PRESENT, ABSENT, UNKNOWN }

/** Raw, asynchronous GATT operations consumed by a session. */
interface GattTransport : AutoCloseable {
    interface Listener {
        fun discovered(id: String, name: String, rssi: Int)
        /** Address is optional; an opaque transport peer ID is not necessarily a MAC address. */
        fun discoveredAddress(id: String, address: String) {}
        /** Supported only when verified by the current transport's peer metadata. */
        fun modeledRingBindingSupported(supported: Boolean) {}
        fun connected(id: String, generation: ULong, mtu: Int)
        fun disconnected(id: String, generation: ULong, error: String?)
        /** The peer connected but lacks what the link needs. The transport has already released it. */
        fun profileRejected(id: String, generation: ULong, error: GattOperationException) = disconnected(id, generation, error.message)
        fun transportLost(id: String, generation: ULong, detail: String, retryable: Boolean) = disconnected(id, generation, detail)
        fun subscribed(id: String, generation: ULong, error: String?)
        fun wrote(id: String, generation: ULong, error: String?)
        fun notification(id: String, generation: ULong, characteristic: String, data: ByteArray)
        fun notification(id: String, generation: ULong, characteristic: String, data: ByteArray, sequence: ULong?) = notification(id, generation, characteristic, data)
        fun failure(message: String)
        /** Non-fatal malformed or unexpected transport input. */
        fun diagnostic(message: String) {}
        /**
         * Runs [then] after the listener has handled everything it was given so far. An emulator waits for this
         * before it lets the devices run on. A listener that hands its work to another thread must override it.
         */
        fun settled(then: () -> Unit) = then()
    }
    val supportsBond: Boolean get() = false
    fun bond(id: String, completion: (String?) -> Unit) = completion("Bonding is unavailable")
    fun unbond(id: String, completion: (String?) -> Unit) = completion("Bond removal is unavailable")
    fun nowMillis(): Long = System.currentTimeMillis()
    /** Runs [action] once [nowMillis] reaches [atMillis], on any thread. The returned function cancels it. */
    fun scheduleAt(atMillis: Long, action: () -> Unit): () -> Unit = runAfter(atMillis - nowMillis(), action)
    /** True when the peers are the original firmware running in an emulator. */
    val executesFirmware: Boolean get() = false
    /** Whether the phone's Bluetooth can be used now, or null when the transport cannot tell. */
    fun bluetoothReady(): Boolean? = null
    /** Whether this connection can carry an R1 firmware update. */
    fun supportsR1Dfu(id: String): Boolean = true
    fun negotiatedMtu(id: String): Int? = null
    /** Discovered service and characteristic UUIDs for the current link, if available. */
    fun discoveredGatt(id: String): Map<java.util.UUID, Set<java.util.UUID>>? = null
    /** Request an MTU; implementations report the negotiated value through the callback. */
    fun requestMtu(id: String, mtu: Int, completion: (Int?, GattOperationException?) -> Unit) =
        completion(null, GattOperationException("unsupported", "MTU requests are unavailable"))
    /** Reports discovered characteristics after connected; UNKNOWN is not proof of absence. */
    fun characteristicPresence(id: String, characteristic: String): CharacteristicPresence = CharacteristicPresence.UNKNOWN
    fun startScan(listener: Listener)
    fun stopScan()
    fun connect(id: String, generation: ULong, listener: Listener)
    /** Opens a link that requires only the services of [profile] and starts no subscriptions. */
    fun connectFirmware(id: String, profile: FirmwareProfile, generation: ULong, listener: Listener) = connect(id, generation, listener)
    fun g2OtaCapabilities(id: String): G2OtaCapabilities = G2OtaCapabilities()
    fun supportsG2LeftMic(id: String): Boolean = false
    fun disconnect(id: String)
    fun subscribe(id: String, characteristic: String)
    fun read(id: String, characteristic: String, completion: (ByteArray?, GattOperationException?) -> Unit) =
        completion(null, GattOperationException("characteristic_not_readable", "Characteristic is not readable"))
    fun write(id: String, characteristic: String, value: ByteArray, withResponse: Boolean)
    fun writeOtaBlock(id: String, characteristic: String, value: ByteArray) = write(id, characteristic, value, false)
}
