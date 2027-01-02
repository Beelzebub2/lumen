import com.android.build.api.variant.HasHostTestsBuilder
import com.android.build.api.variant.HostTestBuilder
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
        versionCode = 20
        versionName = "1.17.0"
        buildConfigField("boolean", "PLAY_DISTRIBUTION", "false")
        // Where files from PCs go, in Download. Installs from GitHub keep the folder they always had.
        // The same name is in phone/src/data.rs.
        buildConfigField("String", "RECEIVED_FOLDER", "\"Lumen\"")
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
        create("play") {
            initWith(getByName("release"))
            // Intentionally unsigned, even on a developer machine with debug or GitHub signing configured.
            // Sign the checked bundle separately with the registered upload key in the protected signer.
            signingConfig = null
            isDebuggable = false
            buildConfigField("boolean", "PLAY_DISTRIBUTION", "true")
            buildConfigField("String", "RECEIVED_FOLDER", "\"PhoneDeskSync\"")
            matchingFallbacks += listOf("release")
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
        getByName("debug") { java.srcDir("src/github/java"); jniLibs.directories.add(layout.buildDirectory.dir("rust/debug").get().asFile.path) }
        getByName("release") { java.srcDir("src/github/java"); jniLibs.directories.add(layout.buildDirectory.dir("rust/release").get().asFile.path) }
        getByName("play") { jniLibs.directories.add(layout.buildDirectory.dir("rust/play").get().asFile.path) }
    }
}

// AGP 9 creates host tests only for debug by default. Also run the Play-only
// disclosure and consent tests, without changing either GitHub build type.
androidComponents.beforeVariants(androidComponents.selector().withBuildType("play")) { variant ->
    val hostTests = (variant as HasHostTestsBuilder).hostTests
    hostTests.getValue(HostTestBuilder.UNIT_TEST_TYPE).enable = true
}

// Local unsigned QA inherits the source's version code. Never reserve a high code implicitly:
// coordinate the next code across GitHub releases and every Play track, then pass it explicitly.
val playVersionCode = providers.gradleProperty("phonedesksync.playVersionCode")
androidComponents.onVariants(androidComponents.selector().withBuildType("play")) { variant ->
    // A separate Store install, but keep the Java namespace/JNI symbols and GitHub app ID unchanged.
    variant.applicationId.set("uk.rrmtools.phonedesksync")
    if (playVersionCode.isPresent) {
        val prior = requireNotNull(android.defaultConfig.versionCode)
        val next = playVersionCode.get().toIntOrNull()
        require(next != null && next > prior && next <= 2_100_000_000) {
            "Play version code must be a coordinated integer higher than the source version ($prior)."
        }
        variant.outputs.forEach { output -> output.versionCode.set(next) }
    }
}

// Phones are arm64; armv7 for old ones and x86_64 for the emulator. A debug build makes only what
// -Plumen.abis asks for (arm64-v8a by default), to keep the edit-build-run loop short.
val releaseAbis = listOf("arm64-v8a", "armeabi-v7a", "x86_64")
val debugAbis = (findProperty("lumen.abis") as String?)?.split(",")?.map { it.trim() } ?: listOf("arm64-v8a")

dependencies {
    testImplementation(libs.junit)
}

fun cargoTask(name: String, release: Boolean, abis: List<String>, play: Boolean = false) = tasks.register<Exec>(name) {
    group = "build"
    description = "Builds libLumen.so with cargo-ndk"
    val out = layout.buildDirectory.dir(if (play) "rust/play" else if (release) "rust/release" else "rust/debug").get().asFile
    workingDir = rootDir
    environment("ANDROID_NDK_HOME", androidComponents.sdkComponents.ndkDirectory.get().asFile.path)
    val args = mutableListOf("cargo", "ndk", "--platform", libs.versions.minSdk.get(), "-o", out.path)
    abis.forEach { args += listOf("-t", it) }
    args += listOf("build", "-p", "lumen-phone")
    if (release) args += listOf("--release", "--locked")
    if (play) args += listOf("--features", "lumen-phone/play-distribution")
    commandLine(args)
    // Cargo decides what to rebuild; Gradle always asks it.
    outputs.upToDateWhen { false }
}

val cargoDebug = cargoTask("cargoDebug", release = false, abis = debugAbis)
val cargoRelease = cargoTask("cargoRelease", release = true, abis = releaseAbis)

val cargoPlay = cargoTask("cargoPlay", release = true, abis = releaseAbis, play = true)

tasks.configureEach {
    when (name) {
        "mergeDebugJniLibFolders" -> dependsOn(cargoDebug)
        "mergeReleaseJniLibFolders" -> dependsOn(cargoRelease)
        "mergePlayJniLibFolders" -> dependsOn(cargoPlay)
    }
}
