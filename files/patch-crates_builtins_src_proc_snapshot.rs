Add FreeBSD process snapshots and sysctl primitives for the builtins.

ps, top, pgrep, pkill and pidwait read the process table through ProcInfo.
Provide a FreeBSD ProcInfo built from kinfo_proc (KERN_PROC_ALL,
KERN_PROC_INC_THREAD for threads, KERN_PROC_ARGS for argv), the sys module
used by omp-shell (cmdline, env_value via KERN_PROC_ENV), and enable the
existing HostProcesses / ChainNode / ProcInfo cfg gates for FreeBSD.

ProcInfo keeps owned scalar fields instead of the kinfo_proc record: the
record contains raw kernel pointers, which would make every future holding a
snapshot !Send.

--- crates/builtins/src/proc_snapshot.rs.orig
+++ crates/builtins/src/proc_snapshot.rs
@@ -154,7 +154,7 @@ fn procargs2_env(buffer: &[u8]) -> impl Iterator<Item = &[u8]> {
 }
 
 /// The value of the first `name=value` among `vars`; `None` when none sets `name`.
-#[cfg(any(target_os = "linux", target_os = "macos"))]
+#[cfg(any(target_os = "linux", target_os = "macos", target_os = "freebsd"))]
 fn env_var_value<'a>(mut vars: impl Iterator<Item = &'a [u8]>, name: &[u8]) -> Option<&'a [u8]> {
 	vars.find_map(|var| var.strip_prefix(name)?.strip_prefix(b"="))
 }
@@ -1334,6 +1334,585 @@ mod proc_snapshot {
 	}
 }
 
+/// FreeBSD process primitives: the same sysctl queries the snapshot uses.
+#[cfg(target_os = "freebsd")]
+pub mod sys {
+	/// The argument vector from `kern.proc.args`; `None` when unreadable.
+	pub fn cmdline(pid: i32) -> Option<Vec<String>> {
+		if pid <= 0 {
+			return None;
+		}
+		let mut mib = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_ARGS, pid];
+		let mut size = 0usize;
+		// SAFETY: sizing query with a null output buffer only writes the size.
+		let ok = unsafe {
+			libc::sysctl(
+				mib.as_mut_ptr(),
+				mib.len() as u32,
+				std::ptr::null_mut(),
+				&raw mut size,
+				std::ptr::null_mut(),
+				0,
+			)
+		} == 0;
+		if !ok {
+			return None;
+		}
+		if size == 0 {
+			return Some(Vec::new());
+		}
+		let mut data = vec![0u8; size];
+		let mut size = size;
+		// SAFETY: `data` is writable for `size` bytes and the kernel fills it.
+		let ok = unsafe {
+			libc::sysctl(
+				mib.as_mut_ptr(),
+				mib.len() as u32,
+				data.as_mut_ptr().cast(),
+				&raw mut size,
+				std::ptr::null_mut(),
+				0,
+			)
+		} == 0;
+		if !ok {
+			return None;
+		}
+		data.truncate(size);
+		Some(
+			data
+				.split(|&byte| byte == 0)
+				.filter(|part| !part.is_empty())
+				.map(|part| String::from_utf8_lossy(part).into_owned())
+				.collect(),
+		)
+	}
+
+	/// The value of `name` in the environment `pid` was exec'd with
+	/// (`kern.proc.env`); `None` when unset or unreadable.
+	pub fn env_value(pid: i32, name: &[u8]) -> Option<Vec<u8>> {
+		if pid <= 0 {
+			return None;
+		}
+		let mut mib = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_ENV, pid];
+		let mut size = 0usize;
+		// SAFETY: sizing query with a null output buffer only writes the size.
+		let ok = unsafe {
+			libc::sysctl(
+				mib.as_mut_ptr(),
+				mib.len() as u32,
+				std::ptr::null_mut(),
+				&raw mut size,
+				std::ptr::null_mut(),
+				0,
+			)
+		} == 0;
+		if !ok || size == 0 {
+			return None;
+		}
+		let mut data = vec![0u8; size];
+		let mut size = size;
+		// SAFETY: `data` is writable for `size` bytes and the kernel fills it.
+		let ok = unsafe {
+			libc::sysctl(
+				mib.as_mut_ptr(),
+				mib.len() as u32,
+				data.as_mut_ptr().cast(),
+				&raw mut size,
+				std::ptr::null_mut(),
+				0,
+			)
+		} == 0;
+		if !ok {
+			return None;
+		}
+		data.truncate(size);
+		super::env_var_value(data.split(|&byte| byte == 0), name).map(<[u8]>::to_vec)
+	}
+}
+
+/// FreeBSD process primitives: `kinfo_proc` snapshots via sysctl.
+#[cfg(target_os = "freebsd")]
+mod proc_snapshot {
+	use std::{
+		collections::HashMap,
+		ffi::CStr,
+		path::Path,
+		time::{Duration, SystemTime, UNIX_EPOCH},
+	};
+
+	use super::{CpuTimes, ProcessStatus, ThreadInfo};
+
+	/// `FSCALE` from `<sys/param.h>`: `ki_pctcpu` counts in 1/2048 units.
+	const FSCALE: f64 = 2048.0;
+
+	/// Reads the `kinfo_proc` describing `pid`'s process leader.
+	fn read_kinfo_proc(pid: i32) -> Option<libc::kinfo_proc> {
+		if pid <= 0 {
+			return None;
+		}
+		let mut info: libc::kinfo_proc = unsafe { std::mem::zeroed() };
+		let mut mib = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_PID, pid];
+		let mut size = size_of::<libc::kinfo_proc>();
+		// SAFETY: `info` is a writable kinfo_proc and `size` carries its exact size.
+		let result = unsafe {
+			libc::sysctl(
+				mib.as_mut_ptr(),
+				mib.len() as u32,
+				(&raw mut info).cast(),
+				&raw mut size,
+				std::ptr::null_mut(),
+				0,
+			)
+		};
+		(result == 0 && size == size_of::<libc::kinfo_proc>()).then_some(info)
+	}
+
+	/// One `kinfo_proc` per thread of `pid`.
+	fn read_thread_kinfo(pid: i32) -> Vec<libc::kinfo_proc> {
+		if pid <= 0 {
+			return Vec::new();
+		}
+		let mut mib = [
+			libc::CTL_KERN,
+			libc::KERN_PROC,
+			libc::KERN_PROC_PID | libc::KERN_PROC_INC_THREAD,
+			pid,
+		];
+		let mut size = 0usize;
+		// SAFETY: sizing query with a null output buffer only writes the size.
+		let ok = unsafe {
+			libc::sysctl(
+				mib.as_mut_ptr(),
+				mib.len() as u32,
+				std::ptr::null_mut(),
+				&raw mut size,
+				std::ptr::null_mut(),
+				0,
+			)
+		} == 0;
+		if !ok || size < size_of::<libc::kinfo_proc>() {
+			return Vec::new();
+		}
+		let count = size / size_of::<libc::kinfo_proc>();
+		let mut buffer: Vec<libc::kinfo_proc> = Vec::with_capacity(count);
+		let mut size = count * size_of::<libc::kinfo_proc>();
+		// SAFETY: `buffer` is writable for `size` bytes and the kernel fills it.
+		let ok = unsafe {
+			libc::sysctl(
+				mib.as_mut_ptr(),
+				mib.len() as u32,
+				buffer.as_mut_ptr().cast(),
+				&raw mut size,
+				std::ptr::null_mut(),
+				0,
+			)
+		} == 0;
+		if !ok {
+			return Vec::new();
+		}
+		let actual = (size / size_of::<libc::kinfo_proc>()).min(count);
+		// SAFETY: the kernel wrote exactly `actual` initialized records.
+		unsafe { buffer.set_len(actual) };
+		buffer
+	}
+
+	/// One `kinfo_proc` per process from a one-shot `kern.proc.all` scan.
+	fn snapshot_all() -> Vec<libc::kinfo_proc> {
+		// `KERN_PROC_ALL` takes a three-element MIB; a trailing selector is rejected.
+		let mut mib = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_ALL];
+		let mut size = 0usize;
+		// SAFETY: sizing query with a null output buffer only writes the size.
+		let ok = unsafe {
+			libc::sysctl(
+				mib.as_mut_ptr(),
+				mib.len() as u32,
+				std::ptr::null_mut(),
+				&raw mut size,
+				std::ptr::null_mut(),
+				0,
+			)
+		} == 0;
+		if !ok || size < size_of::<libc::kinfo_proc>() {
+			return Vec::new();
+		}
+		let count = size / size_of::<libc::kinfo_proc>();
+		let mut buffer: Vec<libc::kinfo_proc> = Vec::with_capacity(count);
+		let mut size = count * size_of::<libc::kinfo_proc>();
+		// SAFETY: `buffer` is writable for `size` bytes and the kernel fills it.
+		let ok = unsafe {
+			libc::sysctl(
+				mib.as_mut_ptr(),
+				mib.len() as u32,
+				buffer.as_mut_ptr().cast(),
+				&raw mut size,
+				std::ptr::null_mut(),
+				0,
+			)
+		} == 0;
+		if !ok {
+			return Vec::new();
+		}
+		let actual = (size / size_of::<libc::kinfo_proc>()).min(count);
+		// SAFETY: the kernel wrote exactly `actual` initialized records.
+		unsafe { buffer.set_len(actual) };
+		buffer
+	}
+
+	/// The argument vector from `kern.proc.args`, NUL separated.
+	fn read_args(pid: i32) -> Vec<String> {
+		if pid <= 0 {
+			return Vec::new();
+		}
+		let mut mib = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_ARGS, pid];
+		let mut size = 0usize;
+		// SAFETY: sizing query with a null output buffer only writes the size.
+		let ok = unsafe {
+			libc::sysctl(
+				mib.as_mut_ptr(),
+				mib.len() as u32,
+				std::ptr::null_mut(),
+				&raw mut size,
+				std::ptr::null_mut(),
+				0,
+			)
+		} == 0;
+		if !ok || size == 0 {
+			return Vec::new();
+		}
+		let mut data = vec![0u8; size];
+		let mut size = size;
+		// SAFETY: `data` is writable for `size` bytes and the kernel fills it.
+		let ok = unsafe {
+			libc::sysctl(
+				mib.as_mut_ptr(),
+				mib.len() as u32,
+				data.as_mut_ptr().cast(),
+				&raw mut size,
+				std::ptr::null_mut(),
+				0,
+			)
+		} == 0;
+		if !ok {
+			return Vec::new();
+		}
+		data.truncate(size);
+		data
+			.split(|&byte| byte == 0)
+			.filter(|part| !part.is_empty())
+			.map(|part| String::from_utf8_lossy(part).into_owned())
+			.collect()
+	}
+
+	/// The NUL-terminated fixed char array at `pointer` as a lossy `String`.
+	///
+	/// # Safety
+	/// `pointer` must name a valid NUL-terminated byte buffer.
+	unsafe fn fixed_string(pointer: *const libc::c_char) -> String {
+		// SAFETY: guaranteed by the caller.
+		unsafe { CStr::from_ptr(pointer) }.to_string_lossy().into_owned()
+	}
+
+	/// Maps a `ki_stat` value to the `ps` state letter.
+	fn state_letter(stat: libc::c_char) -> char {
+		match stat {
+			libc::SIDL => 'I',
+			libc::SRUN => 'R',
+			libc::SSLEEP => 'S',
+			libc::SSTOP => 'T',
+			libc::SZOMB => 'Z',
+			_ => '?',
+		}
+	}
+
+	/// Converts a `timeval` into a `Duration`, saturating negative fields to zero.
+	fn duration_from_timeval(value: libc::timeval) -> Duration {
+		let seconds = u64::try_from(value.tv_sec).unwrap_or(0);
+		let micros = u64::try_from(value.tv_usec).unwrap_or(0);
+		Duration::from_secs(seconds) + Duration::from_micros(micros)
+	}
+
+	/// The scalar process fields a snapshot needs after the kernel record is gone.
+	///
+	/// Kept as plain integers and strings so the snapshot is `Send`; holding the
+	/// raw `kinfo_proc` (with its kernel pointers) would make every future that
+	/// owns a snapshot `!Send`.
+	#[derive(Clone)]
+	struct ProcFields {
+		pid:          i32,
+		ppid:         i32,
+		pgid:         i32,
+		sid:          i32,
+		tpgid:        i32,
+		tdev:         u64,
+		ruid:         u32,
+		uid:          u32,
+		rgid:         u32,
+		egid:         u32,
+		size:         u64,
+		rssize:       i64,
+		start_sec:    i64,
+		start_usec:   i64,
+		flag:         i64,
+		stat:         i8,
+		nice:         i32,
+		numthreads:   i32,
+		pri_user:     u8,
+		minflt:       i64,
+		majflt:       i64,
+		utime:        Duration,
+		stime:        Duration,
+		comm:         String,
+		wmesg:        String,
+	}
+
+	fn fields_from_kinfo(info: &libc::kinfo_proc) -> ProcFields {
+		// SAFETY: ki_comm and ki_wmesg are kernel-filled fixed buffers with NUL termination.
+		let comm = unsafe { fixed_string(info.ki_comm.as_ptr()) };
+		// SAFETY: same, for the sleep message buffer.
+		let wmesg = unsafe { fixed_string(info.ki_wmesg.as_ptr()) };
+		ProcFields {
+			pid:        info.ki_pid,
+			ppid:       info.ki_ppid,
+			pgid:       info.ki_pgid,
+			sid:        info.ki_sid,
+			tpgid:      info.ki_tpgid,
+			tdev:       info.ki_tdev,
+			ruid:       info.ki_ruid,
+			uid:        info.ki_uid,
+			rgid:       info.ki_rgid,
+			egid:       info.ki_groups[0],
+			size:       info.ki_size as u64,
+			rssize:     info.ki_rssize as i64,
+			start_sec:  info.ki_start.tv_sec as i64,
+			start_usec: info.ki_start.tv_usec as i64,
+			flag:       info.ki_flag as i64,
+			stat:       info.ki_stat as i8,
+			nice:       info.ki_nice as i32,
+			numthreads: info.ki_numthreads,
+			pri_user:   info.ki_pri.pri_user,
+			minflt:     info.ki_rusage.ru_minflt as i64,
+			majflt:     info.ki_rusage.ru_majflt as i64,
+			utime:      duration_from_timeval(info.ki_rusage.ru_utime),
+			stime:      duration_from_timeval(info.ki_rusage.ru_stime),
+			comm,
+			wmesg,
+		}
+	}
+
+	#[derive(Clone)]
+	pub struct ProcInfo {
+		fields: ProcFields,
+		args:   Vec<String>,
+	}
+
+	impl ProcInfo {
+		fn from_kinfo(info: &libc::kinfo_proc) -> Option<Self> {
+			(info.ki_pid > 0).then(|| Self {
+				fields: fields_from_kinfo(info),
+				args:   read_args(info.ki_pid),
+			})
+		}
+
+		pub fn all() -> Vec<Self> {
+			snapshot_all()
+				.iter()
+				.filter_map(Self::from_kinfo)
+				.collect()
+		}
+
+		fn from_pid(pid: i32) -> Option<Self> {
+			let info = read_kinfo_proc(pid)?;
+			(info.ki_pid == pid).then(|| Self {
+				fields: fields_from_kinfo(&info),
+				args:   read_args(pid),
+			})
+		}
+
+		/// Reads `pid`'s record only if it still describes the process this
+		/// reference was opened on (the start time has not changed).
+		fn live_fields(&self) -> Option<ProcFields> {
+			let info = read_kinfo_proc(self.fields.pid)?;
+			let fields = fields_from_kinfo(&info);
+			(fields.start_sec == self.fields.start_sec && fields.start_usec == self.fields.start_usec)
+				.then_some(fields)
+		}
+
+		pub const fn pid(&self) -> i32 {
+			self.fields.pid
+		}
+
+		pub const fn ppid(&self) -> Option<i32> {
+			Some(self.fields.ppid)
+		}
+
+		pub fn args(&self) -> Vec<String> {
+			self.args.clone()
+		}
+
+		pub fn group_id(&self) -> Option<i32> {
+			(self.fields.pgid > 0).then_some(self.fields.pgid)
+		}
+
+		pub fn session_id(&self) -> Option<i32> {
+			(self.fields.sid > 0).then_some(self.fields.sid)
+		}
+
+		pub const fn real_user_id(&self) -> Option<u32> {
+			Some(self.fields.ruid)
+		}
+
+		pub const fn effective_user_id(&self) -> Option<u32> {
+			Some(self.fields.uid)
+		}
+
+		pub const fn real_group_id(&self) -> Option<u32> {
+			Some(self.fields.rgid)
+		}
+
+		pub const fn effective_group_id(&self) -> Option<u32> {
+			Some(self.fields.egid)
+		}
+
+		pub fn terminal_id(&self) -> Option<u64> {
+			let device = self.fields.tdev;
+			(device != 0 && device != u64::MAX).then_some(device)
+		}
+
+		pub fn terminal_group_id(&self) -> Option<i32> {
+			(self.fields.tpgid > 0).then_some(self.fields.tpgid)
+		}
+
+		pub const fn priority(&self) -> Option<i32> {
+			Some(self.fields.pri_user as i32)
+		}
+
+		pub const fn flags(&self) -> Option<u64> {
+			Some(self.fields.flag as u64)
+		}
+
+		pub const fn minor_faults(&self) -> Option<u64> {
+			Some(self.fields.minflt as u64)
+		}
+
+		pub const fn major_faults(&self) -> Option<u64> {
+			Some(self.fields.majflt as u64)
+		}
+
+		pub fn wchan(&self) -> Option<String> {
+			(!self.fields.wmesg.is_empty()).then(|| self.fields.wmesg.clone())
+		}
+
+		pub fn state(&self) -> char {
+			state_letter(self.fields.stat)
+		}
+
+		/// Whether this is an exited process its parent has not reaped yet.
+		pub const fn is_zombie(&self) -> bool {
+			self.fields.stat == libc::SZOMB
+		}
+
+		pub const fn start_time(&self) -> u64 {
+			if self.fields.start_sec == 0 {
+				// Without a comparable timestamp, do not treat this process
+				// as an older parent.
+				return u64::MAX;
+			}
+			(self.fields.start_sec as u64)
+				.saturating_mul(1_000_000)
+				.saturating_add(self.fields.start_usec as u64)
+		}
+
+		pub fn started_at(&self) -> Option<SystemTime> {
+			if self.fields.start_sec == 0 {
+				return None;
+			}
+			UNIX_EPOCH.checked_add(
+				Duration::from_secs(self.fields.start_sec as u64)
+					+ Duration::from_micros(self.fields.start_usec as u64),
+			)
+		}
+
+		pub fn age(&self) -> Option<Duration> {
+			SystemTime::now().duration_since(self.started_at()?).ok()
+		}
+
+		pub fn match_name(&self) -> String {
+			self
+				.args
+				.first()
+				.and_then(|arg| Path::new(arg).file_name())
+				.map(|name| name.to_string_lossy().into_owned())
+				.filter(|name| !name.is_empty())
+				.unwrap_or_else(|| self.command_name())
+		}
+
+		pub fn command_name(&self) -> String {
+			self.fields.comm.clone()
+		}
+
+		pub fn status(&self) -> ProcessStatus {
+			match self.live_fields() {
+				Some(fields) if fields.stat != libc::SZOMB => ProcessStatus::Running,
+				_ => ProcessStatus::Exited,
+			}
+		}
+
+		pub fn signal(&self, signal: i32, _queue: Option<i32>) -> bool {
+			if self.live_fields().is_none() {
+				return false;
+			}
+			// SAFETY: identity was rechecked immediately before the scalar kill call.
+			unsafe { libc::kill(self.fields.pid, signal) == 0 }
+		}
+
+		pub fn cpu_times(&self) -> Option<CpuTimes> {
+			Some(CpuTimes { user: self.fields.utime, system: self.fields.stime })
+		}
+
+		pub fn resident_bytes(&self) -> Option<u64> {
+			let pages = u64::try_from(self.fields.rssize).ok()?;
+			// SAFETY: sysconf reads a process-global constant.
+			let page_size = u64::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) }).ok()?;
+			(page_size > 0).then(|| pages.saturating_mul(page_size))
+		}
+
+		pub const fn virtual_bytes(&self) -> Option<u64> {
+			Some(self.fields.size)
+		}
+
+		pub fn thread_count(&self) -> Option<u32> {
+			u32::try_from(self.fields.numthreads).ok()
+		}
+
+		pub const fn nice(&self) -> Option<i32> {
+			Some(self.fields.nice)
+		}
+	}
+
+	/// Lists every thread of each process from a per-process `INC_THREAD` scan.
+	pub fn threads_by_pid(processes: &[ProcInfo]) -> HashMap<i32, Vec<ThreadInfo>> {
+		processes
+			.iter()
+			.map(|process| (process.fields.pid, process_threads(process.fields.pid)))
+			.collect()
+	}
+
+	fn process_threads(pid: i32) -> Vec<ThreadInfo> {
+		read_thread_kinfo(pid).iter().map(thread_info).collect()
+	}
+
+	fn thread_info(info: &libc::kinfo_proc) -> ThreadInfo {
+		ThreadInfo {
+			state:        state_letter(info.ki_stat),
+			priority:     Some(info.ki_pri.pri_user as i32),
+			policy:       None,
+			user_time:    Some(duration_from_timeval(info.ki_rusage.ru_utime)),
+			system_time:  Some(duration_from_timeval(info.ki_rusage.ru_stime)),
+			cpu_percent:  Some(f64::from(info.ki_pctcpu) * 100.0 / FSCALE),
+		}
+	}
+}
+
 /// Windows process primitives: Toolhelp snapshots and process handles.
 #[cfg(target_os = "windows")]
 pub mod sys {
@@ -2109,7 +2688,7 @@ mod proc_snapshot {
 	}
 }
 
-#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
+#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows", target_os = "freebsd"))]
 pub use proc_snapshot::{ProcInfo, threads_by_pid};
 
 /// The processes a signal must never reach: this one and its ancestors.
@@ -2133,7 +2712,7 @@ pub use proc_snapshot::{ProcInfo, threads_by_pid};
 ///
 /// Listing is unaffected: `pgrep` still reports ancestors and `ps` still shows
 /// them. Only signalling consults this.
-#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
+#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows", target_os = "freebsd"))]
 pub struct HostProcesses {
 	/// This process and its ancestors, nearest first.
 	pub pids:  smallvec::SmallVec<[i32; 16]>,
@@ -2146,7 +2725,7 @@ pub struct HostProcesses {
 /// Keeping the walk over this rather than over [`ProcInfo`] lets the recycling
 /// cases — which are otherwise only reachable by winning a race against the OS —
 /// be tested with a synthetic tree.
-#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
+#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows", target_os = "freebsd"))]
 #[derive(Clone, Copy)]
 struct ChainNode {
 	ppid:  Option<i32>,
@@ -2156,7 +2735,7 @@ struct ChainNode {
 	start: u64,
 }
 
-#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
+#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows", target_os = "freebsd"))]
 impl HostProcesses {
 	/// Whether signalling `target` would reach this process or one of its
 	/// ancestors.
@@ -2242,7 +2821,7 @@ impl HostProcesses {
 	}
 }
 
-#[cfg(all(test, any(target_os = "linux", target_os = "macos", target_os = "windows")))]
+#[cfg(all(test, any(target_os = "linux", target_os = "macos", target_os = "windows", target_os = "freebsd")))]
 mod tests {
 	use super::{HostProcesses, ProcInfo};
 
