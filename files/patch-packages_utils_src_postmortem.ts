Skip the SIGUSR1 inspector handler on FreeBSD.

omp registers process.on("SIGUSR1") to open the inspector on demand. On
FreeBSD JavaScriptCore keeps SIGUSR1 as its GC thread suspend/resume signal
(Bun only repoints it to SIGPWR on Linux, and its FreeBSD signal registration
does not reserve sigThreadSuspendResume), so a JS listener replaces JSC's
handler and every stop-the-world GC then waits forever. The stray SIGUSR1
also fires the handler, which is why "Inspector opened: undefined" shows up
unexpectedly.

Keep the handler on the other platforms; SIGUSR2 (omp debug) is unaffected.

--- packages/utils/src/postmortem.ts.orig
+++ packages/utils/src/postmortem.ts
@@ -823,8 +823,13 @@ export function installProcessHandlers(): void {
 		.on("SIGINT", async () => {
 			await runCleanup(Reason.SIGINT);
 			exitProcess(stopSignalsAreRequests ? 0 : 130); // 128 + SIGINT (2)
-		})
-		.on("SIGUSR1", async () => {
+		});
+	// On FreeBSD JSC keeps SIGUSR1 as its GC thread suspend/resume signal (Bun only
+	// repoints it to SIGPWR on Linux), and Bun's FreeBSD signal registration does not
+	// reserve it. A JS listener on SIGUSR1 replaces JSC's handler and deadlocks every
+	// stop-the-world pause, so the inspector hotkey is unavailable there.
+	if (process.platform !== "freebsd") {
+		process.on("SIGUSR1", async () => {
 			if (inspectorOpened) return;
 			inspectorOpened = true;
 			// Signal-only boundary: successful startup never constructs inspector.
@@ -832,7 +837,9 @@ export function installProcessHandlers(): void {
 			inspector.open(undefined, undefined, false);
 			const url = inspector.url();
 			process.stderr.write(`Inspector opened: ${url}\n`);
-		})
+		});
+	}
+	process
 		.on("SIGUSR2", () => {
 			const handler = debugSignalHandler;
 			if (!handler) {
