package dev.h82.evenrealities

import dev.h82.evenrealities.bindings.NoHandle
import dev.h82.evenrealities.bindings.SettingAcknowledgement
import dev.h82.evenrealities.bindings.SettingTicket
import kotlinx.coroutines.*
import org.junit.Assert.*
import org.junit.Test

private class TestSettingTicket(private val ack: SettingAcknowledgement? = null) : SettingTicket(NoHandle) {
    var cancelled = false
    var released = false
    override suspend fun awaitResult(): SettingAcknowledgement = ack ?: awaitCancellation()
    override fun cancel() { cancelled = true }
    override fun close() { released = true }
}
class SettingTicketTest {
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
