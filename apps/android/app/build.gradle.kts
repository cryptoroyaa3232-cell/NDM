plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

// Release signing comes from the environment (CI secrets or a throw-away key); never from files in the repo.
val keystorePath: String? = System.getenv("NOVA_KEYSTORE_PATH")

// The screens are the Android app's own web UI (apps/android/ui): nothing from the Windows app is copied in.
val copyUi by tasks.registering(Copy::class) {
    from(file("../ui")) { exclude("README*") }
    into(layout.buildDirectory.dir("generated/ui/ui"))
}

android {
    namespace = "app.nova.android"
    compileSdk = 35

    // Android Gradle Plugin 8 disables BuildConfig generation unless explicitly enabled.
    buildFeatures {
        buildConfig = true
    }

    defaultConfig {
        applicationId = "app.nova.android"
        minSdk = 29 // Android 10: MediaStore.Downloads lets us save without storage permissions
        targetSdk = 35
        versionCode = System.getenv("NOVA_VERSION_CODE")?.toIntOrNull() ?: 1
        versionName = System.getenv("NOVA_VERSION") ?: "0.4.5"
        ndk { abiFilters += listOf("arm64-v8a", "armeabi-v7a", "x86_64") }
    }

    signingConfigs {
        if (keystorePath != null) {
            create("release") {
                storeFile = file(keystorePath)
                storePassword = System.getenv("NOVA_KEYSTORE_PASSWORD")
                keyAlias = System.getenv("NOVA_KEY_ALIAS")
                keyPassword = System.getenv("NOVA_KEY_PASSWORD")
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            if (keystorePath != null) signingConfig = signingConfigs.getByName("release")
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    kotlinOptions { jvmTarget = "17" }
    // Lint is not needed to produce the APK and its "vital" release check can stop a build over warnings.
    lint {
        checkReleaseBuilds = false
        abortOnError = false
    }
    sourceSets { getByName("main") { assets.srcDir(layout.buildDirectory.dir("generated/ui")) } }
    packaging { resources.excludes += "/META-INF/{AL2.0,LGPL2.1}" }
}

dependencies {
    implementation("androidx.core:core-ktx:1.15.0")
    implementation("androidx.work:work-runtime-ktx:2.10.0")
    testImplementation("junit:junit:4.13.2")
    // The unit tests run on a plain JVM, where android.jar only has stubs of org.json.
    testImplementation("org.json:json:20240303")
}

tasks.matching { it.name == "preBuild" }.configureEach { dependsOn(copyUi) }
