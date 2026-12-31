package dev.h82.evenrealities

import android.content.Context
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import android.os.Build

/** Discover LAN firmware emulators advertising `_even-emu._tcp`. */
class EmulatorDiscovery(context: Context) : AutoCloseable {
    data class Service(val name: String, val host: String, val port: Int, val attributes: Map<String, String>)
    private val manager = context.applicationContext.getSystemService(Context.NSD_SERVICE) as NsdManager
    private val lock = Any()
    private val queue = ArrayDeque<NsdServiceInfo>()
    private val present = mutableSetOf<String>()
    private var resolving = false
    private var generation = 0
    private var listener: NsdManager.DiscoveryListener? = null
    private var onFound: ((Service) -> Unit)? = null
    private var onLost: ((String) -> Unit)? = null
    private var onError: ((String) -> Unit)? = null

    fun start(found: (Service) -> Unit, lost: (String) -> Unit, error: (String) -> Unit) {
        close()
        synchronized(lock) { onFound = found; onLost = lost; onError = error }
        val current = synchronized(lock) { generation }
        val discovery = object : NsdManager.DiscoveryListener {
            override fun onStartDiscoveryFailed(serviceType: String, errorCode: Int) { synchronized(lock) { if (current == generation) onError?.invoke("Discovery failed ($errorCode)") } }
            override fun onStopDiscoveryFailed(serviceType: String, errorCode: Int) { }
            override fun onDiscoveryStarted(serviceType: String) { }
            override fun onDiscoveryStopped(serviceType: String) { }
            override fun onServiceFound(serviceInfo: NsdServiceInfo) {
                synchronized(lock) {
                    if (current != generation) return
                    present.add(serviceInfo.serviceName)
                    queue.addLast(serviceInfo)
                }
                resolveNext()
            }
            override fun onServiceLost(serviceInfo: NsdServiceInfo) {
                synchronized(lock) {
                    if (current != generation) return
                    present.remove(serviceInfo.serviceName)
                    queue.removeAll { it.serviceName == serviceInfo.serviceName }
                    onLost?.invoke(serviceInfo.serviceName)
                }
            }
        }
        synchronized(lock) { listener = discovery }
        try { manager.discoverServices("_even-emu._tcp.", NsdManager.PROTOCOL_DNS_SD, discovery) }
        catch (e: RuntimeException) { synchronized(lock) { listener = null }; error(e.message ?: "Discovery could not start") }
    }
    @Suppress("DEPRECATION")
    private fun resolveNext() {
        val info: NsdServiceInfo
        val current: Int
        synchronized(lock) {
            if (resolving || listener == null || queue.isEmpty()) return
            resolving = true; info = queue.removeFirst(); current = generation
        }
        try {
            manager.resolveService(info, object : NsdManager.ResolveListener {
                override fun onResolveFailed(serviceInfo: NsdServiceInfo, errorCode: Int) {
                    synchronized(lock) { resolving = false }
                    resolveNext()
                }
                override fun onServiceResolved(serviceInfo: NsdServiceInfo) {
                    val addresses = if (Build.VERSION.SDK_INT >= 34) serviceInfo.hostAddresses else listOfNotNull(serviceInfo.host)
                    val address = addresses.firstOrNull { it is java.net.Inet4Address } ?: addresses.firstOrNull()
                    val attributes = serviceInfo.attributes.mapNotNull { (key, value) -> value?.let { key to String(it, Charsets.UTF_8) } }.toMap()
                    synchronized(lock) {
                        if (current == generation && serviceInfo.serviceName in present && address != null) {
                            onFound?.invoke(Service(serviceInfo.serviceName, address.hostAddress ?: return@synchronized, serviceInfo.port, attributes))
                        }
                        resolving = false
                    }
                    resolveNext()
                }
            })
        } catch (_: RuntimeException) {
            synchronized(lock) { resolving = false }
            resolveNext()
        }
    }
    override fun close() {
        val old = synchronized(lock) {
            generation++; queue.clear(); present.clear()
            listener.also { listener = null; onFound = null; onLost = null; onError = null }
        }
        if (old != null) try { manager.stopServiceDiscovery(old) } catch (_: IllegalArgumentException) { }
    }
}
