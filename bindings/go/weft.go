// Package weft embeds the Weft C ABI compiled for WebAssembly.
package weft

import _ "embed"

// Version is the next Weft release version. Release checks require it to match
// the tag before publishing the nested Go module.
const Version = "0.4.60"

//go:embed weft.wasm
var wasmModule []byte

// Bytes returns the release WebAssembly module.
func Bytes() []byte {
	return append([]byte(nil), wasmModule...)
}
