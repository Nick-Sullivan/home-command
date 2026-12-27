import java.util.Properties

plugins {
    id("com.android.application")
    id("kotlin-android")
    // The Flutter Gradle Plugin must be applied after the Android and Kotlin Gradle plugins.
    id("dev.flutter.flutter-gradle-plugin")
}

// Release signing: android/key.properties (gitignored) when it exists;
// otherwise debug signing so `flutter run --release` still works.
val keystoreProperties = Properties().apply {
    val f = rootProject.file("key.properties")
    if (f.exists()) f.inputStream().use { load(it) }
}
val hasReleaseKeystore = keystoreProperties.containsKey("storeFile")

android {
    namespace = "com.homecommand.app"
    // Pinned as in command_tower (Play's target-API requirement), so the
    // level doesn't track Flutter's default.
    compileSdk = 36
    // The plugins (bonsoir, flutter_webrtc and others) need NDK 27. This one is
    // already on GitHub's machines; any other is a 660 MB download on every run.
    ndkVersion = "27.3.13750724"

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_11
        targetCompatibility = JavaVersion.VERSION_11
    }

    kotlinOptions {
        jvmTarget = JavaVersion.VERSION_11.toString()
    }

    defaultConfig {
        // Permanent on Google Play. The code keeps its own namespace, above.
        applicationId = "com.nicksullivan.home_command"
        minSdk = 24
        targetSdk = 36
        versionCode = flutter.versionCode
        versionName = flutter.versionName
        manifestPlaceholders["appLabel"] = "Home Command"
    }

    signingConfigs {
        if (hasReleaseKeystore) {
            create("release") {
                storeFile = rootProject.file(keystoreProperties["storeFile"] as String)
                storePassword = keystoreProperties["storePassword"] as String
                keyAlias = keystoreProperties["keyAlias"] as String
                keyPassword = keystoreProperties["keyPassword"] as String
            }
        }
    }

    // The JVM unit tests (src/test) run without Android: its classes, such
    // as Log, do nothing there.
    testOptions {
        unitTests.isReturnDefaultValues = true
    }

    buildTypes {
        // A separate app, so a local build installs next to the Play one
        // and keeps its own pairing.
        debug {
            applicationIdSuffix = ".dev"
            manifestPlaceholders["appLabel"] = "Home Command (dev)"
        }
        release {
            signingConfig = if (hasReleaseKeystore) {
                signingConfigs.getByName("release")
            } else {
                signingConfigs.getByName("debug")
            }
        }
    }
}

flutter {
    source = "../.."
}

dependencies {
    testImplementation("junit:junit:4.13.2")
}
