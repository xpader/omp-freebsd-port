Disable the desktop automation module on FreeBSD.

The desktop module (mouse/keyboard input, screen capture, accessibility) is
built on enigo/xcap for macOS and Windows and Linux-specific crates for
Linux; it does not compile on FreeBSD (EscapeMonitor, ControlLease and
AxHandle variants exist only for those platforms). The generated JS surface
falls back to missingNativeClass / adaptDesktopSession, so leaving it out
keeps the rest of the addon working.

--- crates/natives/src/lib.rs.orig
+++ crates/natives/src/lib.rs
@@ -37,6 +37,7 @@ pub mod console_threads;
 pub mod crash_handler;
 #[cfg(target_os = "linux")]
 mod dbus_rt;
+#[cfg(not(target_os = "freebsd"))]
 pub mod desktop;
 pub mod devicecheck;
 pub mod diff;
