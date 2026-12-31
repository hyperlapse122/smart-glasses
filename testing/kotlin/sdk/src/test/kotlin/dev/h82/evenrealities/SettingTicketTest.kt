package dev.h82.evenrealities

import dev.h82.evenrealities.bindings.NoHandle
import dev.h82.evenrealities.bindings.SettingAcknowledgement
import dev.h82.evenrealities.bindings.SettingTicket
import kotlinx.coroutines.*
import org.junit.Assert.*
import org.junit.Test

private class TestSettingTicket(
    private val ack: SettingAcknowledgement? = null,
    private val cancelFailure: Exception? = null,
) : SettingTicket(NoHandle) {
    var cancelled = false
    var released = false
    override suspend fun awaitResult(): SettingAcknowledgement = ack ?: awaitCancellation()
    override fun cancel() {
        cancelled = true
        if (cancelFailure != null) throw cancelFailure
    }
    override fun close() { released = true }
}
class SettingTicketTest {
    @Test fun failureBeforeDeliveryReleasesTicketAndKeepsTheTransportError() {
        val ticket = TestSettingTicket(cancelFailure = IllegalStateException("Already settled"))
        val failure = IllegalStateException("Timer unavailable")
        val result = runCatching { settleForDelivery(ticket, ::abandonSetting) { throw failure } }
        assertSame(failure, result.exceptionOrNull())
        assertTrue("cancel was never called", ticket.cancelled)
        assertTrue("close was never called", ticket.released)
    }

    @Test fun successfulDeliveryTransfersOwnershipToTheCaller() {
        val ticket = TestSettingTicket()
        assertSame(ticket, settleForDelivery(ticket, ::abandonSetting) {})
        assertFalse(ticket.cancelled)
        assertFalse(ticket.released)
    }


    @Test fun returnsIndividualAcknowledgementAndReleasesTicket() = runBlocking {
        val ack = SettingAcknowledgement("brightness", false, 7uL, "rejected")
        val ticket = TestSettingTicket(ack)
        assertEquals(ack, awaitSettingTicket(ticket))
        assertTrue(ticket.released); assertFalse(ticket.cancelled)
    }
    @Test fun coroutineCancellationCancelsAndReleasesTicket() = runBlocking {
        val ticket = TestSettingTicket()
        val job = launch(start = CoroutineStart.UNDISPATCHED) { awaitSettingTicket(ticket) }
        job.cancelAndJoin()
        assertTrue(ticket.cancelled); assertTrue(ticket.released)
    }
}
