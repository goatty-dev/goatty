import org.gradle.api.tasks.Exec

plugins {
    alias(libs.plugins.android.library)
}

/** The workspace of the whole repository. */
val rustDir = rootDir.resolve("../..")
val ndk = "28.2.13676358"

/** `-Pabis=arm64-v8a,x86_64`; the default is what phones have. */
val abis = providers.gradleProperty("abis").orElse("arm64-v8a").map { it.split(",") }

/** The full optimisation needs about 4 GB and many minutes: only for releases, or with `-PrustProfile=mobile`. */
val profile: String = providers.gradleProperty("rustProfile").orNull
    ?: if (gradle.startParameter.taskNames.any { "Release" in it }) "mobile" else "phone"

val rustSources = fileTree(rustDir) {
    include("Cargo.toml", "Cargo.lock", "crates/**/*.rs", "crates/**/*.toml")
    // The desktop's crates, which the core doesn't use.
    exclude("crates/goatty-app/**", "crates/goatty-daemon/**", "crates/goatty-shell/**", "target/**", "mobile/**")
}

val buildRust = tasks.register<Exec>("buildRust") {
    description = "Builds the core for the phone."
    inputs.files(rustSources).withPathSensitivity(PathSensitivity.RELATIVE)
    inputs.property("abis", abis)
    inputs.property("profile", profile)
    val out = layout.buildDirectory.dir("jniLibs")
    outputs.dir(out)
    workingDir = rustDir
    environment("ANDROID_NDK_HOME", androidComponents.sdkComponents.sdkDirectory.get().asFile.resolve("ndk/$ndk").path)
    // Android has no C++ library of its own for apps; see the build script of goatty-mobile-ffi.
    environment("CXXSTDLIB", "c++_static")
    commandLine(
        listOf("cargo", "ndk") + abis.get().flatMap { listOf("-t", it) } +
            listOf("-P", "29", "-o", out.get().asFile.path, "build", "--profile", profile, "--locked", "-p", "goatty-mobile-ffi"),
    )
    // It would only show on a phone, where the app then doesn't start.
    val libraries = files(out).asFileTree
    doLast {
        for (library in libraries.filter { it.name == "libgoatty_mobile.so" }) {
            check("libc++_shared.so" !in library.readText(Charsets.ISO_8859_1)) { "$library needs libc++_shared.so, which isn't in the app" }
        }
    }
}

/** For the bindings, and for tests, which run on this computer. */
val buildRustHost = tasks.register<Exec>("buildRustHost") {
    description = "Builds the core for this computer."
    inputs.files(rustSources).withPathSensitivity(PathSensitivity.RELATIVE)
    // Cargo knows best whether there's something to do.
    outputs.upToDateWhen { false }
    workingDir = rustDir
    commandLine("cargo", "build", "--locked", "-p", "goatty-mobile-ffi", "-p", "uniffi-bindgen")
}

abstract class Bindings : DefaultTask() {
    @get:InputFiles
    @get:PathSensitive(PathSensitivity.RELATIVE)
    abstract val sources: ConfigurableFileCollection

    @get:Internal
    abstract val rust: DirectoryProperty

    @get:OutputDirectory
    abstract val out: DirectoryProperty

    @get:javax.inject.Inject
    abstract val exec: ExecOperations

    @TaskAction
    fun run() {
        val dir = rust.get().asFile.resolve("target/debug")
        val library = listOf("libgoatty_mobile.so", "libgoatty_mobile.dylib").map(dir::resolve).first { it.exists() }
        exec.exec {
            workingDir = rust.get().asFile
            commandLine(
                dir.resolve("uniffi-bindgen").path, "generate", "--library", library.path,
                "--language", "kotlin", "--no-format", "--out-dir", out.get().asFile.path,
            )
        }
    }
}

val bindings = tasks.register<Bindings>("bindings") {
    description = "Writes the Kotlin side of the core."
    dependsOn(buildRustHost)
    sources.from(rustSources)
    rust = rustDir
    out = layout.buildDirectory.dir("generated/bindings")
}

android {
    namespace = "dev.goatty.mobile.core"
    compileSdk { version = release(37) { minorApiLevel = 2 } }
    ndkVersion = ndk
    defaultConfig {
        minSdk = 29
        consumerProguardFiles("consumer-rules.pro")
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

androidComponents.onVariants { variant ->
    variant.sources.kotlin?.addGeneratedSourceDirectory(bindings, Bindings::out)
    variant.sources.jniLibs?.addStaticSourceDirectory(layout.buildDirectory.dir("jniLibs").get().asFile.apply { mkdirs() }.path)
}

tasks.matching { it.name.startsWith("merge") && it.name.endsWith("JniLibFolders") }.configureEach { dependsOn(buildRust) }

dependencies {
    api(libs.jna) { artifact { type = "aar" } }
    implementation(libs.coroutines)
    implementation(libs.androidx.annotation)
}
