Use ENOATTR for a missing extended attribute on FreeBSD.

FreeBSD has no ENODATA errno; the provider's "attribute not found" code is
ENOATTR.

--- crates/shell/src/vfs.rs.orig
+++ crates/shell/src/vfs.rs
@@ -646,9 +646,12 @@ fn xattr_name(name: &BStr) -> io::Result<std::ffi::OsString> {
 
 /// `ENOATTR`: a provider reported no attribute of that name.
 fn no_such_attribute() -> io::Error {
-	#[cfg(any(target_os = "macos", target_os = "ios"))]
+	#[cfg(any(target_os = "macos", target_os = "ios", target_os = "freebsd"))]
 	return io::Error::from_raw_os_error(libc::ENOATTR);
-	#[cfg(all(unix, not(any(target_os = "macos", target_os = "ios"))))]
+	#[cfg(all(
+		unix,
+		not(any(target_os = "macos", target_os = "ios", target_os = "freebsd"))
+	))]
 	return io::Error::from_raw_os_error(libc::ENODATA);
 	#[cfg(not(unix))]
 	return io::ErrorKind::NotFound.into();
