package dev.h82.evenrealities

import org.junit.Assert.*
import org.junit.Test

class GattWriteLimitsTest {
    @Test fun respectsAttHeaderAndValidMtuRange() {
        assertTrue(fitsGattWrite(20, 23)); assertFalse(fitsGattWrite(21, 23))
        assertTrue(fitsGattWrite(514, 517)); assertFalse(fitsGattWrite(515, 517))
        assertFalse(fitsGattWrite(0, 22)); assertFalse(fitsGattWrite(0, 518))
        assertFalse(fitsGattWrite(-1, 23))
    }
}
