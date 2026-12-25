Define IUTF8 for FreeBSD.

The libc crate does not expose IUTF8 on FreeBSD; use the kernel's value
(0x4000), as the Linux branch already does for the same reason.

--- crates/shell/src/sys/tty.rs.orig
+++ crates/shell/src/sys/tty.rs
@@ -92,9 +92,9 @@ mod unix {
 	];
 
 	/// `IUTF8` (not in every libc target module).
-	#[cfg(target_os = "linux")]
+	#[cfg(any(target_os = "linux", target_os = "freebsd"))]
 	const IUTF8: libc::tcflag_t = 0o040000;
-	#[cfg(not(target_os = "linux"))]
+	#[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
 	const IUTF8: libc::tcflag_t = libc::IUTF8;
 
 	/// The platform's `c_cc` index for each [`CtlChar`] it has.
