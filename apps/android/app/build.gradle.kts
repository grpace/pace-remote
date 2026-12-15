plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.compose)
}

// What scripts/build-android.sh makes from the rest of the repository:
// the Rust core (crates/pace-client) for each ABI, its Kotlin bindings,
// and the brand kit's fonts and icon.
val generated = rootProject.layout.projectDirectory.dir("generated")
val tailnet = generated.file("tailnet.aar").asFile

android {
    namespace = "com.paceremote.app"
    compileSdk = 37

    defaultConfig {
        applicationId = "com.paceremote.app"
        // Android 8: AAudio, adaptive icons, and the NDK level the Rust
        // core is built for.
        minSdk = 26
        targetSdk = 36
        // The release workflow gives each build its own: the version the
        // programs carry (PACE_VERSION), and a code that grows with it
        // (PACE_ANDROID_VERSION_CODE), as an update over an APK needs.
        versionCode = System.getenv("PACE_ANDROID_VERSION_CODE")?.toIntOrNull() ?: 1
        versionName = System.getenv("PACE_VERSION")?.takeIf { it.isNotBlank() } ?: "0.1.1"
        // Only the ABIs the Rust core is built for, so the libraries of
        // others (JNA and zxing-cpp carry 32-bit ones) stay out of every
        // build, a plain `gradlew bundleRelease` included.
        // scripts/build-android.sh names the ones it built (-Ppace.abis).
        val abis = (project.findProperty("pace.abis") as String?)?.split(",")?.filter { it.isNotEmpty() }
            ?.takeIf { it.isNotEmpty() } ?: listOf("arm64-v8a", "x86_64")
        ndk { abiFilters += abis }
    }

    // The key a release build is signed with, named only by the
    // environment, so no path or password is ever written in the
    // repository: PACE_ANDROID_KEYSTORE (the keystore file),
    // PACE_ANDROID_KEYSTORE_PASSWORD, PACE_ANDROID_KEY_ALIAS and
    // PACE_ANDROID_KEY_PASSWORD. The APK the release page offers is signed
    // with the app signing key, the one Play App Signing is given, so APK
    // and Play installs update each other; the store's bundle with the
    // upload key (docs/android.md, "Install").
    val uploadKeystore = System.getenv("PACE_ANDROID_KEYSTORE")?.takeIf { it.isNotBlank() }
    signingConfigs {
        if (uploadKeystore != null) {
            create("upload") {
                storeFile = file(uploadKeystore)
                storePassword = System.getenv("PACE_ANDROID_KEYSTORE_PASSWORD")
                keyAlias = System.getenv("PACE_ANDROID_KEY_ALIAS")
                keyPassword = System.getenv("PACE_ANDROID_KEY_PASSWORD")
            }
        }
    }

    // Without that key a release build is signed only when asked how
    // (scripts/build-android.sh asks): `-Ppace.releaseSigning=none`
    // leaves it unsigned for a later step to sign, `debug` signs it with
    // the debug key so it can be installed and tried (the store refuses
    // it). Asked nothing, it fails, so a debug-signed release is never
    // made by mistake.
    val releaseSigning = project.findProperty("pace.releaseSigning") as String?
    buildTypes {
        release {
            isMinifyEnabled = false
            signingConfig = signingConfigs.findByName("upload")
                ?: if (releaseSigning == "debug") signingConfigs.getByName("debug") else null
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    buildFeatures {
        compose = true
        buildConfig = true
    }

    sourceSets {
        getByName("main") {
            // The Tailscale built into the app (go/tailnet, through
            // gomobile): its bridge when scripts/build-android.sh built
            // the library, a stand-in that says so when it could not.
            kotlin.directories.add(if (tailnet.exists()) "src/tailnet/kotlin" else "src/notailnet/kotlin")
            kotlin.directories.add(generated.dir("kotlin").asFile.path)
            jniLibs.directories.add(generated.dir("jniLibs").asFile.path)
            res.directories.add(generated.dir("res").asFile.path)
            // THIRD_PARTY_NOTICES.md, which Settings shows (Acknowledgements).
            assets.directories.add(generated.dir("assets").asFile.path)
        }
    }

    packaging {
        jniLibs {
            // Uncompressed and page aligned, as 16 KB page devices need.
            useLegacyPackaging = false
        }
        resources {
            excludes += setOf("META-INF/AL2.0", "META-INF/LGPL2.1", "META-INF/*.kotlin_module")
        }
    }
}

kotlin {
    jvmToolchain(21)
}

// A release build with no upload key and no answer to how it is signed
// stops before anything is built.
if (System.getenv("PACE_ANDROID_KEYSTORE").isNullOrBlank()) {
    val asked = project.findProperty("pace.releaseSigning") as String?
    tasks.matching { it.name == "preReleaseBuild" }.configureEach {
        doFirst {
            if (asked != "none" && asked != "debug") {
                throw GradleException(
                    "a release build needs its key (PACE_ANDROID_KEYSTORE and its passwords): " +
                        "scripts/build-android.sh apk or bundle says how to sign it otherwise",
                )
            }
        }
    }
}

dependencies {
    implementation(libs.androidx.core.ktx)
    implementation(libs.androidx.activity.compose)
    implementation(libs.androidx.lifecycle.runtime.compose)
    implementation(libs.androidx.window)
    // The system's prompt before the fleet's key is used.
    implementation(libs.androidx.biometric)
    implementation(libs.androidx.fragment)

    implementation(platform(libs.compose.bom))
    implementation(libs.compose.ui)
    implementation(libs.compose.foundation)
    implementation(libs.compose.material3)

    // Scanning a join code: the camera, and a QR reader that runs on the
    // device.
    implementation(libs.camerax.camera2)
    implementation(libs.camerax.lifecycle)
    implementation(libs.camerax.view)
    implementation(libs.zxing.cpp)

    // The Rust core's bindings (UniFFI) call it through JNA.
    implementation(libs.jna) { artifact { type = "aar" } }
    // The built-in Tailscale's node, when it was built.
    if (tailnet.exists()) implementation(files(tailnet))
    implementation(libs.kotlinx.coroutines.android)
}
