import java.util.Properties

// Lumen for Android: a few Java classes Android needs by name, and libLumen.so, the Rust library (../, the
// lumen-phone crate) that does the rest. Gradle builds the library with cargo-ndk before packaging it.
plugins {
    alias(libs.plugins.androidApplication)
}

// Release signing is read from an untracked keystore.properties file next to settings.gradle.kts.
val keystoreProperties = Properties().apply {
    val file = rootProject.file("keystore.properties")
    if (file.exists()) file.inputStream().use { load(it) }
}
val releaseSigningReady = listOf("storeFile", "storePassword", "keyAlias", "keyPassword")
    .all { !keystoreProperties.getProperty(it).isNullOrBlank() }

android {
    namespace = "dev.lumen.screencast"
    compileSdk = libs.versions.compileSdk.get().toInt()
    ndkVersion = libs.versions.ndk.get()

    defaultConfig {
        applicationId = "dev.lumen.screencast"
        minSdk = libs.versions.minSdk.get().toInt()
        targetSdk = libs.versions.targetSdk.get().toInt()
        versionCode = 13
        versionName = "1.10.0"
    }

    signingConfigs {
        create("release") {
            if (releaseSigningReady) {
                storeFile = rootProject.file(keystoreProperties.getProperty("storeFile"))
                storePassword = keystoreProperties.getProperty("storePassword")
                keyAlias = keystoreProperties.getProperty("keyAlias")
                keyPassword = keystoreProperties.getProperty("keyPassword")
            }
        }
    }

    buildTypes {
        getByName("debug") {
            applicationIdSuffix = ".debug"
            versionNameSuffix = "-debug"
        }
        getByName("release") {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
            // Without keystore.properties the release build is signed with the local debug key so it still installs.
            signingConfig = signingConfigs.getByName(if (releaseSigningReady) "release" else "debug")
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    buildFeatures {
        buildConfig = true
    }

    sourceSets {
        getByName("debug") { jniLibs.directories.add(layout.buildDirectory.dir("rust/debug").get().asFile.path) }
        getByName("release") { jniLibs.directories.add(layout.buildDirectory.dir("rust/release").get().asFile.path) }
    }
}

// Phones are arm64; armv7 for old ones and x86_64 for the emulator. A debug build makes only what
// -Plumen.abis asks for (arm64-v8a by default), to keep the edit-build-run loop short.
val releaseAbis = listOf("arm64-v8a", "armeabi-v7a", "x86_64")
val debugAbis = (findProperty("lumen.abis") as String?)?.split(",")?.map { it.trim() } ?: listOf("arm64-v8a")

dependencies {
    testImplementation(libs.junit)
}

fun cargoTask(name: String, release: Boolean, abis: List<String>) = tasks.register<Exec>(name) {
    group = "build"
    description = "Builds libLumen.so with cargo-ndk"
    val out = layout.buildDirectory.dir(if (release) "rust/release" else "rust/debug").get().asFile
    workingDir = rootDir
    environment("ANDROID_NDK_HOME", androidComponents.sdkComponents.ndkDirectory.get().asFile.path)
    val args = mutableListOf("cargo", "ndk", "--platform", libs.versions.minSdk.get(), "-o", out.path)
    abis.forEach { args += listOf("-t", it) }
    args += listOf("build", "-p", "lumen-phone")
    if (release) args += listOf("--release", "--locked")
    commandLine(args)
    // Cargo decides what to rebuild; Gradle always asks it.
    outputs.upToDateWhen { false }
}

val cargoDebug = cargoTask("cargoDebug", release = false, abis = debugAbis)
val cargoRelease = cargoTask("cargoRelease", release = true, abis = releaseAbis)

tasks.configureEach {
    when (name) {
        "mergeDebugJniLibFolders" -> dependsOn(cargoDebug)
        "mergeReleaseJniLibFolders" -> dependsOn(cargoRelease)
    }
}
