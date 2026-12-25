Accept FreeBSD in the native addon platform list.

The loader's hardcoded SUPPORTED_PLATFORMS rejected freebsd-x64 before even
probing for the built addon.

--- packages/natives/native/loader-state.js.orig
+++ packages/natives/native/loader-state.js
@@ -37,6 +37,8 @@ const SUPPORTED_PLATFORMS = [
 	"darwin-arm64",
 	"win32-x64",
 	"win32-arm64",
+	"freebsd-x64",
+	"freebsd-arm64",
 ];
 
 /**
