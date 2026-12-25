Fix the getnameinfo hostlen type on FreeBSD.

FreeBSD's getnameinfo takes the host length as size_t, while Linux takes
socklen_t; cast to the platform type.

--- crates/shell/src/sys/socket.rs.orig
+++ crates/shell/src/sys/socket.rs
@@ -385,7 +385,7 @@ fn reverse(addr: IpAddr) -> Option<BString> {
 			(&raw const ss).cast(),
 			len,
 			host.as_mut_ptr(),
-			host.len() as libc::socklen_t,
+			host.len() as _,
 			std::ptr::null_mut(),
 			0,
 			libc::NI_NAMEREQD,
