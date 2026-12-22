# JNA finds its own classes and the bindings' structures by name.
-keep class com.sun.jna.** { *; }
-keep class * extends com.sun.jna.Structure { *; }
-keep interface * extends com.sun.jna.Library { *; }
-keep interface * extends com.sun.jna.Callback { *; }
-keep class dev.goatty.mobile.core.** { *; }
-dontwarn java.awt.**
