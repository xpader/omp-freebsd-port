Add the FreeBSD process platform implementation.

The process-tree module only carried linux, macos and windows backends, so
omp-shell did not build on FreeBSD. Add a FreeBSD backend built on the
kinfo_proc sysctl interface:

- identity is pinned by ki_start (timeval) so a recycled PID cannot
  impersonate the original process;
- process lookups use the 4-element [CTL_KERN, KERN_PROC, KERN_PROC_PID, pid]
  MIB and the full-table scan uses the 3-element [CTL_KERN, KERN_PROC,
  KERN_PROC_ALL] MIB (a trailing selector is rejected with EINVAL);
- descendants are collected post-order (leaves first) from a single snapshot;
- the async exit wait uses kqueue EVFILT_PROC/NOTE_EXIT, the same mechanism
  as the macOS backend (libc::kevent on FreeBSD also needs the ext field).

--- crates/shell/src/proctree.rs.orig
+++ crates/shell/src/proctree.rs
@@ -581,6 +581,303 @@ mod platform {
 			.collect()
 	}
 }
+#[cfg(target_os = "freebsd")]
+mod platform {
+	use std::{
+		collections::{HashMap, HashSet},
+		ffi::CStr,
+		fs,
+		ptr,
+	};
+
+	use super::ProcessStatus;
+
+	/// FreeBSD does not expose pidfds; identity is pinned via the kernel-reported
+	/// `ki_start` timeval so a recycled PID does not silently impersonate the
+	/// original target.
+	#[derive(Clone)]
+	pub struct Process {
+		pid:         i32,
+		start_sec:   u64,
+		start_usec:  u64,
+	}
+
+	fn read_kinfo_proc(pid: i32) -> Option<libc::kinfo_proc> {
+		if pid <= 0 {
+			return None;
+		}
+		let mut info: libc::kinfo_proc = unsafe { std::mem::zeroed() };
+		let mut mib = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_PID, pid];
+		let mut size: usize = std::mem::size_of::<libc::kinfo_proc>();
+		let result = unsafe {
+			libc::sysctl(
+				mib.as_mut_ptr(),
+				mib.len() as u32,
+				(&raw mut info).cast::<std::ffi::c_void>(),
+				&raw mut size,
+				ptr::null_mut(),
+				0,
+			)
+		};
+		if result < 0 || size != std::mem::size_of::<libc::kinfo_proc>() {
+			return None;
+		}
+		Some(info)
+	}
+
+	fn snapshot_all_kinfo() -> Vec<libc::kinfo_proc> {
+		// `KERN_PROC_ALL` takes a three-element MIB; a trailing selector is rejected.
+		let mut mib = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_ALL];
+		let mut size = 0usize;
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
+		let ok = unsafe {
+			libc::sysctl(
+				mib.as_mut_ptr(),
+				mib.len() as u32,
+				buffer.as_mut_ptr().cast::<std::ffi::c_void>(),
+				&raw mut size,
+				ptr::null_mut(),
+				0,
+			)
+		} == 0;
+		if !ok {
+			return Vec::new();
+		}
+		let actual = (size / std::mem::size_of::<libc::kinfo_proc>()).min(count);
+		unsafe { buffer.set_len(actual) };
+		buffer
+	}
+
+	impl Process {
+		pub fn from_pid(pid: i32) -> Option<Self> {
+			if pid <= 0 {
+				return None;
+			}
+			let info = read_kinfo_proc(pid)?;
+			if info.ki_pid != pid {
+				return None;
+			}
+			Some(Self {
+				pid,
+				start_sec:  info.ki_start.tv_sec as u64,
+				start_usec: info.ki_start.tv_usec as u64,
+			})
+		}
+
+		pub const fn pid(&self) -> i32 {
+			self.pid
+		}
+
+		pub fn children(&self) -> Vec<Self> {
+			if self.live_kinfo().is_none() {
+				return Vec::new();
+			}
+			let tree = build_process_tree();
+			Self::children_from_tree(self.pid, &tree)
+		}
+
+		pub fn parent_pid(&self) -> Option<i32> {
+			let info = self.live_kinfo()?;
+			let ppid = info.ki_ppid;
+			if ppid > 0 { Some(ppid) } else { None }
+		}
+
+		pub fn args(&self) -> Vec<String> {
+			if self.live_kinfo().is_none() {
+				return Vec::new();
+			}
+			let Ok(data) = fs::read(format!("/proc/{}/cmdline", self.pid)) else {
+				return Vec::new();
+			};
+			data.split(|&byte| byte == 0)
+				.filter(|part| !part.is_empty())
+				.map(|part| String::from_utf8_lossy(part).into_owned())
+				.collect()
+		}
+
+		pub fn executable_name(&self) -> Option<String> {
+			let info = self.live_kinfo()?;
+			let comm: &[u8] = unsafe { CStr::from_ptr(info.ki_comm.as_ptr()) }.to_bytes();
+			Some(String::from_utf8_lossy(comm).into_owned())
+		}
+
+		pub fn kill(&self, signal: i32) -> bool {
+			if self.live_kinfo().is_none() {
+				return false;
+			}
+			// SAFETY: `kill` takes integer identifiers by value and does not
+			// access caller-owned memory.
+			unsafe { libc::kill(self.pid, signal) == 0 }
+		}
+
+		pub fn group_id(&self) -> Option<i32> {
+			let info = self.live_kinfo()?;
+			let pgid = info.ki_pgid;
+			if pgid > 0 { Some(pgid) } else { None }
+		}
+
+		/// Walk the descendant tree in post-order (leaves first), de-duplicating
+		/// by PID so concurrent reparenting cannot trap us in a cycle.
+		pub fn descendants(&self) -> Vec<Self> {
+			let tree = build_process_tree();
+			let mut out = Vec::new();
+			let mut visited = HashSet::new();
+			visited.insert(self.pid);
+			Self::collect_descendants_from_tree(self.pid, &tree, &mut visited, &mut out);
+			out
+		}
+
+		fn children_from_tree(parent: i32, tree: &HashMap<i32, Vec<i32>>) -> Vec<Self> {
+			let Some(child_pids) = tree.get(&parent) else {
+				return Vec::new();
+			};
+			child_pids
+				.iter()
+				.copied()
+				.filter_map(Self::from_pid)
+				.collect()
+		}
+
+		fn collect_descendants_from_tree(
+			parent: i32,
+			tree: &HashMap<i32, Vec<i32>>,
+			visited: &mut HashSet<i32>,
+			out: &mut Vec<Self>,
+		) {
+			let Some(child_pids) = tree.get(&parent) else {
+				return;
+			};
+			for &child_pid in child_pids {
+				if !visited.insert(child_pid) {
+					continue;
+				}
+				let Some(child) = Self::from_pid(child_pid) else {
+					continue;
+				};
+				// Post-order: grandchildren first, so leaf processes get signalled
+				// before their parents during tree termination.
+				Self::collect_descendants_from_tree(child_pid, tree, visited, out);
+				out.push(child);
+			}
+		}
+
+		pub fn status(&self) -> ProcessStatus {
+			if self.live_kinfo().is_some() {
+				ProcessStatus::Running
+			} else {
+				ProcessStatus::Exited
+			}
+		}
+
+		/// Resolves once the process exits, through a kqueue `NOTE_EXIT`
+		/// filter — the same mechanism the macOS implementation uses.
+		pub async fn exited(&self) -> std::io::Result<()> {
+			use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
+
+			// SAFETY: `kqueue` takes no arguments; a negative result is an error.
+			let kq = unsafe { libc::kqueue() };
+			if kq < 0 {
+				return Err(std::io::Error::last_os_error());
+			}
+			// SAFETY: `kq` is a fresh descriptor nothing else owns.
+			let kq = unsafe { OwnedFd::from_raw_fd(kq) };
+			// Scoped so the raw record (its `udata` is a `*mut c_void`) is gone
+			// before the await below; holding it would make this future `!Send`.
+			let registered = {
+				let change = libc::kevent {
+					ident:  self.pid as libc::uintptr_t,
+					filter: libc::EVFILT_PROC,
+					flags:  libc::EV_ADD | libc::EV_ONESHOT,
+					fflags: libc::NOTE_EXIT,
+					data:   0,
+					udata:  ptr::null_mut(),
+					ext:    [0; 4],
+				};
+				// SAFETY: `change` is one initialized change record; with no event
+				// buffer the call only registers it and the null timeout is unused.
+				unsafe {
+					libc::kevent(kq.as_raw_fd(), &raw const change, 1, ptr::null_mut(), 0, ptr::null())
+				}
+			};
+			if registered < 0 {
+				let err = std::io::Error::last_os_error();
+				// No such process: it is already gone.
+				return (err.raw_os_error() == Some(libc::ESRCH)).ok_or(err);
+			}
+			// The pid may have been reused before the filter was registered, in
+			// which case it watches another process; confirm identity after.
+			if self.status() != ProcessStatus::Running {
+				return Ok(());
+			}
+			// SAFETY: the `OwnedFd` keeps the kqueue open and unchanged for the
+			// `AsyncFd`'s lifetime.
+			let kq = unsafe {
+				tokio::io::unix::AsyncFd::register_with_interest(kq, tokio::io::Interest::READABLE)
+			}?;
+			let _ready = kq.readable().await?;
+			Ok(())
+		}
+
+		/// Returns the current `kinfo_proc` only if it still describes the same
+		/// process this reference was opened on — i.e. the start time has not
+		/// changed.
+		fn live_kinfo(&self) -> Option<libc::kinfo_proc> {
+			let info = read_kinfo_proc(self.pid)?;
+			let sec = info.ki_start.tv_sec as u64;
+			let usec = info.ki_start.tv_usec as u64;
+			if sec == self.start_sec && usec == self.start_usec {
+				Some(info)
+			} else {
+				None
+			}
+		}
+	}
+
+	/// Build a `ppid -> [pids]` map from a one-shot `KERN_PROC_ALL` scan.
+	pub(super) fn build_process_tree() -> HashMap<i32, Vec<i32>> {
+		let procs = snapshot_all_kinfo();
+		let mut tree: HashMap<i32, Vec<i32>> = HashMap::with_capacity(procs.len() / 2);
+		for info in &procs {
+			let pid = info.ki_pid;
+			let ppid = info.ki_ppid;
+			if pid <= 0 || ppid <= 0 {
+				continue;
+			}
+			tree.entry(ppid).or_default().push(pid);
+		}
+		tree
+	}
+
+	/// Find processes whose `ki_comm` matches `target` exactly or as a suffix
+	/// (so `target = ".../omp"` matches comm `omp`).
+	pub fn find_by_path(target: &str) -> Vec<Process> {
+		snapshot_all_kinfo()
+			.into_iter()
+			.filter(|info| info.ki_pid > 0)
+			.filter(|info| {
+				let comm: &[u8] = unsafe { CStr::from_ptr(info.ki_comm.as_ptr()) }.to_bytes();
+				let comm = String::from_utf8_lossy(comm);
+				comm == target || target.ends_with(comm.as_ref())
+			})
+			.filter_map(|info| Process::from_pid(info.ki_pid))
+			.collect()
+	}
+}
 #[cfg(target_os = "windows")]
 mod platform {
 	use std::{
