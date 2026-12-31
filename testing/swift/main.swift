import EvenRealitiesCore

private struct SettingOption {}
precondition(EvenRealitiesCore.parseLanguageCode(text: "42") == 42)

let greeting: Capabilities = unrelatedCapabilities()
precondition(greeting.text == "unrelated crate says hello")

for (factory, width, height, microphone): (() -> Device, UInt16, UInt16, Bool) in [
    (single, 320, 160, false),
    (dual, 576, 288, true),
] {
    let caps: SmartGlassesCapabilities = try factory().capabilities()
    precondition(caps.width == width && caps.height == height && caps.microphone == microphone)
    try documentedExample(factory)
}

print("Swift: both drivers and the unrelated crate passed")
