package dev.h82.evenrealities

import java.util.concurrent.ScheduledThreadPoolExecutor
import java.util.concurrent.TimeUnit

/** The time and timers of the phone. */
internal interface HostClock {
    fun now(): Long
    fun schedule(task: Runnable, delayMs: Long)
    fun cancel(task: Runnable)
}

/**
 * The time the connected devices run on. Real devices share the phone's. An emulator can run its firmware slower
 * than that, so a wait for a device that counted phone time would end before the firmware had its turn.
 *
 * Callbacks run without this clock's lock, so they can use it.
 */
internal class DeviceClock(private val host: HostClock) {
    private class Timer(val dueMs: Long, val action: () -> Unit) {
        var hostTask: Runnable? = null
    }

    private val timers = LinkedHashSet<Timer>()
    /** The followed emulator's reading, or null while the phone's clock counts. */
    private var followedMs: Long? = null
    /** Keeps [now] continuous when the source changes. */
    private var offsetMs = 0L

    @Synchronized fun now(): Long = offsetMs + (followedMs ?: host.now())

    /** Runs [action] once this clock reaches [atMs]. The returned function cancels it. */
    @Synchronized fun scheduleAt(atMs: Long, action: () -> Unit): () -> Unit {
        val timer = Timer(maxOf(atMs, now()), action)
        timers.add(timer)
        arm(timer)
        return { cancel(timer) }
    }

    /** Counts an emulator's time from here on. Call it again with each new reading. */
    fun follow(timeMs: Long) {
        synchronized(this) {
            val previous = followedMs
            if (previous == null) {
                offsetMs = now() - timeMs
                followedMs = timeMs
                timers.forEach(::disarm)
            } else followedMs = maxOf(previous, timeMs)
        }
        // One at a time: a callback can cancel a timer that is due as well.
        while (true) {
            val due = synchronized(this) { nextDue()?.also(timers::remove) } ?: return
            due.action()
        }
    }

    /** Goes back to the phone's clock. Running timers keep the time they had left. */
    @Synchronized fun unfollow() {
        if (followedMs == null) return
        offsetMs = now() - host.now()
        followedMs = null
        timers.forEach(::arm)
    }

    /** How long until the next timer is due, or null without one. */
    @Synchronized fun untilNextMs(): Long? = timers.minOfOrNull { it.dueMs }?.let { maxOf(0, it - now()) }

    /** Drops every timer without running it. */
    @Synchronized fun close() {
        timers.forEach(::disarm)
        timers.clear()
    }

    private fun nextDue(): Timer? = if (followedMs == null) null
        else timers.filter { it.dueMs <= now() }.minByOrNull { it.dueMs }

    private fun arm(timer: Timer) {
        if (followedMs != null) return
        val task = Runnable { if (synchronized(this) { timers.remove(timer) }) timer.action() }
        timer.hostTask = task
        host.schedule(task, maxOf(0, timer.dueMs - now()))
    }

    private fun disarm(timer: Timer) {
        timer.hostTask?.let(host::cancel)
        timer.hostTask = null
    }

    @Synchronized private fun cancel(timer: Timer) {
        if (timers.remove(timer)) disarm(timer)
    }
}

private val hostTimers = ScheduledThreadPoolExecutor(1) { task -> Thread(task, "even-timer").apply { isDaemon = true } }
    .apply { removeOnCancelPolicy = true }

internal fun runAfter(delayMs: Long, action: () -> Unit): () -> Unit {
    val scheduled = hostTimers.schedule(action, maxOf(0, delayMs), TimeUnit.MILLISECONDS)
    return { scheduled.cancel(false) }
}
