package dev.h82.evenrealities

import org.junit.Assert.assertEquals
import org.junit.Test
import java.time.Instant
import java.time.ZoneId

class ClockOffsetsTest {
    @Test fun sleepOffsetUsesRulesAtEightHoursEarlierAcrossDst() {
        assertEquals(-240 to -300, clockOffsets(Instant.parse("2026-03-08T11:00:00Z"), ZoneId.of("America/New_York")))
    }
}
