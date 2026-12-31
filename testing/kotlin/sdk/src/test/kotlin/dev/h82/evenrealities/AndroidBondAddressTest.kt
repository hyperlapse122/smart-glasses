package dev.h82.evenrealities

import android.bluetooth.BluetoothDevice.BOND_BONDED
import android.bluetooth.BluetoothDevice.BOND_BONDING
import android.bluetooth.BluetoothDevice.BOND_NONE
import org.junit.Assert.*
import org.junit.Test

class AndroidBondAddressTest {
    private val platform = FakeBondPlatform()
    private val bond = AndroidBond(platform)

    @Test fun validatesAndNormalizesAddressBeforeBluetoothLookup() {
        assertEquals(BOND_NONE, bond.state(" aa:bb:cc:dd:ee:03 "))
        val results = mutableListOf<String?>()
        for (invalid in listOf("", "AA-BB-CC-DD-EE-03", "AA:BB:CC:DD:EE", UUID)) {
            assertThrows(IllegalArgumentException::class.java) { bond.state(invalid) }
            bond.ensure(invalid, results::add)
            bond.removeAndWait(invalid, results::add)
        }
        assertEquals(List(8) { "Invalid Bluetooth address" }, results)
        assertEquals(listOf(MAC), platform.addresses)
    }

    @Test fun operatesOnNormalizedMacUsingOnlyTheBondPlatform() {
        val address = " aa:bb:cc:dd:ee:03 "
        val results = mutableListOf<String?>()
        platform.currentState = BOND_BONDING
        assertEquals(BOND_BONDING, bond.state(address))
        platform.currentState = BOND_NONE
        bond.ensure(address, 1234, results::add)
        assertEquals(1234L, platform.timeoutMs)
        assertTrue(results.isEmpty())
        platform.currentState = BOND_BONDED
        checkNotNull(platform.observer)(MAC, BOND_BONDING)
        platform.currentState = BOND_NONE
        bond.removeAndWait(address, results::add)
        assertEquals(listOf<String?>(null, null), results)
        assertEquals(listOf(MAC, MAC, MAC), platform.addresses)
        assertEquals(1, platform.requests)
    }

    @Test fun forwardsDefaultAndExplicitTimeoutAndCleansUpAfterTimeout() {
        for (timeoutMs in listOf(25_000L, 1234L)) {
            val results = mutableListOf<String?>()
            if (timeoutMs == 25_000L) bond.ensure(" $MAC ", results::add)
            else bond.ensure(MAC, timeoutMs, results::add)
            assertEquals(timeoutMs, platform.timeoutMs)
            platform.advanceBy(timeoutMs - 1)
            assertTrue(results.isEmpty())
            platform.advanceBy(1)
            assertEquals(listOf("Pairing timed out"), results)
            assertFalse(platform.observing)
            assertFalse(platform.waiting)
        }

        assertEquals(listOf(MAC, MAC), platform.addresses)
        assertEquals(2, platform.requests)
    }

    @Test fun lateEventsAfterTimeoutCannotCompleteARetryForTheSameAddress() {
        val first = mutableListOf<String?>()
        val retry = mutableListOf<String?>()
        bond.ensure(MAC, 1234, first::add)
        val staleReceiver = checkNotNull(platform.observer)
        val staleTimeout = checkNotNull(platform.timeout)
        platform.advanceBy(1234)

        bond.ensure(MAC, 1234, retry::add)
        platform.currentState = BOND_BONDED
        staleReceiver(MAC, BOND_BONDING)
        staleTimeout()
        assertTrue(retry.isEmpty())
        platform.advanceBy(1233)
        checkNotNull(platform.observer)(MAC, BOND_BONDING)
        platform.advanceBy(1)
        assertEquals(listOf("Pairing timed out"), first)
        assertEquals(listOf<String?>(null), retry)
        assertFalse(platform.observing)
        assertFalse(platform.waiting)
    }

    @Test fun rejectsNonpositiveTimeoutBeforeBluetoothLookup() {
        val results = mutableListOf<String?>()
        bond.ensure(MAC, 0, results::add)
        bond.ensure(MAC, -1, results::add)
        assertEquals(List(2) { "Invalid pairing timeout" }, results)
        assertTrue(platform.addresses.isEmpty())
    }

    @Test fun waitsForVerifiedBondStateAndIgnoresUnrelatedDevices() {
        val results = mutableListOf<String?>()
        bond.ensure(MAC, results::add)
        val receiver = checkNotNull(platform.observer)
        receiver(MAC, BOND_NONE)
        platform.currentState = BOND_BONDING
        receiver(MAC, BOND_NONE)
        platform.currentState = BOND_BONDED
        receiver("AA:BB:CC:DD:EE:04", BOND_BONDING)
        assertTrue(results.isEmpty())
        receiver(MAC, BOND_BONDING)
        receiver(MAC, BOND_BONDING)
        assertEquals(listOf<String?>(null), results)
        assertFalse(platform.observing)
        assertFalse(platform.waiting)
    }

    @Test fun completesAlreadyBondedWithoutObservingOrRequestingPairing() {
        platform.currentState = BOND_BONDED
        val results = mutableListOf<String?>()
        assertEquals(BOND_BONDED, bond.state(MAC))
        bond.ensure(MAC, results::add)
        assertEquals(listOf<String?>(null), results)
        assertEquals(0, platform.requests)
        assertFalse(platform.observing)
        assertFalse(platform.waiting)
    }

    @Test fun completesWhenBondBecomesVisibleDuringAnAcceptedRequest() {
        platform.stateAfterRequest = BOND_BONDED
        val results = mutableListOf<String?>()
        bond.ensure(MAC, results::add)
        assertEquals(listOf<String?>(null), results)
        assertEquals(1, platform.requests)
        assertFalse(platform.observing)
        assertFalse(platform.waiting)
    }

    @Test fun joinsPairingThatStartsBeforeTheRequestCanBeAccepted() {
        platform.acceptRequest = false
        platform.stateAfterRequest = BOND_BONDING
        val results = mutableListOf<String?>()
        bond.ensure(MAC, results::add)
        assertTrue(results.isEmpty())
        assertEquals(1, platform.requests)
        platform.currentState = BOND_BONDED
        checkNotNull(platform.observer)(MAC, BOND_BONDING)
        assertEquals(listOf<String?>(null), results)
        assertFalse(platform.observing)
        assertFalse(platform.waiting)
    }

    @Test fun joinsOsPairingAndReportsDecline() {
        platform.currentState = BOND_BONDING
        val results = mutableListOf<String?>()
        bond.ensure(MAC, results::add)
        assertEquals(0, platform.requests)
        assertTrue(results.isEmpty())
        platform.currentState = BOND_NONE
        checkNotNull(platform.observer)(MAC, BOND_BONDING)
        assertEquals(listOf("Pairing was declined or failed"), results)
        assertFalse(platform.observing)
        assertFalse(platform.waiting)
    }

    @Test fun normalizesUnavailablePermissionAndRuntimeErrorsInCallbacks() {
        for (failure in listOf(
            IllegalStateException("Bluetooth is unavailable"),
            IllegalStateException("Bluetooth is off"),
            SecurityException(),
            IllegalStateException("Native bond error"),
        )) {
            platform.failure = failure
            val expected = failure.message ?: "Bluetooth permission denied"
            val results = mutableListOf<String?>()
            assertSame(failure, assertThrows(RuntimeException::class.java) { bond.state(MAC) })
            bond.ensure(MAC, results::add)
            bond.removeAndWait(MAC, results::add)
            assertEquals(List(2) { expected }, results)
        }
        assertEquals(0, platform.requests)
        assertFalse(platform.observing)
        assertFalse(platform.waiting)
    }

    @Test fun reportsRejectedPairingAndAllowsARetry() {
        platform.acceptRequest = false
        val results = mutableListOf<String?>()
        bond.ensure(MAC, results::add)
        assertEquals(listOf("Pairing could not start"), results)
        assertFalse(platform.observing)
        assertFalse(platform.waiting)
        platform.acceptRequest = true
        bond.ensure(MAC, results::add)
        platform.currentState = BOND_BONDED
        checkNotNull(platform.observer)(MAC, BOND_BONDING)
        assertEquals(listOf("Pairing could not start", null), results)
    }

    @Test fun cleansUpAndAllowsARetryWhenPairingSetupFails() {
        for ((message, setFailure) in listOf<Pair<String, FakeBondPlatform.(RuntimeException?) -> Unit>>(
            "Bond receiver error" to { observeFailure = it },
            "Native pairing error" to { requestFailure = it },
            "Pairing timeout could not be scheduled" to { scheduleFailure = it },
        )) {
            platform.currentState = BOND_NONE
            platform.setFailure(IllegalStateException(message))
            val results = mutableListOf<String?>()
            bond.ensure(MAC, results::add)
            assertEquals(listOf(message), results)
            assertFalse(platform.observing)
            assertFalse(platform.waiting)

            platform.setFailure(null)
            bond.ensure(MAC, results::add)
            platform.currentState = BOND_BONDED
            checkNotNull(platform.observer)(MAC, BOND_BONDING)
            assertEquals(listOf(message, null), results)
        }
    }

    @Test fun reportsLostPermissionWhileVerifyingAnObservedState() {
        val results = mutableListOf<String?>()
        bond.ensure(MAC, 1234, results::add)
        val receiver = checkNotNull(platform.observer)
        platform.stateFailure = SecurityException()
        receiver(MAC, BOND_BONDING)
        receiver(MAC, BOND_BONDING)
        platform.advanceBy(1234)
        assertEquals(listOf("Bluetooth permission denied"), results)
        assertFalse(platform.observing)
        assertFalse(platform.waiting)
    }

    @Test fun removalWaitsForTheOsToReportNoBond() {
        val results = mutableListOf<String?>()
        bond.removeAndWait(" $MAC ", results::add)
        assertEquals(listOf<String?>(null), results)
        assertEquals(0, platform.removals)

        platform.currentState = BOND_BONDED
        bond.removeAndWait(" $MAC ", results::add)
        assertEquals(1, platform.removals)
        assertEquals(25_000L, platform.timeoutMs)
        val receiver = checkNotNull(platform.observer)
        receiver(MAC, BOND_BONDED)
        receiver("AA:BB:CC:DD:EE:04", BOND_BONDED)
        assertEquals(1, results.size)
        platform.currentState = BOND_NONE
        receiver(MAC, BOND_BONDED)
        receiver(MAC, BOND_BONDED)
        assertEquals(listOf<String?>(null, null), results)
        assertEquals(listOf(MAC, MAC), platform.addresses)
        assertEquals(0, platform.requests)
        assertFalse(platform.observing)
        assertFalse(platform.waiting)
    }

    @Test fun reportsRefusedThrownAndTimedOutRemovalAndAllowsARetry() {
        platform.currentState = BOND_BONDED
        val results = mutableListOf<String?>()
        platform.acceptRemoval = false
        bond.removeAndWait(MAC, results::add)
        assertFalse(bond.remove(MAC))
        platform.removalFailure = SecurityException()
        bond.removeAndWait(MAC, results::add)
        assertFalse(bond.remove(MAC))
        platform.removalFailure = null
        platform.acceptRemoval = true
        bond.removeAndWait(MAC, results::add)
        platform.advanceBy(25_000)
        assertEquals(listOf("Bond removal could not start", "Bluetooth permission denied", "Bond removal timed out"), results)
        assertFalse(platform.observing)
        assertFalse(platform.waiting)

        platform.stateAfterRemoval = BOND_NONE
        bond.removeAndWait(MAC, results::add)
        assertNull(results.last())
        assertEquals(4, results.size)
        assertFalse(platform.observing)
        assertFalse(platform.waiting)
    }

    @Test fun removeReportsWhetherTheOsAcceptedTheRequest() {
        assertFalse(bond.remove(MAC))
        assertEquals(0, platform.removals)
        platform.currentState = BOND_BONDED
        assertTrue(bond.remove(" $MAC "))
        assertFalse(bond.remove(UUID))
        assertEquals(1, platform.removals)
        assertFalse(platform.observing)
    }

    @Test fun removalBlocksOtherOperationsAndCloseCancelsIt() {
        platform.currentState = BOND_BONDED
        val results = mutableListOf<String?>()
        bond.removeAndWait(MAC, results::add)
        bond.removeAndWait(MAC, results::add)
        bond.ensure(MAC, results::add)
        assertFalse(bond.remove(MAC))
        assertEquals(List(2) { "Pairing is already in progress" }, results)
        assertEquals(1, platform.removals)
        bond.close()
        assertEquals("Pairing cancelled", results.last())
        assertFalse(platform.observing)
        assertFalse(platform.waiting)
    }

    @Test fun limitsLongPairingTimeoutToOneMinute() {
        bond.ensure(MAC, 90_000) {}
        assertEquals(60_000L, platform.timeoutMs)
    }

    @Test fun rejectsOverlappingOperationsAndCancelsOnceOnClose() {
        val results = mutableListOf<String?>()
        bond.ensure(MAC, results::add)
        bond.ensure(MAC, results::add)
        bond.removeAndWait(MAC, results::add)
        assertEquals(List(2) { "Pairing is already in progress" }, results)

        val staleTimeout = checkNotNull(platform.timeout)
        val staleReceiver = checkNotNull(platform.observer)
        bond.close()
        bond.close()
        platform.currentState = BOND_BONDED
        staleReceiver(MAC, BOND_BONDING)
        staleTimeout()
        assertEquals(List(2) { "Pairing is already in progress" } + "Pairing cancelled", results)
        assertEquals(1, platform.requests)
        assertFalse(platform.observing)
        assertFalse(platform.waiting)
    }

    @Test fun rejectsAllOperationsAfterCloseWithoutTouchingBluetooth() {
        bond.close()
        val results = mutableListOf<String?>()
        assertEquals("Pairing manager is closed", assertThrows(IllegalStateException::class.java) {
            bond.state(MAC)
        }.message)
        bond.ensure(MAC, results::add)
        bond.removeAndWait(MAC, results::add)
        assertFalse(bond.remove(MAC))
        assertEquals(List(2) { "Pairing manager is closed" }, results)
        assertTrue(platform.addresses.isEmpty())
    }

    private class FakeBondPlatform : AndroidBondPlatform, AndroidBondDevice {
        val addresses = mutableListOf<String>()
        var currentState = BOND_NONE
        var failure: RuntimeException? = null
        var stateFailure: RuntimeException? = null
        var observeFailure: RuntimeException? = null
        var requestFailure: RuntimeException? = null
        var scheduleFailure: RuntimeException? = null
        var acceptRequest = true
        var stateAfterRequest: Int? = null
        var requests = 0
        var acceptRemoval = true
        var removalFailure: RuntimeException? = null
        var stateAfterRemoval: Int? = null
        var removals = 0
        var observer: ((String, Int) -> Unit)? = null
        var timeoutMs: Long? = null
        var timeout: (() -> Unit)? = null
        val observing get() = observer != null
        val waiting get() = timeout != null
        private var nowMs = 0L
        private var deadlineMs = 0L

        override fun device(address: String): AndroidBondDevice {
            addresses.add(address)
            failure?.let { throw it }
            return this
        }

        override fun state(): Int {
            stateFailure?.let { throw it }
            return currentState
        }

        override fun createBond(): Boolean {
            requests++
            requestFailure?.let { throw it }
            stateAfterRequest?.let { currentState = it }
            return acceptRequest
        }

        override fun removeBond(): Boolean {
            removals++
            removalFailure?.let { throw it }
            stateAfterRemoval?.let { currentState = it }
            return acceptRemoval
        }

        override fun observe(onChange: (String, Int) -> Unit): () -> Unit {
            observeFailure?.let { throw it }
            observer = onChange
            return { observer = null }
        }

        override fun after(timeoutMs: Long, onTimeout: () -> Unit): () -> Unit {
            scheduleFailure?.let { throw it }
            this.timeoutMs = timeoutMs
            deadlineMs = nowMs + timeoutMs
            timeout = onTimeout
            return { timeout = null }
        }

        fun advanceBy(elapsedMs: Long) {
            nowMs += elapsedMs
            if (nowMs >= deadlineMs) timeout?.invoke()
        }
    }

    private companion object {
        const val MAC = "AA:BB:CC:DD:EE:03"
        const val UUID = "6F1A2B3C-4D5E-4F60-9A8B-0C1D2E3F4A5B"
    }
}
