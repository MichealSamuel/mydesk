// Versions (verified Nov 2026, see android/README.md "Toolchain"):
// - AGP 9.5.1 needs Gradle >= 9.6.0 and JDK 17, supports compileSdk up to 37.
// - AGP 9 has built-in Kotlin: no org.jetbrains.kotlin.android plugin. It
//   depends on KGP 2.2.10 at runtime; the AGP 9 release notes say to pin a
//   higher KGP with a buildscript classpath entry, which is what keeps the
//   Kotlin compiler in step with the Compose compiler plugin (2.4.21) below.
buildscript {
    repositories {
        google()
        mavenCentral()
    }
    dependencies {
        classpath("org.jetbrains.kotlin:kotlin-gradle-plugin:2.4.21")
    }
}

plugins {
    id("com.android.application") version "9.5.1" apply false
    id("org.jetbrains.kotlin.plugin.compose") version "2.4.21" apply false
}
