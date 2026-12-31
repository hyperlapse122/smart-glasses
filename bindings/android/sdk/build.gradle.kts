plugins {
    id("com.android.library")
    id("org.jetbrains.kotlin.android")
    id("maven-publish")
}
val nativeBindings = (rootProject.extra["nativeBindingsDir"] as File).resolve("android")

android {
    namespace = "dev.h82.evenrealities"
    compileSdk = 36
    buildToolsVersion = "36.0.0"
    defaultConfig { minSdk = 26 }
    sourceSets["main"].java.srcDir(nativeBindings.resolve("kotlin"))
    sourceSets["main"].jniLibs.srcDir(nativeBindings.resolve("jniLibs"))
    compileOptions { sourceCompatibility = JavaVersion.VERSION_17; targetCompatibility = JavaVersion.VERSION_17 }
    kotlinOptions { jvmTarget = "17" }
    publishing { singleVariant("release") { withSourcesJar() } }
}
dependencies {
    testImplementation("junit:junit:4.13.2")
    testImplementation("org.json:json:20240303")
    testRuntimeOnly("net.java.dev.jna:jna:5.18.1")
    implementation("net.java.dev.jna:jna:5.18.1@aar")
    implementation("com.squareup.okhttp3:okhttp:4.12.0")
    api("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.10.2")
}
afterEvaluate {
    publishing { publications { create<MavenPublication>("release") {
        from(components["release"])
        groupId = "dev.h82.evenrealities"
        artifactId = "evenrealities"
        version = rootProject.extra["sdkVersion"] as String
    } }; repositories { maven { url = uri(layout.buildDirectory.dir("repo")) } } }
}

tasks.withType<Test>().configureEach {
    val native = nativeBindings.resolve("jvm")
    inputs.dir(native).withPathSensitivity(PathSensitivity.RELATIVE)
    systemProperty("jna.library.path", native.absolutePath)
}
