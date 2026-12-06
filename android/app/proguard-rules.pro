# JNI: libmydesk_android.so looks these up by name.
-keep class app.mydesk.core.NativeBridge { *; }
# Accessibility/foreground services and activities are referenced from the manifest
# (kept by AAPT rules automatically).
