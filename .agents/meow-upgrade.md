# Rust Core release updates

The [meow-rs fork](https://github.com/Ive4/meow-rs) owns the engine, FlClash
compatibility crate and build matrix. It publishes desktop executables and
separate Android JNI and HarmonyOS C-ABI libraries. Consult [the binary integration
manual](https://github.com/Ive4/meow-rs/blob/main/docs/flclash-core.md) when
changing a native interface or fixing a platform build.

1. Build and test the compatible Core in the fork. Dispatch the FlClash Core
   workflow with a fresh fork tag and verify that its release exposes every
   target in the current pin.
2. Update [the release pin](../core/meow-release.json) with the published tag,
   source commit and per-asset SHA-256. Use the same release as the build and
   test input, including each mobile target's companion C++ runtime.
3. Run the backup and Core contract tests and package the changed platforms.
   Inspect the packaged executable or native library. Validate native TUN,
   platform permissions and service recovery on the corresponding device.
4. Roll back by restoring the previous complete pin and rebuilding the app.

The [0.28 compatibility ledger](https://github.com/Ive4/FlClashX/blob/46b2453d760f0b91de8a900f69e04cc2576ae6fc/.agents/meow-upgrade.md)
records the behavior and test cases the fork carries forward.
