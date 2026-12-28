plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.compose)
    alias(libs.plugins.roborazzi)
}

/** goatty's version, from the workspace's Cargo.toml: `0.4.8` or `0.4.8-rc.1`. */
val goattyVersion: String = providers.fileContents(layout.projectDirectory.file("../../../Cargo.toml")).asText.get()
    .substringAfter("[workspace.package]").let { Regex("(?m)^version = \"([^\"]+)\"").find(it)!!.groupValues[1] }

/** Rises with every version, a pre-release below its release: 0.4.8-rc.1 is 40801, 0.4.8 is 40899. As in ios-assets.py. */
fun versionCodeOf(version: String): Int {
    val (major, minor, patch, rc) = Regex("""(\d+)\.(\d+)\.(\d+)(?:-rc\.(\d+))?""").matchEntire(version)?.destructured
        ?: error("no version code for $version: it's neither X.Y.Z nor X.Y.Z-rc.N")
    val parts = listOf(minor.toInt(), patch.toInt(), if (rc.isEmpty()) 99 else rc.toInt())
    check(parts.take(2).all { it < 100 } && (rc.isEmpty() || parts[2] < 99)) { "no version code for $version" }
    return parts.fold(major.toInt()) { code, part -> code * 100 + part }
}

/** The key of published releases (docs/releasing.md), if this build has it. */
val releaseKeystore: String? = providers.environmentVariable("ANDROID_KEYSTORE").orNull?.ifEmpty { null }

android {
    namespace = "dev.goatty.mobile"
    compileSdk { version = release(37) { minorApiLevel = 2 } }
    defaultConfig {
        applicationId = "dev.goatty.mobile"
        minSdk = 29
        targetSdk = 36
        versionCode = versionCodeOf(goattyVersion)
        versionName = goattyVersion
        // Only what `:core` builds: JNA ships more, and the app can't start there.
        ndk.abiFilters += providers.gradleProperty("abis").orElse("arm64-v8a").get().split(",")
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    buildFeatures {
        compose = true
        buildConfig = true
    }
    signingConfigs {
        releaseKeystore?.let {
            create("release") {
                storeFile = file(it)
                storePassword = providers.environmentVariable("ANDROID_KEYSTORE_PASSWORD").get()
                keyAlias = "goatty"
                keyPassword = storePassword
            }
        }
    }
    buildTypes {
        debug {
            // -Pbeside=.check installs next to a debug app that another machine built and signed.
            applicationIdSuffix = ".debug" + (findProperty("beside") ?: "")
        }
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
            // Without the key of the published releases, one of this computer's.
            signingConfig = signingConfigs.getByName(if (releaseKeystore != null) "release" else "debug")
        }
    }
    androidResources {
        noCompress += "ttf"
        // The libraries bring words in every language, which would stand next to our English ones.
        localeFilters += "en"
    }
    packaging {
        resources.excludes += "META-INF/{AL2.0,LGPL2.1,LICENSE*,NOTICE*}"
        jniLibs.useLegacyPackaging = false
    }
    testOptions.unitTests {
        isIncludeAndroidResources = true
        all {
            val library = rootDir.resolve("../../target/debug").path
            it.systemProperty("jna.library.path", library)
            it.systemProperty("java.library.path", library)
            it.systemProperty("robolectric.graphicsMode", "NATIVE")
            it.systemProperty("robolectric.pixelCopyRenderMode", "hardware")
            it.maxHeapSize = "1500m"
            // Two at a time are faster, where there's memory for it: -PtestForks=2
            it.maxParallelForks = providers.gradleProperty("testForks").map(String::toInt).getOrElse(1)
            // Where only the log is left, it has to say what went wrong.
            it.testLogging.exceptionFormat = org.gradle.api.tasks.testing.logging.TestExceptionFormat.FULL
            it.jvmArgs("--add-exports=java.base/jdk.internal.ref=ALL-UNNAMED")
        }
    }
}

dependencies {
    implementation(project(":terminal"))
    implementation(platform(libs.compose.bom))
    implementation(libs.androidx.core)
    implementation(libs.androidx.activity)
    implementation(libs.androidx.lifecycle)
    implementation(libs.androidx.window)
    implementation(libs.compose.ui)
    implementation(libs.compose.foundation)
    implementation(libs.compose.material3)
    implementation(libs.coroutines)
    implementation(libs.zxing)
    implementation(libs.camera.camera2)
    implementation(libs.camera.lifecycle)
    implementation(libs.camera.view)

    testImplementation(libs.junit)
    testImplementation(libs.robolectric)
    testImplementation(libs.roborazzi)
    testImplementation(libs.roborazzi.compose)
    testImplementation(platform(libs.compose.bom))
    testImplementation(libs.compose.test)
    // The desktop's JNA, for running the core on this computer.
    testImplementation("net.java.dev.jna:jna:${libs.versions.jna.get()}")
    debugImplementation(libs.compose.test.manifest)
}
