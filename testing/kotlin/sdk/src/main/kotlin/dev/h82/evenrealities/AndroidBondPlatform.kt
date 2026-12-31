package dev.h82.evenrealities

import android.Manifest
import android.annotation.SuppressLint
import android.bluetooth.BluetoothDevice
import android.bluetooth.BluetoothManager
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import java.lang.reflect.InvocationTargetException

internal interface AndroidBondDevice {
    fun state(): Int
    fun createBond(): Boolean
    fun removeBond(): Boolean
}

internal interface AndroidBondPlatform {
    fun device(address: String): AndroidBondDevice
    fun observe(onChange: (address: String, previous: Int) -> Unit): () -> Unit
    fun after(timeoutMs: Long, onTimeout: () -> Unit): () -> Unit
}

@SuppressLint("MissingPermission")
internal class SystemBondPlatform(private val context: Context) : AndroidBondPlatform {
    private val handler = Handler(Looper.getMainLooper())

    override fun device(address: String): AndroidBondDevice {
        if (Build.VERSION.SDK_INT >= 31 &&
            context.checkSelfPermission(Manifest.permission.BLUETOOTH_CONNECT) != PackageManager.PERMISSION_GRANTED
        ) {
            throw SecurityException("Bluetooth permission denied")
        }
        val adapter = (context.getSystemService(Context.BLUETOOTH_SERVICE) as? BluetoothManager)?.adapter
            ?: error("Bluetooth is unavailable")
        check(adapter.isEnabled) { "Bluetooth is off" }
        val device = adapter.getRemoteDevice(address)
        return object : AndroidBondDevice {
            override fun state() = device.bondState
            override fun createBond() = device.createBond()
            override fun removeBond(): Boolean = try {
                // BluetoothDevice.removeBond is not in the public SDK.
                BluetoothDevice::class.java.getMethod("removeBond").invoke(device) as? Boolean ?: false
            } catch (e: InvocationTargetException) {
                throw e.targetException as? RuntimeException ?: IllegalStateException("Bond removal failed", e)
            } catch (_: ReflectiveOperationException) {
                false
            }
        }
    }

    override fun observe(onChange: (String, Int) -> Unit): () -> Unit {
        val receiver = object : BroadcastReceiver() {
            override fun onReceive(context: Context, intent: Intent) {
                if (intent.action != BluetoothDevice.ACTION_BOND_STATE_CHANGED) return
                val address = try {
                    deviceFrom(intent)?.address?.let(::normalizeBluetoothAddress)
                } catch (_: RuntimeException) {
                    null
                } ?: return
                val previous = intent.getIntExtra(BluetoothDevice.EXTRA_PREVIOUS_BOND_STATE, BluetoothDevice.ERROR)
                onChange(address, previous)
            }
        }
        val filter = IntentFilter(BluetoothDevice.ACTION_BOND_STATE_CHANGED)
        if (Build.VERSION.SDK_INT >= 33) {
            // Bluetooth broadcasts can come from the Bluetooth process outside the system UID.
            context.registerReceiver(receiver, filter, Context.RECEIVER_EXPORTED)
        } else {
            @Suppress("DEPRECATION")
            context.registerReceiver(receiver, filter)
        }
        return {
            try {
                context.unregisterReceiver(receiver)
            } catch (_: IllegalArgumentException) {
                // The receiver is already unregistered.
            } catch (_: SecurityException) {
                // Access can change while pairing is in progress.
            }
        }
    }

    override fun after(timeoutMs: Long, onTimeout: () -> Unit): () -> Unit {
        val timeout = Runnable { onTimeout() }
        check(handler.postDelayed(timeout, timeoutMs)) { "Pairing timeout could not be scheduled" }
        return { handler.removeCallbacks(timeout) }
    }

    @Suppress("DEPRECATION")
    private fun deviceFrom(intent: Intent): BluetoothDevice? =
        if (Build.VERSION.SDK_INT >= 33) intent.getParcelableExtra(BluetoothDevice.EXTRA_DEVICE, BluetoothDevice::class.java)
        else intent.getParcelableExtra(BluetoothDevice.EXTRA_DEVICE)
}
