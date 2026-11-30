import org.jetbrains.kotlin.gradle.dsl.JvmTarget
import java.io.ByteArrayOutputStream
import java.util.zip.ZipEntry
import java.util.zip.ZipFile
import java.util.zip.ZipInputStream
import java.util.zip.ZipOutputStream
import javax.inject.Inject

plugins {
    id("com.android.library")
}

android {
    namespace = "com.follow.clash.core"
    compileSdk = libs.versions.compileSdk.get().toInt()
    ndkVersion = libs.versions.ndkVersion.get()

    defaultConfig {
        minSdk = libs.versions.minSdk.get().toInt()
        consumerProguardFiles("consumer-rules.pro")
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

kotlin {
    compilerOptions {
        jvmTarget.set(JvmTarget.JVM_17)
    }
}

val gomobileTargetByPlatform =
    linkedMapOf("android-arm" to "android/arm", "android-arm64" to "android/arm64", "android-x64" to "android/amd64")
val coreTargets = (rootProject.findProperty("target-platform") as String?)
    ?.split(",")?.map { it.trim() }?.distinct() ?: gomobileTargetByPlatform.keys.toList()
val gomobileTargets = coreTargets.map {
    gomobileTargetByPlatform[it] ?: throw GradleException("No Core for Flutter target platform $it")
}

val isWindows = System.getProperty("os.name").startsWith("Windows")

// Gradle started from Android Studio sees the PATH of the GUI session, which leaves out Homebrew and the Go installer.
val goExecutablePath =
    providers.provider {
        val name = if (isWindows) "go.exe" else "go"
        val home = System.getProperty("user.home")
        val searchPath =
            System.getenv("PATH").orEmpty().split(File.pathSeparator) +
                listOf("/opt/homebrew/bin", "/usr/local/bin", "/usr/local/go/bin", "$home/go/bin")
        searchPath
            .filter { it.isNotEmpty() }
            .map { File(it, name) }
            .firstOrNull { it.canExecute() }
            ?.path
            ?: throw GradleException("The Android Core is built with gomobile, which needs Go on PATH")
    }

val goModule = rootProject.layout.projectDirectory.dir("../core")
val rustModule = goModule.dir("rust")
val buildRust = providers.gradleProperty("flclashxAndroidRust")
    .orElse(providers.environmentVariable("FLCLASH_BUILD_RUST_CORE"))
    .map { it == "true" }
    .orElse(false)

// gomobile names the library gojni, both as the file it builds and in go.Seq's System.loadLibrary, and has no option to change it.
val coreLibraryName = "clash"

val buildConfig =
    providers.fileContents(rootProject.layout.projectDirectory.file("../build_config.yaml")).asText.map { text ->
        text.lines()
            .mapNotNull { Regex("""^(\w+):\s*(.*?)\s*$""").find(it)?.destructured }
            .associate { (key, value) -> key to value.trim('"', '\'') }
    }

abstract class GomobileBind : DefaultTask() {
    @get:Inject
    abstract val execOperations: ExecOperations

    @get:InputFiles
    @get:PathSensitive(PathSensitivity.RELATIVE)
    abstract val sources: ConfigurableFileCollection

    @get:Internal
    abstract val moduleDirectory: DirectoryProperty

    @get:Internal
    abstract val goExecutable: Property<String>

    @get:Input
    abstract val goVersion: Property<String>

    @get:Input
    abstract val targets: ListProperty<String>

    @get:Input
    abstract val androidApi: Property<Int>

    @get:Input
    abstract val tags: Property<String>

    @get:Input
    abstract val ldflags: Property<String>

    @get:Internal
    abstract val sdkDirectory: DirectoryProperty

    @get:Internal
    abstract val ndkDirectory: DirectoryProperty

    @get:Input
    abstract val ndkVersion: Property<String>

    @get:Input
    abstract val libraryName: Property<String>

    @get:OutputFile
    abstract val aar: RegularFileProperty

    @get:OutputFile
    abstract val classesJar: RegularFileProperty

    @TaskAction
    fun bind() {
        val go = goExecutable.get()
        val tools = temporaryDir.resolve("bin")
        val executableSuffix = if (System.getProperty("os.name").startsWith("Windows")) ".exe" else ""
        tools.mkdirs()
        val path =
            listOf(tools, File(System.getProperty("java.home"), "bin"), File(go).parentFile)
                .joinToString(File.pathSeparator) { it.path } + File.pathSeparator + System.getenv("PATH").orEmpty()
        execOperations.exec {
            workingDir(moduleDirectory)
            environment("PATH", path)
            commandLine(go, "build", "-o", tools.path + File.separator, "golang.org/x/mobile/cmd/gomobile", "golang.org/x/mobile/cmd/gobind")
        }
        // gomobile links the library as the main package of a module it generates, whose go line is the toolchain's,
        // so the GODEBUG defaults that the go line of core/go.mod sets for the desktop Core would not reach it on their own.
        val godebug = ByteArrayOutputStream()
        execOperations.exec {
            workingDir(moduleDirectory)
            environment("PATH", path)
            commandLine(go, "list", "-f", "{{.DefaultGODEBUG}}", "./cmd/core")
            standardOutput = godebug
        }
        execOperations.exec {
            workingDir(moduleDirectory)
            environment("PATH", path)
            environment("ANDROID_HOME", sdkDirectory.get().asFile.path)
            environment("ANDROID_NDK_HOME", ndkDirectory.get().asFile.path)
            commandLine(
                tools.resolve("gomobile$executableSuffix").path,
                "bind",
                "-trimpath",
                "-target=${targets.get().joinToString(",")}",
                "-androidapi=${androidApi.get()}",
                "-javapkg=com.follow.clash.core",
                "-tags=${tags.get()}",
                "-ldflags=${ldflags.get()} -X=runtime.godebugDefault=${godebug.toString().trim()}",
                "-o",
                aar.get().asFile.path,
                "./mobile",
            )
        }
        ZipFile(aar.get().asFile).use { aarFile ->
            ZipInputStream(aarFile.getInputStream(aarFile.getEntry("classes.jar"))).use { jar ->
                ZipOutputStream(classesJar.get().asFile.outputStream()).use { out ->
                    var seqPatched = false
                    generateSequence { jar.nextEntry }.forEach { entry ->
                        var bytes = jar.readBytes()
                        if (entry.name == "go/Seq.class") {
                            bytes = bytes.replaceUtf8Constant("gojni", libraryName.get())
                            seqPatched = true
                        }
                        out.putNextEntry(ZipEntry(entry.name).apply { time = entry.time })
                        out.write(bytes)
                    }
                    if (!seqPatched) throw GradleException("gomobile's classes.jar has no go/Seq.class to load lib${libraryName.get()}.so")
                }
            }
        }
    }

    private fun ByteArray.replaceUtf8Constant(old: String, new: String): ByteArray {
        fun constant(value: String) = value.toByteArray().let { byteArrayOf(1, (it.size shr 8).toByte(), it.size.toByte()) + it }
        val target = constant(old)
        val matches = (0..size - target.size).filter { start -> target.indices.all { this[start + it] == target[it] } }
        if (matches.size != 1) throw GradleException("Expected one \"$old\" constant in go/Seq.class, found ${matches.size}")
        val start = matches.single()
        return copyOfRange(0, start) + constant(new) + copyOfRange(start + target.size, size)
    }
}

abstract class UnpackJniLibs : DefaultTask() {
    @get:Inject
    abstract val archiveOperations: ArchiveOperations

    @get:Inject
    abstract val fileSystemOperations: FileSystemOperations

    @get:InputFile
    @get:PathSensitive(PathSensitivity.NONE)
    abstract val aar: RegularFileProperty

    @get:Input
    abstract val libraryName: Property<String>

    @get:OutputDirectory
    abstract val outputDirectory: DirectoryProperty

    @TaskAction
    fun unpack() {
        var renamed = 0
        fileSystemOperations.sync {
            from(archiveOperations.zipTree(aar)) {
                include("jni/**")
                eachFile {
                    path = path.removePrefix("jni/")
                    if (name == "libgojni.so") {
                        name = "lib${libraryName.get()}.so"
                        renamed++
                    }
                }
                includeEmptyDirs = false
            }
            into(outputDirectory)
        }
        if (renamed == 0) throw GradleException("gomobile's AAR has no libgojni.so to rename")
    }
}

val cargoExecutablePath = providers.provider {
    val name = if (System.getProperty("os.name").startsWith("Windows")) "cargo.exe" else "cargo"
    val cargoHome = System.getenv("CARGO_HOME") ?: File(System.getProperty("user.home"), ".cargo").path
    val search = listOf(File(cargoHome, "bin").path) + System.getenv("PATH").orEmpty().split(File.pathSeparator)
    search.map { File(it, name) }.firstOrNull { it.canExecute() }?.path
        ?: throw GradleException("The Rust Core requires cargo on PATH; install Rust and the Android Rust targets")
}

abstract class BuildRustCore : DefaultTask() {
    @get:Inject
    abstract val execOperations: ExecOperations

    @get:Inject
    abstract val fileSystemOperations: FileSystemOperations

    @get:InputFiles
    @get:PathSensitive(PathSensitivity.RELATIVE)
    abstract val sources: ConfigurableFileCollection

    @get:Internal
    abstract val moduleDirectory: DirectoryProperty

    @get:Input
    abstract val cargo: Property<String>

    @get:Input
    abstract val toolchainVersion: Property<String>

    @get:Input
    abstract val targets: ListProperty<String>

    @get:Input
    abstract val androidApi: Property<Int>

    @get:Input
    abstract val nativeEnvironment: MapProperty<String, String>

    @get:Internal
    abstract val sdkDirectory: DirectoryProperty

    @get:Internal
    abstract val ndkDirectory: DirectoryProperty

    @get:Input
    abstract val ndkVersion: Property<String>

    @get:OutputDirectory
    abstract val outputDirectory: DirectoryProperty

    @TaskAction
    fun build() {
        val windows = System.getProperty("os.name").startsWith("Windows")
        val host = when {
            windows -> "windows-x86_64"
            System.getProperty("os.name").startsWith("Mac") -> "darwin-x86_64"
            else -> "linux-x86_64"
        }
        val ndk = ndkDirectory.get().asFile
        val llvm = ndk.resolve("toolchains/llvm/prebuilt/$host")
        val executable = if (windows) ".exe" else ""
        val bin = llvm.resolve("bin")
        val libclangCandidates = listOf("lib", "lib64", "bin").map { llvm.resolve(it) } +
            listOfNotNull(System.getenv("LIBCLANG_PATH")?.let { File(it) }) +
            listOf(File(System.getenv("ProgramFiles").orEmpty(), "LLVM/bin"),
                File("/opt/homebrew/opt/llvm/lib"), File("/usr/local/opt/llvm/lib")) +
            File("/usr/lib").listFiles().orEmpty().filter { it.name.startsWith("llvm-") }.map { it.resolve("lib") }
        val libclang = libclangCandidates
            .firstOrNull { it.listFiles()?.any { file -> file.name.startsWith("libclang.") } == true }
            ?: throw GradleException("Install LLVM/libclang and set LIBCLANG_PATH; this NDK ships no host libclang")
        val cmakeBin = sdkDirectory.get().asFile.resolve("cmake").listFiles()
            ?.filter { it.isDirectory }?.sortedByDescending { it.name }
            ?.map { it.resolve("bin") }?.firstOrNull { it.resolve("cmake$executable").isFile }
        val path = listOfNotNull(cmakeBin?.path, bin.path, File(cargo.get()).parent)
            .joinToString(File.pathSeparator) + File.pathSeparator + System.getenv("PATH").orEmpty()
        val staged = temporaryDir.resolve("jni-staging")
        val cargoTarget = temporaryDir.resolve("cargo")
        val api = androidApi.get()
        val targetMap = mapOf(
            "android-arm" to Triple("armeabi-v7a", "armv7-linux-androideabi", "armv7a-linux-androideabi"),
            "android-arm64" to Triple("arm64-v8a", "aarch64-linux-android", "aarch64-linux-android"),
            "android-x64" to Triple("x86_64", "x86_64-linux-android", "x86_64-linux-android"),
        )
        fileSystemOperations.delete { delete(staged) }
        for (platform in targets.get()) {
            val (abi, rustTarget, clangTarget) = targetMap[platform]
                ?: throw GradleException("No Rust Core for Flutter target platform $platform")
            val suffix = rustTarget.replace('-', '_')
            val linker = bin.resolve("$clangTarget$api-clang${if (windows) ".cmd" else ""}")
            if (!linker.isFile) throw GradleException("Missing NDK linker $linker")
            val flags = "--target=$clangTarget$api --sysroot=\"${llvm.resolve("sysroot").path}\""
            val cmakeToolchain = temporaryDir.resolve("$abi.cmake")
            cmakeToolchain.writeText(
                "set(ANDROID_ABI \"$abi\")\n" +
                    "set(ANDROID_PLATFORM android-$api)\n" +
                    "set(ANDROID_STL c++_shared)\n" +
                    "include(\"${ndk.resolve("build/cmake/android.toolchain.cmake").invariantSeparatorsPath}\")\n",
            )
            val environment = mapOf(
                "PATH" to path,
                "ANDROID_NDK_HOME" to ndk.path,
                "LIBCLANG_PATH" to libclang.path,
                "CMAKE_GENERATOR" to "Ninja",
                "CC_SHELL_ESCAPED_FLAGS" to "1",
                "CARGO_TARGET_${suffix.uppercase()}_LINKER" to linker.path,
                "CC_$suffix" to bin.resolve("clang$executable").path,
                "CXX_$suffix" to bin.resolve("clang++$executable").path,
                "AR_$suffix" to bin.resolve("llvm-ar$executable").path,
                "CFLAGS_$suffix" to flags,
                "CXXFLAGS_$suffix" to flags,
                "BINDGEN_EXTRA_CLANG_ARGS_$suffix" to flags,
                "CMAKE_TOOLCHAIN_FILE_$suffix" to cmakeToolchain.path,
                "BORING_BSSL_RUST_CPPLIB_$suffix" to "c++_shared",
            )
            execOperations.exec {
                workingDir(moduleDirectory)
                environment(environment)
                commandLine(
                    cargo.get(), "build", "--locked", "--release", "--lib", "--target", rustTarget,
                    "--target-dir", cargoTarget.path,
                )
            }
            val built = cargoTarget.resolve("$rustTarget/release/libflclash.so")
            if (!built.isFile || built.length() == 0L) throw GradleException("Cargo produced no $built")
            val abiDirectory = staged.resolve(abi).apply { mkdirs() }
            built.copyTo(abiDirectory.resolve("libflclash_rust.so"), overwrite = true)
            val runtimeTriple = if (abi == "armeabi-v7a") "arm-linux-androideabi" else clangTarget
            val cxxRuntime = llvm.resolve("sysroot/usr/lib/$runtimeTriple/libc++_shared.so")
            if (!cxxRuntime.isFile) throw GradleException("Missing NDK C++ runtime $cxxRuntime")
            cxxRuntime.copyTo(abiDirectory.resolve("libc++_shared.so"), overwrite = true)
        }
        fileSystemOperations.sync {
            from(staged)
            into(outputDirectory)
        }
    }
}

val bindCore =
    tasks.register<GomobileBind>("bindCore") {
        sources.from(
            fileTree(goModule) {
                exclude("**/*_test.go", "**/testdata/**", "cmd/**", "Clash.Meta/.github/**", "rust/**")
            },
        )
        moduleDirectory.set(goModule)
        goExecutable.set(goExecutablePath)
        goVersion.set(
            goExecutablePath
                .flatMap { go -> providers.exec { commandLine(go, "env", "GOVERSION") }.standardOutput.asText }
                .map { it.trim() },
        )
        targets.set(gomobileTargets)
        androidApi.set(libs.versions.minSdk.get().toInt())
        tags.set(buildConfig.map { it["tags"].orEmpty() })
        ldflags.set(
            buildConfig.map { config ->
                val flags = config["go_ldflags"].orEmpty().split(" ").filter { it.isNotEmpty() }
                val version = config["core_version"].orEmpty()
                (flags + listOfNotNull(version.takeIf { it.isNotEmpty() }?.let { "-X=github.com/metacubex/mihomo/constant.Version=$it" }))
                    .joinToString(" ")
            },
        )
        sdkDirectory.set(androidComponents.sdkComponents.sdkDirectory)
        ndkDirectory.set(androidComponents.sdkComponents.ndkDirectory)
        ndkVersion.set(libs.versions.ndkVersion)
        libraryName.set(coreLibraryName)
        aar.set(layout.buildDirectory.file("gomobile/core.aar"))
        classesJar.set(layout.buildDirectory.file("gomobile/classes.jar"))
    }

fun registerRustCoreBuild(variant: String) =
    tasks.register<BuildRustCore>("build${variant}RustCore") {
        sources.from(
            fileTree(rustModule) { exclude("target/**", "target-ohos/**", ".git/**") },
            rootProject.fileTree("../.cargo"),
            rootProject.fileTree("..") { include("rust-toolchain", "rust-toolchain.toml") },
        )
        moduleDirectory.set(rustModule)
        cargo.set(cargoExecutablePath)
        toolchainVersion.set(cargoExecutablePath.flatMap { executable ->
            val rustc = File(executable).resolveSibling(if (isWindows) "rustc.exe" else "rustc")
            providers.exec {
                workingDir(rustModule)
                commandLine(rustc, "-Vv")
            }.standardOutput.asText.map { it.trim() }
        })
        targets.set(coreTargets)
        androidApi.set(libs.versions.minSdk.get().toInt())
        nativeEnvironment.set(providers.environmentVariablesPrefixedBy("").map { variables ->
            variables.filterKeys { key ->
                key in setOf("PATH", "RUSTUP_TOOLCHAIN", "RUSTC", "RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS", "LIBCLANG_PATH") ||
                    listOf("CARGO_TARGET_", "CC_", "CXX_", "AR_", "CFLAGS_", "CXXFLAGS_", "CMAKE_", "BORING_", "BINDGEN_", "NASM")
                        .any { key.startsWith(it) }
            }
        })
        sdkDirectory.set(androidComponents.sdkComponents.sdkDirectory)
        ndkDirectory.set(androidComponents.sdkComponents.ndkDirectory)
        ndkVersion.set(libs.versions.ndkVersion)
    }

// A library cannot bundle a local AAR into its own, so the gomobile AAR reaches AGP as a classes jar and generated jniLibs.
androidComponents {
    onVariants { variant ->
        val variantName = variant.name.replaceFirstChar { it.uppercase() }
        val unpack =
            tasks.register<UnpackJniLibs>("unpack${variantName}CoreJniLibs") {
                aar.set(bindCore.flatMap { it.aar })
                libraryName.set(coreLibraryName)
            }
        variant.sources.jniLibs?.addGeneratedSourceDirectory(unpack, UnpackJniLibs::outputDirectory)
        if (buildRust.get()) {
            variant.sources.jniLibs?.addGeneratedSourceDirectory(
                registerRustCoreBuild(variantName),
                BuildRustCore::outputDirectory,
            )
        }
    }
}

dependencies {
    implementation(files(bindCore.flatMap { it.classesJar }))
}
