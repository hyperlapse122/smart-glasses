plugins {
    id("com.android.library") version "8.13.2" apply false
    id("org.jetbrains.kotlin.android") version "2.2.20" apply false
    id("org.jetbrains.kotlin.jvm") version "2.2.20" apply false
}

extra["sdkVersion"] = providers.gradleProperty("evenVersion").orElse("0.2.0").get()
extra["nativeBindingsDir"] = rootProject.file(
    providers.gradleProperty("nativeBindingsDir").orElse("../../target/dist").get()
)
