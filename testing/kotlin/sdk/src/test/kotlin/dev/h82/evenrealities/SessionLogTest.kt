package dev.h82.evenrealities

import dev.h82.evenrealities.bindings.DeviceRole
import org.junit.Assert.assertEquals
import org.junit.Test

class SessionLogTest {
    @Test fun keepsOnlyLast200RedactedEventRecords() {
        var records = emptyList<SessionLog>()
        repeat(205) { i -> records = appendLog(records, SessionLog(DeviceRole.G2_RIGHT, "5402", 9u, i, i.toLong())) }
        assertEquals(200, records.size)
        assertEquals(5, records.first().byteCount)
        assertEquals(204, records.last().byteCount)
    }
}
