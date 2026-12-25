Add the FreeBSD process table module for omp-shell.

Implements list(), info(), now() and signal_pinned() through kinfo_proc
sysctl snapshots so the shell's leak checks, session/group membership and
identity-pinned signalling work on FreeBSD.

--- crates/shell/src/sys/proc.rs.orig
+++ crates/shell/src/sys/proc.rs
@@ -460,6 +460,138 @@ mod sys {
 	}
 }
 
+/// FreeBSD's process table through `kinfo_proc` sysctl snapshots.
+#[cfg(target_os = "freebsd")]
+mod sys {
+	use std::{ffi::CStr, io, ptr};
+
+	use bstr::BString;
+
+	use super::{ProcInfo, ProcState};
+
+	fn read_kinfo_proc(pid: i32) -> Option<libc::kinfo_proc> {
+		if pid <= 0 {
+			return None;
+		}
+		let mut info: libc::kinfo_proc = unsafe { std::mem::zeroed() };
+		let mut mib = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_PID, pid];
+		let mut size = std::mem::size_of::<libc::kinfo_proc>();
+		// SAFETY: `info` is writable for `size` bytes and the kernel fills it.
+		let result = unsafe {
+			libc::sysctl(
+				mib.as_mut_ptr(),
+				mib.len() as u32,
+				(&raw mut info).cast(),
+				&raw mut size,
+				ptr::null_mut(),
+				0,
+			)
+		};
+		(result == 0 && size == std::mem::size_of::<libc::kinfo_proc>()).then_some(info)
+	}
+
+	fn snapshot_all() -> Vec<libc::kinfo_proc> {
+		// `KERN_PROC_ALL` takes a three-element MIB; a trailing selector is rejected.
+		let mut mib = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_ALL];
+		let mut size = 0usize;
+		// SAFETY: sizing query with a null buffer only writes the size.
+		let ok = unsafe {
+			libc::sysctl(
+				mib.as_mut_ptr(),
+				mib.len() as u32,
+				ptr::null_mut(),
+				&raw mut size,
+				ptr::null_mut(),
+				0,
+			)
+		} == 0;
+		if !ok || size < std::mem::size_of::<libc::kinfo_proc>() {
+			return Vec::new();
+		}
+		let count = size / std::mem::size_of::<libc::kinfo_proc>();
+		let mut buffer: Vec<libc::kinfo_proc> = Vec::with_capacity(count);
+		let mut size = count * std::mem::size_of::<libc::kinfo_proc>();
+		// SAFETY: `buffer` is writable for `size` bytes and the kernel fills it.
+		let ok = unsafe {
+			libc::sysctl(
+				mib.as_mut_ptr(),
+				mib.len() as u32,
+				buffer.as_mut_ptr().cast(),
+				&raw mut size,
+				ptr::null_mut(),
+				0,
+			)
+		} == 0;
+		if !ok {
+			return Vec::new();
+		}
+		let actual = (size / std::mem::size_of::<libc::kinfo_proc>()).min(count);
+		// SAFETY: the kernel wrote exactly `actual` initialized records.
+		unsafe { buffer.set_len(actual) };
+		buffer
+	}
+
+	fn proc_from_kinfo(info: &libc::kinfo_proc) -> ProcInfo {
+		// SAFETY: ki_comm is a kernel-filled fixed buffer with NUL termination.
+		let name = unsafe { CStr::from_ptr(info.ki_comm.as_ptr()) }.to_bytes();
+		let state = match info.ki_stat {
+			libc::SRUN => ProcState::Running,
+			libc::SSLEEP => ProcState::Sleeping,
+			libc::SSTOP => ProcState::Stopped,
+			libc::SZOMB => ProcState::Zombie,
+			_ => ProcState::Other,
+		};
+		ProcInfo {
+			pid:   info.ki_pid,
+			ppid:  info.ki_ppid,
+			pgid:  info.ki_pgid,
+			sid:   info.ki_sid,
+			state,
+			name:  BString::from(name),
+			start: (info.ki_start.tv_sec as u64)
+				.saturating_mul(1_000_000)
+				.saturating_add(info.ki_start.tv_usec as u64),
+		}
+	}
+
+	pub fn list() -> io::Result<Vec<ProcInfo>> {
+		Ok(snapshot_all()
+			.iter()
+			.filter(|info| info.ki_pid > 0)
+			.map(proc_from_kinfo)
+			.collect())
+	}
+
+	pub fn info(pid: i32) -> Option<ProcInfo> {
+		read_kinfo_proc(pid)
+			.filter(|info| info.ki_pid == pid)
+			.map(|info| proc_from_kinfo(&info))
+	}
+
+	pub fn now() -> io::Result<u64> {
+		let since = std::time::SystemTime::now()
+			.duration_since(std::time::UNIX_EPOCH)
+			.map_err(io::Error::other)?;
+		Ok(since.as_micros() as u64)
+	}
+
+	pub fn signal_pinned(p: &ProcInfo, sig: i32) -> io::Result<bool> {
+		if info(p.pid).is_none_or(|now| now.start != p.start) {
+			return Ok(false);
+		}
+		// SAFETY: plain syscall without pointer arguments.
+		if unsafe { libc::kill(p.pid, sig) } == 0 {
+			return Ok(true);
+		}
+		let e = io::Error::last_os_error();
+		if e.raw_os_error() == Some(libc::ESRCH) {
+			Ok(false)
+		} else {
+			Err(e)
+		}
+	}
+}
+
 #[cfg(test)]
 mod tests {
 	use super::*;
