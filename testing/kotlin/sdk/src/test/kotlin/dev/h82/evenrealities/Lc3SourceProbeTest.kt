package dev.h82.evenrealities

import dev.h82.evenrealities.bindings.AudioException
import dev.h82.evenrealities.bindings.Lc3Decoder
import dev.h82.evenrealities.bindings.MicrophonePacket
import java.io.File
import java.security.MessageDigest
import java.util.Base64
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit.SECONDS
import org.json.JSONObject
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

class Lc3SourceProbeTest {
    private val fixtures by lazy { Fixtures() }

    @Test
    fun pinnedPacketsPreservePcmFramesAndMetadata() {
        val cases = listOf(
            fixtures.packet204 to fixtures.valid,
            fixtures.packet205 to fixtures.valid,
            fixtures.packet204.copyOf(200) to fixtures.valid,
            fixtures.plcPacket to fixtures.plc,
        )
        Lc3Decoder().use { decoder ->
            for ((bytes, expected) in cases) {
                decoder.reset()
                val packet = decoder.decodePacket(bytes)
                assertPacket(packet, bytes, expected.status)
                assertEquals("Packet length ${bytes.size}", expected.sha256, sha256(packet.pcm))
                for ((index, hash) in expected.frameHashes.withIndex()) {
                    val start = index * 320
                    assertEquals("Frame $index", hash, sha256(packet.pcm.copyOfRange(start, start + 320)))
                }
            }
        }
    }

    @Test
    fun invalidLengthsReturnCodecErrorAndPreserveDecoder() {
        Lc3Decoder().use { decoder ->
            for (length in listOf(0, 199, 203, 206, 1000)) {
                val error = assertThrows("Length $length", AudioException.Codec::class.java) {
                    decoder.decodePacket(fixtures.packet204.copyOf(length))
                }
                assertEquals("Length $length", 4, error.code)
            }
            val packet = decoder.decodePacket(fixtures.packet204)
            assertPacket(packet, fixtures.packet204, fixtures.valid.status)
            assertEquals(fixtures.valid.sha256, sha256(packet.pcm))
        }
    }

    @Test
    fun decoderRecoversAfterConcealmentAndResetRestoresPcm() {
        Lc3Decoder().use { decoder ->
            decoder.decodePacket(fixtures.packet204)
            val concealed = decoder.decodePacket(fixtures.plcPacket)
            assertPacket(concealed, fixtures.plcPacket, fixtures.plc.status)

            val recovered = decoder.decodePacket(fixtures.packet204)
            assertPacket(recovered, fixtures.packet204, fixtures.valid.status)
            decoder.reset()
            val reset = decoder.decodePacket(fixtures.packet204)
            assertPacket(reset, fixtures.packet204, fixtures.valid.status)
            assertEquals(fixtures.valid.sha256, sha256(reset.pcm))
        }
    }

    @Test
    fun closedDecoderStaysClosedAfterOpeningAnother() {
        val closed = Lc3Decoder().use { decoder ->
            assertEquals(fixtures.valid.sha256, sha256(decoder.decode(fixtures.packet204)))
            decoder
        }
        closed.close()
        assertThrows(IllegalStateException::class.java) { closed.reset() }
        assertThrows(IllegalStateException::class.java) { closed.decodePacket(fixtures.packet204) }

        Lc3Decoder().use { fresh ->
            assertEquals(fixtures.valid.sha256, sha256(fresh.decode(fixtures.packet204)))
            assertThrows(IllegalStateException::class.java) { closed.decodePacket(fixtures.packet204) }
        }
    }

    @Test
    fun concurrentCallsOnOneDecoderPreservePacketsAndReset() {
        val input = fixtures.packet204
        val expected = fixtures.valid
        Lc3Decoder().use { decoder ->
            onFourWorkers {
                repeat(25) {
                    assertPacket(decoder.decodePacket(input), input, expected.status)
                }
            }
            decoder.reset()
            assertEquals(expected.sha256, sha256(decoder.decode(input)))
        }
    }

    @Test
    fun concurrentDecodersResetIndependently() {
        val input = fixtures.packet204
        val expected = fixtures.valid
        onFourWorkers {
            Lc3Decoder().use { decoder ->
                repeat(25) {
                    decoder.reset()
                    val packet = decoder.decodePacket(input)
                    assertPacket(packet, input, expected.status)
                    assertEquals(expected.sha256, sha256(packet.pcm))
                }
            }
        }
    }

    private fun assertPacket(packet: MicrophonePacket, input: ByteArray, status: ByteArray) {
        assertArrayEquals(input, packet.raw)
        assertArrayEquals(input.copyOf(200), packet.stream)
        assertArrayEquals(input.copyOfRange(200, input.size), packet.metadata)
        assertEquals(1600, packet.pcm.size)
        assertArrayEquals(status, packet.frameStatus)
        assertEquals(status.count { it == 0.toByte() }, packet.okFrames.toInt())
        assertEquals(status.count { it == 1.toByte() }, packet.plcFrames.toInt())
    }

    private fun onFourWorkers(work: () -> Unit) {
        val pool = Executors.newFixedThreadPool(4)
        val ready = CountDownLatch(4)
        val start = CountDownLatch(1)
        try {
            val results = List(4) {
                pool.submit {
                    ready.countDown()
                    check(start.await(10, SECONDS)) { "Timed out waiting to start LC3 worker" }
                    work()
                }
            }
            assertTrue("Timed out waiting for LC3 workers", ready.await(10, SECONDS))
            start.countDown()
            results.forEach { it.get(10, SECONDS) }
        } finally {
            pool.shutdownNow()
        }
    }

    private class Fixtures {
        private val directory = System.getenv("EVEN_LC3_FIXTURES")?.let(::File)
            ?: generateSequence(File(".").canonicalFile) { it.parentFile }
                .map { it.resolve("crates/audio/fixtures") }
                .firstOrNull { it.isDirectory }
            ?: error("Cannot locate crates/audio/fixtures. Set EVEN_LC3_FIXTURES to its absolute path.")

        private fun load(name: String) = JSONObject(directory.resolve(name).readText())

        private fun packet(json: JSONObject): ByteArray =
            Base64.getDecoder().decode(json.getString("packetBase64"))

        private val expected = load("expected-decode.json")
        private val concealment = expected.getJSONObject("plc")
        val packet204 = packet(load("valid-packet-204.json"))
        val packet205 = packet(load("valid-packet-205.json"))
        val plcPacket = packet(concealment)
        val valid = Expected(expected)
        val plc = Expected(concealment)
    }

    private class Expected(json: JSONObject) {
        val sha256: String = json.getString("pcmSha256")
        private val hashes = json.getJSONArray("perFrameSha256")
        val frameHashes = List(hashes.length()) { hashes.getString(it) }
        private val statuses = json.getJSONArray("decodeStatus")
        val status = ByteArray(statuses.length()) { statuses.getInt(it).toByte() }
    }
}

private fun sha256(bytes: ByteArray): String =
    MessageDigest.getInstance("SHA-256").digest(bytes).joinToString("") { "%02x".format(it) }
