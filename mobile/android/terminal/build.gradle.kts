plugins {
    alias(libs.plugins.android.library)
}

android {
    namespace = "dev.goatty.mobile.terminal"
    compileSdk { version = release(37) { minorApiLevel = 2 } }
    defaultConfig { minSdk = 29 }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    testOptions.unitTests.isReturnDefaultValues = true
    // Its lambdas are for the drawing code to do without.
    lint.disable += "UseKtx"
}

dependencies {
    api(project(":core"))
    implementation(libs.androidx.core)
    testImplementation(libs.junit)
}
