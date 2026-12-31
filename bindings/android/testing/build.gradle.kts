plugins {
    id("com.android.library")
    id("org.jetbrains.kotlin.android")
    id("maven-publish")
}
android {
    namespace = "dev.h82.evenrealities.testing"
    compileSdk = 36
    buildToolsVersion = "36.0.0"
    defaultConfig { minSdk = 26 }
    compileOptions { sourceCompatibility = JavaVersion.VERSION_17; targetCompatibility = JavaVersion.VERSION_17 }
    kotlinOptions { jvmTarget = "17" }
    publishing { singleVariant("release") { withSourcesJar() } }
}
dependencies { implementation("com.squareup.okhttp3:okhttp:4.12.0") }
afterEvaluate {
    publishing { publications { create<MavenPublication>("release") {
        from(components["release"])
        groupId = "dev.h82.evenrealities"
        artifactId = "evenrealitiestesting"
        version = rootProject.extra["sdkVersion"] as String
    } }; repositories { maven { url = uri(rootProject.layout.projectDirectory.dir("sdk/build/repo")) } } }
}
