plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("org.jetbrains.kotlin.plugin.compose")
}

val nativeOutput = layout.buildDirectory.dir("generated/aniwatch")
val workspace = rootDir.parentFile
val buildAndroidFfi by tasks.registering(Exec::class) {
    group = "build"
    description = "Build the Android Rust libraries and generate UniFFI Kotlin sources"
    workingDir(workspace)
    commandLine("bash", "scripts/build-android-ffi.sh", nativeOutput.get().asFile)
    environment("ANDROID_HOME", androidComponents.sdkComponents.sdkDirectory.get().asFile)
    inputs.files(fileTree(workspace) {
        include("scripts/build-android-ffi.sh", "Cargo.toml", "Cargo.lock")
        include("crates/aniwatch-*/Cargo.toml", "crates/aniwatch-*/src/**")
        exclude("crates/aniwatch-desktop/**")
    })
    outputs.dir(nativeOutput)
}

tasks.named("preBuild") {
    dependsOn(buildAndroidFfi)
}

android {
    namespace = "dev.aniwatch"
    compileSdk = 35

    sourceSets.named("main") {
        java.srcDir(nativeOutput.map { it.dir("kotlin") })
        jniLibs.srcDir(nativeOutput.map { it.dir("jniLibs") })
    }

    defaultConfig {
        applicationId = "dev.aniwatch"
        minSdk = 26
        targetSdk = 35
        versionCode = 2
        versionName = "0.1.1-beta"

        ndk {
            abiFilters += listOf("arm64-v8a", "x86_64")
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = true
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro"
            )
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    kotlinOptions {
        jvmTarget = "17"
    }

    buildFeatures {
        compose = true
    }

    packaging {
        resources {
            excludes += "/META-INF/{AL2.0,LGPL2.1}"
        }
    }
}

dependencies {
    val composeBom = platform("androidx.compose:compose-bom:2024.12.01")
    implementation(composeBom)
    androidTestImplementation(composeBom)

    implementation("androidx.core:core-ktx:1.15.0")
    implementation("androidx.activity:activity-compose:1.9.3")
    implementation("androidx.lifecycle:lifecycle-runtime-ktx:2.8.7")
    implementation("androidx.lifecycle:lifecycle-viewmodel-compose:2.8.7")
    implementation("androidx.navigation:navigation-compose:2.8.5")

    implementation("androidx.compose.ui:ui")
    implementation("androidx.compose.ui:ui-tooling-preview")
    implementation("androidx.compose.material3:material3")
    implementation("androidx.compose.material:material-icons-extended")

    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.9.0")
    implementation("net.java.dev.jna:jna:5.15.0@aar")

    // Native Media3 (ExoPlayer) video slot + GPU video upscaling shaders
    implementation("androidx.media3:media3-exoplayer:1.5.1")
    implementation("androidx.media3:media3-exoplayer-hls:1.5.1")
    implementation("androidx.media3:media3-effect:1.5.1")
    implementation("androidx.media3:media3-ui:1.5.1")
    implementation("androidx.media3:media3-session:1.5.1")

    // WorkManager background trigger delegating to Rust Core
    implementation("androidx.work:work-runtime-ktx:2.10.0")

    // Coil strictly for local File paths resolved by Rust BlobStore (zero HTTP/OkHttp in UI)
    implementation("io.coil-kt:coil-compose:2.7.0")

    testImplementation("junit:junit:4.13.2")
}
