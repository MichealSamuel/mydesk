plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.plugin.compose")
}

android {
    namespace = "app.mydesk"
    // Compose 1.12 (BOM 2026.08.00) requires compileSdk 37 and AGP >= 9.1.2.
    compileSdk = 37
    // Only used by AGP to strip the prebuilt .so files; CI installs the same NDK.
    ndkVersion = "28.2.13676358"

    defaultConfig {
        applicationId = "app.mydesk"
        minSdk = 26
        // 36, not 37: with targetSdk <= 36 local-network access is still
        // implicitly granted by INTERNET on Android 17. The ACCESS_LOCAL_NETWORK
        // runtime flow is already written (LocalNetwork.kt) and switches on
        // automatically when this becomes 37 (also uncomment the manifest entry).
        targetSdk = 36
        versionCode = 1
        versionName = "0.1.0"
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    buildFeatures {
        compose = true
    }

    packaging {
        jniLibs {
            // Store .so uncompressed and page-aligned (extractNativeLibs=false).
            useLegacyPackaging = false
        }
    }

    lint {
        abortOnError = true
        checkReleaseBuilds = false
        // Version-bump nags are not build failures.
        disable += setOf("GradleDependency", "NewerVersionAvailable", "OldTargetApi", "AndroidGradlePluginVersion")
    }
}

dependencies {
    val composeBom = platform("androidx.compose:compose-bom:2026.08.00")
    implementation(composeBom)
    implementation("androidx.compose.ui:ui")
    implementation("androidx.compose.foundation:foundation")
    implementation("androidx.compose.material3:material3")

    implementation("androidx.activity:activity-compose:1.13.0")
    implementation("androidx.core:core-ktx:1.19.1")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.11.0")

    val camerax = "1.7.0"
    implementation("androidx.camera:camera-core:$camerax")
    implementation("androidx.camera:camera-camera2:$camerax")
    implementation("androidx.camera:camera-lifecycle:$camerax")
    implementation("androidx.camera:camera-view:$camerax")

    // QR decoding without Google Play Services (F-Droid friendly).
    implementation("com.google.zxing:core:3.5.4")
}
