pluginManagement {
    repositories {
        google()
        mavenCentral()
        gradlePluginPortal()
    }
}

dependencyResolutionManagement {
    repositoriesMode.set(RepositoriesMode.FAIL_ON_PROJECT_REPOS)
    repositories {
        exclusiveContent {
            forRepository { maven { url = uri("https://artifact.bytedance.com/repository/Volcengine") } }
            filter { includeGroupByRegex("com\\.pico\\..*") }
        }
        google()
        mavenCentral()
    }
}

rootProject.name = "SpatialCompanion"
include(":app")
