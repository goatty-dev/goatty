# The bindings are found by name: by JNA, and by the core through JNI.
-keep class dev.goatty.mobile.core.** { *; }
-keep class com.sun.jna.** { *; }
-keep class * implements com.sun.jna.** { *; }
-dontwarn java.awt.**
