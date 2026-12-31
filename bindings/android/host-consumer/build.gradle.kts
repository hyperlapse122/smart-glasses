plugins { kotlin("jvm") version "2.2.20" }
kotlin { jvmToolchain(17) }
val sdkVersion = providers.gradleProperty("evenVersion").orElse("0.2.0").get()
dependencies {
    testImplementation("dev.h82.evenrealities:evenrealitieshosttesting:$sdkVersion")
    testImplementation("junit:junit:4.13.2")
}
tasks.test { testLogging { events("passed", "failed", "skipped") } }
