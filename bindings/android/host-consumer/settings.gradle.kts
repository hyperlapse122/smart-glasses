pluginManagement { repositories { gradlePluginPortal(); mavenCentral() } }
dependencyResolutionManagement {
    repositoriesMode.set(RepositoriesMode.FAIL_ON_PROJECT_REPOS)
    repositories {
        exclusiveContent {
            forRepository {
                maven { url = uri(providers.gradleProperty("evenRepository").orElse("../sdk/build/repo").get()) }
            }
            filter { includeGroup("dev.h82.evenrealities") }
        }
        mavenCentral()
    }
}
rootProject.name = "EvenRealitiesHostConsumer"
