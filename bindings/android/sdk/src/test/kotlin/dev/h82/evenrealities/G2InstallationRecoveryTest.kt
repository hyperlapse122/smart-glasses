package dev.h82.evenrealities

import dev.h82.evenrealities.bindings.BondState
import dev.h82.evenrealities.bindings.DeviceRole
import dev.h82.evenrealities.bindings.LinkPhase
import dev.h82.evenrealities.bindings.LinkSnapshot
import dev.h82.evenrealities.bindings.G2Installation
import dev.h82.evenrealities.bindings.G2InstallationStatus
import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Test

class G2InstallationRecoveryTest {
    private fun link(role: DeviceRole, id: String, phase: LinkPhase = LinkPhase.READY, authenticated: Boolean = true) =
        LinkSnapshot(role, id, 1u, phase, authenticated, true, 247u, null, BondState.SKIPPED, null)
    @Test fun remembersOnlyOriginalReadyPairWithAuthenticatedRight() {
        val left = link(DeviceRole.G2_LEFT, "original-left", authenticated = false)
        val right = link(DeviceRole.G2_RIGHT, "original-right")
        assertEquals(G2RecoveryPeers("original-left", "original-right", 1u, 1u), G2RecoveryPeers.fromReadyLinks(listOf(left, right)))
        assertNull(G2RecoveryPeers.fromReadyLinks(listOf(left)))
        assertNull(G2RecoveryPeers.fromReadyLinks(listOf(left, right.copy(authenticated = false))))
        assertNull(G2RecoveryPeers.fromReadyLinks(listOf(left, right.copy(phase = LinkPhase.IDLE))))
        assertNull(G2RecoveryPeers.fromReadyLinks(listOf(left, right.copy(deviceId = "original-left"))))
        assertNull(G2RecoveryPeers.fromReadyLinks(listOf(left, right, right)))
    }
    @Test fun reconnectsOriginalPairBeforeReadbackAndPreservesSdkStatus() = runBlocking {
        val plan = G2RecoveryPlan(3, G2RecoveryPeers("left", "right", 4u, 7u), "2.5.1.12")
        for (status in G2InstallationStatus.entries) {
            val calls = mutableListOf<String>()
            val reported = G2Installation(status, "2.5.1.12", if (status == G2InstallationStatus.MISMATCH) "2.4.1.4" else null)
            val result = recoverG2Installation(plan, { role, id, generation -> calls += "$role:$id:$generation" },
                { calls += "check" }, { calls += "refresh" }, { calls += "result"; reported })
            assertEquals(listOf("G2_LEFT:left:4", "G2_RIGHT:right:7", "check", "refresh", "check", "result"), calls)
            assertEquals(reported, result)
        }
    }
    @Test fun failedReconnectOrReadbackCannotProduceConfirmation() = runBlocking {
        val plan = G2RecoveryPlan(3, G2RecoveryPeers("left", "right", 4u, 7u), "2.5.1.12")
        val calls = mutableListOf<String>()
        val error = runCatching { recoverG2Installation(plan, { _, _, _ -> calls += "connect"; throw IllegalStateException("unavailable") },
            { calls += "check" }, { calls += "refresh" }, { calls += "result"; G2Installation(G2InstallationStatus.CONFIRMED, "2.5.1.12", "2.5.1.12") }) }.exceptionOrNull()
        assertTrue(error is IllegalStateException); assertEquals(listOf("connect"), calls)
        calls.clear()
        val readError = runCatching { recoverG2Installation(plan, { role, _, _ -> calls += role.name },
            { calls += "check" }, { calls += "refresh"; throw IllegalStateException("read failed") },
            { calls += "result"; G2Installation(G2InstallationStatus.CONFIRMED, "2.5.1.12", "2.5.1.12") }) }.exceptionOrNull()
        assertTrue(readError is IllegalStateException)
        assertEquals(listOf("G2_LEFT", "G2_RIGHT", "check", "refresh"), calls)
        calls.clear()
        val stale = runCatching { recoverG2Installation(plan, { role, _, _ -> calls += role.name },
            { calls += "check"; throw IllegalStateException("stale") }, { calls += "refresh" },
            { calls += "result"; G2Installation(G2InstallationStatus.CONFIRMED, "2.5.1.12", "2.5.1.12") }) }.exceptionOrNull()
        assertTrue(stale is IllegalStateException)
        assertEquals(listOf("G2_LEFT", "G2_RIGHT", "check"), calls)
        Unit
    }
}
