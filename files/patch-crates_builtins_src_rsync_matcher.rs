Use ENOATTR for the short-read status on FreeBSD.

FreeBSD has no ENODATA errno; the equivalent "no data" code is ENOATTR.

--- crates/builtins/src/rsync/matcher.rs.orig
+++ crates/builtins/src/rsync/matcher.rs
@@ -740,7 +740,11 @@ impl<'d> Window<'d> {
 fn enodata() -> io::Error {
 	#[cfg(unix)]
 	{
-		io::Error::from_raw_os_error(libc::ENODATA)
+		#[cfg(target_os = "freebsd")]
+		let errno = libc::ENOATTR;
+		#[cfg(not(target_os = "freebsd"))]
+		let errno = libc::ENODATA;
+		io::Error::from_raw_os_error(errno)
 	}
 	#[cfg(not(unix))]
 	{
