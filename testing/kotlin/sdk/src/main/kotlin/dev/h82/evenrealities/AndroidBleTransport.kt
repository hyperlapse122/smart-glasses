package dev.h82.evenrealities

import android.annotation.SuppressLint
import android.bluetooth.BluetoothDevice
import android.bluetooth.BluetoothGatt
import android.bluetooth.BluetoothGattCallback
import android.bluetooth.BluetoothGattCharacteristic
import android.bluetooth.BluetoothGattDescriptor
import android.bluetooth.BluetoothManager
import android.bluetooth.BluetoothProfile
import android.bluetooth.BluetoothStatusCodes
import android.bluetooth.le.ScanCallback
import android.bluetooth.le.ScanResult
import android.bluetooth.le.ScanSettings
import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import java.util.UUID

/** Android Bluetooth transport. Grant the platform Bluetooth permissions before use. */
class AndroidBleTransport private constructor(
    private val transport: AndroidBleGattTransport,
    private val bondManager: AndroidBond,
) : GattTransport by transport {
    constructor(context: Context) : this(
        AndroidBleGattTransport(AndroidBlePlatform(context.applicationContext)),
        AndroidBond(context.applicationContext),
    )

    override val supportsBond: Boolean get() = true
    override fun bond(id: String, completion: (String?) -> Unit) = bondManager.ensure(id, completion)
    override fun unbond(id: String, completion: (String?) -> Unit) = bondManager.removeAndWait(id, completion)

    /**
     * Requests an ATT MTU and returns the value reported by Android. Android 14 and later
     * control negotiation for the ACL connection and may ignore subsequent requests.
     * After a timeout the link remains usable at its previous MTU. New MTU requests return
     * `busy` until the outstanding callback arrives or the link is reconnected.
     */
    override fun requestMtu(id: String, mtu: Int, completion: (Int?, GattOperationException?) -> Unit) =
        transport.requestMtu(id, mtu, completion)

    /** Services and characteristic UUIDs discovered for the current ready link. */
    override fun discoveredGatt(id: String): Map<UUID, Set<UUID>>? = transport.discoveredGatt(id)

    override fun close() {
        try {
            transport.close()
        } finally {
            bondManager.close()
        }
    }
}

@SuppressLint("MissingPermission")
private class AndroidBlePlatform(private val context: Context) : BlePlatform {
    private val handler = Handler(Looper.getMainLooper())
    private val adapter
        get() = (context.getSystemService(Context.BLUETOOTH_SERVICE) as? BluetoothManager)?.adapter

    override val apiLevel: Int get() = Build.VERSION.SDK_INT
    override fun hasPermission(permission: String) =
        context.checkSelfPermission(permission) == PackageManager.PERMISSION_GRANTED

    override fun adapterEnabled(): Boolean? = adapter?.isEnabled

    override fun scan(events: BleScanEvents): (() -> Unit)? {
        val scanner = adapter?.bluetoothLeScanner ?: return null
        val callback = object : ScanCallback() {
            override fun onScanResult(callbackType: Int, result: ScanResult) {
                val advertisedName = result.scanRecord?.deviceName?.takeIf { it.isNotBlank() }
                try {
                    val name = advertisedName ?: result.device.name ?: return
                    events.discovered(result.device.address, name, result.rssi)
                } catch (_: SecurityException) {
                    events.failed("Bluetooth scan permission denied")
                }
            }

            override fun onBatchScanResults(results: MutableList<ScanResult>) =
                results.forEach { onScanResult(0, it) }

            override fun onScanFailed(errorCode: Int) = events.failed("Bluetooth scan failed ($errorCode)")
        }
        val settings = ScanSettings.Builder().setScanMode(ScanSettings.SCAN_MODE_LOW_LATENCY).build()
        try {
            scanner.startScan(null, settings, callback)
        } catch (e: SecurityException) {
            ignoreBluetoothCleanup { scanner.stopScan(callback) }
            throw e
        } catch (e: IllegalStateException) {
            ignoreBluetoothCleanup { scanner.stopScan(callback) }
            throw e
        }
        return { scanner.stopScan(callback) }
    }

    override fun connect(address: String, events: BleGattEvents): BleGatt? {
        val device = adapter?.getRemoteDevice(address) ?: return null
        val callback = object : BluetoothGattCallback() {
            override fun onConnectionStateChange(gatt: BluetoothGatt, status: Int, newState: Int) {
                when {
                    status != BluetoothGatt.GATT_SUCCESS ->
                        handler.post { events.disconnected(bleStatusMessage("GATT connection", status)) }
                    newState == BluetoothProfile.STATE_DISCONNECTED ->
                        handler.post { events.disconnected(null) }
                    newState == BluetoothProfile.STATE_CONNECTED -> handler.post { events.connected() }
                }
            }

            override fun onServicesDiscovered(gatt: BluetoothGatt, status: Int) {
                handler.post { events.servicesDiscovered(status) }
            }

            override fun onMtuChanged(gatt: BluetoothGatt, mtu: Int, status: Int) {
                handler.post { events.mtuChanged(mtu, status) }
            }

            override fun onDescriptorWrite(gatt: BluetoothGatt, descriptor: BluetoothGattDescriptor, status: Int) {
                if (descriptor.uuid == CLIENT_CONFIGURATION) {
                    val target = descriptor.characteristic.address()
                    handler.post { events.subscribed(target, status) }
                }
            }

            @Suppress("OVERRIDE_DEPRECATION")
            override fun onCharacteristicRead(gatt: BluetoothGatt, characteristic: BluetoothGattCharacteristic, status: Int) {
                if (apiLevel >= 33) return
                @Suppress("DEPRECATION") val value = characteristic.value ?: byteArrayOf()
                onCharacteristicRead(gatt, characteristic, value, status)
            }

            override fun onCharacteristicRead(gatt: BluetoothGatt, characteristic: BluetoothGattCharacteristic, value: ByteArray, status: Int) {
                val data = value.copyOf()
                val target = characteristic.address()
                handler.post { events.read(target, data, status) }
            }

            override fun onCharacteristicWrite(gatt: BluetoothGatt, characteristic: BluetoothGattCharacteristic, status: Int) {
                val target = characteristic.address()
                handler.post { events.wrote(target, status) }
            }

            @Suppress("OVERRIDE_DEPRECATION")
            override fun onCharacteristicChanged(gatt: BluetoothGatt, characteristic: BluetoothGattCharacteristic) {
                if (apiLevel >= 33) return
                @Suppress("DEPRECATION") val value = characteristic.value ?: return
                onCharacteristicChanged(gatt, characteristic, value)
            }

            override fun onCharacteristicChanged(gatt: BluetoothGatt, characteristic: BluetoothGattCharacteristic, value: ByteArray) {
                val data = value.copyOf()
                val target = characteristic.address()
                handler.post { events.notification(target, data) }
            }
        }
        return device.connectGatt(context, false, callback, BluetoothDevice.TRANSPORT_LE)?.let(::AndroidBleGatt)
    }

    override fun after(delayMillis: Long, action: () -> Unit): () -> Unit {
        val callback = Runnable(action)
        handler.postDelayed(callback, delayMillis)
        return { handler.removeCallbacks(callback) }
    }
}

@SuppressLint("MissingPermission")
private class AndroidBleGatt(private val gatt: BluetoothGatt) : BleGatt {
    override val peerName: String? get() = gatt.device.name
    override fun discoverServices() = gatt.discoverServices()
    override fun requestMtu(mtu: Int) = gatt.requestMtu(mtu)

    override fun discoveredServices(): Map<UUID, Set<UUID>> =
        gatt.services.distinctBy { it.uuid }
            .associate { service -> service.uuid to service.characteristics.map { it.uuid }.toSet() }

    override fun findCharacteristic(target: BleGattAddress): BleCharacteristic? =
        gatt.getService(target.service)?.getCharacteristic(target.characteristic)?.let(::AndroidBleCharacteristic)

    override fun disconnect() = gatt.disconnect()
    override fun close() = gatt.close()

    private inner class AndroidBleCharacteristic(private val characteristic: BluetoothGattCharacteristic) : BleCharacteristic {
        override val address = characteristic.address()
        override val readable = characteristic.properties and BluetoothGattCharacteristic.PROPERTY_READ != 0

        override fun disableLocalNotifications() {
            gatt.setCharacteristicNotification(characteristic, false)
        }

        @Suppress("DEPRECATION")
        override fun subscribe(): String? {
            val cccd = characteristic.getDescriptor(CLIENT_CONFIGURATION) ?: return "Notification descriptor is unavailable"
            if (!gatt.setCharacteristicNotification(characteristic, true)) return "Could not enable notifications"
            val enable = if (characteristic.properties and BluetoothGattCharacteristic.PROPERTY_INDICATE != 0)
                BluetoothGattDescriptor.ENABLE_INDICATION_VALUE else BluetoothGattDescriptor.ENABLE_NOTIFICATION_VALUE

            var started = false
            try {
                started = if (Build.VERSION.SDK_INT >= 33) gatt.writeDescriptor(cccd, enable) == BluetoothStatusCodes.SUCCESS else {
                    cccd.value = enable
                    gatt.writeDescriptor(cccd)
                }
                return if (started) null else "Subscribe could not start"
            } finally {
                if (!started) ignoreBluetoothCleanup(::disableLocalNotifications)
            }
        }

        override fun read() = gatt.readCharacteristic(characteristic)

        @Suppress("DEPRECATION")
        override fun write(value: ByteArray, withResponse: Boolean): Boolean {
            val mode = if (withResponse) BluetoothGattCharacteristic.WRITE_TYPE_DEFAULT else BluetoothGattCharacteristic.WRITE_TYPE_NO_RESPONSE
            if (Build.VERSION.SDK_INT >= 33) return gatt.writeCharacteristic(characteristic, value, mode) == BluetoothStatusCodes.SUCCESS
            characteristic.writeType = mode
            characteristic.value = value
            return gatt.writeCharacteristic(characteristic)
        }
    }
}

private val CLIENT_CONFIGURATION = UUID.fromString("00002902-0000-1000-8000-00805f9b34fb")
private fun BluetoothGattCharacteristic.address() = BleGattAddress(service.uuid, uuid)
