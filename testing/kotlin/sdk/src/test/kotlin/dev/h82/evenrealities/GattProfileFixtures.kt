package dev.h82.evenrealities

import org.json.JSONArray
import org.json.JSONObject

internal fun fullOtaProfile(includeRender: Boolean = false, omit: String? = null): JSONArray {
    val prefix = "00002760-08c2-11e1-9073-0e8ac72e"
    fun service(service: String, chars: List<Pair<String, String>>): JSONObject {
        val entries = JSONArray()
        chars.filter { it.first != omit }.forEach { (id, property) ->
            entries.put(JSONObject().put("uuid", prefix + id).put("properties", JSONArray().put(property)))
        }
        return JSONObject().put("uuid", prefix + service).put("characteristics", entries)
    }
    return JSONArray()
        .put(service("1001", listOf("0001" to "writeWithoutResponse", "0002" to "notify")))
        .put(service("5450", listOf("5401" to "writeWithoutResponse", "5402" to "notify")))
        .also { if (includeRender) it.put(service("6450", listOf("6402" to "notify"))) }
}
