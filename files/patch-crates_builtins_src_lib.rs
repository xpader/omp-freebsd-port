Export the process primitives (proc_sys) from omp-builtins on FreeBSD.

The re-export was gated to linux, macos and windows; omp-shell builds its
identity-pinned process references on it.

--- crates/builtins/src/lib.rs.orig
+++ crates/builtins/src/lib.rs
@@ -309,6 +309,11 @@ pub use proc_snapshot::{ProcInfo, ProcessStatus};
 /// implementation.
 #[cfg(all(
 	feature = "util.procs",
-	any(target_os = "linux", target_os = "macos", target_os = "windows")
+	any(
+		target_os = "linux",
+		target_os = "macos",
+		target_os = "windows",
+		target_os = "freebsd"
+	)
 ))]
 pub use proc_snapshot::sys as proc_sys;
