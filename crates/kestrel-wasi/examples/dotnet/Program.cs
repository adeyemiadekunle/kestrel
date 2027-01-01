// Embed Kestrel's single-artifact WASI runtime in C# / .NET via Wasmtime.
// Build first: ./scripts/build-wasi.sh dist/wasi-p1 wasm32-wasip1
using System;
using System.IO;
using Wasmtime;

var inPath = Path.GetTempFileName();
var outPath = Path.GetTempFileName();
try
{
    File.WriteAllText(
        inPath,
        "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"execute_code\",\"params\":{\"code\":\"return 6 * 7;\"}}\n"
    );

    using var engine = new Engine();
    using var module = Module.FromFile(engine, "dist/wasi-p1/kestrel-wasi.wasm");
    using var linker = new Linker(engine);
    linker.DefineWasi();

    using var store = new Store(engine);
    store.SetWasiConfiguration(
        new WasiConfiguration()
            .WithStandardInput(inPath)
            .WithStandardOutput(outPath)
    );

    var instance = linker.Instantiate(store, module);
    instance.GetAction("_start")?.Invoke();

    Console.WriteLine(File.ReadAllText(outPath));
}
finally
{
    File.Delete(inPath);
    File.Delete(outPath);
}
