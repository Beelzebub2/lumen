# WebRTC: Java classes are called from native code through JNI.
-keep class org.webrtc.** { *; }
-dontwarn org.webrtc.**
# The WebRTC library registers its JNI methods through org.jni_zero when it loads.
-keep class org.jni_zero.** { *; }
-dontwarn org.jni_zero.**

# Ktor server and its optional dependencies that do not exist on Android.
-keep class io.ktor.server.cio.** { *; }
-keepclassmembers class io.ktor.** { volatile <fields>; }
-dontwarn io.ktor.**
-dontwarn org.slf4j.**
-dontwarn java.lang.management.**
-dontwarn javax.naming.**
-dontwarn sun.misc.**

# kotlinx.coroutines
-keepclassmembers class kotlinx.coroutines.** { volatile <fields>; }
-dontwarn kotlinx.coroutines.**
