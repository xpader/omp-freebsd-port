Report total memory on FreeBSD.

Read hw.physmem through sysctlbyname, the FreeBSD counterpart of the Linux
/proc/meminfo and macOS hw.memsize implementations.

--- crates/builtins/src/ps.rs.orig
+++ crates/builtins/src/ps.rs
@@ -1315,6 +1315,24 @@ fn ps_total_memory_bytes() -> Option<u64> {
 	(status == 0 && size == std::mem::size_of::<u64>()).then_some(value)
 }
 
+#[cfg(target_os = "freebsd")]
+fn ps_total_memory_bytes() -> Option<u64> {
+	let mut value = 0_u64;
+	let mut size = std::mem::size_of::<u64>();
+	// SAFETY: the output pointer names a writable u64 and `size` reports its
+	// exact capacity; hw.physmem has no input buffer.
+	let status = unsafe {
+		libc::sysctlbyname(
+			c"hw.physmem".as_ptr(),
+			(&raw mut value).cast(),
+			&raw mut size,
+			std::ptr::null_mut(),
+			0,
+		)
+	};
+	(status == 0 && size == std::mem::size_of::<u64>()).then_some(value)
+}
+
 #[cfg(target_os = "windows")]
 fn ps_total_memory_bytes() -> Option<u64> {
 	None
