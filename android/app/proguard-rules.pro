# Keep JNA classes, structures, and callbacks used by UniFFI Kotlin bindings
-keep class com.sun.jna.** { *; }
-keep class * implements com.sun.jna.** { *; }
-keepclassmembers class * extends com.sun.jna.Structure {
    public <fields>;
    public <methods>;
}
-keepattributes *Annotation*,Signature,InnerClasses,EnclosingMethod

# Keep UniFFI generated Kotlin bindings
-keep class uniffi.aniwatch_ffi.** { *; }
-keep interface uniffi.aniwatch_ffi.** { *; }

# Keep WorkManager worker reflection constructor
-keep class dev.aniwatch.core.SyncWorker { <init>(...); }

-dontwarn com.sun.jna.**
-dontwarn java.awt.**
-dontwarn javax.naming.**
