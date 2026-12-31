package dev.h82.evenrealities.testing

import org.json.JSONObject
import java.net.HttpURLConnection
import java.net.URL

/** Controls a host firmware emulator from Android instrumentation tests. */
class EmulatorControl(private val controlUrl: String, private val token: String) {
    /** The caller must execute this blocking operation off the Android main thread. */
    fun command(method: String, params: JSONObject = JSONObject()): String {
        require(method.isNotBlank()) { "A command method is required" }
        val connection = URL("${controlUrl.trimEnd('/')}/command").openConnection() as HttpURLConnection
        try {
            connection.requestMethod = "POST"
            connection.connectTimeout = 10_000
            connection.readTimeout = 60_000
            connection.doOutput = true
            connection.setRequestProperty("Authorization", "Bearer $token")
            connection.setRequestProperty("Content-Type", "application/json")
            connection.outputStream.use {
                it.write(JSONObject().put("method", method).put("params", params).toString().toByteArray(Charsets.UTF_8))
            }
            val status = connection.responseCode
            val body = (if (status in 200..299) connection.inputStream else connection.errorStream)
                ?.bufferedReader()?.use { it.readText() }.orEmpty()
            check(status in 200..299) { "Emulator control returned HTTP $status: $body" }
            return body
        } finally {
            connection.disconnect()
        }
    }
}
