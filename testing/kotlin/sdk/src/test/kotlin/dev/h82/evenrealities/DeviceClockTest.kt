package dev.h82.evenrealities

import org.junit.Assert.*
import org.junit.Test

class DeviceClockTest {
    private class Phone : HostClock {
        private var time = 0L
        private val tasks = linkedMapOf<Runnable, Long>()
        override fun now() = time
        override fun schedule(task: Runnable, delayMs: Long) { tasks[task] = time + delayMs }
        override fun cancel(task: Runnable) { tasks.remove(task) }
        fun advance(delta: Long) {
            val end = time + delta
            while (true) {
                val next = tasks.entries.filter { it.value <= end }.minByOrNull { it.value } ?: break
                time = next.value; tasks.remove(next.key); next.key.run()
            }
            time = end
        }
    }

    @Test fun runsDueTimersInOrderAndSkipsOneThatAnEarlierOneCleared() {
        val clock = DeviceClock(Phone())
        clock.follow(0)
        val ran = mutableListOf<String>()
        val cancelLater = clock.scheduleAt(30) { ran += "later" }
        clock.scheduleAt(10) { ran += "sooner"; cancelLater() }
        clock.scheduleAt(40) { ran += "last" }
        clock.follow(9)
        assertEquals(emptyList<String>(), ran)
        clock.follow(40)
        assertEquals(listOf("sooner", "last"), ran)
        assertNull(clock.untilNextMs())
    }

    @Test fun keepsTheTimeATimerHadLeftWhenTheSourceChanges() {
        val phone = Phone()
        val clock = DeviceClock(phone)
        var done = 0
        clock.scheduleAt(100) { done++ }
        phone.advance(40)
        val before = clock.now()
        clock.follow(7_000)
        assertEquals(before, clock.now())
        phone.advance(10_000)
        clock.follow(7_050)
        assertEquals(10L, clock.untilNextMs())
        clock.unfollow()
        phone.advance(9)
        assertEquals(0, done)
        phone.advance(1)
        assertEquals(1, done)
    }
}
