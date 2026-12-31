package dev.h82.evenrealities

import dev.h82.evenrealities.bindings.ConversateSnapshot
import dev.h82.evenrealities.bindings.GlassesStatusSnapshot
import dev.h82.evenrealities.bindings.HubImageReport
import dev.h82.evenrealities.bindings.HubLiveReport

data class GlassFeatureState(
    val status: GlassesStatusSnapshot,
    val hub: HubLiveReport,
    val image: HubImageReport,
    val conversation: ConversateSnapshot,
    /** The same JSON as [EvenRealities.evenAiSnapshot]. */
    val evenAi: String,
)
