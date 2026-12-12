# Weft Go embedding (experimental)

This experimental nested Go module embeds the WebAssembly C ABI without cgo.
`Bytes()` returns a copy of the module, and `Version` is checked against the
release tag. The host compiles the bytes with wazero and owns the runtime,
compilation cache, instance lifecycle, and memory limit.

Create one instance per goroutine and never share an instance concurrently.
Close an instance after any trap; WASM builds abort on panic, so `catch_unwind`
cannot convert a panic into an error envelope. Set an explicit memory limit in
the host runtime.

The build output is ignored on `main`. For Go module consumers, make a
release-only commit containing `bindings/go/weft.wasm`; force-add the ignored
file with `git add -f` and keep that commit out of `main`. After creating that
commit, run `scripts/build-go-weft-wasm.sh` again and
`scripts/check-release-version.py vX.Y.Z`; the build must match the tracked
artifact and the module version. Tag the checked release commit
`bindings/go/vX.Y.Z`. Reproducible bytes require the same source, lockfile,
pinned toolchain and target, build flags, and linker environment; the artifact
is not compressed.
