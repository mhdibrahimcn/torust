plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.compose)
    alias(libs.plugins.roborazzi)
}

android {
    namespace = "dev.mhdibrahimcn.torust"
    compileSdk {
        version = release(37) { minorApiLevel = 2 }
    }

    defaultConfig {
        applicationId = "dev.mhdibrahimcn.torust"
        minSdk = 26
        targetSdk = 36
        versionCode = 1
        versionName = "0.1.0"
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
        // Rust engine by default. `-Ptorust.demo=true` builds the demo app on FakeTorustRepository
        // (canned data, no native code needed); the Compose UI tests in androidTest expect it.
        val demo = providers.gradleProperty("torust.demo").map { it.toBoolean() }.getOrElse(false)
        buildConfigField("boolean", "USE_FAKE_REPOSITORY", demo.toString())
    }

    // One APK per ABI for sideload/GitHub releases (an arm64 phone skips ~24 MB of unused native code),
    // plus a universal APK. These are the ABIs android/build-rust.sh builds libtorust_mobile.so for.
    splits {
        abi {
            isEnable = true
            reset()
            include("arm64-v8a", "armeabi-v7a", "x86_64")
            isUniversalApk = true
        }
    }
    // JNA ships ABIs the engine isn't built for; keep them out of the universal APK.
    packaging {
        jniLibs {
            excludes += listOf("lib/x86/**", "lib/armeabi/**", "lib/mips/**", "lib/mips64/**", "lib/riscv64/**", "lib/loongarch64/**", "lib/s390x/**", "lib/ppc64le/**")
        }
    }

    // Release signing from env (keystore lives outside the repo):
    // TORUST_KEYSTORE, TORUST_KEYSTORE_PASSWORD, TORUST_KEY_ALIAS, TORUST_KEY_PASSWORD.
    val releaseKeystore = providers.environmentVariable("TORUST_KEYSTORE").orNull
    signingConfigs {
        if (releaseKeystore != null) {
            create("release") {
                storeFile = file(releaseKeystore)
                storePassword = providers.environmentVariable("TORUST_KEYSTORE_PASSWORD").orNull
                keyAlias = providers.environmentVariable("TORUST_KEY_ALIAS").getOrElse("torust")
                keyPassword = providers.environmentVariable("TORUST_KEY_PASSWORD").orNull
                    ?: providers.environmentVariable("TORUST_KEYSTORE_PASSWORD").orNull
            }
        }
    }

    buildTypes {
        release {
            if (releaseKeystore != null) signingConfig = signingConfigs.getByName("release")
            isMinifyEnabled = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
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
    testOptions {
        unitTests {
            isIncludeAndroidResources = true
            all {
                it.systemProperty("robolectric.pixelCopyRenderMode", "hardware")
                it.maxHeapSize = "3g"
            }
        }
    }
}

// Per-ABI versionCodes (base * 10 + n) so a store or updater always prefers the matching split.
androidComponents {
    onVariants { variant ->
        variant.outputs.forEach { output ->
            val abi = output.filters.find { it.filterType == com.android.build.api.variant.FilterConfiguration.FilterType.ABI }?.identifier
            val n = mapOf("armeabi-v7a" to 1, "arm64-v8a" to 2, "x86_64" to 3)[abi] ?: 0
            output.versionCode.set((output.versionCode.orNull ?: 1) * 10 + n)
        }
    }
}

kotlin {
    compilerOptions {
        jvmTarget.set(org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17)
        optIn.addAll(
            "androidx.compose.material3.ExperimentalMaterial3Api",
            "androidx.compose.material3.ExperimentalMaterial3ExpressiveApi",
            "androidx.compose.foundation.ExperimentalFoundationApi",
        )
    }
}

roborazzi {
    outputDir.set(file("screenshots"))
}

dependencies {
    implementation(libs.androidx.core.ktx)
    implementation(libs.androidx.activity.compose)
    implementation(libs.androidx.lifecycle.runtime.compose)
    implementation(libs.androidx.lifecycle.viewmodel.compose)
    implementation(libs.androidx.lifecycle.process)
    implementation(libs.androidx.navigation.compose)
    implementation(platform(libs.compose.bom))
    implementation(libs.compose.ui)
    implementation(libs.compose.ui.graphics)
    implementation(libs.compose.ui.tooling.preview)
    implementation(libs.compose.material3)
    implementation(libs.kotlinx.coroutines.android)
    // UniFFI bindings load libtorust_mobile.so through JNA.
    implementation("net.java.dev.jna:jna:${libs.versions.jna.get()}@aar")
    debugImplementation(libs.compose.ui.tooling)
    debugImplementation(libs.compose.ui.test.manifest)

    testImplementation(libs.junit)
    testImplementation(libs.kotlinx.coroutines.test)
    testImplementation(libs.robolectric)
    testImplementation(libs.androidx.test.core)
    testImplementation(libs.androidx.test.ext.junit)
    testImplementation(platform(libs.compose.bom))
    testImplementation(libs.compose.ui.test.junit4)
    testImplementation(libs.roborazzi)
    testImplementation(libs.roborazzi.compose)
    testImplementation(libs.roborazzi.junit.rule)

    androidTestImplementation(platform(libs.compose.bom))
    androidTestImplementation(libs.compose.ui.test.junit4)
    androidTestImplementation(libs.androidx.test.runner)
    androidTestImplementation(libs.androidx.test.rules)
    androidTestImplementation(libs.androidx.test.ext.junit)
    androidTestImplementation(libs.kotlinx.coroutines.test)
}
