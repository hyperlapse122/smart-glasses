package dev.h82.evenrealities

import android.Manifest
import dev.h82.evenrealities.GattTransport.Listener
import dev.h82.evenrealities.bindings.DeviceRole
import dev.h82.evenrealities.bindings.classifyDevice
import java.util.Locale
import java.util.UUID

internal interface BlePlatform {
    val apiLevel: Int
    fun hasPermission(permission: String): Boolean
    fun adapterEnabled(): Boolean?
    fun scan(events: BleScanEvents): (() -> Unit)?
    fun connect(address: String, events: BleGattEvents): BleGatt?
    fun after(delayMillis: Long, action: () -> Unit): () -> Unit
}

internal interface BleScanEvents {
    fun discovered(address: String, name: String, rssi: Int)
    fun failed(reason: String)
}

internal data class BleGattAddress(val service: UUID, val characteristic: UUID)

internal interface BleCharacteristic {
    val address: BleGattAddress
    val readable: Boolean
    fun subscribe(): String?
    fun disableLocalNotifications()
    fun read(): Boolean
    fun write(value: ByteArray, withResponse: Boolean): Boolean
}

internal interface BleGatt {
    val peerName: String?
    fun discoverServices(): Boolean
    fun discoveredServices(): Map<UUID, Set<UUID>>
    fun findCharacteristic(target: BleGattAddress): BleCharacteristic?
    fun requestMtu(mtu: Int): Boolean
    fun disconnect()
    fun close()
}

internal interface BleGattEvents {
    fun connected()
    fun disconnected(reason: String?)
    fun servicesDiscovered(status: Int)
    fun mtuChanged(mtu: Int, status: Int)
    fun subscribed(target: BleGattAddress, status: Int)
    fun read(target: BleGattAddress, data: ByteArray, status: Int)
    fun wrote(target: BleGattAddress, status: Int)
    fun notification(target: BleGattAddress, data: ByteArray)
}

internal class AndroidBleGattTransport(private val platform: BlePlatform) : GattTransport {
    private val links = mutableMapOf<String, Link>()
    private var scan: Scan? = null
    private var closed = false

    private class Scan(val listener: Listener) {
        val names = mutableMapOf<String, String>()
        var stop: (() -> Unit)? = null
        var starting = true
        var accepting = true
        var failure: String? = null
    }

    private enum class Phase { CONNECTING, DISCOVERING, NEGOTIATING, READY }
    private enum class Kind(val label: String) { SUBSCRIBE("Subscribe"), READ("Read"), WRITE("Write") }

    private class Operation(
        val kind: Kind,
        val target: BleCharacteristic,
        val complete: (ByteArray?, GattOperationException?) -> Unit,
    ) {
        var cancelTimeout: (() -> Unit)? = null
    }

    private class MtuRequest(val complete: (Int?, GattOperationException?) -> Unit) {
        var cancelTimeout: (() -> Unit)? = null
    }

    private class Link(val id: String, val generation: ULong, val listener: Listener) {
        val address = id.uppercase(Locale.ROOT)
        var gatt: BleGatt? = null
        var connectedBeforeAttach = false
        var phase = Phase.CONNECTING
        var mtu = DEFAULT_MTU
        var awaitingLateMtu = false
        var mtuRequest: MtuRequest? = null
        var services: Map<UUID, Set<UUID>> = emptyMap()
        var cancelSetupTimeout: (() -> Unit)? = null
        var operation: Operation? = null
        val subscriptions = mutableSetOf<BleGattAddress>()
    }

    private fun accessFailure(scanning: Boolean): String? = try {
        val missing = requiredPermissions(scanning).firstOrNull { !platform.hasPermission(it) }
        if (missing != null) "Bluetooth permission denied: ${missing.substringAfterLast('.')}"
        else when (platform.adapterEnabled()) {
            true -> null
            false -> "Bluetooth is off"
            null -> "Bluetooth is unavailable"
        }
    } catch (_: SecurityException) { "Bluetooth permission denied" }
    catch (_: IllegalStateException) { "Bluetooth is unavailable" }

    private fun requiredPermissions(scanning: Boolean): List<String> = when {
        platform.apiLevel >= 31 && scanning -> listOf(Manifest.permission.BLUETOOTH_SCAN, Manifest.permission.BLUETOOTH_CONNECT)
        platform.apiLevel >= 31 -> listOf(Manifest.permission.BLUETOOTH_CONNECT)
        scanning -> listOf(Manifest.permission.ACCESS_FINE_LOCATION)
        else -> emptyList()
    }

    override fun bluetoothReady(): Boolean = accessFailure(scanning = true) == null

    @Synchronized
    override fun startScan(listener: Listener) {
        if (closed) return listener.failure(CLOSED)
        if (scan != null) return listener.failure("Bluetooth scan is already running")
        accessFailure(scanning = true)?.let { return listener.failure(it) }

        val owner = Scan(listener)
        scan = owner
        val events = object : BleScanEvents {
            override fun discovered(address: String, name: String, rssi: Int) = synchronized(this@AndroidBleGattTransport) {
                if (scan !== owner || !owner.accepting || name.isBlank() || !MAC.matches(address)) return@synchronized
                val canonical = address.uppercase(Locale.ROOT)
                if (owner.names.put(canonical, name) == name) return@synchronized
                listener.discovered(canonical, name, rssi)
                if (owner.accepting) listener.discoveredAddress(canonical, canonical)
            }

            override fun failed(reason: String) = synchronized(this@AndroidBleGattTransport) {
                if (scan !== owner || !owner.accepting) return@synchronized
                owner.failure = reason
                stopScan()
            }
        }
        try {
            owner.stop = platform.scan(events)
            if (owner.stop == null) events.failed("Bluetooth scanner is unavailable")
        } catch (e: SecurityException) {
            events.failed("Bluetooth scan permission denied")
        } catch (e: IllegalStateException) {
            events.failed(e.message ?: "Bluetooth scan could not start")
        } finally {
            owner.starting = false
            finishScan(owner)
        }
    }

    @Synchronized
    override fun stopScan() {
        val owner = scan ?: return
        if (!owner.accepting) return
        owner.accepting = false
        finishScan(owner)
    }

    private fun finishScan(owner: Scan) {
        if (owner.starting || owner.accepting || scan !== owner) return
        owner.stop?.let(::ignoreBluetoothCleanup)
        scan = null
        owner.failure?.let(owner.listener::failure)
    }

    @Synchronized
    override fun connect(id: String, generation: ULong, listener: Listener) = connectPeer(id, generation, listener, firmware = null)

    @Synchronized
    override fun connectFirmware(id: String, profile: FirmwareProfile, generation: ULong, listener: Listener) =
        connectPeer(id, generation, listener, firmware = profile)

    private fun connectPeer(id: String, generation: ULong, listener: Listener, firmware: FirmwareProfile?) {
        if (closed) return listener.disconnected(id, generation, CLOSED)
        accessFailure(scanning = false)?.let { return listener.disconnected(id, generation, it) }
        if (!MAC.matches(id)) return listener.disconnected(id, generation, "Bluetooth device address is invalid")
        val link = Link(id, generation, listener)
        val previous = links.put(link.address, link)
        if (previous != null) release(previous, null, disconnect = true)
        if (links[link.address] !== link) return
        val events = object : BleGattEvents {
            override fun connected() = withLink(link) {
                if (link.gatt == null) link.connectedBeforeAttach = true else discover(link)
            }

            override fun disconnected(reason: String?) = withLink(link) {
                end(link, reason ?: "Device disconnected", disconnect = false)
            }

            override fun servicesDiscovered(status: Int) = withLink(link) {
                if (link.phase != Phase.DISCOVERING) return@withLink
                if (status != 0) return@withLink end(link, bleStatusMessage("Service discovery", status))
                val gatt = link.gatt ?: return@withLink
                val (inventory, name) = gattCall(link) { gatt.discoveredServices() to gatt.peerName } ?: return@withLink
                val role = name?.let(::classifyDevice)
                profileFailure(inventory, role, firmware)?.let { return@withLink end(link, it.message, rejection = it) }
                link.services = inventory
                link.phase = Phase.NEGOTIATING
                link.cancelSetupTimeout?.invoke()
                link.cancelSetupTimeout = platform.after(MTU_TIMEOUT_MILLIS) {
                    withLink(link) {
                        if (link.phase == Phase.NEGOTIATING) {
                            link.awaitingLateMtu = true
                            mtuRefused(link, firmware, GattOperationException("mtu_timeout", "MTU request timed out"))
                        }
                    }
                }
                val started = gattCall(link) { gatt.requestMtu(247) } ?: return@withLink
                if (!started && link.phase == Phase.NEGOTIATING) {
                    mtuRefused(link, firmware, GattOperationException("mtu_failed", "MTU request could not start"))
                }
            }

            override fun mtuChanged(mtu: Int, status: Int) = withLink(link) {
                if (link.awaitingLateMtu) {
                    link.awaitingLateMtu = false
                    return@withLink
                }
                val error = statusError(status, "mtu_failed", "MTU request")
                    ?: if (mtu in DEFAULT_MTU..MAX_MTU) null else GattOperationException("mtu_failed", "MTU request returned an invalid value: $mtu")
                if (error == null) link.mtu = mtu
                link.mtuRequest?.let { finishMtu(link, it, if (error == null) mtu else null, error) }
                if (link.phase == Phase.NEGOTIATING) {
                    if (error == null) ready(link) else mtuRefused(link, firmware, error)
                }
            }

            override fun subscribed(target: BleGattAddress, status: Int) = withLink(link) {
                val operation = matching(link, Kind.SUBSCRIBE, target) ?: return@withLink
                if (status == 0) link.subscriptions.add(target)
                else ignoreBluetoothCleanup(operation.target::disableLocalNotifications)
                finish(link, operation, error = statusError(status, "subscribe_failed", "Subscribe"))
            }

            override fun read(target: BleGattAddress, data: ByteArray, status: Int) = withLink(link) {
                val operation = matching(link, Kind.READ, target) ?: return@withLink
                finish(link, operation, if (status == 0) data.copyOf() else null, statusError(status, "read_failed", "GATT read"))
            }

            override fun wrote(target: BleGattAddress, status: Int) = withLink(link) {
                val operation = matching(link, Kind.WRITE, target) ?: return@withLink
                finish(link, operation, error = statusError(status, "write_failed", "Write"))
            }

            override fun notification(target: BleGattAddress, data: ByteArray) = withLink(link) {
                if (target in link.subscriptions) listener.notification(id, generation, target.characteristic.toString(), data.copyOf())
            }
        }
        val gatt = gattCall(link) { platform.connect(link.address, events) }
        if (gatt == null) return end(link, "GATT connection could not start")
        if (links[link.address] !== link) {
            ignoreBluetoothCleanup(gatt::disconnect)
            ignoreBluetoothCleanup(gatt::close)
            return
        }
        link.gatt = gatt
        link.cancelSetupTimeout = platform.after(12_000) {
            withLink(link) {
                if (link.phase == Phase.CONNECTING || link.phase == Phase.DISCOVERING) {
                    end(link, "GATT connection or service discovery timed out")
                }
            }
        }
        if (link.connectedBeforeAttach) discover(link)
    }

    private fun discover(link: Link) {
        if (link.phase != Phase.CONNECTING) return
        link.phase = Phase.DISCOVERING
        val started = gattCall(link) { link.gatt?.discoverServices() == true } ?: return
        if (!started && link.phase == Phase.DISCOVERING) end(link, "Service discovery failed to start")
    }

    private fun withLink(link: Link, action: () -> Unit) {
        synchronized(this) { if (links[link.address] === link) action() }
    }

    private fun linkFor(id: String) = links[id.uppercase(Locale.ROOT)]

    private fun <T> gattCall(link: Link, action: () -> T): T? = try {
        action()
    } catch (_: SecurityException) {
        end(link, "Bluetooth permission denied")
        null
    } catch (_: IllegalStateException) {
        end(link, "Bluetooth GATT is unavailable")
        null
    }

    private fun ready(link: Link) {
        if (link.phase != Phase.NEGOTIATING) return
        link.phase = Phase.READY
        link.cancelSetupTimeout?.invoke()
        link.cancelSetupTimeout = null
        link.listener.connected(link.id, link.generation, link.mtu)
    }

    /** Nordic DFU packets fit the default MTU, so only an R1 firmware link continues without a larger one. */
    private fun mtuRefused(link: Link, firmware: FirmwareProfile?, error: GattOperationException) {
        if (firmware == FirmwareProfile.R1_DFU_BUTTONLESS || firmware == FirmwareProfile.R1_DFU_BOOTLOADER) ready(link)
        else end(link, error.message)
    }

    private fun end(link: Link, reason: String?, disconnect: Boolean = true, pendingError: GattOperationException? = null,
                    rejection: GattOperationException? = null) {
        if (links[link.address] !== link) return
        links.remove(link.address)
        release(link, reason, disconnect, pendingError, rejection)
    }

    private fun release(link: Link, reason: String?, disconnect: Boolean, pendingError: GattOperationException? = null,
                        rejection: GattOperationException? = null) {
        link.cancelSetupTimeout?.invoke()
        val disconnectFailure = if (disconnect) bluetoothCleanupFailure("GATT disconnect") { link.gatt?.disconnect() } else null
        val closeFailure = bluetoothCleanupFailure("GATT close") { link.gatt?.close() }
        val detail = reason ?: disconnectFailure ?: closeFailure
        val code = if (closed) "transport_disposed" else "disconnected"
        val error = pendingError ?: GattOperationException(code, detail ?: "Device disconnected")
        link.mtuRequest?.let { finishMtu(link, it, null, error) }
        link.operation?.let {
            finish(link, it, error = error)
        }
        if (rejection != null) link.listener.profileRejected(link.id, link.generation, rejection)
        else link.listener.disconnected(link.id, link.generation, detail)
    }

    private fun matching(link: Link, kind: Kind, target: BleGattAddress): Operation? =
        link.operation?.takeIf { it.kind == kind && it.target.address == target }

    private fun finish(link: Link, operation: Operation, data: ByteArray? = null, error: GattOperationException? = null) {
        if (link.operation !== operation) return
        link.operation = null
        operation.cancelTimeout?.invoke()
        operation.complete(data, error)
    }

    private fun startOperation(link: Link, kind: Kind, characteristic: String,
                               complete: (ByteArray?, GattOperationException?) -> Unit,
                               start: (BleCharacteristic) -> GattOperationException?) {
        if (link.phase != Phase.READY) return complete(null, GattOperationException("not_connected", "GATT is not ready"))
        if (link.operation != null || link.mtuRequest != null) return complete(null, GattOperationException("busy", "Another GATT operation is pending"))
        val target = try { find(link, characteristic) }
        catch (_: SecurityException) {
            return complete(null, GattOperationException("permission_denied", "Bluetooth permission denied"))
        } catch (_: IllegalStateException) {
            return complete(null, GattOperationException("not_connected", "Bluetooth GATT is unavailable"))
        } ?: return complete(null, GattOperationException("characteristic_not_found", "${kind.label} characteristic is unavailable"))
        val pending = Operation(kind, target, complete)
        link.operation = pending
        val error = try { start(target) }
        catch (_: SecurityException) {
            GattOperationException("permission_denied", "Bluetooth permission denied")
        } catch (_: IllegalStateException) {
            GattOperationException("not_connected", "Bluetooth GATT is unavailable")
        }
        if (error != null) finish(link, pending, error = error)
        else if (link.operation === pending) {
            pending.cancelTimeout = platform.after(15_000) {
                withLink(link) {
                    if (link.operation === pending) {
                        val message = "${kind.label} timed out"
                        // Android callbacks lack an operation ID and can arrive after the timeout.
                        end(link, message, pendingError = GattOperationException("timeout", message))
                    }
                }
            }
        }
    }

    private fun address(link: Link, characteristic: String): BleGattAddress? {
        val uuid = try { UUID.fromString(characteristic) } catch (_: IllegalArgumentException) { return null }
        if (!uuid.toString().equals(characteristic, ignoreCase = true)) return null
        val service = when {
            uuid.toString().startsWith("8ec9000") -> DFU_SERVICE
            else -> CHARACTERISTIC_SERVICES[uuid] ?: link.services.keys.singleOrNull { uuid in link.services[it].orEmpty() }
        } ?: return null
        if (uuid !in link.services[service].orEmpty()) return null
        return BleGattAddress(service, uuid)
    }

    private fun find(link: Link, characteristic: String): BleCharacteristic? =
        address(link, characteristic)?.let { link.gatt?.findCharacteristic(it) }

    @Synchronized
    override fun negotiatedMtu(id: String): Int? = linkFor(id)?.takeIf { it.phase == Phase.READY }?.mtu

    @Synchronized
    override fun requestMtu(id: String, mtu: Int, completion: (Int?, GattOperationException?) -> Unit) {
        if (closed) return completion(null, GattOperationException("transport_disposed", CLOSED))
        if (mtu !in DEFAULT_MTU..MAX_MTU) {
            return completion(null, GattOperationException("invalid_mtu", "MTU must be between $DEFAULT_MTU and $MAX_MTU"))
        }
        val link = linkFor(id)?.takeIf { it.phase == Phase.READY }
        val gatt = link?.gatt ?: return completion(null, GattOperationException("not_connected", "GATT is not ready"))
        if (link.operation != null || link.mtuRequest != null || link.awaitingLateMtu) {
            return completion(null, GattOperationException("busy", "Another GATT or MTU operation is pending"))
        }
        val request = MtuRequest(completion)
        link.mtuRequest = request
        val error = try {
            if (gatt.requestMtu(mtu)) null else GattOperationException("mtu_failed", "MTU request could not start")
        } catch (_: SecurityException) {
            GattOperationException("permission_denied", "Bluetooth permission denied")
        } catch (_: IllegalStateException) {
            GattOperationException("not_connected", "Bluetooth GATT is unavailable")
        }
        if (error != null) finishMtu(link, request, null, error)
        else if (link.mtuRequest === request) {
            request.cancelTimeout = platform.after(MTU_TIMEOUT_MILLIS) {
                withLink(link) {
                    if (link.mtuRequest === request) {
                        // Android does not identify MTU requests in callbacks. Drain a late reply before allowing another.
                        link.awaitingLateMtu = true
                        finishMtu(link, request, null, GattOperationException("mtu_timeout", "MTU request timed out"))
                    }
                }
            }
        }
    }

    private fun finishMtu(link: Link, request: MtuRequest, mtu: Int?, error: GattOperationException?) {
        if (link.mtuRequest !== request) return
        link.mtuRequest = null
        request.cancelTimeout?.invoke()
        request.complete(mtu, error)
    }

    @Synchronized
    override fun discoveredGatt(id: String): Map<UUID, Set<UUID>>? =
        linkFor(id)?.takeIf { it.phase == Phase.READY }?.services?.mapValues { (_, characteristics) -> characteristics.toSet() }

    @Synchronized
    override fun g2OtaCapabilities(id: String): G2OtaCapabilities {
        val link = linkFor(id)?.takeIf { it.phase == Phase.READY } ?: return G2OtaCapabilities()
        val present = missingRequirement(link.services, G2_OTA) == null
        return G2OtaCapabilities(supported = present, batch = false)
    }

    override fun supportsG2LeftMic(id: String): Boolean =
        characteristicPresence(id, RAW_NOTIFY.toString()) == CharacteristicPresence.PRESENT

    @Synchronized
    override fun characteristicPresence(id: String, characteristic: String): CharacteristicPresence {
        val link = linkFor(id)?.takeIf { it.phase == Phase.READY } ?: return CharacteristicPresence.UNKNOWN
        return if (address(link, characteristic) != null) CharacteristicPresence.PRESENT else CharacteristicPresence.ABSENT
    }

    @Synchronized
    override fun subscribe(id: String, characteristic: String) {
        val link = linkFor(id) ?: return
        if (link.subscriptions.any { it.characteristic.toString().equals(characteristic, true) }) {
            return link.listener.subscribed(link.id, link.generation, null)
        }
        startOperation(link, Kind.SUBSCRIBE, characteristic, { _, error -> link.listener.subscribed(link.id, link.generation, error?.message) }) {
            it.subscribe()?.let { message -> GattOperationException("subscribe_failed", message) }
        }
    }

    @Synchronized
    override fun read(id: String, characteristic: String, completion: (ByteArray?, GattOperationException?) -> Unit) {
        if (closed) return completion(null, GattOperationException("transport_disposed", CLOSED))
        val link = linkFor(id) ?: return completion(null, GattOperationException("not_connected", "Device is not connected"))
        startOperation(link, Kind.READ, characteristic, completion) {
            when {
                !it.readable -> GattOperationException("characteristic_not_readable", "Characteristic is not readable")
                !it.read() -> GattOperationException("read_failed", "GATT read could not start")
                else -> null
            }
        }
    }

    @Synchronized
    override fun write(id: String, characteristic: String, value: ByteArray, withResponse: Boolean) {
        val link = linkFor(id) ?: return
        if (!fitsGattWrite(value.size, link.mtu)) return link.listener.wrote(link.id, link.generation, "Write exceeds negotiated MTU")
        startOperation(link, Kind.WRITE, characteristic, { _, error -> link.listener.wrote(link.id, link.generation, error?.message) }) {
            if (it.write(value, withResponse)) null else GattOperationException("write_failed", "Write could not start")
        }
    }

    @Synchronized
    override fun disconnect(id: String) {
        linkFor(id)?.let { end(it, null) }
    }

    @Synchronized
    override fun close() {
        if (closed) return
        closed = true
        stopScan()
        links.values.toList().forEach { end(it, null) }
    }
}

internal fun ignoreBluetoothCleanup(action: () -> Unit) {
    try { action() } catch (_: SecurityException) { } catch (_: IllegalStateException) { }
}

private fun bluetoothCleanupFailure(label: String, action: () -> Unit): String? = try {
    action()
    null
} catch (_: SecurityException) {
    "$label failed: Bluetooth permission denied"
} catch (_: IllegalStateException) {
    "$label failed: Bluetooth GATT is unavailable"
}

internal const val PAIRING_GUIDANCE = "Pair or bond this device in Android Bluetooth settings, then reconnect."

internal fun bleStatusMessage(label: String, status: Int): String =
    "$label failed ($status)" + if (status == 5 || status == 15) ": $PAIRING_GUIDANCE" else ""

private fun statusError(status: Int, code: String, label: String) =
    if (status == 0) null else GattOperationException(code, bleStatusMessage(label, status))

private fun dfuUuid(id: Int): UUID = UUID.fromString("8ec9000$id-f315-4f60-9fb8-838830daea50")
private fun g2Uuid(suffix: String): UUID = UUID.fromString("00002760-08c2-11e1-9073-0e8ac72e$suffix")
private val MAC = Regex("(?:[0-9a-fA-F]{2}:){5}[0-9a-fA-F]{2}")
private const val CLOSED = "Bluetooth transport is closed"
private const val DEFAULT_MTU = 23
private const val MAX_MTU = 517
private const val MTU_TIMEOUT_MILLIS = 5_000L
private val DFU_SERVICE = UUID.fromString("0000fe59-0000-1000-8000-00805f9b34fb")
private val R1_SERVICE = UUID.fromString("bae80001-4f05-4503-8e65-3af1f7329d1f")
private val G2_CONTROL_SERVICE = g2Uuid("5450")
private val G2_RAW_SERVICE = g2Uuid("6450")
private val G2_OTA_SERVICE = g2Uuid("1001")
private val RAW_NOTIFY = g2Uuid("6402")
private val G2_CONTROL = mapOf(G2_CONTROL_SERVICE to setOf(g2Uuid("5401"), g2Uuid("5402")))
private val G2_LEFT = G2_CONTROL + (G2_RAW_SERVICE to setOf(RAW_NOTIFY))
private val G2_OTA = G2_CONTROL + (G2_OTA_SERVICE to setOf(g2Uuid("0001"), g2Uuid("0002")))
private val R1_APP = mapOf(
    R1_SERVICE to setOf(
        UUID.fromString("bae80012-4f05-4503-8e65-3af1f7329d1f"),
        UUID.fromString("bae80013-4f05-4503-8e65-3af1f7329d1f"),
    ),
)
private val CHARACTERISTIC_SERVICES = (G2_LEFT + G2_OTA + R1_APP + mapOf(
    g2Uuid("7450") to setOf(g2Uuid("7401"), g2Uuid("7402")),
    UUID.fromString("00001800-0000-1000-8000-00805f9b34fb") to setOf(UUID.fromString(DEVICE_NAME_CHARACTERISTIC)),
)).flatMap { (service, characteristics) -> characteristics.map { it to service } }.toMap()

private val FIRMWARE_REQUIREMENTS = mapOf(
    FirmwareProfile.G2_OTA to G2_OTA,
    FirmwareProfile.R1_DFU_BUTTONLESS to mapOf(DFU_SERVICE to setOf(dfuUuid(3))),
    FirmwareProfile.R1_DFU_BOOTLOADER to mapOf(DFU_SERVICE to setOf(dfuUuid(1), dfuUuid(2))),
)

private fun profileFailure(services: Map<UUID, Set<UUID>>, role: DeviceRole?, firmware: FirmwareProfile?): GattOperationException? {
    if (firmware != null) {
        return role?.let(firmware::mismatch) ?: missingRequirement(services, FIRMWARE_REQUIREMENTS.getValue(firmware))
    }
    val required = when (role) {
        DeviceRole.G2_LEFT -> G2_LEFT
        DeviceRole.G2_RIGHT -> G2_CONTROL
        DeviceRole.R1 -> R1_APP
        null -> when {
            G2_CONTROL_SERVICE in services -> G2_CONTROL
            R1_SERVICE in services || DFU_SERVICE in services -> R1_APP
            else -> G2_CONTROL
        }
    }
    return missingRequirement(services, required)
}

private fun missingRequirement(services: Map<UUID, Set<UUID>>, required: Map<UUID, Set<UUID>>): GattOperationException? {
    for ((service, expected) in required) {
        val available = services[service] ?: return GattOperationException("service_not_found", "Required service not found: $service")
        val missing = expected.firstOrNull { it !in available }
        if (missing != null) return GattOperationException("characteristic_not_found", "Required characteristic not found: $missing in $service")
    }
    return null
}
