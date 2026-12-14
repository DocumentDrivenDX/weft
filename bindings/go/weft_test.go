package weft

import (
	"bufio"
	"bytes"
	"context"
	"encoding/base64"
	"encoding/json"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"

	"github.com/tetratelabs/wazero"
	"github.com/tetratelabs/wazero/api"
)

type wasmHost struct {
	ctx     context.Context
	mod     api.Module
	call    api.Function
	free    api.Function
	alloc   api.Function
	dealloc api.Function
}

func loadWasm(t *testing.T) *wasmHost {
	t.Helper()
	ctx := context.Background()
	rt := wazero.NewRuntime(ctx)
	compiled, err := rt.CompileModule(ctx, Bytes())
	if err != nil {
		t.Fatal(err)
	}
	if len(compiled.ImportedFunctions()) != 0 || len(compiled.ImportedMemories()) != 0 {
		t.Fatal("Weft module must have no imports")
	}
	mod, err := rt.InstantiateModule(ctx, compiled, wazero.NewModuleConfig())
	if err != nil {
		t.Fatal(err)
	}
	host := &wasmHost{ctx: ctx, mod: mod,
		call: mod.ExportedFunction("weft_call"), free: mod.ExportedFunction("weft_free"),
		alloc: mod.ExportedFunction("weft_alloc"), dealloc: mod.ExportedFunction("weft_dealloc")}
	if host.call == nil || host.free == nil || host.alloc == nil || host.dealloc == nil {
		t.Fatal("missing C ABI or memory allocator exports")
	}
	t.Cleanup(func() { _ = rt.Close(ctx) })
	return host
}

func (h *wasmHost) callJSON(t *testing.T, name, input string) string {
	t.Helper()
	nameBytes, inputBytes := append([]byte(name), 0), append([]byte(input), 0)
	namePtr := h.allocate(t, nameBytes)
	inputPtr := h.allocate(t, inputBytes)
	defer h.deallocate(t, namePtr, len(nameBytes))
	defer h.deallocate(t, inputPtr, len(inputBytes))
	result, err := h.call.Call(h.ctx, uint64(namePtr), uint64(inputPtr))
	if err != nil || len(result) != 1 {
		t.Fatalf("weft_call failed: result=%v err=%v", result, err)
	}
	outputPtr := uint32(result[0])
	defer func() {
		if _, err := h.free.Call(h.ctx, uint64(outputPtr)); err != nil {
			t.Errorf("weft_free failed: %v", err)
		}
	}()
	return readCString(t, h.mod.Memory(), outputPtr)
}

func (h *wasmHost) allocate(t *testing.T, data []byte) uint32 {
	t.Helper()
	result, err := h.alloc.Call(h.ctx, uint64(len(data)))
	if err != nil || len(result) != 1 || result[0] == 0 {
		t.Fatalf("weft_alloc failed: result=%v err=%v", result, err)
	}
	ptr := uint32(result[0])
	if !h.mod.Memory().Write(ptr, data) {
		t.Fatalf("could not write %d bytes at %d", len(data), ptr)
	}
	return ptr
}

func (h *wasmHost) deallocate(t *testing.T, ptr uint32, size int) {
	t.Helper()
	if _, err := h.dealloc.Call(h.ctx, uint64(ptr), uint64(size)); err != nil {
		t.Errorf("weft_dealloc failed: %v", err)
	}
}

func readCString(t *testing.T, memory api.Memory, ptr uint32) string {
	t.Helper()
	data, ok := memory.Read(ptr, memory.Size()-ptr)
	if !ok {
		t.Fatalf("could not read string at %d", ptr)
	}
	end := bytes.IndexByte(data, 0)
	if end < 0 {
		t.Fatal("unterminated C string")
	}
	return string(data[:end])
}

type parityCall struct {
	name  string
	input string
	wasm  string
}

func nativeCalls(t *testing.T, calls []parityCall) []string {
	t.Helper()
	root, err := filepath.Abs(filepath.Join("..", ".."))
	if err != nil {
		t.Fatal(err)
	}
	cmd := exec.Command("cargo", "run", "--locked", "-j", "4", "--quiet", "--manifest-path",
		filepath.Join(root, "Cargo.toml"), "-p", "weft-ffi", "--example", "native_oracle")
	var stdin strings.Builder
	for _, call := range calls {
		stdin.WriteString(call.name)
		stdin.WriteByte('\n')
		stdin.WriteString(call.input)
		stdin.WriteByte('\n')
	}
	cmd.Stdin = strings.NewReader(stdin.String())
	var stderr bytes.Buffer
	cmd.Stderr = &stderr
	output, err := cmd.Output()
	if err != nil {
		t.Fatalf("native oracle failed: %v: %s", err, strings.TrimSpace(stderr.String()))
	}
	scanner := bufio.NewScanner(bytes.NewReader(output))
	var responses []string
	for scanner.Scan() {
		responses = append(responses, scanner.Text())
	}
	if err := scanner.Err(); err != nil {
		t.Fatal(err)
	}
	if len(responses) != len(calls) {
		t.Fatalf("native oracle returned %d responses for %d calls", len(responses), len(calls))
	}
	return responses
}

func request(protocol, operation, input string) string {
	return `{"protocol":"` + protocol + `","operation":"` + operation + `","input":` + input + `}`
}

func programFrom(t *testing.T, response string) json.RawMessage {
	t.Helper()
	var result struct {
		Program json.RawMessage `json:"program"`
	}
	if err := json.Unmarshal([]byte(response), &result); err != nil || len(result.Program) == 0 {
		t.Fatalf("compile did not return a program: %s (err %v)", response, err)
	}
	return result.Program
}

func checkInput(t *testing.T, program, results string) string {
	t.Helper()
	var out bytes.Buffer
	out.WriteString(`{"program":`)
	out.WriteString(program)
	out.WriteString(`,"results":`)
	out.WriteString(results)
	out.WriteByte('}')
	return out.String()
}

func TestWasmMatchesNativeReadCheckGraphPairAndRefusals(t *testing.T) {
	host := loadWasm(t)
	var calls []parityCall
	add := func(name, input string) string {
		output := host.callJSON(t, name, input)
		calls = append(calls, parityCall{name: name, input: input, wasm: output})
		return output
	}

	inspect := request("truss-host/0.1", "installation.inspect", `{}`)
	inspectOutput := add("compile_truss_installation_inspect_json", inspect)
	inspectProgram := programFrom(t, inspectOutput)
	inspectResults := `{"statements":[{"rows":[["false",null,null,null,null,null,null]]}]}`
	inspectCheck := checkInput(t, string(inspectProgram), inspectResults)
	add("check_truss_installation_inspect_json", inspectCheck)

	// This is a valid release manifest and an admitted object-read request.
	release := `{"manifest_base64":"eyJyZWxlYXNlSWQiOiJnby13YXNtLXRlc3QifQ=="}`
	objectRead := request("truss-host/0.2", "object.read_by_key",
		`{"release":`+release+`,"type":{"document_id":"doc","module_id":"mod","record_id":"record"},"key":[{"kind":"string","text":"clé"}]}`)
	graphCompile := add("compile_truss_object_read_by_key_json", objectRead)
	graphProgram := programFrom(t, graphCompile)
	graphCheck := checkInput(t, string(graphProgram), `{}`)
	add("check_truss_object_read_by_key_json", graphCheck)

	batch := request("truss-host/0.3", "graph.apply_batch",
		`{"release":`+release+`,"putNodes":[],"putLinks":[],"deleteNodes":[{"type":["doc","mod","record"],"key":[{"kind":"string","text":"clé"}]}],"deleteLinks":[]}`)
	batchProgram := programFrom(t, add("compile_truss_graph_apply_batch_json", batch))
	applied := base64.StdEncoding.EncodeToString([]byte(`{"outcome":"applied","created":"0","changed":"0","deleted":"1","unchanged":"0"}`))
	batchCheck := checkInput(t, string(batchProgram), `{"statements":[{"rows":[["`+applied+`"]]}]}`)
	if out := add("check_truss_graph_apply_batch_json", batchCheck); !strings.Contains(out, `"outcome":"ok"`) {
		t.Fatalf("expected applied batch, got %s", out)
	}

	refused := request("truss-host/0.1", "object.read_by_key",
		`{"release":`+release+`,"type":{"document_id":"doc","module_id":"mod","record_id":"record"},"key":[{"kind":"string","text":"k"}]}`)
	if out := add("compile_truss_object_read_by_key_json", refused); !strings.Contains(out, `"code":"unsupported_protocol"`) {
		t.Fatalf("expected protocol refusal, got %s", out)
	}
	nonASCII := request("truss-host/0.1", "installation.inspect", `{"note":"雪🚀"}`)
	if out := add("compile_truss_installation_inspect_json", nonASCII); !strings.Contains(out, `"outcome":"refused"`) {
		t.Fatalf("expected non-ASCII request refusal, got %s", out)
	}

	native := nativeCalls(t, calls)
	for i, call := range calls {
		if call.wasm != native[i] {
			t.Errorf("%s differs from native ABI:\nwasm:   %s\nnative: %s", call.name, call.wasm, native[i])
		}
	}
	name := "compile_truss_installation_inspect_json"
	input := request("truss-host/0.1", "installation.inspect", `{}`)
	if got := host.callJSON(t, name, input); !strings.HasPrefix(got, `{"program":`) {
		t.Fatalf("unexpected read result: %s", got)
	}
	steadySize := host.mod.Memory().Size()
	for i := 0; i < 1000; i++ {
		if got := host.callJSON(t, name, input); !strings.HasPrefix(got, `{"program":`) {
			t.Fatalf("call %d returned unexpected result: %s", i, got)
		}
	}
	if got := host.mod.Memory().Size(); got != steadySize {
		t.Fatalf("linear memory grew after warmup despite releasing buffers: before=%d after=%d", steadySize, got)
	}
}
