package dev.h82.evenrealities.testing

import dev.h82.evenrealities.testing.bindings.BridgeOptions
import dev.h82.evenrealities.testing.bindings.Emulator

/** Owns a Renode emulator for the lifetime of one host-side test. */
class EmulatorFixture(configJson: String = "{}") : AutoCloseable {
    val emulator = Emulator(configJson)
    private var closed = false

    fun startBridge(): String = emulator.startBridge()
    fun startBridge(options: BridgeOptions): String = emulator.startBridgeWithOptions(options)
    fun bridgeService() = emulator.bridgeService()
    fun driveClock(untilMs: Long?): Long = emulator.driveClock(untilMs)
    fun bridgeCommands(): String = emulator.bridgeCommands()

    /** Returns JSON evidence with events after [since] and without startup credentials. */
    fun bridgeEvidence(since: ULong = 0uL, maxEvents: UInt? = null): String =
        emulator.bridgeEvidence(since, maxEvents)

    fun command(method: String, paramsJson: String = "{}"): String = emulator.command(method, paramsJson)

    /** Stops the GATT bridge and test controller while keeping the emulator running. */
    @Synchronized
    fun stopBridge() {
        if (!closed) emulator.stopBridge()
    }

    @Synchronized
    override fun close() {
        if (closed) return
        closed = true
        try {
            emulator.shutdown()
        } finally {
            emulator.close()
        }
    }
}
