package dev.h82.evenrealities

import dev.h82.evenrealities.bindings.SessionSnapshot
import dev.h82.evenrealities.bindings.DeviceRole
import dev.h82.evenrealities.bindings.LinkPhase
import dev.h82.evenrealities.bindings.RingOwnership
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.Test
import java.util.concurrent.CopyOnWriteArrayList

private const val RING = "02:45:76:00:01:01"
private const val RIGHT_LENS = "02:45:76:00:02:01"

/** The original firmware behind a phone that can bond, which the emulator's own transport cannot. */
private class BondingPhone(private val firmware: GattTransport) : GattTransport by firmware {
    val calls = CopyOnWriteArrayList<String>()
    override val supportsBond get() = true
    override fun bond(id: String, completion: (String?) -> Unit) = completion(null)
    override fun unbond(id: String, completion: (String?) -> Unit) { calls += "unbond:$id"; completion(null) }
    override fun disconnect(id: String) { calls += "disconnect:$id"; firmware.disconnect(id) }
    override fun write(id: String, characteristic: String, value: ByteArray, withResponse: Boolean) {
        calls += "write:$id:" + value.joinToString("") { "%02x".format(it) }
        firmware.write(id, characteristic, value, withResponse)
    }
    /** DevCfg UNPAIR (command 9, body in field 8) for a device kind and an optional reversed address. */
    fun sent(body: String) = calls.any { it.startsWith("write:g2_r:") && it.contains("0809") && it.contains(body) }
}

/** Requires an explicitly started private Renode fixture; ordinary unit runs skip it. */
class UnpairRenodeTest {
    private fun paired(roles: Set<DeviceRole>, use: suspend (EvenRealities, BondingPhone) -> Unit) = runBlocking {
        val url = System.getenv("EVEN_TEST_PRIVATE_BRIDGE_URL").orEmpty()
        val token = System.getenv("EVEN_TEST_PRIVATE_BRIDGE_TOKEN").orEmpty()
        assumeTrue("Explicit private Renode fixture not configured", url.isNotBlank() && token.isNotBlank())
        val phone = BondingPhone(EmulatorGattTransport(url, token, HostBridgeRuntime()))
        EvenRealities(phone, RingOwnership(1u, RING, "EVEN R1_000101", true, RIGHT_LENS, "Old G2")).use { sdk ->
            sdk.startScan()
            sdk.until { state -> state.devices.map { it.role }.containsAll(roles) }
            for (device in sdk.snapshot.value.devices.filter { it.role in roles }) sdk.connect(device.role, device.deviceId)
            sdk.until { state -> state.links.filter { it.phase == LinkPhase.READY }.map { it.role }.containsAll(roles) }
            use(sdk, phone)
        }
    }
    private suspend fun EvenRealities.until(condition: (SessionSnapshot) -> Boolean) =
        withTimeout(120_000) { snapshot.first(condition) }
    private suspend fun EvenRealities.untilLogged(vararg labels: String) =
        withTimeout(60_000) { sessionDiagnostics.first { entries -> entries.map { it.label }.containsAll(labels.toList()) } }

    @Test fun unpairingTheRingRemovesItsBondTellsTheGlassesAndForgetsIt() = paired(setOf(DeviceRole.G2_RIGHT, DeviceRole.R1)) { sdk, phone ->
        sdk.performAction("action.settings.ring-unpair")
        val state = sdk.until { it.ringOwnership.pairedRingAddress == null && it.links.none { link -> link.role == DeviceRole.R1 && link.phase != LinkPhase.IDLE } }
        assertNull(state.ringOwnership.pairedRingName)
        assertFalse(state.ringOwnership.linkedToGlasses)
        assertEquals("Canceled", state.offlinePairing.status)
        assertFalse(state.offlinePairing.r1Bonded)
        assertTrue("UNPAIR(RING) with the ring's reversed address", phone.sent("1206010100764502"))
        val steps = phone.calls.filterNot { it.startsWith("write:") }
        assertEquals(listOf("unbond:r1", "disconnect:r1"), steps.takeLast(2))
        sdk.untilLogged("R1_UNPAIR", "R1_UNPAIR_BOND")
        assertEquals(LinkPhase.READY, state.links.single { it.role == DeviceRole.G2_RIGHT }.phase)
    }

    @Test fun unpairingTheGlassesRemovesTheirBondAndKeepsTheRing() = paired(setOf(DeviceRole.G2_RIGHT)) { sdk, phone ->
        sdk.performAction("action.settings.g2-unpair-glasses")
        val owner = sdk.until { it.ringOwnership.lastG2Address == null }.ringOwnership
        assertNull(owner.lastG2Name)
        assertEquals(RING, owner.pairedRingAddress)
        assertEquals("EVEN R1_000101", owner.pairedRingName)
        assertTrue(owner.linkedToGlasses)
        assertTrue("UNPAIR(GLASSES) without an address", phone.sent("42020801"))
        sdk.untilLogged("G2_UNPAIR_SENT", "G2_UNPAIR_BOND")
        assertTrue(phone.calls.contains("unbond:g2_r"))
    }
}
