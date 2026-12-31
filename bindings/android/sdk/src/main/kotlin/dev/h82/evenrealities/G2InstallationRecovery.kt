package dev.h82.evenrealities

import dev.h82.evenrealities.bindings.DeviceRole
import dev.h82.evenrealities.bindings.LinkPhase
import dev.h82.evenrealities.bindings.LinkSnapshot

/** Peer IDs come from the authenticated session at installation start, never from a later scan. */
internal data class G2RecoveryPeers(val left: String, val right: String, val leftGeneration: ULong, val rightGeneration: ULong) {
    companion object {
        fun fromReadyLinks(links: List<LinkSnapshot>): G2RecoveryPeers? {
            val left = links.singleOrNull { it.role == DeviceRole.G2_LEFT && it.phase == LinkPhase.READY && it.deviceId.isNotBlank() }
            val right = links.singleOrNull { it.role == DeviceRole.G2_RIGHT && it.phase == LinkPhase.READY && it.authenticated && it.deviceId.isNotBlank() }
            return if (left == null || right == null || left.deviceId == right.deviceId) null else G2RecoveryPeers(left.deviceId, right.deviceId, left.generation, right.generation)
        }
    }
}
internal data class G2RecoveryPlan(val epoch: Long, val peers: G2RecoveryPeers, val expectedVersion: String)

/** Keep recovery ordering independent of transport while leaving version judgment to Rust. */
internal suspend fun recoverG2Installation(
    plan: G2RecoveryPlan,
    connect: suspend (DeviceRole, String, ULong) -> Unit,
    checkCurrent: suspend () -> Unit,
    refresh: suspend () -> Unit,
    readResult: suspend () -> dev.h82.evenrealities.bindings.G2Installation,
): dev.h82.evenrealities.bindings.G2Installation {
    connect(DeviceRole.G2_LEFT, plan.peers.left, plan.peers.leftGeneration)
    connect(DeviceRole.G2_RIGHT, plan.peers.right, plan.peers.rightGeneration)
    checkCurrent()
    refresh()
    checkCurrent()
    return readResult()
}
