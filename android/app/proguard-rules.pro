# App + generated UniFFI bindings (dev.mhdibrahimcn.torust.ffi): JNA reflects on their
# Structure fields and callback interfaces.
-keep class dev.mhdibrahimcn.torust.** { *; }
# JNA
-keep class com.sun.jna.** { *; }
-keep class * implements com.sun.jna.** { *; }
-dontwarn java.awt.**
