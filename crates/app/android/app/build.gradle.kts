plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

val version = providers.gradleProperty("gproxyVersion").get()

android {
    namespace = "com.leenhawk.gproxy.desktop"
    compileSdk = 36
    defaultConfig {
        // The ID of gproxy 4, so that this updates it.
        applicationId = "com.leenhawk.gproxy.desktop"
        minSdk = 28
        targetSdk = 36
        buildConfigField("String", "CHANNEL", "\"${providers.gradleProperty("gproxyChannel").get()}\"")
        versionName = version
        val (major, minor, patch) = version.substringBefore('-').split('.').map(String::toInt)
        versionCode = major * 1_000_000 + minor * 1_000 + patch
    }
    buildTypes {
        getByName("release") {
            isMinifyEnabled = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"))
            proguardFiles(*fileTree(".") { include("*.pro", "src/**/*.pro") }.files.toTypedArray())
        }
    }
    buildFeatures.buildConfig = true
    // The lint of this Gradle plugin crashes on the project.
    lint.checkReleaseBuilds = false
    packaging.jniLibs.useLegacyPackaging = true
}

dependencies {
    implementation("androidx.webkit:webkit:1.14.0")
    implementation("androidx.appcompat:appcompat:1.7.1")
    implementation("androidx.activity:activity-ktx:1.10.1")
    implementation("androidx.lifecycle:lifecycle-process:2.10.0")
    implementation("androidx.preference:preference-ktx:1.2.1")
    implementation("com.google.android.material:material:1.12.0")
}

apply(from = "tauri.build.gradle.kts")
