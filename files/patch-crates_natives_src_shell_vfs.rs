Map the ENODATA errno name to ENOATTR on FreeBSD.

FreeBSD has no ENODATA errno; ENOATTR is its "no data" code.

--- crates/natives/src/shell/vfs.rs.orig
+++ crates/natives/src/shell/vfs.rs
@@ -1650,7 +1650,10 @@ fn errno_for_code(code: &str) -> Option<i32> {
 		"ELOOP" => libc::ELOOP,
 		"ENAMETOOLONG" => libc::ENAMETOOLONG,
 		"EBADF" => libc::EBADF,
+		#[cfg(not(target_os = "freebsd"))]
 		"ENODATA" => libc::ENODATA,
+		#[cfg(target_os = "freebsd")]
+		"ENODATA" => libc::ENOATTR,
 		#[cfg(any(target_os = "linux", target_os = "android"))]
 		"ENOATTR" => libc::ENODATA,
 		#[cfg(not(any(target_os = "linux", target_os = "android")))]
